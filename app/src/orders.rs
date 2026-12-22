//! From a signal to an order: five routes, the checks every order must pass, and a record of each one.
//!
//! Nothing here talks to IBKR. `broker.rs` does, and only with orders that `Orders::release` handed it.

use crate::fmt;
use crate::options;
use crate::rules::{Fees, MAX_NOTIONAL, Ticket};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::Sender;

/// How long an order waits for a yes, and how long one that chases a quote may stay unfilled.
pub const PATIENCE: i64 = 120;
pub const CHASE: i64 = 60;
/// How long IBKR may take to look something up, or to confirm a cancel, before nothing more waits for it.
pub const ANSWER: i64 = 20;
/// How often what is held is offered again, at the new price, when a sale does not fill.
const ROUNDS: u32 = 3;

/// What happens when a signal fires.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Route {
    Tell,
    Practice,
    Ask,
    Hold,
    Send,
}

impl Route {
    pub const ALL: [Route; 5] = [Route::Tell, Route::Practice, Route::Ask, Route::Hold, Route::Send];
    pub fn name(self) -> &'static str {
        ["Only tell me", "Practise in this app", "Ask me each time", "Leave it in TWS", "Send it at once"][self as usize]
    }
    pub fn what(self) -> &'static str {
        [
            "The signal is written down. No order is made.",
            "Filled here at the current quote. Nothing leaves this app.",
            "The order waits for your yes, then goes to your paper account.",
            "The order shows up in TWS unsent, for you to press Transmit. This needs TWS itself: IB Gateway has no order window.",
            "The order goes to your paper account as soon as it passes every check.",
        ][self as usize]
    }
    /// Whether it needs a paper account.
    pub fn paper(self) -> bool {
        self >= Route::Ask
    }
}

impl PartialOrd for Route {
    fn partial_cmp(&self, o: &Route) -> Option<std::cmp::Ordering> {
        (*self as usize).partial_cmp(&(*o as usize))
    }
}

/// What an order is made of. Options are only ever bought, or sold when they are held, so the most a
/// position can lose is what was paid for it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct With {
    pub options: bool,
    /// Days to expiry to aim for, and how far past the money: 0.02 is 2% out, -0.02 is 2% in.
    pub days: u32,
    pub away: f64,
    /// Hold a buy or sell of shares for up to a minute, until the forecast turns against waiting.
    pub wait: bool,
}

impl Default for With {
    fn default() -> Self {
        With { options: false, days: 30, away: 0.0, wait: false }
    }
}

impl With {
    pub const DAYS: [u32; 4] = [7, 30, 60, 90];
    pub const AWAY: [(f64, &str); 3] = [(-0.02, "2% in"), (0.0, "At the money"), (0.02, "2% out")];
    pub fn tidy(mut self) -> Self {
        if !Self::DAYS.contains(&self.days) {
            self.days = 30;
        }
        if !Self::AWAY.iter().any(|a| a.0 == self.away) {
            self.away = 0.0;
        }
        self
    }
}

/// One listed option on a stock or fund.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Opt {
    /// YYYYMMDD
    pub expiry: String,
    pub strike: f64,
    pub call: bool,
}

/// Where a price came from. An order may only go where its price is real.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Price {
    Simulated,
    Recorded,
    StandIn,
    Ibkr,
    /// Closing prices from the lab, for orders that trade at the next open.
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Limits {
    /// US dollars in one order, and in one stock or fund.
    pub order: f64,
    pub position: f64,
    pub per_day: u32,
    /// Stop everything when the paper account is down this much today.
    pub loss: f64,
    pub profile: usize,
    /// Skip a forecast that does not cover the cost of trading on it.
    pub worth: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { order: 5_000.0, position: 10_000.0, per_day: 30, loss: 250.0, profile: 0, worth: true }
    }
}

