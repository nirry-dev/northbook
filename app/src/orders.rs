//! From a signal to an order: five routes, the checks every order must pass, and a record of each one.
//!
//! Nothing here talks to IBKR. `broker.rs` does, and only with orders that `Orders::release` handed it.

use crate::engine::Rule;
use crate::fmt;
use crate::options;
use crate::rules::{Fees, MAX_NOTIONAL, Ticket};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// How long an order waits for a yes, and how long one that chases a quote may stay unfilled.
pub const PATIENCE: i64 = 120;
pub const CHASE: i64 = 60;
/// How long IBKR may take to look something up, or to confirm a cancel, before nothing more waits for it.
pub const ANSWER: i64 = 20;
/// How long it may take to acknowledge an order. TWS has taken 13 s over one for an option. After this the order is taken
/// back, whatever became of it.
const ACKNOWLEDGE: i64 = 30;
/// How far IBKR's list of positions may lag behind a fill.
const LAG: Duration = Duration::from_millis(1500);
/// How often what is held is offered again, at the new price, when a sale does not fill.
const ROUNDS: u32 = 3;
/// The record is started afresh once it is this long, in bytes.
const LONG: usize = 4_000_000;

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
            "The order waits two minutes for your yes, then it lapses.",
            "The order shows up in TWS unsent, for you to press Transmit. This needs TWS itself: IB Gateway has no order window.",
            "The order goes to your paper account as soon as it passes every check. Each time Northbook starts, this goes back to asking.",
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
    /// Hold a buy or sell of shares for up to a minute, until the balance of the book turns against waiting.
    pub wait: bool,
}

impl Default for With {
    fn default() -> Self {
        With { options: false, days: 30, away: 0.0, wait: false }
    }
}

impl With {
    pub const DAYS: [u32; 4] = [7, 30, 60, 90];
    pub const AWAY: [(f64, &str); 3] = [(-0.02, "2% in the money"), (0.0, "At today's price"), (0.02, "2% out of the money")];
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
        ["Told you", "Finding an option", "Practised", "Waiting for you", "Sending", "In TWS, not sent", "Open at IBKR", "Filled", "Cancelled", "Refused", "Skipped", "Expired", "Not known"][self as usize]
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
    /// When it was released, and from then on when it went to IBKR. Other orders can be ahead of it.
    #[serde(default)]
    pub sent: i64,
    /// The paper account it went to.
    #[serde(default)]
    pub account: String,
    /// The user sent it from TWS, so it stays until they take it back or the day ends.
    #[serde(default)]
    pub by_hand: bool,
    /// It gets out of a position, so it may never do more than that.
    #[serde(default)]
    pub closing: bool,
    /// What a daily idea's order counted on holding already.
    #[serde(default)]
    pub from: Option<f64>,
    /// It is to be cancelled, whether or not IBKR has heard yet.
    #[serde(default)]
    pub unwanted: bool,
    /// When IBKR was first asked to cancel it (0 if it could not be told), when that was last repeated, and whether the
    /// user knows that it has not answered.
    #[serde(default)]
    pub asked: i64,
    #[serde(default)]
    pub again: i64,
    #[serde(default)]
    pub late: bool,
    /// How much IBKR says has filled. Its reports of those fills can come later, and only they are counted in `filled`.
    #[serde(default)]
    pub said: f64,
    /// How much of that IBKR's list of positions includes.
    #[serde(default)]
    pub counted: f64,
    /// The stock's price when the signal fired, to pick an option by.
    #[serde(default)]
    pub spot: f64,
}

impl Order {
    pub fn signed(&self) -> f64 {
        if self.buy { self.qty } else { -self.qty }
    }
    /// How much of it may still change what is held: all that is left while it is open, and afterwards any fills that
    /// IBKR has counted but not reported yet.
    pub fn pending(&self) -> f64 {
        (if self.state.open() { self.qty } else { self.said } - self.filled.max(self.counted)).max(0.0)
    }
    /// Whether it was for the session of this time or a later one. IBKR lists no fills from the days before.
    fn current(&self, at: i64) -> bool {
        let today = day(at);
        self.basket.as_ref().map_or(day(self.sent) == today, |b| b.1 >= today.to_string())
    }
    /// "40 of 100 filled at $20.00", when only a part has.
    pub fn part(&self) -> Option<String> {
        (self.filled > 0.0 && self.filled < self.qty - 1e-9).then(|| format!("{} of {} filled at {}", fmt::num(self.filled, 0), fmt::num(self.qty, 0), fmt::usd(self.paid / self.filled, 2)))
    }
    /// Everything there is to say about it, apart from why it was made.
    pub fn remarks(&self) -> String {
        let pulled = match self.unwanted && self.state.open() {
            true if self.asked == 0 => Some("IBKR can't be reached, so Northbook asks again once it can"),
            true if self.late => Some("IBKR hasn't confirmed it"),
            _ => None,
        };
        [self.part().as_deref(), Some(self.note.as_str()).filter(|n| !n.is_empty()), pulled].into_iter().flatten().collect::<Vec<_>>().join(". ")
    }
    /// Shares a unit stands for.
    pub fn size(&self) -> f64 {
        if self.opt.is_some() { 100.0 } else { 1.0 }
    }
    /// What it comes to at its limit, in dollars.
    pub fn worth(&self) -> f64 {
        self.qty * self.size() * self.limit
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

/// A position that IBKR's list may have wrong still: what fills have changed since, and when it last heard of one, or of
/// an order that ended and may have filled in part.
#[derive(Clone, Debug)]
pub struct Moved {
    pub symbol: String,
    pub n: f64,
    pub at: Instant,
}

/// A position on its way out. Everything open on the stock is cancelled first. Once IBKR has answered, the shares
/// and each option held on it are sold, each on its own, and again at the new price when a sale did not fill within
/// its minute.
#[derive(Clone, Debug)]
struct Exit {
    symbol: String,
    /// The position being sold, by `what()`, or none while IBKR is still cancelling.
    what: Option<String>,
    why: String,
    price: Price,
    /// The route it began with, or the one the user has picked since. A stop after losses leaves this alone.
    route: Route,
    since: i64,
    rounds: u32,
    /// Its latest sale.
    key: Option<String>,
    /// Since when less is held than that sale would sell, or 0.
    thin: i64,
    /// Why there will be no other after that one.
    last: Option<String>,
}

/// How long something the user should see stays true. After that it is taken back.
#[derive(Clone, Debug, PartialEq)]
pub enum Until {
    /// The user has read it.
    Read,
    /// The paper account can be reached again.
    Back,
    /// That, or this alert no longer waits to close a position.
    Able(Rule),
    /// IBKR has confirmed every cancel.
    Cancelled,
    /// Nothing is left of this position on the stock, or of any when none is named.
    Sold(String, Option<String>),
    /// There are prices again.
    Priced,
}

/// What IBKR says has become of an order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    Open,
    Filled,
    Cancelled,
    Rejected,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Paper {
    Off,
    Busy(String),
    Live { account: String, stand_in: bool },
    Failed(String),
}

/// Something that went away by itself and is asked for again: 10 seconds later, then after 20, 40, and once a minute.
#[derive(Clone, Debug)]
pub struct Retry<T> {
    pub what: T,
    at: Instant,
}

impl<T> Retry<T> {
    pub fn after(what: T, tries: u32) -> Self {
        Retry { what, at: Instant::now() + Duration::from_secs((10u64 << tries.min(3)).min(60)) }
    }
    pub fn due(&self) -> bool {
        Instant::now() >= self.at
    }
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
    /// The route that closing a position still follows, after the loss limit has stopped everything else.
    spared: Option<Route>,
    pub with: With,
    pub limits: Limits,
    pub list: Vec<Order>,
    pub paper: Paper,
    /// What the paper account holds, by `what()`.
    pub held: BTreeMap<String, Held>,
    pub positions_in: bool,
    /// What fills have added to `held` since IBKR last sent its whole list. The list may have counted them already,
    /// so until it is sent again what is really held lies between `held` with these and without them.
    pub moved: BTreeMap<String, Moved>,
    /// TWS is there, but it has lost its own connection to IBKR.
    pub cut: bool,
    /// Everything was stopped since the market last looked, so signals that wait for a better moment are void.
    pub stopped: bool,
    /// Today's profit in the paper account, from IBKR, and the currency it is in.
    pub pnl: Option<f64>,
    pub money: Option<String>,
    pub send: Option<Sender<Cmd>>,
    /// A paper connection the user asked for.
    pub wish: Option<u16>,
    /// The port of the paper connection that worked last, when to try it again after it ended by itself, and how often that
    /// has failed.
    pub good: Option<u16>,
    pub again: Option<Retry<u16>>,
    pub tries: u32,
    /// Orders of ours that IBKR has open and that are not in the record, once the user knows of them.
    strays: HashSet<String>,
    /// How many warnings there have been.
    pub warned: u64,
    /// The route to start with next time, when orders were only stopped to close the window.
    pub keep: Option<Route>,
    /// What the user should see at once, and how long each stays true.
    pub alarms: Vec<(String, Until)>,
    /// The user has been told that there are no prices.
    pub blind: bool,
    /// Alerts that would have closed a position by now, and wait until that can be done.
    pub owing: Vec<Rule>,
    /// The paper account that was connected last.
    home: String,
    pub file: Option<PathBuf>,
    /// The file ends in the middle of a line.
    ragged: Cell<bool>,
    exits: Vec<Exit>,
    /// Closes that have nothing on sale yet, as orders for nothing. They are only in the file, for the next start to tell of.
    marks: Vec<Order>,
    run: String,
    made: u32,
}

pub fn now() -> i64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs() as i64)
}

