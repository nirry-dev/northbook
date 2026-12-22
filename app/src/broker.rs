//! The only code that sends orders: to a paper account in TWS or IB Gateway on this computer.
//!
//! It runs on its own connection, apart from the one that reads prices. It places only orders that
//! `Orders::release` has checked and written to disk, one limit order each, good for the day. It never sends
//! one twice: after a lost connection it asks IBKR what happened and records the answer.
//!
//! Two threads share the connection. One looks contracts up, quotes options and sends orders, which can take
//! seconds. The other listens and cancels, so a stop never waits for a lookup.

use crate::feed::{World, take};
use crate::fmt::{num, pct, usd};
use crate::options;
use crate::orders::{Cmd, Held, Opt, Order, Orders, Paper, Price, Route, State, now, what};
use crate::rules::VENUES;
use ibapi::accounts::{Position, PositionUpdate};
use ibapi::client::blocking::Client;
use ibapi::contracts::{Contract, ExpirationDate, OptionRight, SecurityType, TradingSession};
use ibapi::market_data::MarketDataType;
use ibapi::market_data::realtime::TickTypes;
use ibapi::notices::Notice;
use ibapi::orders::{Action, ExecutionFilter, Order as Ticket, OrderStatusKind, OrderType, OrderUpdate, Orders as Listed, TimeInForce};
use ibapi::subscriptions::SubscriptionItem;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use time::PrimitiveDateTime;

const CLIENT: i32 = 62;
const LOST: &str = "The paper connection was lost. Check that TWS or IB Gateway is still running";
/// How long IBKR may take over one lookup. TWS has been seen never to answer.
const LOOKUP: Duration = Duration::from_secs(10);

/// Connect the paper account. Orders wait until IBKR has listed its positions and today's profit.
pub fn connect(world: Arc<Mutex<World>>, port: u16, wake: impl Fn() + Send + Sync + 'static) {
    let (tx, rx) = channel();
    {
        let o = &mut take(&world).orders;
        if let Some(s) = o.send.take() {
            let _ = s.send(Cmd::Stop);
        }
        o.lost();
        o.paper = Paper::Busy(format!("Looking for IBKR on port {port}"));
    }
    std::thread::Builder::new()
        .name("orders".into())
        .spawn(move || {
            let mine = tx.clone();
            if let Err(e) = run(&world, port, mine, &rx, &wake) {
                // A newer connection has told this one to stop.
                if !matches!(rx.try_recv(), Ok(Cmd::Stop)) {
                    let o = &mut take(&world).orders;
                    o.lost();
                    o.paper = Paper::Failed(e.clone());
                    if o.open() > 0 {
                        o.warn(&e);
                    }
                }
            }
            wake();
        })
        .unwrap();
}

/// Now in New York, without a time zone database: US daylight saving runs from 2:00 on the second Sunday of
/// March to 2:00 on the first Sunday of November.
pub fn new_york(unix: i64) -> PrimitiveDateTime {
    let utc = time::OffsetDateTime::from_unix_timestamp(unix).unwrap_or(time::OffsetDateTime::UNIX_EPOCH);
    let sunday = |month: time::Month, nth: u8| {
        let first = time::Date::from_calendar_date(utc.year(), month, 1).unwrap();
        let d = 1 + (7 - first.weekday().number_days_from_sunday()) % 7 + 7 * (nth - 1);
        time::Date::from_calendar_date(utc.year(), month, d).unwrap()
    };
    let at = |d: time::Date, h: u8| d.with_hms(h, 0, 0).unwrap().assume_utc();
    let summer = utc >= at(sunday(time::Month::March, 2), 7) && utc < at(sunday(time::Month::November, 1), 6);
    let t = utc + time::Duration::hours(if summer { -4 } else { -5 });
    PrimitiveDateTime::new(t.date(), t.time())
}

/// Whether the market is open, and the day of the session that is on or comes next.
pub fn session(list: &[TradingSession], at: PrimitiveDateTime) -> (bool, Option<time::Date>) {
    let mut next: Option<PrimitiveDateTime> = None;
    for s in list {
        if let TradingSession::Open { start, end } = s {
            if *start <= at && at < *end {
                return (true, Some(end.date()));
            }
            if *start > at && next.is_none_or(|n| *start < n) {
                next = Some(*start);
            }
        }
    }
    (false, next.map(|n| n.date()))
}