impl Limits {
    pub fn tidy(mut self) -> Self {
        let or = |v: f64, d: f64, lo: f64, hi: f64| if v.is_finite() { v.clamp(lo, hi) } else { d };
        let d = Limits::default();
        self.order = or(self.order, d.order, 100.0, MAX_NOTIONAL);
        self.position = or(self.position, d.position, 100.0, MAX_NOTIONAL);
        self.loss = or(self.loss, d.loss, 10.0, 10_000.0);
        self.per_day = self.per_day.clamp(1, 200);
        self.profile = self.profile.min(3);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    /// A signal with no order.
    Told,
    /// Looking up an option and its quote.
    Pricing,
    Practised,
    /// Waiting for the user's yes.
    Waiting,
    /// Handed to the broker thread; IBKR has not answered.
    Sending,
    /// In TWS, not transmitted.
    Held,
    Working,
    Filled,
    Cancelled,
    /// Stopped by a check here, or rejected by IBKR.
    Refused,
    Skipped,
    Expired,
    /// The connection went while it was open.
    Unknown,
}

impl State {
    pub fn name(self) -> &'static str {
        ["Told you", "Finding an option", "Practised", "Waiting for you", "Sending", "In TWS, not sent", "Working", "Filled", "Cancelled", "Refused", "Skipped", "Expired", "Not known"][self as usize]
    }
    /// IBKR may still act on it.
    pub fn open(self) -> bool {
        matches!(self, State::Sending | State::Held | State::Working | State::Unknown)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Order {
    /// Goes to IBKR as the order reference, so a reconnection can match what it finds.
    pub key: String,
    /// Unix seconds.
    pub at: i64,
    pub symbol: String,
    pub buy: bool,
    pub qty: f64,
    /// Limit price in dollars.
    pub limit: f64,
    pub why: String,
    pub price: Price,
    /// The daily idea it belongs to, and the session it is for (YYYY-MM-DD).
    pub basket: Option<(String, String)>,
    /// Set when it is an option; `qty` is then contracts of 100 and `limit` the premium a share.
    #[serde(default)]
    pub opt: Option<Opt>,
    /// An option is wanted but not picked yet: a call, or a put.
    #[serde(default)]
    pub wants: Option<bool>,
    /// Size of the forecast behind it, dollars a share.
    #[serde(default)]
    pub edge: Option<f64>,
    pub state: State,
    pub note: String,
    pub id: Option<i32>,
    pub filled: f64,
    pub paid: f64,
    pub fees: f64,
    /// Executions and fee reports already counted.
    #[serde(default)]
    pub seen: Vec<String>,
    /// When it was handed to IBKR.
    #[serde(default)]
    pub sent: i64,
    /// It gets out of a position, so it may never do more than that.
    #[serde(default)]
    pub closing: bool,
    /// What a daily idea's order counted on holding already.
    #[serde(default)]
    pub from: Option<f64>,
    /// It is to be cancelled, whether or not IBKR has heard yet.
    #[serde(default)]
    pub unwanted: bool,
}

impl Order {
    pub fn signed(&self) -> f64 {
        if self.buy { self.qty } else { -self.qty }
    }
    pub fn left(&self) -> f64 {
        self.qty - self.filled
    }
    /// Shares a unit stands for.
    pub fn size(&self) -> f64 {
        if self.opt.is_some() { 100.0 } else { 1.0 }
    }
    /// The position it changes: the symbol, or the option contract.
    pub fn what(&self) -> String {
        what(&self.symbol, self.opt.as_ref())
    }
    pub fn words(&self) -> String {
        let side = if self.buy { "Buy" } else { "Sell" };
        match &self.opt {
            Some(o) => format!("{side} {} {} {}", fmt::num(self.qty, 0), self.symbol, options::label(o)),
            None if self.wants.is_some() => format!("{side} {} {} {}{}", fmt::num(self.qty, 0), self.symbol, if self.wants == Some(true) { "call" } else { "put" }, if self.qty == 1.0 { "" } else { "s" }),
            None if self.qty == 0.0 => format!("Close {}", self.symbol),
            None => format!("{side} {} {}", fmt::num(self.qty, 0), self.symbol),
        }
    }
}

pub fn what(symbol: &str, o: Option<&Opt>) -> String {
    o.map_or(symbol.to_string(), |o| format!("{symbol} {}", options::label(o)))
}

/// What a rule or a daily idea wants.
#[derive(Clone, Debug)]
pub struct Signal {
    pub symbol: String,
    /// Shares, negative to sell.
    pub shares: f64,
    pub why: String,
    pub price: Price,
    pub bid: f64,
    pub ask: f64,
    /// Size of the forecast behind it, dollars a share.
    pub edge: Option<f64>,
}

/// One position in the paper account.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    pub symbol: String,
    pub opt: Option<Opt>,
    /// Shares or contracts, negative when short, and what one share cost.
    pub n: f64,
    pub cost: f64,
    /// IBKR's number for the contract, or 0 when only a fill has named it.
    pub id: i32,
}

/// A position on its way out. What was open on it is cancelled first. Once IBKR has answered, what is really
/// held is sold, and sold again at the new price when a sale did not fill within its minute.
#[derive(Clone, Debug)]
struct Exit {
    symbol: String,
    why: String,
    price: Price,
    /// The route it began with. A stop after losses changes the route, but not for this.
    route: Route,
    since: i64,
    rounds: u32,
    /// The sales of the last round.
    keys: Vec<String>,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Paper {
    Off,
    Busy(String),
    Live { account: String, stand_in: bool },
    Failed(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// Find an option for this order and ask for its quote.
    Price(String),
    /// Send the order with this key; `hold` leaves it untransmitted in TWS.
    Place { key: String, hold: bool },
    Cancel(String),
    Stop,
}

/// Every order this app knows of, and what it may do next.
pub struct Orders {
    pub route: Route,
    pub with: With,
    pub limits: Limits,
    pub list: Vec<Order>,
    pub paper: Paper,
    /// What the paper account holds, by `what()`.
    pub held: BTreeMap<String, Held>,
    pub positions_in: bool,
    /// What fills have added to `held` since IBKR last sent its whole list. The list may have counted them already,
    /// so until it is sent again what is really held lies between `held` with these and without them.
    pub moved: BTreeMap<String, f64>,
    /// Today's profit in the paper account, from IBKR.
    pub pnl: Option<f64>,
    pub send: Option<Sender<Cmd>>,
    /// A paper connection the user asked for.
    pub wish: Option<u16>,
    /// Something the user should see at once.
    pub alarm: Option<String>,
    pub file: Option<PathBuf>,
    exits: Vec<Exit>,
    run: String,
    made: u32,
}

pub fn now() -> i64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs() as i64)
}

/// The local calendar day of a Unix time.
pub fn day(at: i64) -> time::Date {
    let off = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    time::OffsetDateTime::from_unix_timestamp(at).unwrap_or(time::OffsetDateTime::UNIX_EPOCH).to_offset(off).date()
}

const UNSENT: &str = "Left unsent in TWS. If it is still there you can press Transmit";

/// The dearest price a buyer may pay, or the cheapest a seller may take: the other side's quote and a little more.
pub fn marketable(bid: f64, ask: f64, buy: bool) -> f64 {
    let give = (0.0005 * ask).max(0.01);
    if buy { ((ask + give) * 100.0 - 1e-6).ceil() / 100.0 } else { (((bid - give) * 100.0 + 1e-6).floor() / 100.0).max(0.01) }
}

/// Cost in dollars a share of buying now and selling later, or the reverse, at these quotes.
pub fn round_trip(bid: f64, ask: f64, shares: f64) -> f64 {
    let f = |sell| Fees::TIERED.order(shares.abs(), 0.5 * (bid + ask), sell, true) / shares.abs().max(1.0);
    ask - bid + f(false) + f(true)
}

impl Orders {
    /// `file` keeps a line for every change, so nothing sent is forgotten when the app closes.
    pub fn new(route: Route, limits: Limits, file: Option<PathBuf>) -> Orders {
        let (mut list, mut place): (Vec<Order>, HashMap<String, usize>) = Default::default();
        if let Some(t) = file.as_ref().and_then(|f| std::fs::read_to_string(f).ok()) {
            for o in t.lines().filter_map(|l| serde_json::from_str::<Order>(l).ok()) {
                match place.get(&o.key) {
                    Some(&n) => list[n] = o,
                    None => {
                        place.insert(o.key.clone(), list.len());
                        list.push(o);
                    }
                }
            }
        }
        for o in &mut list {
            if o.state == State::Held && day(o.sent) == day(now()) {
                // IBKR never lists these, so asking it later would say nothing.
                o.note = UNSENT.into();
            } else if o.state == State::Sending && o.id.is_none() {
                (o.state, o.note, o.sent) = (State::Cancelled, "Northbook closed before it was sent".into(), 0);
            } else if o.state.open() {
                (o.state, o.note) = (State::Unknown, "Northbook closed while this was open. Connect the paper account to see what happened".into());
            } else if matches!(o.state, State::Waiting | State::Pricing) {
                o.state = State::Expired;
            }
        }
        // Sending without asking is switched on by hand each time the app opens.
        let route = if route == Route::Send { Route::Ask } else { route };
        let run = format!("{:x}", now() & 0xffffff);
        let mut o = Orders { route, with: With::default(), limits: limits.tidy(), list, paper: Paper::Off, held: BTreeMap::new(), positions_in: false, moved: BTreeMap::new(), pnl: None, send: None, wish: None, alarm: None, file, exits: vec![], run, made: 0 };
        o.trim(300);
        o
    }