/// The day of a Unix time in New York, where the market is.
pub fn day(at: i64) -> time::Date {
    crate::broker::new_york(at).date()
}

const UNCHECKED: &str = "IBKR hasn't sent today's profit yet, so your loss limit can't be checked";
const UNSENT: &str = "Left unsent in TWS. If it is still there you can press Transmit";
const LEFT: &str = "It was left unsent. TWS drops it when the day ends";
/// What an order says that IBKR took too long over. It never left, so a position on its way out is offered again.
pub const SLOW: &str = "IBKR took too long to look it up, so it was not sent";
const ELSEWHERE: &str = "Cancelled in TWS or by IBKR";

/// The note on an order that is being cancelled, as it reads once that is done.
fn done(note: &str) -> String {
    let n = note.strip_prefix("Cancelling: ").unwrap_or(note);
    n.chars().take(1).flat_map(char::to_uppercase).chain(n.chars().skip(1)).collect()
}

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
        let (bytes, shut) = match file.as_ref().map(std::fs::read) {
            Some(Ok(b)) => (b, None),
            Some(Err(e)) if e.kind() != std::io::ErrorKind::NotFound => (vec![], Some(e)),
            _ => (vec![], None),
        };
        // One damaged line costs that line and no other. The last one can be cut off when the computer went down.
        let ragged = bytes.last().is_some_and(|b| *b != b'\n');
        let lines: Vec<_> = bytes.split(|b| *b == b'\n').filter(|l| !l.trim_ascii().is_empty()).collect();
        let mut bad = 0;
        for (i, l) in lines.iter().enumerate() {
            let Ok(o) = serde_json::from_str::<Order>(&String::from_utf8_lossy(l)) else {
                bad += usize::from(!ragged || i + 1 < lines.len());
                continue;
            };
            match place.get(&o.key) {
                Some(&n) => list[n] = o,
                None => {
                    place.insert(o.key.clone(), list.len());
                    list.push(o);
                }
            }
        }
        // A close without a sale: over, or still wanted when Northbook closed.
        list.retain(|o| !(o.closing && o.qty == 0.0) || o.state == State::Waiting);
        let (mut exits, mut held, mut over) = (vec![], vec![], vec![]);
        for o in &mut list {
            let under_way = o.closing && (o.state.open() && o.state != State::Held || matches!(o.state, State::Waiting | State::Pricing));
            match o.state {
                // IBKR never lists these, so asking it later would say nothing.
                State::Held if !o.unwanted => o.note = UNSENT.into(),
                State::Held => {}
                State::Sending if o.id.is_none() => (o.state, o.note, o.sent) = (State::Cancelled, "Northbook closed before it was sent".into(), 0),
                State::Waiting if o.closing && o.qty == 0.0 => (o.state, o.note) = (State::Expired, "Northbook closed before anything was sold".into()),
                s if s.open() && o.unwanted => o.state = State::Unknown,
                s if s.open() => (o.state, o.note) = (State::Unknown, "Northbook closed while this was open. Connect the paper account to see what happened".into()),
                State::Waiting | State::Pricing => (o.state, o.note) = (State::Expired, "Northbook closed before you answered".into()),
                _ => {}
            }
            (o.asked, o.late) = (0, false);
            if under_way && !o.state.open() {
                over.push(o.clone());
            }
            if under_way {
                held.push((o.symbol.clone(), (o.qty > 0.0).then(|| o.what())));
            }
            if under_way && o.qty > 0.0 {
                exits.push(Exit { symbol: o.symbol.clone(), what: Some(o.what()), why: o.why.clone(), price: o.price, route, since: now(), rounds: ROUNDS, key: Some(o.key.clone()), thin: 0, last: Some("Northbook closed while it was being sold".into()) });
            }
        }
        // Sending without asking is switched on by hand each time the app opens.
        let route = if route == Route::Send { Route::Ask } else { route };
        // IBKR knows orders by these names, so no two runs may share one.
        let mut n = now() & 0xffffff;
        while list.iter().any(|o| o.key.starts_with(&format!("NB-{n:x}-"))) {
            n += 1;
        }
        let run = format!("{n:x}");
        let home = list.iter().rev().map(|o| &o.account).find(|a| !a.is_empty()).cloned().unwrap_or_default();
        let mut o = Orders { route, spared: None, with: With::default(), limits: limits.tidy(), list, paper: Paper::Off, held: BTreeMap::new(), positions_in: false, moved: BTreeMap::new(), cut: false, stopped: false, pnl: None, send: None, wish: None, alarms: vec![], blind: false, owing: vec![], home, file, exits, marks: vec![], run, made: 0, money: None, good: None, again: None, tries: 0, strays: HashSet::new(), warned: 0, keep: None, ragged: Cell::new(ragged) };
        o.trim(300);
        if let Some(e) = shut {
            o.warn(format!("Northbook can't read its record of your orders: {e}. Look in TWS for what is open"), Until::Read);
        }
        if bad > 0 || bytes.len() > LONG {
            let kept = o.file.clone().is_some_and(|f| o.rewrite(&f).is_ok());
            if bad > 0 {
                o.warn(format!("Part of Northbook's record of your orders was damaged, so an order may be missing here. Look in TWS for what is open{}", if kept { ". The damaged file is kept as orders.old.jsonl" } else { "" }), Until::Read);
            }
        }
        // Written down, so that the next start does not bring these up again.
        over.iter().for_each(|q| { o.save(q); });
        for (s, what) in held {
            o.warn(format!("{} may still be held. Northbook closed while it was being sold, so connect the paper account or look in TWS", what.as_ref().unwrap_or(&s)), Until::Sold(s, what));
        }
        o
    }

    /// Forget the oldest entries, but none that is waiting, that IBKR may still act on, or that counts as sent today.
    fn trim(&mut self, keep: usize) {
        let (today, mut extra) = (day(now()), self.list.len().saturating_sub(keep));
        self.list.retain(|o| {
            let needed = o.state.open() || o.pending() > 0.0 || matches!(o.state, State::Waiting | State::Pricing) || (o.sent > 0 && day(o.sent) == today);
            let go = extra > 0 && !needed;
            extra -= usize::from(go);
            !go
        });
    }

    pub fn find(&mut self, key: &str) -> Option<&mut Order> {
        self.list.iter_mut().rev().find(|o| o.key == key)
    }

    /// Change an order and write it down as it is then.
    pub fn edit(&mut self, key: &str, f: impl FnOnce(&mut Order)) {
        if let Some(o) = self.find(key) {
            f(o);
            let o = o.clone();
            self.save(&o);
        }
    }

    /// Start the file again with the orders that are still listed, and keep the old one beside it.
    fn rewrite(&self, f: &Path) -> std::io::Result<()> {
        let new = f.with_extension("new");
        let mut h = std::fs::File::create(&new)?;
        for o in &self.list {
            h.write_all(format!("{}\n", serde_json::to_string(o)?).as_bytes())?;
        }
        h.sync_all()?;
        drop(h);
        std::fs::copy(f, f.with_extension("old.jsonl"))?;
        std::fs::rename(new, f)?;
        self.ragged.set(false);
        Ok(())
    }

    /// Write an order down as it stands now. True when it is safely on disk.
    pub fn save(&self, o: &Order) -> bool {
        let Some(f) = &self.file else { return true };
        let write = || -> std::io::Result<()> {
            if let Some(d) = f.parent() {
                std::fs::create_dir_all(d)?;
            }
            let mut f = std::fs::OpenOptions::new().create(true).append(true).open(f)?;
            // A line that was cut off must not swallow this one.
            f.write_all(format!("{}{}\n", if self.ragged.get() { "\n" } else { "" }, serde_json::to_string(o)?).as_bytes())?;
            f.sync_data()
        };
        let ok = write().is_ok();
        self.ragged.set(!ok);
        ok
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
            note: String::new(), id: None, filled: 0.0, paid: 0.0, fees: 0.0, seen: vec![], sent: 0, account: String::new(), by_hand: false, closing: false, from: None, unwanted: false, asked: 0, again: 0, late: false, said: 0.0, counted: 0.0, spot: 0.5 * (s.bid + s.ask),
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

    /// What is held, what orders may still add to it, and what they may still take, leaving out the order `but`.
    fn stake(&self, what: &str, but: &str) -> (f64, f64, f64) {
        let side = |buy: bool| self.list.iter().filter(|o| o.pending() > 0.0 && o.buy == buy && o.key != but && o.what() == what).map(|o| o.pending()).sum::<f64>();
        (self.held.get(what).map_or(0.0, |h| h.n), side(true), side(false))
    }

    /// Shares or contracts that would be held if everything open filled.
    pub fn exposure(&self, what: &str) -> f64 {
        let (held, buying, selling) = self.stake(what, "");
        held + buying - selling
    }

    /// The latest sale of a position on its way out.
    fn sale(&self, e: &Exit) -> Option<&Order> {
        self.list.iter().rev().find(|o| Some(&o.key) == e.key.as_ref())
    }

    /// Positions on their way out. One whose sale a lost connection ended is not, unless IBKR turns out to have that open.
    pub fn closing(&self) -> Vec<&str> {
        let on = |e: &&Exit| e.last.is_none() || self.sale(e).is_some_and(|o| matches!(o.state, State::Sending | State::Working));
        self.exits.iter().filter(on).map(|e| e.what.as_ref().unwrap_or(&e.symbol).as_str()).collect()
    }

    /// The route that closing a position follows.
    pub fn way_out(&self) -> Route {
        self.spared.unwrap_or(self.route)
    }

    /// Whether there is anything to stop: orders open or waiting, a position on its way out, or a way for new ones to go out.
    pub fn busy(&self) -> bool {
        self.way_out().paper() || self.open() > 0 || !self.closing().is_empty() || self.list.iter().any(|o| matches!(o.state, State::Waiting | State::Pricing))
    }

    /// The route that closing a position kept when the loss limit stopped everything else, to be saved.
    pub fn spared(&self) -> Option<Route> {
        self.spared
    }

    /// Northbook starts again after the loss limit. Closing a position goes on as it did, but nothing is sent unasked.
    pub fn spare(&mut self, r: Option<Route>) {
        self.spared = r.filter(|_| self.route == Route::Tell).map(|r| if r == Route::Send { Route::Ask } else { r });
    }

    /// IBKR has an order of ours open that is not in the record.
    pub fn stray(&mut self, key: &str, what: String) {
        let ours = key.strip_prefix("NB-").and_then(|k| k.split_once('-')).is_some_and(|(run, n)| u32::from_str_radix(run, 16).is_ok() && n.parse::<u32>().is_ok());
        if ours && self.strays.insert(key.into()) {
            self.warn(format!("IBKR has an order from Northbook open that is not in its record: {what}. Look in TWS"), Until::Read);
        }
    }

    /// Say something the user should see at once.
    pub fn warn(&mut self, s: impl Into<String>, until: Until) {
        let s = s.into();
        if !self.alarms.iter().any(|a| a.0 == s) {
            self.warned += 1;
            self.alarms.push((s, until));
        }
    }

    /// Everything the user should see at once, the newest first.
    pub fn alarm(&self) -> Option<String> {
        (!self.alarms.is_empty()).then(|| self.alarms.iter().rev().map(|a| a.0.as_str()).collect::<Vec<_>>().join(". "))
    }

    /// Take back what has stopped being true.
    fn calm(&mut self) {
        let mut all = std::mem::take(&mut self.alarms);
        let there = matches!(self.paper, Paper::Live { .. }) && !self.cut;
        all.retain(|(_, until)| match until {
            Until::Read => true,
            Until::Back => !there,
            Until::Able(r) => !there && self.owing.contains(r),
            Until::Cancelled => self.list.iter().any(|o| o.unwanted && o.state.open()),
            Until::Sold(s, what) => !self.quiet(s, what.as_deref()) || self.held.iter().any(|(k, h)| h.symbol == *s && h.n != 0.0 && what.as_ref().is_none_or(|w| w == k)),
            Until::Priced => self.blind,
        });
        self.alarms = all;
    }

    /// An amount in the currency that IBKR reports the account's profit in.
    pub fn cash(&self, v: f64) -> String {
        fmt::money(v, self.money.as_deref().unwrap_or("USD"), 0)
    }

    /// Why nothing can be sent to the account now, or none.
    pub fn away(&self) -> Option<&'static str> {
        match self.paper {
            Paper::Live { .. } if self.cut => Some("TWS has lost its connection to IBKR"),
            Paper::Live { .. } if !self.positions_in => Some("IBKR hasn't listed the account's positions yet. Try again in a moment"),
            Paper::Live { .. } => None,
            _ => Some("The paper account isn't connected"),
        }
    }

    /// Whether the account is out of reach only for now: TWS has lost IBKR, or IBKR is about to list the positions, as it does
    /// a moment after a connection comes up or comes back. A way out waits for that.
    fn returning(&self) -> bool {
        matches!(self.paper, Paper::Live { .. }) && (self.cut || !self.positions_in)
    }

    /// What the user's yes to an order has to wait for, or none. Given now, it would only be refused.
    pub fn unready(&self, closing: bool) -> Option<&'static str> {
        self.away().or((!closing && self.pnl.is_none()).then_some(UNCHECKED))
    }

    /// Why an order at such a price may not go to the account, or none.
    pub fn foreign(&self, p: Price) -> Option<&'static str> {
        let stand_in = matches!(self.paper, Paper::Live { stand_in: true, .. });
        match p {
            Price::Simulated => Some("Its price came from the simulator, so it can't go to an account. Connect live prices first"),
            Price::Recorded => Some("Its price came from a recorded day, so it can't go to an account. Connect live prices first"),
            Price::StandIn if !stand_in => Some("Its price came from the stand-in gateway, not from the market"),
            Price::Ibkr if stand_in => Some("The account is the stand-in, but the price is real"),
            _ => None,
        }
    }

    /// The first reason this order may not be sent, or none. Asked when it is made, and again as it leaves.
    pub fn refuse(&self, o: &Order) -> Option<String> {
        let l = &self.limits;
        if let Some(why) = self.away().or(self.foreign(o.price)) {
            return Some(why.into());
        }
        let Paper::Live { account, .. } = &self.paper else { return None };
        if !o.closing && self.exits.iter().any(|e| e.symbol == o.symbol) {
            return Some(format!("{} is being closed", o.symbol));
        }
        let (held, buying, selling) = self.stake(&o.what(), &o.key);
        if o.from.is_some_and(|f| (held + buying - selling - f).abs() > 1e-6) {
            return Some(format!("What you hold of {} has changed since this was prepared. Prepare the orders again", o.symbol));
        }
        let other = held - self.moved.get(&o.what()).map_or(0.0, |m| m.n);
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
            Some(p) if p <= -l.loss => Some(format!("The paper account is down {} today, past your {} limit", self.cash(-p), self.cash(l.loss))),
            None => Some(UNCHECKED.into()),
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
            self.decline(key, why);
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
            self.set(&k, State::Skipped, "There is no position to close");
            return k;
        }
        // An option is weighed once it has a quote.
        if let (true, false, Some(e)) = (self.limits.worth, option, s.edge) {
            let c = round_trip(s.bid, s.ask, s.shares);
            if e < c {
                let k = self.add(s, limit, State::Skipped, None);
                self.set(&k, State::Skipped, format!("The forecast is {}¢ a share. Getting in and out costs {}¢", fmt::num(100.0 * e, 1), fmt::num(100.0 * c, 1)));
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
        if option && s.shares != 0.0 {
            self.edit(key, |o| (o.buy, o.qty, o.wants) = (true, (s.shares.abs() / 100.0).round().max(1.0), Some(s.shares > 0.0)));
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

    /// The route an order follows. One that closes a position has a route of its own.
    pub fn route_of(&self, o: &Order) -> Route {
        self.exits.iter().find(|e| e.key.as_ref() == Some(&o.key)).map_or(self.route, |e| e.route)
    }

    /// Check a new order, then ask, or send it on.
    pub fn route_on(&mut self, k: &str) {
        let Some(o) = self.find(k).cloned() else { return };
        let route = self.route_of(&o);
        if let Some(why) = self.refuse(&o) {
            self.decline(k, why);
        } else if route > Route::Ask {
            self.release(k, route == Route::Hold);
        }
    }

    /// Turn an order down for good. What was closing a position is offered again if the account is only out of reach for now.
    pub fn decline(&mut self, key: &str, why: impl Into<String>) {
        let again = self.returning();
        let Some(o) = self.find(key) else { return };
        o.sent = 0;
        if o.closing && again { self.later(key, &why.into()) } else { self.set(key, State::Refused, why) }
    }

    /// The user picks another route. Positions on their way out follow it from their next sale on.
    pub fn choose(&mut self, route: Route) {
        (self.route, self.spared, self.keep) = (route, None, None);
        self.exits.iter_mut().for_each(|e| e.route = route);
    }

    /// Get out of everything held on `symbol`, options included.
    pub fn close(&mut self, symbol: &str, why: &str, price: Price, bid: f64, ask: f64) {
        let s = Signal { symbol: symbol.into(), shares: 0.0, why: why.into(), price, bid, ask, edge: None };
        let route = self.way_out();
        if route == Route::Tell {
            let n = self.held.get(symbol).map_or(0.0, |h| h.n);
            self.take(&Signal { shares: -n, ..s }, false);
            return;
        }
        // Asked before anything is cancelled for it. What happens at invented prices is no reason to worry about the account.
        let real = !matches!(price, Price::Simulated | Price::Recorded);
        if let Some(no) = self.away().filter(|_| real && !self.returning()).or(self.foreign(price)) {
            self.remark(&s, State::Refused, no);
            if real {
                self.warn(format!("{symbol} was not closed. {no}"), Until::Sold(symbol.into(), None));
            }
            return;
        }
        // Parts of it that are on sale already. A sale that lies unsent in TWS is replaced by one at the price now.
        let sold = |e: &&Exit| e.symbol == symbol && e.last.is_none() && e.route.paper() && self.sale(e).is_some_and(|o| o.state.open() && o.state != State::Held);
        let busy: Vec<String> = self.exits.iter().filter(sold).filter_map(|e| e.what.clone()).collect();
        let rest: Vec<String> = self.held.iter().filter(|(k, h)| h.symbol == symbol && h.n.trunc() != 0.0 && !busy.contains(k)).map(|(k, _)| k.clone()).collect();
        if !busy.is_empty() && rest.is_empty() {
            self.remark(&s, State::Skipped, "It is already being closed");
            return;
        }
        // An option that is wanted but not picked yet goes by the stock's name, so only a sale is left alone for its name.
        let mine = |o: &&Order| o.symbol == symbol && !(o.closing && busy.contains(&o.what())) && (o.state.open() || o.basket.is_none() && matches!(o.state, State::Waiting | State::Pricing));
        for (k, open) in self.list.iter().filter(mine).map(|o| (o.key.clone(), o.state.open())).collect::<Vec<_>>() {
            if open {
                self.pull(&k, "Cancelling: the position is being closed");
            } else {
                self.set(&k, State::Skipped, "Replaced: the position is being closed");
            }
        }
        self.exits.retain(|e| e.symbol != symbol || e.what.as_ref().is_some_and(|w| busy.contains(w)));
        for what in if busy.is_empty() { vec![None] } else { rest.into_iter().map(Some).collect() } {
            self.exits.push(Exit { symbol: symbol.into(), what, why: why.into(), price, route, since: now(), rounds: 0, key: None, thin: 0, last: None });
        }
        self.carry_on(symbol, price, bid, ask);
    }

    /// Write down a signal that led to no order.
    pub fn remark(&mut self, s: &Signal, state: State, note: &str) {
        let k = self.add(s, 0.0, state, None);
        self.set(&k, state, note);
    }

    /// Go on closing a position, at the quote now. Called whenever the market moves. A sale is only ever priced where the
    /// one before it was: a recorded day of the same stock says nothing about its price today.
    pub fn carry_on(&mut self, symbol: &str, price: Price, bid: f64, ask: f64) {
        let mut n = 0;
        while let Some(e) = self.exits.get(n).cloned() {
            if e.symbol != symbol || e.price != price || !self.step(n, e, bid, ask) {
                n += 1;
            }
        }
        self.jot();
    }

    /// Write down each close that has nothing on sale, and when that is over.
    fn jot(&mut self) {
        let on_sale = |k: &String| self.list.iter().rev().find(|o| o.key == *k).is_some_and(|o| o.state.open() || matches!(o.state, State::Waiting | State::Pricing));
        let mut idle: Vec<_> = self.exits.iter().filter(|e| e.route.paper() && e.last.is_none() && !e.key.as_ref().is_some_and(on_sale)).map(|e| (e.symbol.clone(), e.why.clone(), e.price)).collect();
        idle.dedup_by(|a, b| a.0 == b.0);
        if idle.is_empty() && self.marks.is_empty() {
            return;
        }
        let (on, over): (Vec<_>, Vec<_>) = std::mem::take(&mut self.marks).into_iter().partition(|m| idle.iter().any(|i| i.0 == m.symbol));
        self.marks = on;
        for m in over {
            self.save(&Order { state: State::Skipped, ..m });
        }
        for (symbol, why, price) in idle.into_iter().filter(|i| !self.marks.iter().any(|m| m.symbol == i.0)).collect::<Vec<_>>() {
            let k = self.add(&Signal { symbol, shares: 0.0, why, price, bid: 0.0, ask: 0.0, edge: None }, 0.0, State::Waiting, None);
            let m = Order { closing: true, ..self.list.pop().unwrap() };
            debug_assert_eq!(m.key, k);
            self.save(&m);
            self.marks.push(m);
        }
    }

    /// One step for the exit at `n`. True when something may follow at once.
    fn step(&mut self, n: usize, e: Exit, bid: f64, ask: f64) -> bool {
        let s = Signal { symbol: e.symbol.clone(), shares: 0.0, why: e.why.clone(), price: e.price, bid, ask, edge: None };
        let Some(what) = e.what.clone() else {
            if !self.quiet(&e.symbol, None) {
                return false;
            }
            // Nothing is open, so what is held now is what there is to sell.
            self.exits.remove(n);
            let all: Vec<_> = self.held.iter().filter(|(_, h)| h.symbol == e.symbol && h.n.trunc() != 0.0).map(|(k, _)| k.clone()).collect();
            if all.is_empty() {
                match self.bit(&e.symbol) {
                    Some(b) => self.warn(b, Until::Sold(e.symbol.clone(), Some(e.symbol.clone()))),
                    None => self.remark(&s, State::Skipped, "There is no position to close"),
                }
            }
            for what in all {
                self.exits.push(Exit { what: Some(what), since: now(), ..e.clone() });
            }
            return true;
        };
        if let Some(say) = self.over(&e) {
            self.exits.remove(n);
            say.into_iter().for_each(|t| self.warn(t, Until::Sold(e.symbol.clone(), e.what.clone())));
            return true;
        }
        if !self.quiet(&e.symbol, Some(&what)) {
            return false;
        }
        // The API takes whole shares only.
        let (opt, left) = (self.held[&what].opt.clone(), self.held[&what].n.trunc());
        let (limit, state) = if opt.is_some() { (0.0, State::Pricing) } else { (marketable(bid, ask, left < 0.0), State::Waiting) };
        let k = self.add(&Signal { shares: -left, ..s }, limit, state, None);
        let o = self.find(&k).unwrap();
        (o.opt, o.closing) = (opt, true);
        let o = o.clone();
        self.save(&o);
        let x = &mut self.exits[n];
        (x.key, x.rounds, x.since, x.thin) = (Some(k.clone()), e.rounds + 1, now(), 0);
        if state == State::Pricing { self.quote(&k) } else { self.route_on(&k) }
        true
    }

    /// Part of a share that is still held and can't be sold from here.
    fn bit(&self, symbol: &str) -> Option<String> {
        let b = self.held.get(symbol).map_or(0.0, |h| h.n.fract().abs());
        (b > 1e-6).then(|| format!("{} of a share of {symbol} is still held. IBKR takes only whole shares from other programs, so sell it in TWS", fmt::num(b, 4)))
    }

    /// Whether a position on its way out will see no more sales, and what the user has to know then.
    fn over(&self, e: &Exit) -> Option<Option<String>> {
        let (what, sale) = (e.what.as_ref()?, self.sale(e));
        // Unsent in TWS, where the user goes on with it.
        if sale.is_some_and(|o| o.state == State::Held) {
            return Some(None);
        }
        if !self.quiet(&e.symbol, Some(what)) {
            return None;
        }
        if self.held.get(what).is_none_or(|h| h.n.trunc() == 0.0) {
            return Some(self.bit(what));
        }
        let ended = sale.and_then(|o| match o.state {
            State::Refused | State::Expired => Some(o.note.clone()),
            State::Cancelled if !o.unwanted && e.last.is_none() => Some(if o.note.is_empty() || o.note == ELSEWHERE { "Its sale was cancelled in TWS or by IBKR".into() } else { o.note.clone() }),
            _ => None,
        });
        // Skipped: the user's own word.
        if sale.is_some_and(|o| o.state == State::Skipped) {
            return Some(None);
        }
        if let Some(why) = ended.or(e.last.clone()).or((!e.route.paper()).then(|| "You changed the route while it was being sold".into())) {
            return Some(Some(format!("{what} is still held. {why}")));
        }
        let last = sale.map(|o| &o.note).filter(|n| !n.is_empty()).map_or(String::new(), |n| format!(". {n}"));
        (e.rounds >= ROUNDS).then(|| Some(format!("{what} is still held after {ROUNDS} tries{last}")))
    }

    /// Whether what is held of `symbol`, or of one position in it, is certain: nothing open, nothing on its way, every
    /// fill reported, and IBKR's list counts them all.
    fn quiet(&self, symbol: &str, what: Option<&str>) -> bool {
        let same = |s: &str, w: &str| s == symbol && what.is_none_or(|x| x == w);
        self.positions_in
            && !self.moved.iter().any(|(w, m)| same(&m.symbol, w))
            && !self.list.iter().any(|o| (o.state.open() || o.pending() > 0.0 || o.closing && matches!(o.state, State::Waiting | State::Pricing)) && same(&o.symbol, &o.what()))
    }

    /// Time passing: orders nobody answered expire, and chasing orders that did not fill are pulled.
    pub fn age(&mut self, at: i64) {
        let late = |o: &Order| match o.state {
            State::Waiting if o.basket.is_none() && at - o.at > PATIENCE => Some((State::Expired, "Two minutes passed, so the price is out of date")),
            State::Waiting if o.basket.is_some() && !o.current(at) => Some((State::Expired, "The day it was for has passed")),
            State::Pricing if at - o.at > PATIENCE => Some((State::Expired, "IBKR took too long to quote it")),
            // The broker thread numbers an order as it sends it, so one without a number has not left.
            State::Sending if o.id.is_none() && at - o.sent > if o.basket.is_some() { PATIENCE } else { ANSWER } => Some((State::Cancelled, SLOW)),
            State::Held if !o.current(at) => Some((State::Expired, LEFT)),
            _ => None,
        };
        for (k, (state, why)) in self.list.iter().filter_map(|o| Some((o.key.clone(), late(o)?))).collect::<Vec<_>>() {
            if state == State::Cancelled { self.later(&k, why) } else { self.set(&k, state, why) }
        }
        let mut n = 0;
        for o in self.list.iter_mut().filter(|o| o.unwanted && !o.late && o.state.open() && o.asked > 0 && at - o.asked > ANSWER) {
            o.late = true;
            n += 1;
        }
        match n {
            0 => {}
            1 => self.warn("IBKR hasn't confirmed that an order was cancelled. It may still be open, so look in TWS", Until::Cancelled),
            n => self.warn(format!("IBKR hasn't confirmed that {n} orders were cancelled. They may still be open, so look in TWS"), Until::Cancelled),
        }
        let stuck = |o: &Order| match o.state {
            State::Working if o.basket.is_none() && !o.by_hand && at - o.sent > CHASE => Some("Cancelling: not filled within a minute"),
            // It may still reach the market later, at a price that is old by then.
            State::Sending if o.id.is_some() && at - o.sent > ACKNOWLEDGE => Some("Cancelling: IBKR did not acknowledge it within 30 seconds"),
            _ => None,
        };
        let mut pull: Vec<_> = self.list.iter().filter(|o| !o.unwanted).filter_map(|o| Some((o.key.clone(), stuck(o)?))).collect();
        // Sold by hand in the meantime, a position would end up short. IBKR's list can count a fill before its report comes,
        // so this has to last.
        let thin = |e: &Exit| self.sale(e).is_some_and(|o| {
            let n = self.held.get(&o.what()).map_or(0.0, |h| if o.buy { -h.n } else { h.n });
            self.positions_in && !self.moved.contains_key(&o.what()) && o.state.open() && o.id.is_some() && !o.unwanted && o.qty - o.filled.max(o.said) > n.max(0.0) + 1e-9
        });
        for (n, thin) in self.exits.iter().map(thin).collect::<Vec<_>>().into_iter().enumerate() {
            let e = &mut self.exits[n];
            e.thin = if !thin { 0 } else if e.thin == 0 { at } else { e.thin };
            if e.thin > 0 && at - e.thin > 2 {
                pull.extend(e.key.clone().map(|k| (k, "Cancelling: less is held now than it would sell")));
            }
        }
        for (k, why) in pull {
            self.pull(&k, why);
        }
        // Without the account nothing can be said about a position.
        let mut n = if self.positions_in { 0 } else { self.exits.len() };
        while let Some(e) = self.exits.get(n).cloned() {
            let what = e.what.as_ref().unwrap_or(&e.symbol);
            let long = at - e.since > if e.what.is_none() { ANSWER } else { PATIENCE + CHASE + ANSWER };
            let say = self.over(&e).or(long.then(|| {
                if !self.quiet(&e.symbol, e.what.as_deref()) {
                    Some(format!("{what} may still be held. IBKR did not confirm what happened to an order in time, so look in TWS"))
                } else {
                    // Its price is no longer followed, so nothing has gone on with it.
                    self.held.contains_key(what).then(|| format!("{what} is still held. Its sale stopped when Northbook lost its price"))
                }
            }));
            match say {
                None => n += 1,
                Some(t) => {
                    self.exits.remove(n);
                    t.into_iter().for_each(|t| self.warn(t, Until::Sold(e.symbol.clone(), e.what.clone())));
                }
            }
        }
        self.jot();
        self.calm();
    }

    /// Drop an order that could not leave now, and why. What it was to close is offered again as soon as that can be done.
    pub fn later(&mut self, key: &str, why: &str) {
        if let Some(o) = self.find(key) {
            (o.sent, o.unwanted) = (0, true);
            self.set(key, State::Cancelled, why);
        }
    }

    /// The user wants this order gone. If it was a sale to get out of a position, no other follows.
    pub fn cancel(&mut self, key: &str, note: &str) {
        self.exits.retain(|e| e.key.as_deref() != Some(key));
        self.pull(key, note);
    }

    /// Cancel one order. False when IBKR may have it and could not be told.
    fn pull(&mut self, key: &str, note: &str) -> bool {
        let there = !self.cut && self.send.is_some();
        let Some(o) = self.find(key) else { return true };
        let state = o.state;
        if matches!(state, State::Waiting | State::Pricing) {
            self.set(key, State::Skipped, if note.is_empty() { "You skipped it".into() } else { done(note) });
        } else if state == State::Sending && o.id.is_none() {
            o.sent = 0;
            self.set(key, State::Cancelled, "It had not been sent");
        } else if state.open() {
            o.late &= there;
            o.asked = if !there { 0 } else if o.unwanted && o.asked > 0 { o.asked } else { now() };
            (o.unwanted, o.again) = (true, now());
            let told = self.send.as_ref().is_some_and(|c| c.send(Cmd::Cancel(key.into())).is_ok());
            self.set(key, state, note);
            return there && told;
        }
        true
    }

    /// TWS has lost its own connection to IBKR, or this one has just come up. Nothing known about the account is certain now.
    /// `needed` says that something of the user's depends on it, besides open orders.
    pub fn link(&mut self, cut: bool, needed: bool) {
        (self.cut, self.positions_in, self.pnl) = (cut, false, None);
        if let Paper::Live { account, .. } = &self.paper {
            let last = std::mem::replace(&mut self.home, account.clone());
            if !last.is_empty() && last != self.home {
                // This account can't show how things ended in the last one, so what was said of them stays until it is read.
                self.exits.retain(|e| e.last.is_none());
                self.alarms.iter_mut().filter(|a| matches!(a.1, Until::Cancelled | Until::Sold(..))).for_each(|a| a.1 = Until::Read);
            }
        }
        if cut && (needed || self.open() > 0 || !self.exits.is_empty()) {
            self.warn("TWS has lost its connection to IBKR. Your open orders stay as they are, and nothing can be sent or cancelled until it is back", Until::Back);
        }
        if !cut {
            self.list.iter_mut().for_each(|o| (o.asked, o.late) = (0, false));
            self.insist();
        }
    }

    /// Ask again for every cancel that IBKR has not confirmed, every few seconds at first and later once a minute. One can
    /// get lost without a word. Orders left in TWS are never listed, so they are asked for by
    /// number like the rest.
    pub fn insist(&mut self) {
        for (k, note) in self.list.iter().filter(|o| o.unwanted && o.state.open() && (o.asked == 0 || now() - o.again > if o.late { 60 } else { 5 })).map(|o| (o.key.clone(), o.note.clone())).collect::<Vec<_>>() {
            self.pull(&k, &note);
        }
    }

    /// The stop button: nothing new is sent and everything of ours still open is cancelled.
    pub fn stop(&mut self, why: &str) {
        self.halt(why, false);
    }

    /// `spare` lets positions still be closed, by the route there was.
    pub fn halt(&mut self, why: &str, spare: bool) {
        self.stopped = true;
        if !spare || self.route.paper() {
            (self.spared, self.route) = (spare.then_some(self.route), Route::Tell);
        }
        if !spare {
            self.exits.clear();
        }
        let keys: Vec<_> = self.list.iter().filter(|o| (matches!(o.state, State::Waiting | State::Pricing) || o.state.open()) && !(spare && o.closing)).map(|o| o.key.clone()).collect();
        let lost = keys.iter().filter(|k| !self.pull(k, "Cancelling: everything was stopped")).count();
        self.warn(why, Until::Read);
        let (n, it) = if lost == 1 { ("one order".to_string(), "it") } else { (format!("{lost} orders"), "them") };
        if lost > 0 && self.cut {
            self.warn(format!("TWS can't reach IBKR, so {n} may still be open there. Northbook cancels {it} as soon as it can"), Until::Cancelled);
        } else if lost > 0 {
            self.warn(format!("IBKR can't be reached, so {n} may still be open there. Cancel {it} in TWS, or connect again and Northbook does"), Until::Cancelled);
        }
        self.jot();
    }

    /// Today's loss, once it is past the limit and anything could still add to it.
    pub fn past(&self) -> Option<f64> {
        let adds = |o: &Order| !o.closing && !o.unwanted && (o.state.open() || matches!(o.state, State::Waiting | State::Pricing));
        self.pnl.filter(|p| *p <= -self.limits.loss && (self.route.paper() || self.list.iter().any(adds))).map(|p| -p)
    }

    pub fn open(&self) -> usize {
        self.list.iter().filter(|o| o.state.open()).count()
    }

    // --- what IBKR says ---

    /// An order as TWS has it now. Its size and its limit can be changed there by hand.
    pub fn found(&mut self, key: &str, id: i32, qty: f64, limit: Option<f64>) {
        if let Some(q) = self.find(key) {
            q.id = Some(id);
            if qty > 0.0 {
                q.qty = qty;
            }
            q.limit = limit.filter(|l| *l > 0.0).unwrap_or(q.limit);
        }
    }

    /// IBKR is done with an order. It may have filled in part a moment ago, so what is held is not certain until the next list.
    pub fn finish(&mut self, key: &str, state: State, note: impl Into<String>) {
        self.set(key, state, note);
        if let Some((what, symbol)) = self.find(key).map(|q| (q.what(), q.symbol.clone())) {
            self.moved.entry(what).or_insert(Moved { symbol, n: 0.0, at: Instant::now() }).at = Instant::now();
        }
    }

    /// What has become of an order, how much of it has filled, and how much is left.
    pub fn heard(&mut self, key: &str, news: News, filled: f64, left: f64) {
        let Some(q) = self.find(key) else { return };
        let more = filled > q.said;
        q.said = q.said.max(filled);
        if matches!(news, News::Open | News::Filled) && filled + left > 0.0 {
            q.qty = filled + left;
        }
        if news == News::Filled {
            q.said = q.said.max(q.qty);
        }
        // Said twice, it is no news.
        let (was, whole, note) = (q.state, q.filled.max(q.said) >= q.qty - 1e-9, q.note.clone());
        let fresh = was.open() || more;
        match news {
            News::Filled if fresh => self.finish(key, State::Filled, ""),
            News::Cancelled if fresh && was != State::Filled => {
                let note = if q.unwanted { done(&note) } else { ELSEWHERE.into() };
                self.finish(key, State::Cancelled, note)
            }
            News::Rejected if fresh && was != State::Filled => self.finish(key, State::Refused, if note.is_empty() { "IBKR rejected it".into() } else { note }),
            News::Open => {
                match was {
                    State::Working => {}
                    s if s == State::Held || s == State::Expired && note == LEFT => {
                        // The user pressed Transmit in TWS, perhaps after the day it was made.
                        (q.sent, q.by_hand) = (now(), true);
                        let note = if q.unwanted { note } else { "Sent from TWS".into() };
                        self.set(key, State::Working, note);
                    }
                    State::Unknown if !q.unwanted => self.set(key, State::Working, ""),
                    State::Unknown | State::Sending => self.set(key, State::Working, note),
                    _ if whole => return,
                    // Given up too soon, or made larger in TWS after it had filled.
                    _ => {
                        q.asked = 0;
                        let words = q.words();
                        self.set(key, State::Working, "IBKR has it open after all");
                        self.warn(format!("IBKR turned out to have an order open that looked finished: {words}"), Until::Read);
                    }
                }
                self.insist();
            }
            _ => {}
        }
    }

    /// Orders that must be over if IBKR does not list them: it had ten seconds to hear of them, and lists all but those left
    /// in TWS.
    pub fn doubtful(&self) -> Vec<String> {
        self.list.iter().filter(|q| q.state == State::Unknown || q.state == State::Working && now() - q.sent > 10).map(|q| q.key.clone()).collect()
    }

    /// IBKR has listed what is open and what filled today, and did not name these. When `sure` is false it was asked so soon
    /// after a start that TWS may not have its own orders back yet, and it has to be asked again.
    pub fn missing(&mut self, keys: &[String], sure: bool) {
        let here = if let Paper::Live { account, .. } = &self.paper { account.clone() } else { String::new() };
        for k in keys {
            let Some(q) = self.find(k).filter(|q| q.state.open()).map(|q| q.clone()) else { continue };
            if !q.account.is_empty() && q.account != here {
                self.set(k, State::Expired, format!("It went to another paper account, {}. Look for it there", q.account));
            } else if !sure {
                self.set(k, State::Unknown, if q.unwanted { q.note.as_str() } else { "IBKR doesn't list it yet. Northbook asks again in a few seconds" });
            } else if q.current(now()) {
                self.finish(k, State::Cancelled, "It is no longer open at IBKR");
            } else {
                self.finish(k, State::Expired, "It was for an earlier day. IBKR lists only today's fills, so check the account's history");
            }
        }
    }

    /// Whether IBKR has counted fills today that it has not reported.
    pub fn short(&self) -> bool {
        self.list.iter().any(|o| o.said > o.filled + 1e-9 && o.current(now()))
    }

    /// IBKR's list of everything the account holds, asked for at `asked`. It counts every fill but the latest.
    pub fn listed(&mut self, held: BTreeMap<String, Held>, asked: Instant) {
        if !self.positions_in {
            self.exits.iter_mut().for_each(|e| e.since = now());
        }
        (self.held, self.positions_in) = (held, true);
        self.moved.retain(|_, m| m.at + LAG > asked);
        for o in self.list.iter_mut().filter(|o| o.said > o.counted) {
            if !self.moved.contains_key(&o.what()) {
                o.counted = o.said;
            }
        }
    }

    /// Whether a new list would count fills that the last one may have missed.
    pub fn stale(&self) -> bool {
        self.moved.values().any(|m| m.at.elapsed() > LAG)
    }

    /// One execution. Counted once however often it is reported.
    pub fn fill(&mut self, key: &str, exec: &str, shares: f64, price: f64) {
        let Some(o) = self.find(key) else { return };
        if o.seen.iter().any(|s| s == exec) {
            return;
        }
        o.seen.push(exec.into());
        o.filled += shares;
        o.paid += shares * price;
        let (what, symbol, signed) = (o.what(), o.symbol.clone(), if o.buy { shares } else { -shares });
        let new = Held { symbol: symbol.clone(), opt: o.opt.clone(), n: 0.0, cost: price, id: 0 };
        // A fill can overtake a cancel, so it always wins over an earlier end.
        if o.filled >= o.qty - 1e-9 {
            (o.state, o.note) = (State::Filled, String::new());
        } else if o.state == State::Held {
            // Transmitted in TWS while nobody was listening.
            (o.state, o.note, o.by_hand) = (State::Unknown, "Sent from TWS".into(), true);
        }
        let o = o.clone();
        self.save(&o);
        // The broker thread asks IBKR for the positions again soon after, and that replaces this.
        let m = self.moved.entry(what.clone()).or_insert(Moved { symbol, n: 0.0, at: Instant::now() });
        (m.n, m.at) = (m.n + signed, Instant::now());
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
        if let Paper::Live { account, .. } = &self.paper {
            self.home = account.clone();
        }
        (self.send, self.pnl, self.positions_in, self.cut) = (None, None, false, false);
        self.held.clear();
        // What became of a sale is told once IBKR can be asked.
        for e in self.exits.clone().iter().filter(|e| e.last.is_none()) {
            self.warn(format!("{} may still be held. The paper connection closed while it was being sold, so look in TWS", e.what.as_ref().unwrap_or(&e.symbol)), Until::Sold(e.symbol.clone(), e.what.clone()));
        }
        self.exits.retain(|e| e.key.is_some());
        for e in self.exits.iter_mut().filter(|e| e.last.is_none()) {
            e.last = Some("The paper connection closed while it was being sold".into());
        }
        for (k, state, id, unwanted) in self.list.iter().filter(|o| o.state.open()).map(|o| (o.key.clone(), o.state, o.id, o.unwanted)).collect::<Vec<_>>() {
            let o = self.find(&k).unwrap();
            (o.asked, o.late) = (0, false);
            match state {
                State::Held if !unwanted => self.set(&k, state, UNSENT),
                State::Held => {}
                State::Sending if id.is_none() => {
                    o.sent = 0;
                    self.set(&k, State::Cancelled, "The connection closed before it was sent")
                }
                _ if unwanted => {
                    let note = o.note.clone();
                    self.set(&k, State::Unknown, note)
                }
                _ => self.set(&k, State::Unknown, "The connection closed while this was open. Reconnect to see what happened"),
            }
        }
        self.jot();
    }
}
