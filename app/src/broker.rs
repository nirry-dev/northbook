//! The only code that sends orders: to a paper account in TWS or IB Gateway on this computer.
//!
//! It runs on its own connection, apart from the one that reads prices. It places only orders that
//! `Orders::release` has checked and written to disk, one limit order each, good for the day. It never sends
//! one twice: after a lost connection it asks IBKR what happened and records the answer.
//!
//! One thread listens, asks and cancels, and never waits for an answer, so a stop goes out at once. Looking contracts
//! up, quoting options and sending orders can take seconds. One thread does that for orders in turn. Each step of an
//! order that gets out of a position has a thread of its own, so that waits for nothing else.

use crate::feed::{MISTAKE, World, dial, take};
use crate::fmt::{num, pct, usd};
use crate::options;
use crate::orders::{Cmd, Held, News, Opt, Order, Orders, Paper, Retry, Route, SLOW, State, Until, now, what};
use crate::rules::VENUES;
use ibapi::accounts::{AccountSummaryResult, PnL, Position, PositionUpdate};
use ibapi::client::blocking::{Client, Subscription};
use ibapi::contracts::{Contract, ExpirationDate, OptionRight, SecurityType, TradingSession};
use ibapi::market_data::MarketDataType;
use ibapi::market_data::realtime::TickTypes;
use ibapi::notices::{Notice, TwsLink};
use ibapi::orders::{Action, ExecutionFilter, Executions, Order as Ticket, OrderStatusKind, OrderType, OrderUpdate, Orders as Listed, TimeInForce};
use ibapi::subscriptions::SubscriptionItem;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use time::PrimitiveDateTime;

const CLIENT: i32 = 62;
const LOST: &str = "The paper connection was lost. Check that TWS or IB Gateway is still running";
/// How long IBKR may take over one question. TWS has been seen never to answer.
const LOOKUP: Duration = Duration::from_secs(10);
/// How long after a connection comes up TWS may still be without its own list of open orders. One was seen to send them
/// 2 s after it restarted, and another had them when asked after 5 s.
const SETTLED: Duration = Duration::from_secs(10);
const LIVE_ACCOUNT: &str = "This is not a paper account. Northbook only sends orders to paper accounts";
/// How far this computer's clock may be from IBKR's, in seconds. Market hours and the age of orders go by it.
const DRIFT: i64 = 60;

/// Connect the paper account, because the user asked for it. Orders wait until IBKR has listed its positions and today's
/// profit.
pub fn connect(world: Arc<Mutex<World>>, port: u16, wake: impl Fn() + Send + Sync + 'static) {
    take(&world).orders.tries = 0;
    begin(world, port, wake);
}