    /// Forget the oldest entries, but none that is waiting, that IBKR may still act on, or that counts as sent today.
    fn trim(&mut self, keep: usize) {
        let (today, mut extra) = (day(now()), self.list.len().saturating_sub(keep));
        self.list.retain(|o| {
            let needed = o.state.open() || matches!(o.state, State::Waiting | State::Pricing) || (o.sent > 0 && day(o.sent) == today);
            let go = extra > 0 && !needed;
            extra -= usize::from(go);
            !go
        });
    }

    pub fn find(&mut self, key: &str) -> Option<&mut Order> {
        self.list.iter_mut().rev().find(|o| o.key == key)
    }

    /// Write an order down as it stands now. True when it is safely on disk.
    pub fn save(&self, o: &Order) -> bool {
        let Some(f) = &self.file else { return true };
        let write = || -> std::io::Result<()> {
            if let Some(d) = f.parent() {
                std::fs::create_dir_all(d)?;
            }
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(f)?;
            f.write_all(format!("{}\n", serde_json::to_string(o)?).as_bytes())?;
            f.sync_data()
        };
        write().is_ok()
    }

    /// Change an order and record the change.
    pub fn set(&mut self, key: &str, state: State, note: impl Into<String>) {
        if let Some(o) = self.find(key) {
            let note = note.into();
            if o.state == state && o.note == note {
                return;
            }
            (o.state, o.note) = (state, note);
            let o = o.clone();
            self.save(&o);
        }
    }