struct Listing {
    contract: Contract,
    tick: f64,
    hours: Vec<TradingSession>,
}

struct Link<'a> {
    client: &'a Client,
    account: String,
    known: HashMap<String, Listing>,
}

impl Link<'_> {
    fn look(&mut self, key: String, ask: &Contract) -> Result<&Listing, String> {
        if !self.known.contains_key(&key) {
            let d = self.client.contract_details(ask).subscribe().and_then(|s| s.collect_to_end_within(LOOKUP)).map_err(|e| format!("IBKR could not look up {key}: {e}"))?;
            let d = d.into_iter().next().ok_or_else(|| format!("IBKR has no {key} in US dollars"))?;
            if !["US/Eastern", "EST", "EST5EDT", "America/New_York"].contains(&d.time_zone_id.as_str()) {
                return Err(format!("{key} trades in the {} time zone. Northbook follows US markets only", d.time_zone_id));
            }
            let hours = d.liquid_sessions().map_err(|e| format!("IBKR's trading hours for {key} make no sense: {e}"))?;
            self.known.insert(key.clone(), Listing { contract: d.contract, tick: if d.min_tick > 0.0 { d.min_tick } else { 0.01 }, hours });
        }
        Ok(&self.known[&key])
    }

    fn stock(&mut self, symbol: &str) -> Result<&Listing, String> {
        let l = self.look(symbol.into(), &Contract::stock(symbol).on_exchange("SMART").in_currency("USD").build())?;
        let home = l.contract.primary_exchange.to_string();
        if !VENUES.iter().any(|v| !v.2 && v.1 == home) {
            return Err(format!("{symbol} is listed on {home}. IBKR Canada takes API orders for US listings only"));
        }
        Ok(l)
    }

    fn option(&mut self, symbol: &str, o: &Opt) -> Result<&Listing, String> {
        let day: ExpirationDate = o.expiry.parse().map_err(|_| format!("{} is not an expiry date", o.expiry))?;
        self.look(what(symbol, Some(o)), &Contract::option(symbol, day, o.strike, if o.call { OptionRight::Call } else { OptionRight::Put }))
    }

    /// The listed option closest to what the user asked for.
    fn choose(&mut self, symbol: &str, spot: f64, call: bool, days: u32, away: f64) -> Result<Opt, String> {
        let id = self.stock(symbol)?.contract.contract_id;
        let all = self.client.option_chain(symbol, SecurityType::Stock, id).subscribe().and_then(|s| s.collect_to_end_within(LOOKUP)).map_err(|e| format!("IBKR sent no option list for {symbol}: {e}"))?;
        let c = all.iter().find(|c| c.exchange == "SMART" && c.trading_class == symbol && c.multiplier == "100").or_else(|| all.iter().find(|c| c.multiplier == "100")).ok_or_else(|| format!("{symbol} has no listed options"))?;
        let today = new_york(now()).date();
        let left = |e: &str| parse_day(e).map(|d| (d - today).whole_days());
        let expiry = c.expirations.iter().map(|e| e.to_string()).filter(|e| left(e).is_some_and(|n| n >= 1)).min_by_key(|e| (left(e).unwrap() - days as i64).abs()).ok_or("No option on it has a day or more left")?;
        // The list mixes the strikes of all expiries, so try the nearest few until IBKR knows one.
        let mut strikes = c.strikes.clone();
        for _ in 0..6 {
            let Some(strike) = options::pick(strikes.iter().copied(), spot, away, call) else { break };
            let o = Opt { expiry: expiry.clone(), strike, call };
            if self.option(symbol, &o).is_ok() {
                return Ok(o);
            }
            strikes.retain(|k| *k != strike);
        }
        Err(format!("IBKR has no {symbol} option near {} for that date", usd(spot, 0)))
    }
}

fn parse_day(s: &str) -> Option<time::Date> {
    let n = |a, b| s.get(a..b)?.parse::<u16>().ok();
    time::Date::from_calendar_date(n(0, 4)? as i32, (n(4, 6)? as u8).try_into().ok()?, n(6, 8)? as u8).ok()
}