/// The same for a connection that ended by itself.
pub fn begin(world: Arc<Mutex<World>>, port: u16, wake: impl Fn() + Send + Sync + 'static) {
    let (tx, rx) = channel();
    {
        let o = &mut take(&world).orders;
        o.again = None;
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
            let r = catch_unwind(AssertUnwindSafe(|| run(&world, port, mine, &rx, &wake)));
            let broke = r.is_err();
            if let Err(e) = r.unwrap_or_else(|_| Err(MISTAKE.into())) {
                // A newer connection has told this one to stop.
                if !rx.try_iter().any(|c| c == Cmd::Stop) {
                    let w = &mut take(&world);
                    let needed = matches!(w.orders.paper, Paper::Live { .. }) && w.trades();
                    let o = &mut w.orders;
                    o.lost();
                    // After a mistake in the part that sends orders, the user decides whether to go on.
                    let again = o.good.filter(|_| !broke && e != LIVE_ACCOUNT);
                    if let Some(p) = again {
                        o.again = Some(Retry::after(p, o.tries));
                        o.tries += 1;
                    }
                    o.paper = Paper::Failed(e.clone());
                    let then = if again.is_some() { "Northbook keeps trying to get it back" } else { "Connect it again" };
                    if broke {
                        o.warn(format!("The connection to the paper account stopped, so look in TWS for what is open. {e}"), Until::Read);
                    } else if needed {
                        o.warn(format!("{e}. Your alerts can't trade until the paper account is back. {then}"), Until::Back);
                    } else if o.open() > 0 {
                        o.warn(format!("{e}. {then}"), Until::Back);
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

#[derive(Clone)]
struct Listing {
    contract: Contract,
    tick: f64,
    hours: Vec<TradingSession>,
}

struct Link<'a> {
    client: &'a Client,
    account: String,
    known: Mutex<HashMap<String, Listing>>,
}

impl Link<'_> {
    fn look(&self, key: String, ask: &Contract) -> Result<Listing, String> {
        let known = || self.known.lock().unwrap();
        if !known().contains_key(&key) {
            let d = self.client.contract_details(ask).subscribe().and_then(|s| s.collect_to_end_within(LOOKUP)).map_err(|e| if matches!(e, ibapi::Error::Timeout) { SLOW.into() } else { format!("IBKR could not look up {key}: {e}") })?;
            let d = d.into_iter().next().ok_or_else(|| format!("IBKR has no {key} in US dollars"))?;
            if !["US/Eastern", "EST", "EST5EDT", "America/New_York"].contains(&d.time_zone_id.as_str()) {
                return Err(format!("{key} trades in the {} time zone. Northbook follows US markets only", d.time_zone_id));
            }
            let hours = d.liquid_sessions().map_err(|e| format!("IBKR's trading hours for {key} make no sense: {e}"))?;
            known().insert(key.clone(), Listing { contract: d.contract, tick: if d.min_tick > 0.0 { d.min_tick } else { 0.01 }, hours });
        }
        Ok(known()[&key].clone())
    }

    fn stock(&self, symbol: &str) -> Result<Listing, String> {
        let l = self.look(symbol.into(), &Contract::stock(symbol).on_exchange("SMART").in_currency("USD").build())?;
        let home = l.contract.primary_exchange.to_string();
        if !VENUES.iter().any(|v| !v.2 && v.1 == home) {
            return Err(format!("{symbol} is listed on {home}. IBKR Canada takes API orders for US listings only"));
        }
        Ok(l)
    }

    fn option(&self, symbol: &str, o: &Opt) -> Result<Listing, String> {
        let day: ExpirationDate = o.expiry.parse().map_err(|_| format!("{} is not an expiry date", o.expiry))?;
        self.look(what(symbol, Some(o)), &Contract::option(symbol, day, o.strike, if o.call { OptionRight::Call } else { OptionRight::Put }))
    }

    /// The listed option closest to what the user asked for.
    fn choose(&self, symbol: &str, spot: f64, call: bool, days: u32, away: f64) -> Result<Opt, String> {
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
    let client = dial(&addr.to_string(), CLIENT)?;
    let accounts = client.handshake_managed_accounts().to_vec();
    let Some(account) = accounts.first().cloned() else { return Err("IBKR named no account".into()) };
    if !accounts.iter().all(|a| a.starts_with("DU") || a.starts_with("DF")) {
        return Err(LIVE_ACCOUNT.into());
    }
    let link = &Link { client: &client, account, known: Mutex::new(HashMap::new()) };
    let act = &|c: Cmd| {
        let work = || match &c {
            Cmd::Price(k) => price(link, world, k),
            Cmd::Place { key, hold } => place(link, world, key, *hold),
            _ => {}
        };
        if catch_unwind(AssertUnwindSafe(work)).is_err() {
            take(world).orders.warn(format!("An order may not have been sent, so look in TWS. {MISTAKE}"), Until::Read);
        }
        wake();
    };
    std::thread::scope(|s| {
        let (work, jobs) = channel();
        s.spawn(move || jobs.into_iter().for_each(act));
        s.spawn(move || {
            let off = link.client.server_time().map_or(0, |t| now() - t.unix_timestamp());
            if off.abs() > DRIFT {
                let far = if off.abs() < 120 { format!("{} seconds", off.abs()) } else { format!("{} minutes", off.abs() / 60) };
                take(world).orders.warn(format!("This computer's clock is {far} {} IBKR's. Set it right, because market hours and the age of orders go by it", if off > 0 { "ahead of" } else { "behind" }), Until::Read);
                wake();
            }
        });
        let hand = |c, out: bool| if out { s.spawn(move || act(c)); } else { let _ = work.send(c); };
        let r = listen(link, port, world, tx, rx, &hand, wake);
        // The others may be waiting for an answer that will not come any more.
        client.disconnect();
        drop(work);
        r
    })
}

/// A question to IBKR: which of our orders are open, and what has filled today. The answers come in their own time, so
/// nothing waits for them. Orders IBKR has open are also reported like any other change, so here only their names count.
struct Check {
    /// Orders that must be over if neither answer names them, when TWS had time enough to be `sure`.
    asked: Vec<String>,
    sure: bool,
    since: Instant,
    open: Subscription<Listed>,
    fills: Subscription<Executions>,
    named: HashSet<String>,
}

impl Check {
    fn new(client: &Client, world: &Mutex<World>, sure: bool) -> Result<Check, ibapi::Error> {
        // Named before asking: an order sent after the question would be missing from the answer too.
        let asked = take(world).orders.doubtful();
        let (open, fills) = (client.open_orders()?, client.executions(ExecutionFilter { client_id: Some(CLIENT), ..Default::default() })?);
        Ok(Check { asked, sure, since: Instant::now(), open, fills, named: HashSet::new() })
    }

    /// Take in what has come. True once both answers are complete.
    fn read(&mut self, world: &Mutex<World>) -> Result<bool, ibapi::Error> {
        while let Some(i) = self.open.try_next() {
            if let SubscriptionItem::Data(Listed::OpenOrder(d)) = i? {
                self.named.insert(d.order.order_ref);
            }
        }
        while let Some(i) = self.fills.try_next() {
            let o = &mut take(world).orders;
            match i? {
                SubscriptionItem::Data(Executions::ExecutionData(e)) => o.fill(&e.execution.order_ref, &e.execution.execution_id, e.execution.shares, e.execution.price),
                SubscriptionItem::Data(Executions::CommissionAndFeesReport(c)) => o.fee(&c.execution_id, c.commission_and_fees),
                _ => {}
            }
        }
        Ok(self.open.is_terminated() && self.fills.is_terminated())
    }
}

/// How often in a row IBKR has refused a question or left it unanswered, and when it may be asked again.
struct Patience {
    vain: u32,
    after: Instant,
}

impl Patience {
    fn lose(&mut self, client: &Client, e: Option<ibapi::Error>) -> Result<(), String> {
        (self.vain, self.after) = (self.vain + 1, Instant::now() + Duration::from_secs(1));
        match e {
            _ if !client.is_connected() => Err(LOST.into()),
            _ if self.vain <= 3 => Ok(()),
            Some(e) => Err(format!("IBKR would not answer: {e}")),
            None => Err("IBKR has stopped answering. Restart TWS or IB Gateway if it hangs, then connect again".into()),
        }
    }
}

/// Hear what IBKR says about orders, positions and profit, and cancel. What new orders need is handed on by `hand`, which is
/// also told whether the order gets out of a position.
fn listen(l: &Link, port: u16, world: &Mutex<World>, tx: Sender<Cmd>, rx: &Receiver<Cmd>, hand: &dyn Fn(Cmd, bool), wake: &dyn Fn()) -> Result<(), String> {
    let (client, account) = (l.client, &l.account);
    let stand_in = account == "DUSTANDIN";
    // Listen before asking, so nothing falls between the two.
    let updates = client.order_update_stream().map_err(|e| format!("IBKR would not answer: {e}"))?;
    {
        let o = &mut take(world).orders;
        o.send = Some(tx);
        (o.paper, o.good, o.money) = (Paper::Live { account: account.clone(), stand_in }, Some(port), None);
    }
    // The currency of today's profit. Without an answer the page says less.
    let mut summary = client.account_summary("All", &["NetLiquidation"]).ok();
    let mut up = Instant::now();
    let mut patience = Patience { vain: 0, after: up };
    // TWS's own connection to IBKR: whether it is lost, and how often it came back.
    let mut state = None::<(bool, u64)>;
    // What has been asked: today's profit, a check on the orders, whether one is complete, and when the next is due.
    let (mut pnl, mut check, mut known, mut due) = (None::<(Instant, Subscription<PnL>)>, None::<Check>, false, None::<Instant>);
    // The account's positions, and a list of them being received with the time it was asked for.
    let (mut positions, mut list) = (None::<Subscription<PositionUpdate>>, None::<(Instant, BTreeMap<String, Held>)>);
    let (mut beat, mut short, mut zero) = (up, 0, false);
    loop {
        let (mut got, at) = (false, Instant::now());
        let link = client.link_state();
        let is = (matches!(link.tws, TwsLink::Lost { .. }), link.epoch);
        if state != Some(is) {
            let w = &mut take(world);
            let needed = w.trades();
            w.orders.link(is.0, needed);
            (state, up, known, due, pnl, check, list) = (Some(is), at, false, Some(at), None, None, None);
            got = true;
        }
        loop {
            match rx.try_recv() {
                Ok(Cmd::Stop) | Err(TryRecvError::Disconnected) => return Ok(()),
                Ok(Cmd::Cancel(k)) => {
                    let o = &mut take(world).orders;
                    // The answer comes on the update stream.
                    let id = o.find(&k).and_then(|q| q.id).filter(|id| owner(o, *id).as_ref() == Some(&k));
                    if let (Some(Err(_)), Some(q)) = (id.map(|id| client.cancel_order(id)), o.find(&k)) {
                        q.asked = 0;
                    }
                }
                Ok(c) => {
                    let out = matches!(&c, Cmd::Price(k) | Cmd::Place { key: k, .. } if take(world).orders.find(k).is_some_and(|q| q.closing));
                    hand(c, out);
                }
                Err(TryRecvError::Empty) => break,
            }
            got = true;
        }
        // Nothing is asked while TWS is cut off. It would refuse, or never answer.
        if !is.0 && at >= patience.after {
            let mut ask = || -> Result<(), ibapi::Error> {
                if pnl.is_none() {
                    pnl = Some((at, client.pnl(account.as_str()).subscribe()?));
                    zero = false;
                }
                if check.is_none() && due.is_some_and(|t| at >= t) {
                    check = Some(Check::new(client, world, up.elapsed() >= SETTLED)?);
                    due = None;
                }
                // A fill and the position it leaves come in either order, so the whole list is asked for again after fills.
                let old = { let o = &take(world).orders; !o.positions_in || o.stale() };
                if known && list.is_none() && old {
                    positions = None;
                    positions = Some(client.positions()?);
                    list = Some((at, BTreeMap::new()));
                }
                Ok(())
            };
            if let Err(e) = ask() {
                patience.lose(client, Some(e))?;
            }
        }
        let read = check.as_mut().map(|c| c.read(world));
        // Whatever was sent before the end of those answers is here by now.
        while let Some(i) = updates.try_next() {
            let o = &mut take(world).orders;
            match i {
                Ok(SubscriptionItem::Data(u)) => hear(o, u),
                Ok(SubscriptionItem::Notice(n)) => told(o, &n, up.elapsed() >= SETTLED),
                // It went and came back on its own. What happened in between is not known.
                Ok(SubscriptionItem::Gap(_)) => return Err(LOST.into()),
                Err(e) => return Err(if client.is_connected() { format!("IBKR would not answer: {e}") } else { LOST.into() }),
            }
            got = true;
        }
        let late = check.as_ref().is_some_and(|c| c.since.elapsed() > LOOKUP);
        match read {
            Some(Ok(true)) => {
                let c = check.take().unwrap();
                let o = &mut take(world).orders;
                o.missing(&c.asked.into_iter().filter(|k| !c.named.contains(k)).collect::<Vec<_>>(), c.sure);
                // Asked again until nothing is left to find out.
                due = o.list.iter().any(|q| q.state == State::Unknown).then(|| (up + SETTLED).max(at + Duration::from_secs(2)));
                (known, patience.vain, got) = (true, 0, true);
            }
            Some(Err(e)) => {
                (check, due) = (None, Some(at));
                patience.lose(client, Some(e))?;
            }
            Some(Ok(false)) if late => {
                (check, due) = (None, Some(at));
                patience.lose(client, None)?;
            }
            _ => {}
        }
        while let Some(i) = positions.as_ref().and_then(|p| p.try_next()) {
            let o = &mut take(world).orders;
            match i {
                Ok(SubscriptionItem::Data(PositionUpdate::Position(p))) => {
                    if let Some((name, h)) = held(&p, account) {
                        let to = list.as_mut().map_or(&mut o.held, |l| &mut l.1);
                        if h.n == 0.0 { to.remove(&name) } else { to.insert(name, h) };
                    }
                }
                Ok(SubscriptionItem::Data(PositionUpdate::End)) => {
                    if let Some((asked, l)) = list.take() {
                        o.listed(l, asked);
                        patience.vain = 0;
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    (positions, list, o.positions_in) = (None, None, false);
                    patience.lose(client, Some(e))?;
                }
            }
            got = true;
        }
        if list.as_ref().is_some_and(|l| l.0.elapsed() > LOOKUP) {
            (positions, list) = (None, None);
            patience.lose(client, None)?;
        }
        while let Some(i) = pnl.as_ref().and_then(|p| p.1.try_next()) {
            match i {
                // The first figures can be zeros with the real ones a second behind, so a zero has to last.
                Ok(SubscriptionItem::Data(p)) => {
                    zero = p.daily_pnl == Some(0.0);
                    if !zero {
                        take(world).orders.pnl = p.daily_pnl;
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    pnl = None;
                    patience.lose(client, Some(e))?;
                }
            }
            got = true;
        }
        if zero && pnl.as_ref().is_some_and(|p| p.0.elapsed() > Duration::from_secs(3)) {
            (zero, take(world).orders.pnl) = (false, Some(0.0));
        }
        while let Some(i) = summary.as_ref().and_then(|s| s.try_next()) {
            match i {
                Ok(SubscriptionItem::Data(AccountSummaryResult::Summary(a))) if a.account == *account && !a.currency.is_empty() => take(world).orders.money = Some(a.currency),
                Ok(SubscriptionItem::Data(AccountSummaryResult::Summary(_)) | SubscriptionItem::Notice(_) | SubscriptionItem::Gap(_)) => continue,
                _ => {}
            }
            (summary, got) = (None, true);
        }
        if beat.elapsed() > Duration::from_secs(1) {
            beat = at;
            let o = &mut take(world).orders;
            // One that comes up and ends at once is not tried every ten seconds for ever.
            if up.elapsed() > Duration::from_secs(60) {
                o.tries = 0;
            }
            if let Some(loss) = o.past() {
                o.halt(&format!("The paper account is down {} today, past your {} limit. Northbook stopped sending orders", o.cash(loss), o.cash(o.limits.loss)), true);
            }
            if !is.0 {
                o.insist();
            }
            // Fills that IBKR has counted usually arrive with the count. Ask for them when they don't.
            short = if o.short() { short + 1 } else { 0 };
            if matches!(short, 3 | 10 | 30) && check.is_none() {
                due = Some(at);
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

/// Which order a number belongs to. The newest, should TWS have started counting again.
fn owner(o: &Orders, id: i32) -> Option<String> {
    o.list.iter().rev().find(|q| q.id == Some(id)).map(|q| q.key.clone())
}

fn news(s: &OrderStatusKind) -> Option<News> {
    match s {
        OrderStatusKind::Filled => Some(News::Filled),
        OrderStatusKind::Cancelled | OrderStatusKind::ApiCancelled => Some(News::Cancelled),
        OrderStatusKind::Inactive => Some(News::Rejected),
        s if s.is_active() => Some(News::Open),
        _ => None,
    }
}

fn hear(o: &mut Orders, u: OrderUpdate) {
    match u {
        OrderUpdate::ExecutionData(e) => o.fill(&e.execution.order_ref, &e.execution.execution_id, e.execution.shares, e.execution.price),
        OrderUpdate::CommissionAndFeesReport(c) => o.fee(&c.execution_id, c.commission_and_fees),
        OrderUpdate::OrderStatus(s) if s.client_id == CLIENT => {
            if let (Some(k), Some(n)) = (owner(o, s.order_id), news(&s.status)) {
                o.heard(&k, n, s.filled, s.remaining);
            }
        }
        OrderUpdate::OpenOrder(d) => {
            let k = &d.order.order_ref;
            let n = news(&d.order_state.status);
            if n == Some(News::Open) && o.find(k).is_none() {
                o.stray(k, format!("{} {} {}", if d.order.action == Action::Buy { "buy" } else { "sell" }, num(d.order.total_quantity, 0), d.contract.symbol));
            }
            o.found(k, d.order.order_id, d.order.total_quantity, d.order.limit_price);
            if let Some(n) = n {
                o.heard(k, n, 0.0, 0.0);
            }
        }
        _ => {}
    }
}

/// An IBKR message about one order. When `sure` is false TWS may just have started, without its own orders yet.
fn told(o: &mut Orders, n: &Notice, sure: bool) {
    let Some(key) = n.request_id.and_then(|id| owner(o, id)) else { return };
    let Some((state, unwanted)) = o.find(&key).map(|q| (q.state, q.unwanted)) else { return };
    let words = n.message.replace("Order rejected - reason:", "IBKR rejected it: ").replace("Order Message:", "").replace(['\n', '\r'], " ").trim().to_string();
    match n.code {
        202 | 161 => {}
        10147 if state.open() && (sure || state != State::Unknown) => o.finish(&key, State::Cancelled, "TWS no longer has it"),
        // It is over, and this may be the only word of it: TWS lists no order that was left unsent there and then deleted.
        10148 if state.open() && n.message.contains("state: Cancelled") => o.heard(&key, News::Cancelled, 0.0, 0.0),
        10148 if state.open() && n.message.contains("state: Filled") => o.heard(&key, News::Filled, 0.0, 0.0),
        10147 | 10148 => {}
        399 | 404 | 2109 if !unwanted => o.set(&key, state, words),
        _ if n.is_warning() => {}
        // A rejection. Some come with no status at all.
        _ if state.open() => o.finish(&key, State::Refused, words),
        _ if state == State::Refused => o.set(&key, state, words),
        _ => {}
    }
}

/// Send one released order.
fn place(l: &Link, world: &Mutex<World>, key: &str, hold: bool) {
    // Only one that is still wanted. It may be stopped or given up on at any time, here or while IBKR is looking.
    let waits = |q: &&mut Order| q.state == State::Sending && q.sent > 0;
    let Some(q) = take(world).orders.find(key).filter(|q| waits(q) && q.id.is_none()).cloned() else { return };
    if let Err(e) = send(l, world, &q, hold) {
        let o = &mut take(world).orders;
        if o.find(key).filter(waits).is_some() {
            if e == SLOW { o.later(key, SLOW) } else { o.decline(key, e) }
        }
    }
}

fn send(l: &Link, world: &Mutex<World>, q: &Order, hold: bool) -> Result<(), String> {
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
        order_ref: q.key.clone(), outside_rth: false, transmit: !hold, account: l.account.clone(), ..Default::default()
    };
    // Its number goes on disk first, so a crash between here and the send can be traced.
    let n = o.find(&q.key).unwrap();
    (n.id, n.limit, n.sent, n.account) = (Some(id), limit, now(), l.account.clone());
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
fn price(l: &Link, world: &Mutex<World>, key: &str) {
    let r = quote(l, world, key);
    let o = &mut take(world).orders;
    match r {
        // Everything may have been stopped while IBKR was looking.
        _ if o.find(key).is_none_or(|q| q.state != State::Pricing) => {}
        Err(e) if e == SLOW => o.later(key, SLOW),
        Err(e) => o.decline(key, e),
        Ok(p) => {
            let q = o.find(key).unwrap();
            (q.opt, q.limit, q.state, q.note) = (Some(p.opt), p.limit, State::Waiting, p.note);
            let q = q.clone();
            o.save(&q);
            let ask_first = o.route_of(&q) <= Route::Ask;
            if o.dear(key, p.limit, p.gap, p.delta.unwrap_or(0.5)) {
            } else if p.late && !ask_first {
                o.set(key, State::Refused, "The option's quote is 15 minutes old. Live option quotes need the OPRA subscription");
            } else {
                o.route_on(key);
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

fn quote(l: &Link, world: &Mutex<World>, key: &str) -> Result<Quote, String> {
    let (q, with) = {
        let o = &mut take(world).orders;
        let q = o.find(key).cloned().ok_or("It was removed")?;
        if let Some(why) = o.foreign(q.price) {
            return Err(why.into());
        }
        (q, o.with)
    };
    let opt = match q.opt.clone() {
        Some(o) => o,
        None => l.choose(&q.symbol, q.spot, q.wants.unwrap_or(true), with.days, with.away)?,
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