    pub fn add(&mut self, s: &Signal, limit: f64, state: State, basket: Option<(String, String)>) -> String {
        self.made += 1;
        let o = Order {
            key: format!("NB-{}-{}", self.run, self.made), at: now(), symbol: s.symbol.clone(), buy: s.shares > 0.0, qty: s.shares.abs(), limit, why: s.why.clone(), price: s.price, basket, opt: None, wants: None, edge: s.edge, state,
            note: String::new(), id: None, filled: 0.0, paid: 0.0, fees: 0.0, seen: vec![], sent: 0, closing: false, from: None, unwanted: false,
        };
        self.save(&o);
        let key = o.key.clone();
        self.list.push(o);
        if self.list.len() > 600 {
            self.trim(500);
        }
        key
    }

    /// Orders handed to IBKR today.
    pub fn sent_today(&self) -> u32 {
        self.sent_but("")
    }

    fn sent_but(&self, key: &str) -> u32 {
        let d = day(now());
        self.list.iter().filter(|o| o.key != key && o.sent > 0 && day(o.sent) == d).count() as u32
    }

    /// What is held, what open orders may still buy, and what they may still sell, leaving out the order `but`.
    fn stake(&self, what: &str, but: &str) -> (f64, f64, f64) {
        let side = |buy: bool| self.list.iter().filter(|o| o.state.open() && o.buy == buy && o.key != but && o.what() == what).map(|o| o.left()).sum::<f64>();
        (self.held.get(what).map_or(0.0, |h| h.n), side(true), side(false))
    }

    /// Shares or contracts that would be held if everything open filled.
    pub fn exposure(&self, what: &str) -> f64 {
        let (held, buying, selling) = self.stake(what, "");
        held + buying - selling
    }

    /// Positions on their way out.
    pub fn closing(&self) -> Vec<&str> {
        self.exits.iter().map(|e| e.symbol.as_str()).collect()
    }

    /// Say something the user should see at once, in front of what is there already.
    pub fn warn(&mut self, s: &str) {
        self.alarm = Some(match self.alarm.take() {
            Some(a) if a.contains(s) => a,
            Some(a) => format!("{s}. {a}"),
            None => s.into(),
        });
    }

    /// The first reason this order may not be sent, or none. Asked when it is made, and again as it leaves.
    pub fn refuse(&self, o: &Order) -> Option<String> {
        let l = &self.limits;
        let (account, stand_in) = match &self.paper {
            Paper::Live { account, stand_in } => (account, *stand_in),
            _ => return Some("The paper account isn't connected".into()),
        };
        match o.price {
            Price::Simulated => return Some("Its price came from the simulator, so it can't go to an account. Connect live prices first".into()),
            Price::Recorded => return Some("Its price came from a recorded day, so it can't go to an account. Connect live prices first".into()),
            Price::StandIn if !stand_in => return Some("Its price came from the stand-in gateway, not from the market".into()),
            Price::Ibkr if stand_in => return Some("The account is the stand-in, but the price is real".into()),
            _ => {}
        }
        if !self.positions_in {
            return Some("IBKR hasn't listed the account's positions yet. Try again in a moment".into());
        }
        if !o.closing && self.exits.iter().any(|e| e.symbol == o.symbol) {
            return Some(format!("{} is being closed", o.symbol));
        }
        let (held, buying, selling) = self.stake(&o.what(), &o.key);
        if o.from.is_some_and(|f| (held + buying - selling - f).abs() > 1e-6) {
            return Some(format!("What you hold of {} has changed since this was prepared. Prepare the orders again", o.symbol));
        }
        let other = held - self.moved.get(&o.what()).copied().unwrap_or(0.0);
        let (low, high) = (held.min(other), held.max(other));
        // What there is to get out of, less what is on its way out. An open buy may never fill, so it is not something to sell.
        let own = if low > 0.0 { (low - selling).max(0.0) } else if high < 0.0 { (high + buying).min(0.0) } else { 0.0 };
        let out = if o.buy { -own >= o.qty } else { own >= o.qty };
        let size = o.size();
        if o.closing && !out {
            return Some(if own == 0.0 { "There is nothing left to close".into() } else { format!("Only {} are left to close", fmt::num(own.abs(), 0)) });
        }
        if o.opt.is_some() && !o.buy && !out {
            return Some("Northbook only sells options you already hold".into());
        }
        let t = Ticket { symbol: o.symbol.clone(), venue: 0, usd: true, paper: account.starts_with("DU") || account.starts_with("DF"), profile: l.profile, sell: !o.buy, qty: o.qty, limit: o.limit * size, held: own };
        if let Some(c) = t.checks().into_iter().find(|c| !c.ok) {
            return Some(c.why);
        }
        // Getting out of a position is held back by the checks above and nothing else.
        if out {
            return None;
        }
        // The most this could leave, if what is open the other way never fills.
        let then = if o.buy { high + buying + o.qty } else { low - selling - o.qty };
        let v = o.qty * o.limit * size;
        if v > l.order {
            return Some(format!("{} is over your {} limit for one order", fmt::usd(v, 0), fmt::usd(l.order, 0)));
        }
        if then.abs() * o.limit * size > l.position {
            return Some(format!("You'd hold {} of {}, over your {} limit", fmt::usd(then.abs() * o.limit * size, 0), o.what(), fmt::usd(l.position, 0)));
        }
        if self.sent_but(&o.key) >= l.per_day {
            return Some(format!("{} orders have gone out today, your daily limit", l.per_day));
        }
        match self.pnl {
            Some(p) if p <= -l.loss => Some(format!("The paper account is down {} today, past your {} limit", fmt::usd(-p, 0), fmt::usd(l.loss, 0))),
            None => Some("IBKR hasn't sent today's profit yet, so your loss limit can't be checked".into()),
            _ => None,
        }
    }