/// Round to a price the exchange accepts, away from missing the trade.
fn fit(limit: f64, tick: f64, buy: bool) -> f64 {
    let n = limit / tick;
    let n = if buy { (n - 1e-6).ceil() } else { (n + 1e-6).floor().max(1.0) };
    (n * tick * 1e4).round() / 1e4
}

fn run(world: &Mutex<World>, port: u16, tx: Sender<Cmd>, rx: &Receiver<Cmd>, wake: &(dyn Fn() + Sync)) -> Result<(), String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|_| format!("Nothing is listening on port {port}. Start TWS or IB Gateway, sign in to a paper account, turn on API connections and turn off Read-Only API"))?;
    let mut tries = 0;
    let client = loop {
        match Client::connect(&addr.to_string(), CLIENT) {
            Ok(c) => break c,
            // The connection this one replaces may still be closing.
            Err(_) if tries < 4 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(e) => return Err(format!("IBKR refused the connection: {e}")),
        }
    };
    let accounts = client.handshake_managed_accounts().to_vec();
    let Some(account) = accounts.first().cloned() else { return Err("IBKR named no account".into()) };
    if !accounts.iter().all(|a| a.starts_with("DU") || a.starts_with("DF")) {
        return Err("This is not a paper account. Northbook only sends orders to paper accounts".into());
    }
    let client = &client;
    std::thread::scope(|s| {
        let (work, jobs) = channel();
        let mut link = Link { client, account: account.clone(), known: HashMap::new() };
        s.spawn(move || {
            for c in jobs {
                match c {
                    Cmd::Price(k) => price(&mut link, world, &k),
                    Cmd::Place { key, hold } => place(&mut link, world, &key, hold),
                    _ => {}
                }
                wake();
            }
        });
        let r = listen(client, world, account, tx, rx, &work, wake);
        // The other thread may be waiting for an answer that will not come any more.
        client.disconnect();
        drop(work);
        r
    })
}