    /// Hand an order to the broker thread if every check passes. It is on disk before it leaves.
    pub fn release(&mut self, key: &str, hold: bool) -> bool {
        let Some(o) = self.find(key).cloned() else { return false };
        if !matches!(o.state, State::Waiting) {
            return false;
        }
        if let Some(why) = self.refuse(&o) {
            self.set(key, State::Refused, why);
            return false;
        }
        let o = self.find(key).unwrap();
        (o.state, o.sent, o.note) = (State::Sending, now(), String::new());
        let o = o.clone();
        if !self.save(&o) {
            self.find(key).unwrap().sent = 0;
            self.set(key, State::Refused, "Northbook couldn't write its order record, so nothing was sent");
            return false;
        }
        let ok = self.send.as_ref().is_some_and(|s| s.send(Cmd::Place { key: key.into(), hold }).is_ok());
        if !ok {
            self.set(key, State::Refused, "The paper account isn't connected");
        }
        ok
    }

    /// Act on a signal by the chosen route. The practice route is the caller's, since it owns that account.
    pub fn act(&mut self, s: &Signal) -> String {
        self.take(s, self.with.options)
    }

    fn take(&mut self, s: &Signal, option: bool) -> String {
        let limit = marketable(s.bid, s.ask, s.shares > 0.0);
        if self.route == Route::Tell {
            let k = self.add(s, limit, State::Told, None);
            self.wish(&k, s, option);
            return k;
        }
        if s.shares == 0.0 {
            let k = self.add(s, 0.0, State::Skipped, None);
            self.find(&k).unwrap().note = "There is no position to close".into();
            return k;
        }
        // An option is weighed once it has a quote.
        if let (true, false, Some(e)) = (self.limits.worth, option, s.edge) {
            let c = round_trip(s.bid, s.ask, s.shares);
            if e < c {
                let k = self.add(s, limit, State::Skipped, None);
                self.find(&k).unwrap().note = format!("The forecast is {}¢ a share. Getting in and out costs {}¢", fmt::num(100.0 * e, 1), fmt::num(100.0 * c, 1));
                return k;
            }
        }
        if self.route == Route::Practice {
            return self.add(s, limit, State::Practised, None);
        }
        if option {
            return self.option(s);
        }
        let k = self.add(s, limit, State::Waiting, None);
        self.route_on(&k);
        k
    }

    /// Note that a signal is to be traded with an option: a call to buy, a put to sell.
    fn wish(&mut self, key: &str, s: &Signal, option: bool) {
        if let (true, Some(o)) = (option && s.shares != 0.0, self.find(key)) {
            (o.buy, o.qty, o.wants) = (true, (s.shares.abs() / 100.0).round().max(1.0), Some(s.shares > 0.0));
        }
    }

    /// Buy a call for a buy signal or a put for a sell signal. IBKR lists and quotes the contracts first.
    fn option(&mut self, s: &Signal) -> String {
        let k = self.add(s, 0.0, State::Pricing, None);
        self.wish(&k, s, true);
        self.quote(&k);
        k
    }

    /// Skip an option if the forecast behind it is worth less than getting in and out. `gap` is its ask less its bid, and
    /// `delta` how much it moves for a dollar in the stock. True when it was skipped.
    pub fn dear(&mut self, key: &str, price: f64, gap: f64, delta: f64) -> bool {
        let Some((n, edge)) = self.find(key).and_then(|q| Some((q.qty, q.edge?))) else { return false };
        let (gain, cost) = (edge * delta.abs(), gap + 2.0 * options::fee(n, price) / (100.0 * n));
        let dear = self.limits.worth && gain < cost;
        if dear {
            self.set(key, State::Skipped, format!("The forecast is worth {}¢ a share to this option. Getting in and out costs {}¢", fmt::num(100.0 * gain, 1), fmt::num(100.0 * cost, 1)));
        }
        dear
    }

    fn quote(&mut self, k: &str) {
        if !self.send.as_ref().is_some_and(|c| c.send(Cmd::Price(k.into())).is_ok()) {
            self.set(k, State::Refused, "The paper account isn't connected");
        }
    }

    /// The route an order follows. One that closes a position keeps the route it began with.
    pub fn route_of(&self, o: &Order) -> Route {
        self.exits.iter().find(|e| o.closing && e.symbol == o.symbol).map_or(self.route, |e| e.route)
    }

    /// Check a new order, then ask, or send it on.
    pub fn route_on(&mut self, k: &str) {
        let Some(o) = self.find(k).cloned() else { return };
        let route = self.route_of(&o);
        if let Some(why) = self.refuse(&o) {
            self.set(k, State::Refused, why);
        } else if route > Route::Ask {
            self.release(k, route == Route::Hold);
        }
    }

    /// Get out of everything held on `symbol`, options included.
    pub fn close(&mut self, symbol: &str, why: &str, price: Price, bid: f64, ask: f64) {
        let s = Signal { symbol: symbol.into(), shares: 0.0, why: why.into(), price, bid, ask, edge: None };
        if self.route == Route::Tell {
            let n = self.held.get(symbol).map_or(0.0, |h| h.n);
            self.take(&Signal { shares: -n, ..s }, false);
            return;
        }
        if !matches!(self.paper, Paper::Live { .. }) || !self.positions_in {
            self.remark(&s, State::Refused, "The paper account isn't connected, so Northbook can't see what you hold");
            self.warn(&format!("{symbol} was not closed, because the paper account isn't connected"));
            return;
        }
        if self.list.iter().any(|o| o.symbol == symbol && o.closing && o.state.open()) {
            self.remark(&s, State::Skipped, "It is already being closed");
            return;
        }
        for (k, open) in self.list.iter().filter(|o| o.symbol == symbol && (o.state.open() || o.basket.is_none() && matches!(o.state, State::Waiting | State::Pricing))).map(|o| (o.key.clone(), o.state.open())).collect::<Vec<_>>() {
            if open {
                self.pull(&k, "Cancelling: the position is being closed");
            } else {
                self.set(&k, State::Skipped, "Replaced: the position is being closed");
            }
        }
        self.exits.retain(|e| e.symbol != symbol);
        self.exits.push(Exit { symbol: symbol.into(), why: why.into(), price, route: self.route, since: now(), rounds: 0, keys: vec![] });
        self.carry_on(symbol, bid, ask);
    }

    /// Write down a signal that led to no order.
    fn remark(&mut self, s: &Signal, state: State, note: &str) {
        let k = self.add(s, 0.0, state, None);
        self.set(&k, state, note);
    }

    /// Go on closing a position, at the quote now. Called whenever the market moves.
    pub fn carry_on(&mut self, symbol: &str, bid: f64, ask: f64) {
        while self.step(symbol, bid, ask) {}
    }