/// Hear what IBKR says about orders, positions and profit, pass new orders on to `work`, and cancel.
fn listen(client: &Client, world: &Mutex<World>, account: String, tx: Sender<Cmd>, rx: &Receiver<Cmd>, work: &Sender<Cmd>, wake: &dyn Fn()) -> Result<(), String> {
    let stand_in = account == "DUSTANDIN";
    let oops = |e: ibapi::Error| if client.is_connected() { format!("IBKR would not answer: {e}") } else { LOST.into() };
    // Listen before asking, so nothing falls between the two.
    let updates = client.order_update_stream().map_err(oops)?;
    let mut positions = client.positions().map_err(oops)?;
    // A list of positions being received, and when to ask for a new one.
    let (mut fresh, mut again) = (Some(BTreeMap::new()), None::<Instant>);
    let pnl = client.pnl(account.as_str()).subscribe().map_err(oops)?;
    settle(client, world).map_err(oops)?;
    {
        let o = &mut take(world).orders;
        o.send = Some(tx);
        o.paper = Paper::Live { account: account.clone(), stand_in };
    }
    wake();
    let mut beat = Instant::now();
    loop {
        let mut got = false;
        loop {
            match rx.try_recv() {
                Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => return Ok(()),
                Ok(Cmd::Cancel(k)) => {
                    let id = take(world).orders.find(&k).and_then(|o| o.id);
                    // The answer comes on the update stream.
                    if let Some(Err(e)) = id.map(|id| client.cancel_order(id)) {
                        take(world).orders.set(&k, State::Unknown, format!("The cancel didn't reach IBKR: {e}"));
                    }
                }
                Ok(c) => { let _ = work.send(c); }
                Err(TryRecvError::Empty) => break,
            }
            got = true;
        }
        while let Some(i) = updates.try_next() {
            let mut w = take(world);
            match i.map_err(oops)? {
                SubscriptionItem::Data(u) => {
                    if matches!(u, OrderUpdate::ExecutionData(_)) {
                        again = Some(Instant::now() + Duration::from_millis(1500));
                    }
                    hear(&mut w.orders, u)
                }
                SubscriptionItem::Notice(n) => told(&mut w.orders, &n),
                SubscriptionItem::Gap(_) => {
                    drop(w);
                    settle(client, world).map_err(oops)?;
                    again = Some(Instant::now());
                }
            }
            got = true;
        }
        while let Some(i) = positions.try_next() {
            let o = &mut take(world).orders;
            match i.map_err(oops)? {
                SubscriptionItem::Data(PositionUpdate::Position(p)) => {
                    if let Some((name, h)) = held(&p, &account) {
                        let to = fresh.as_mut().unwrap_or(&mut o.held);
                        if h.n == 0.0 { to.remove(&name) } else { to.insert(name, h) };
                    }
                }
                SubscriptionItem::Data(PositionUpdate::End) => {
                    if let Some(f) = fresh.take() {
                        (o.held, o.positions_in) = (f, true);
                        // A fill heard since the list was asked for may be missing from it.
                        if again.is_none() {
                            o.moved.clear();
                        }
                    }
                }
                SubscriptionItem::Gap(_) => again = Some(Instant::now()),
                _ => {}
            }
            got = true;
        }
        while let Some(i) = pnl.try_next() {
            if let SubscriptionItem::Data(p) = i.map_err(oops)? {
                take(world).orders.pnl = p.daily_pnl;
                got = true;
            }
        }
        // A fill and the position it leaves come in either order, so ask for the whole list after fills.
        if again.is_some_and(|t| Instant::now() >= t) {
            drop(positions);
            positions = client.positions().map_err(oops)?;
            (fresh, again) = (Some(BTreeMap::new()), None);
        }
        if beat.elapsed() > Duration::from_secs(1) {
            beat = Instant::now();
            let quiet = {
                let o = &mut take(world).orders;
                if let Some(p) = o.pnl.filter(|p| *p <= -o.limits.loss) {
                    if o.route.paper() {
                        o.halt(&format!("The paper account is down {} today, past your {} limit. Northbook stopped sending orders", usd(-p, 0), usd(o.limits.loss, 0)), true);
                    }
                }
                o.list.iter().any(|q| q.state == State::Sending && q.id.is_some() && now() - q.sent > 10)
            };
            if quiet {
                settle(client, world).map_err(oops)?;
                again = Some(Instant::now());
            }
            got = true;
        }
        if got {
            wake();
        } else if !client.is_connected() {
            return Err(LOST.into());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A position in shares or options, and the name it goes by here. IBKR's average cost is for a whole contract.
/// The same name in Toronto is another share, and other accounts on the same login are not ours to trade.
fn held(p: &Position, account: &str) -> Option<(String, Held)> {
    let (c, n, cost) = (&p.contract, p.position, p.average_cost);
    if p.account != account || c.currency.to_string() != "USD" {
        return None;
    }
    let symbol = c.symbol.to_string();
    let (opt, unit) = match c.security_type.as_ref()? {
        SecurityType::Stock => (None, 1.0),
        SecurityType::Option => {
            let o = Opt { expiry: c.last_trade_date_or_contract_month.as_ref()?.to_string(), strike: c.strike?, call: matches!(c.right?, OptionRight::Call) };
            (Some(o), 100.0)
        }
        _ => return None,
    };
    Some((what(&symbol, opt.as_ref()), Held { symbol, opt, n, cost: cost / unit, id: c.contract_id }))
}

/// Ask IBKR which of our orders are open and which filled today, and write the answers down.
fn settle(client: &Client, world: &Mutex<World>) -> Result<(), ibapi::Error> {
    // Only these are judged by their absence. One sent after the question would be missing from the answer too.
    let asked: HashSet<String> = take(world).orders.list.iter().filter(|q| q.state == State::Unknown || q.state == State::Sending && q.id.is_some() && now() - q.sent > 10).map(|q| q.key.clone()).collect();
    let mut open = vec![];
    for i in &client.open_orders()? {
        if let SubscriptionItem::Data(Listed::OpenOrder(d)) = i? {
            open.push((d.order.order_id, d.order.order_ref.clone(), d.order_state.status));
        }
    }
    let mut fills = vec![];
    for i in &client.executions(ExecutionFilter { client_id: Some(CLIENT), ..Default::default() })? {
        fills.push(i?);
    }
    let o = &mut take(world).orders;
    let (held, moved) = (o.held.clone(), o.moved.clone());
    for f in fills {
        if let SubscriptionItem::Data(f) = f {
            match f {
                ibapi::orders::Executions::ExecutionData(e) => o.fill(&e.execution.order_ref, &e.execution.execution_id, e.execution.shares, e.execution.price),
                ibapi::orders::Executions::CommissionAndFeesReport(c) => o.fee(&c.execution_id, c.commission_and_fees),
            }
        }
    }
    // The next list of positions counts those fills.
    (o.held, o.moved) = (held, moved);
    let mut unwanted = vec![];
    for (id, key, status) in &open {
        if let Some(q) = o.find(key) {
            q.id = Some(*id);
            // IBKR has it open, whatever was written down here.
            if !q.state.open() && q.state != State::Filled {
                q.state = State::Unknown;
            }
            if q.unwanted {
                q.note = "Cancelling: you asked while IBKR could not be reached".into();
                unwanted.push(*id);
            }
        }
        status_is(o, key, status.clone());
    }
    let today = crate::orders::day(now());
    for q in o.list.iter().filter(|q| asked.contains(&q.key) && matches!(q.state, State::Unknown | State::Sending) && !open.iter().any(|x| x.1 == q.key)).cloned().collect::<Vec<Order>>() {
        let part = if q.filled > 0.0 { format!(" after filling {} of {}", num(q.filled, 0), num(q.qty, 0)) } else { String::new() };
        if crate::orders::day(q.sent) == today {
            o.set(&q.key, State::Cancelled, format!("It is no longer open at IBKR{part}"));
        } else {
            o.set(&q.key, State::Expired, "It was for an earlier day. IBKR lists only today's fills, so check the account's history");
        }
    }
    for id in unwanted {
        // The answer comes on the update stream.
        let _ = client.cancel_order(id)?;
    }
    Ok(())
}

/// Which order a message is about: ours by reference, else by number.
fn owner(o: &Orders, id: i32) -> Option<String> {
    o.list.iter().rev().find(|q| q.id == Some(id)).map(|q| q.key.clone())
}

fn status_is(o: &mut Orders, key: &str, s: OrderStatusKind) {
    let Some(q) = o.find(key) else { return };
    let note = q.note.clone();
    match s {
        // Executions say how much filled, so a finished order waits for them.
        OrderStatusKind::Filled if q.filled >= q.qty => {}
        OrderStatusKind::Filled => o.set(key, State::Filled, note),
        OrderStatusKind::Cancelled | OrderStatusKind::ApiCancelled if q.state != State::Filled => {
            let note = note.strip_prefix("Cancelling: ").map_or(note.clone(), |r| format!("{}{}", r[..1].to_uppercase(), &r[1..]));
            o.set(key, State::Cancelled, note)
        }
        OrderStatusKind::Inactive if q.state != State::Filled => o.set(key, State::Refused, if note.is_empty() { "IBKR rejected it".into() } else { note }),
        s if s.is_active() && q.state == State::Held => {
            // The user pressed Transmit in TWS. Its minute starts now.
            q.sent = now();
            o.set(key, State::Working, "Sent from TWS")
        }
        s if s.is_active() && !matches!(q.state, State::Filled | State::Cancelled | State::Refused) => o.set(key, State::Working, note),
        _ => {}
    }
}

fn hear(o: &mut Orders, u: OrderUpdate) {
    match u {
        OrderUpdate::ExecutionData(e) => o.fill(&e.execution.order_ref, &e.execution.execution_id, e.execution.shares, e.execution.price),
        OrderUpdate::CommissionAndFeesReport(c) => o.fee(&c.execution_id, c.commission_and_fees),
        OrderUpdate::OrderStatus(s) if s.client_id == CLIENT => {
            if let Some(k) = owner(o, s.order_id) {
                status_is(o, &k, s.status);
            }
        }
        OrderUpdate::OpenOrder(d) => status_is(o, &d.order.order_ref, d.order_state.status),
        _ => {}
    }
}

/// An IBKR message about one order.
fn told(o: &mut Orders, n: &Notice) {
    let Some(key) = n.request_id.and_then(|id| owner(o, id)) else { return };
    let Some(state) = o.find(&key).map(|q| q.state) else { return };
    let words = n.message.replace("Order rejected - reason:", "IBKR rejected it: ").replace("Order Message:", "").replace(['\n', '\r'], " ").trim().to_string();
    match n.code {
        202 | 161 => {}
        10147 if state.open() => o.set(&key, State::Cancelled, "TWS no longer has it"),
        10147 | 10148 => {}
        399 | 404 | 2109 => o.set(&key, state, words),
        _ if n.is_warning() => {}
        // A rejection. Some come with no status at all.
        _ if matches!(state, State::Sending | State::Working | State::Held | State::Refused) => o.set(&key, State::Refused, words),
        _ => {}
    }
}

/// Send one released order.
fn place(l: &mut Link, world: &Mutex<World>, key: &str, hold: bool) {
    // Only one that is still wanted. It may be stopped or given up on at any time, here or while IBKR is looking.
    let waits = |q: &&mut Order| q.state == State::Sending && q.sent > 0;
    let Some(q) = take(world).orders.find(key).filter(|q| waits(q) && q.id.is_none()).cloned() else { return };
    if let Err(e) = send(l, world, &q, hold) {
        let o = &mut take(world).orders;
        if let Some(q) = o.find(key).filter(waits) {
            q.sent = 0;
            o.set(key, State::Refused, e);
        }
    }
}

fn send(l: &mut Link, world: &Mutex<World>, q: &Order, hold: bool) -> Result<(), String> {
    let account = l.account.clone();
    let list = match &q.opt {
        Some(o) => l.option(&q.symbol, o)?,
        None => l.stock(&q.symbol)?,
    };
    let (open, next) = session(&list.hours, new_york(now()));
    match &q.basket {
        None if !open => return Err("The market is closed, and this price would be stale when it opens".into()),
        Some((_, day)) if next.is_none_or(|n| n.to_string() != *day) => {
            return Err(format!("This signal is for {day}. The market's {} session is {}", if open { "current" } else { "next" }, next.map_or("not listed".into(), |n| n.to_string())));
        }
        _ => {}
    }
    let (contract, limit) = (list.contract.clone(), fit(q.limit, list.tick, q.buy));
    // Held from here until the order is on its way, so a stop comes either before it, and then it stays, or after it.
    let mut w = take(world);
    let o = &mut w.orders;
    let Some(q) = o.find(&q.key).filter(|n| n.state == State::Sending && n.id.is_none()).cloned() else { return Ok(()) };
    // What is held, or the day's loss, may have changed since it was released.
    if let Some(why) = o.refuse(&q) {
        return Err(why);
    }
    if (!q.buy || q.closing) && o.held.get(&q.what()).is_some_and(|h| h.id != 0 && h.id != contract.contract_id) {
        return Err(format!("The {} you hold is another listing than the one Northbook trades", q.symbol));
    }
    let id = l.client.next_order_id();
    let t = Ticket {
        action: if q.buy { Action::Buy } else { Action::Sell }, total_quantity: q.qty, order_type: Some(OrderType::Limit), limit_price: Some(limit), tif: TimeInForce::Day,
        order_ref: q.key.clone(), outside_rth: false, transmit: !hold, account, ..Default::default()
    };
    // Its number goes on disk first, so a crash between here and the send can be traced.
    let n = o.find(&q.key).unwrap();
    (n.id, n.limit) = (Some(id), limit);
    let n = n.clone();
    if !o.save(&n) {
        return Err("Northbook couldn't write its order record, so nothing was sent".into());
    }
    l.client.submit_order(id, &contract, &t).map_err(|e| format!("It didn't reach IBKR: {e}"))?;
    if hold {
        o.set(&q.key, State::Held, "Press Transmit in TWS to send it. TWS forgets it when it restarts");
    }
    Ok(())
}

/// Find the option an order calls for, quote it, and carry on by the chosen route.
fn price(l: &mut Link, world: &Mutex<World>, key: &str) {
    let r = quote(l, world, key);
    let o = &mut take(world).orders;
    match r {
        // Everything may have been stopped while IBKR was looking.
        _ if o.find(key).is_none_or(|q| q.state != State::Pricing) => {}
        Err(e) => o.set(key, State::Refused, e),
        Ok(p) => {
            let worth = o.limits.worth;
            let q = o.find(key).unwrap();
            (q.opt, q.limit, q.state, q.note) = (Some(p.opt), p.limit, State::Waiting, p.note);
            let q = q.clone();
            o.save(&q);
            let ask_first = o.route_of(&q) <= Route::Ask;
            let gain = q.edge.map(|e| e * p.delta.unwrap_or(0.5));
            let cost = p.gap + 2.0 * options::fee(q.qty, p.limit) / (100.0 * q.qty);
            match gain {
                Some(g) if worth && g < cost => o.set(key, State::Skipped, format!("The forecast is worth {}¢ a share to this option. Getting in and out costs {}¢", num(100.0 * g, 1), num(100.0 * cost, 1))),
                _ if p.late && !ask_first => o.set(key, State::Refused, "The option's quote is 15 minutes old. Live option quotes need the OPRA subscription"),
                _ => o.route_on(key),
            }
        }
    }
}

struct Quote {
    opt: Opt,
    limit: f64,
    /// Ask less bid, and how much the option moves for a dollar in the stock.
    gap: f64,
    delta: Option<f64>,
    note: String,
    late: bool,
}

fn quote(l: &mut Link, world: &Mutex<World>, key: &str) -> Result<Quote, String> {
    let (q, with, spot) = {
        let w = &mut take(world);
        let (with, spot) = (w.orders.with, w.eng.mid() / 100.0);
        (w.orders.find(key).cloned().ok_or("It was removed")?, with, spot)
    };
    let stand_in = matches!(take(world).orders.paper, Paper::Live { stand_in: true, .. });
    match q.price {
        Price::Simulated | Price::Recorded => return Err("Its price came from the simulator or a recorded day, so it can't go to an account. Connect live prices first".into()),
        Price::StandIn if !stand_in => return Err("Its price came from the stand-in gateway, not from the market".into()),
        _ => {}
    }
    let opt = match q.opt.clone() {
        Some(o) => o,
        None => l.choose(&q.symbol, spot, q.wants.unwrap_or(true), with.days, with.away)?,
    };
    let list = l.option(&q.symbol, &opt)?;
    if !session(&list.hours, new_york(now())).0 {
        return Err("The market is closed, so there is no option quote to trade on".into());
    }
    let (c, tick) = (list.contract.clone(), list.tick);
    // Delayed quotes arrive when the account has no live ones.
    let _ = l.client.switch_market_data_type(MarketDataType::Delayed);
    let ticks = l.client.market_data(&c).fetch_snapshot(Duration::from_secs(12)).map_err(|e| format!("IBKR sent no quote for {}: {e}", options::label(&opt)))?;
    let (mut bid, mut ask, mut vol, mut delta, mut late) = (0.0, 0.0, None, None, false);
    for t in &ticks {
        use ibapi::contracts::tick_types::TickType as T;
        let mut px = |t: &T, v: f64| match t {
            T::Bid | T::DelayedBid => bid = v,
            T::Ask | T::DelayedAsk => ask = v,
            _ => {}
        };
        match t {
            TickTypes::Price(p) => px(&p.tick_type, p.price),
            TickTypes::PriceSize(p) => px(&p.price_tick_type, p.price),
            TickTypes::OptionComputation(g) if matches!(g.tick_type, T::ModelOption | T::DelayedModelOption) => (vol, delta) = (g.implied_volatility, g.delta),
            TickTypes::MarketDataType(m) => late |= matches!(m, MarketDataType::Delayed | MarketDataType::DelayedFrozen),
            _ => {}
        }
    }
    if ask <= 0.0 || bid < 0.0 || ask < bid {
        return Err(format!("IBKR sent no usable quote for {} {}. Option quotes may need the OPRA subscription", q.symbol, options::label(&opt)));
    }
    let limit = fit(if q.buy { ask } else { bid.max(tick) }, tick, q.buy);
    let mut note = format!("Quoted {} to {}", num(bid, 2), num(ask, 2));
    if let Some(d) = delta {
        note += &format!(", moves {}¢ per dollar", num(100.0 * d.abs(), 0));
    }
    if let Some(v) = vol {
        note += &format!(", priced for {} a year of movement", pct(v, 0));
    }
    if late {
        note += ". This quote is 15 minutes old";
    }
    Ok(Quote { opt, limit, gap: ask - bid, delta: delta.map(f64::abs), note, late })
}