    /// One step of that. True when the next can follow at once.
    fn step(&mut self, symbol: &str, bid: f64, ask: f64) -> bool {
        let Some(e) = self.exits.iter().find(|e| e.symbol == symbol).cloned() else { return false };
        let mine = |s: State| self.list.iter().find(|o| o.state == s && e.keys.contains(&o.key));
        // Once its orders are in TWS, or were refused, the user decides there.
        if e.route == Route::Hold && e.rounds > 0 {
            if [State::Pricing, State::Waiting, State::Sending].into_iter().any(|s| mine(s).is_some()) {
                return false;
            }
            let failed = mine(State::Refused).map(|o| o.note.clone());
            self.exits.retain(|x| x.symbol != symbol);
            if let Some(why) = failed {
                self.warn(&format!("{symbol} is still held. {why}"));
            }
            return false;
        }
        if !self.quiet(symbol) {
            return false;
        }
        // Nothing is open, so what is held now is what there is to sell. The API takes whole shares only.
        let left: Vec<_> = self.held.values().filter(|h| h.symbol == symbol && h.n.trunc() != 0.0).map(|h| (h.opt.clone(), h.n.trunc())).collect();
        // Cancelled, but not by us.
        let cut = self.list.iter().find(|o| o.state == State::Cancelled && !o.unwanted && e.keys.contains(&o.key)).map(|o| if o.note.is_empty() { "Its sale was cancelled in TWS or by IBKR".into() } else { o.note.clone() });
        let failed = mine(State::Refused).map(|o| o.note.clone()).or(cut).or((e.rounds >= ROUNDS).then(|| format!("It did not sell in {ROUNDS} tries"))).filter(|_| !left.is_empty());
        // Skipped or left to expire: the user's own choice.
        if left.is_empty() || failed.is_some() || mine(State::Skipped).is_some() || mine(State::Expired).is_some() {
            let bit = self.held.get(symbol).map_or(0.0, |h| h.n.fract().abs());
            self.exits.retain(|x| x.symbol != symbol);
            if let Some(why) = failed {
                self.warn(&format!("{symbol} is still held. {why}"));
            } else if left.is_empty() && bit > 1e-6 {
                self.warn(&format!("{} of a share of {symbol} is still held. IBKR takes only whole shares from other programs, so sell it in TWS", fmt::num(bit, 4)));
            } else if e.rounds == 0 {
                self.remark(&Signal { symbol: symbol.into(), shares: 0.0, why: e.why, price: e.price, bid, ask, edge: None }, State::Skipped, "There is no position to close");
            }
            return false;
        }
        let mut keys = vec![];
        for (opt, n) in left {
            let s = Signal { symbol: symbol.into(), shares: -n, why: e.why.clone(), price: e.price, bid, ask, edge: None };
            let (limit, state) = if opt.is_some() { (0.0, State::Pricing) } else { (marketable(bid, ask, n < 0.0), State::Waiting) };
            let k = self.add(&s, limit, state, None);
            let o = self.find(&k).unwrap();
            (o.opt, o.closing) = (opt, true);
            let o = o.clone();
            self.save(&o);
            keys.push(k);
        }
        let x = self.exits.iter_mut().find(|x| x.symbol == symbol).unwrap();
        (x.keys, x.rounds, x.since) = (keys.clone(), e.rounds + 1, now());
        for k in &keys {
            if self.find(k).is_some_and(|o| o.state == State::Pricing) { self.quote(k) } else { self.route_on(k) }
        }
        true
    }

    /// Whether what is held of `symbol` is certain: nothing open, nothing on its way, and IBKR's list counts every fill.
    fn quiet(&self, symbol: &str) -> bool {
        self.moved.is_empty() && !self.list.iter().any(|o| o.symbol == symbol && (o.state.open() || o.closing && matches!(o.state, State::Waiting | State::Pricing)))
    }

    /// Time passing: orders nobody answered expire, and chasing orders that did not fill are pulled.
    pub fn age(&mut self, at: i64) {
        let late = |o: &Order| match o.state {
            State::Waiting if o.basket.is_none() && at - o.at > PATIENCE => Some((State::Expired, "Two minutes passed, so the price is out of date")),
            State::Pricing if at - o.at > PATIENCE => Some((State::Expired, "IBKR took too long to quote it")),
            // The broker thread numbers an order as it sends it, so one without a number has not left.
            State::Sending if o.id.is_none() && at - o.sent > ANSWER => Some((State::Cancelled, "IBKR took too long to look it up, so it was not sent")),
            State::Held if day(o.sent) != day(at) => Some((State::Expired, "It was left unsent. TWS drops it when the day ends")),
            _ => None,
        };
        for (k, (state, why)) in self.list.iter().filter_map(|o| Some((o.key.clone(), late(o)?))).collect::<Vec<_>>() {
            if state == State::Cancelled {
                self.find(&k).unwrap().sent = 0;
            }
            self.set(&k, state, why);
        }
        for k in self.list.iter().filter(|o| o.state == State::Working && o.basket.is_none() && at - o.sent > CHASE && !o.unwanted).map(|o| o.key.clone()).collect::<Vec<_>>() {
            self.pull(&k, "Cancelling: not filled within a minute");
        }
        for e in self.exits.iter().filter(|e| at - e.since > if e.rounds == 0 { ANSWER } else { PATIENCE + CHASE + ANSWER }).cloned().collect::<Vec<_>>() {
            self.exits.retain(|x| x.symbol != e.symbol);
            if !self.quiet(&e.symbol) {
                self.warn(&format!("{} may still be held. IBKR did not confirm what happened to an order in time, so look in TWS", e.symbol));
            } else if self.held.values().any(|h| h.symbol == e.symbol) {
                // Its price is no longer followed, so nothing has gone on with it.
                self.warn(&format!("{} is still held. Its sale stopped when Northbook lost its price", e.symbol));
            }
        }
    }

    /// The user, or the stop button, wants this order gone.
    pub fn cancel(&mut self, key: &str, note: &str) {
        let Some(o) = self.find(key) else { return };
        if o.closing {
            let s = o.symbol.clone();
            self.exits.retain(|e| e.symbol != s);
        }
        self.pull(key, note);
    }

    /// Cancel one order. False when IBKR may have it and could not be told.
    fn pull(&mut self, key: &str, note: &str) -> bool {
        let Some(o) = self.find(key) else { return true };
        let state = o.state;
        if matches!(state, State::Waiting | State::Pricing) {
            self.set(key, State::Skipped, "You skipped it");
        } else if state == State::Sending && o.id.is_none() {
            o.sent = 0;
            self.set(key, State::Cancelled, "It had not been sent");
        } else if state.open() {
            o.unwanted = true;
            let told = self.send.as_ref().is_some_and(|c| c.send(Cmd::Cancel(key.into())).is_ok());
            self.set(key, state, if told { note } else { "Cancelling: IBKR can't be reached. It will be told when the paper account is connected again" });
            return told;
        }
        true
    }

    /// The stop button: nothing new is sent and everything of ours still open is cancelled.
    pub fn stop(&mut self, why: &str) {
        self.halt(why, false);
    }

    /// `spare` lets sales that get out of a position go on.
    pub fn halt(&mut self, why: &str, spare: bool) {
        if self.route.paper() {
            self.route = Route::Tell;
        }
        if !spare {
            self.exits.clear();
        }
        let keys: Vec<_> = self.list.iter().filter(|o| (matches!(o.state, State::Waiting | State::Pricing) || o.state.open()) && !(spare && o.closing)).map(|o| o.key.clone()).collect();
        let lost = keys.iter().filter(|k| !self.pull(k, "Cancelling: everything was stopped")).count();
        self.warn(why);
        match lost {
            0 => {}
            1 => self.warn("IBKR can't be reached, so one order may still be open there. Cancel it in TWS"),
            n => self.warn(&format!("IBKR can't be reached, so {n} orders may still be open there. Cancel them in TWS")),
        }
    }

    pub fn open(&self) -> usize {
        self.list.iter().filter(|o| o.state.open()).count()
    }

    // --- what IBKR says ---

    /// One execution. Counted once however often it is reported.
    pub fn fill(&mut self, key: &str, exec: &str, shares: f64, price: f64) {
        let Some(o) = self.find(key) else { return };
        if o.seen.iter().any(|s| s == exec) {
            return;
        }
        o.seen.push(exec.into());
        o.filled += shares;
        o.paid += shares * price;
        let (what, signed) = (o.what(), if o.buy { shares } else { -shares });
        let new = Held { symbol: o.symbol.clone(), opt: o.opt.clone(), n: 0.0, cost: price, id: 0 };
        let done = o.filled >= o.qty - 1e-9;
        let (state, note) = if done { (State::Filled, String::new()) } else { (o.state, format!("{} of {} filled", fmt::num(o.filled, 0), fmt::num(o.qty, 0))) };
        // A fill can overtake a cancel, so it always wins over an earlier end.
        (o.state, o.note) = (state, note);
        let o = o.clone();
        self.save(&o);
        // The broker thread asks IBKR for the positions again soon after, and that replaces this.
        *self.moved.entry(what.clone()).or_default() += signed;
        self.held.entry(what).or_insert(new).n += signed;
    }

    /// A commission report. It names the execution, not the order.
    pub fn fee(&mut self, exec: &str, fee: f64) {
        let tag = format!("fee {exec}");
        if let Some(o) = self.list.iter_mut().rev().find(|o| o.seen.iter().any(|s| s == exec)) {
            if !o.seen.contains(&tag) {
                o.seen.push(tag);
                o.fees += fee;
                let o = o.clone();
                self.save(&o);
            }
        }
    }

    /// The connection went: what was open is now unknown.
    pub fn lost(&mut self) {
        (self.send, self.pnl, self.positions_in) = (None, None, false);
        self.held.clear();
        self.moved.clear();
        for e in std::mem::take(&mut self.exits) {
            self.warn(&format!("{} may still be held. The paper connection closed while it was being sold, so look in TWS", e.symbol));
        }
        for (k, state, id) in self.list.iter().filter(|o| o.state.open()).map(|o| (o.key.clone(), o.state, o.id)).collect::<Vec<_>>() {
            match state {
                State::Held => self.set(&k, state, UNSENT),
                State::Sending if id.is_none() => {
                    self.find(&k).unwrap().sent = 0;
                    self.set(&k, State::Cancelled, "The connection closed before it was sent")
                }
                _ => self.set(&k, State::Unknown, "The connection closed while this was open. Reconnect to see what happened"),
            }
        }
    }
}
