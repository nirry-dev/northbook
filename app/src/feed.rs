//! Where prices come from: the built-in simulator, a recorded day, or ticks from IBKR on this computer.
//! This connection only reads. Orders go through broker.rs, on a connection of their own.

use crate::engine::{Act, Arm, Engine, Fired, Lot, Maker, Rule, Ticker, WAIT, leans};
use crate::fmt;
use crate::options;
use crate::broker::{new_york, session};
use crate::orders::{Limits, Opt, Orders, Paper, Price, Retry, Route, Signal, State, Until, now};
use crate::rules::VENUES;
use crate::sim::{Book, Event, Shock, Sim};
use crate::tape::{Tape, Tick};
use ibapi::client::blocking::{Client, Subscription};
use ibapi::contracts::Contract;
use ibapi::market_data::{IgnoreSize, realtime::TickLast};
use ibapi::notices::TwsLink;
use ibapi::subscriptions::SubscriptionItem;
use std::cell::Cell;
use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Simulated session length: 9:30 to 16:00.
const DAY: f64 = 23400.0;
/// The models need half an hour of prices before the first fit.
pub const WARM: usize = 1860;
/// Minutes until the first of them is done.
pub const FIRST: usize = (WARM + 60) / 60;

#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    Sim,
    Tape { symbol: String, day: String },
    Ib { symbol: String, stand_in: bool },
}

impl Source {
    pub fn live(&self) -> bool {
        matches!(self, Source::Ib { .. })
    }
    pub fn symbol(&self) -> &str {
        match self {
            Source::Sim => "SIM",
            Source::Tape { symbol, .. } | Source::Ib { symbol, .. } => symbol,
        }
    }
    /// Whose prices these are, for alerts that belong to one stock. SIM is also the name of a real one.
    pub fn home(&self) -> Ticker {
        if *self == Source::Sim { Ticker::new("simulated") } else { Ticker::new(self.symbol()) }
    }
    pub fn price(&self) -> Price {
        match self {
            Source::Sim => Price::Simulated,
            Source::Tape { .. } => Price::Recorded,
            Source::Ib { stand_in: true, .. } => Price::StandIn,
            Source::Ib { .. } => Price::Ibkr,
        }
    }
}

impl Engine {
    fn at(mut self, src: &Source) -> Self {
        (self.live, self.home) = (src.live(), src.home());
        self
    }
}

#[derive(Clone, PartialEq, Debug)]
pub enum Link {
    Off,
    Busy(String),
    Live,
    Failed(String),
}

pub struct World {
    pub eng: Engine,
    pub src: Source,
    pub link: Link,
    pub play: bool,
    pub speed: f64,
    /// Time of day, in seconds, when the engine's clock was zero.
    pub clock0: f64,
    pub seed: u32,
    pub over: bool,
    sim: Sim,
    tape: Option<Tape>,
    /// Every signal and order, and where they may go.
    pub orders: Orders,
    /// Practice orders waiting for their fill.
    due: Vec<String>,
    /// Signals waiting for a better moment, and when each fired.
    later: Vec<(Fired, usize)>,
    /// When the last live quote or trade came.
    pub heard: Instant,
    /// The market is closed now, by IBKR's trading hours.
    pub shut: bool,
    /// The latest quote came while the market was open and TWS had its connection to IBKR.
    fresh: bool,
    old: Option<Book>,
    target: f64,
    own: Option<f64>,
    pub last_order: Option<LastOrder>,
    ib_stop: Option<Arc<AtomicBool>>,
    /// Seconds on the engine's clock for each real one while connected. Only tests change it, to match a
    /// stand-in gateway that runs fast.
    pub pace: f64,
    /// A connection the user asked for: port and symbol.
    pub wish: Option<(u16, String)>,
    /// How the alerts stood on live prices when something else took their place.
    pub kept: Vec<(Rule, Arm)>,
    /// The engine's time is the live stream's less this.
    origin: f64,
    /// When live prices last moved on, by both of this computer's clocks.
    beat: Instant,
    wall: i64,
    /// Nothing is quoted because the market is closed, and the engine stands still.
    quiet: bool,
    /// The live prices that worked last, to go back to when they stop, and when that is tried next.
    good: Option<(u16, String)>,
    pub again: Option<Retry<(u16, String)>>,
    tries: u32,
}

#[derive(Clone, Copy, Debug)]
pub struct LastOrder {
    pub lots: f64,
    pub px: f64,
    /// Dollars lost against the mid just before the order, fees included.
    pub cost: f64,
}

/// Seconds without a live quote or trade before the price is too old to trade on, and before the user has to know. On two
/// days of best national quotes for 18 funds, SPY never went 3 s without a change. The quietest, DBC, went 30 s in 3% of
/// the day and once 112 s.
pub const OLD: u64 = 30;
pub const SILENT: u64 = 120;
/// The longest break in seconds that the models go on over. A quiet stock can go two minutes without a quote.
const GAP: f64 = 300.0;

impl World {
    pub fn new(seed: u32, maker: Maker, rules: Vec<Rule>) -> Self {
        World {
            eng: Engine::new(maker, rules, 10000.0).at(&Source::Sim),
            src: Source::Sim,
            link: Link::Off,
            play: true,
            speed: 10.0,
            clock0: 34200.0,
            seed,
            over: false,
            sim: Sim::new(DAY, seed, 1.0, Shock::NONE),
            tape: None,
            orders: Orders::new(Route::Tell, Limits::default(), None),
            due: vec![],
            later: vec![],
            heard: Instant::now(),
            shut: false,
            fresh: true,
            old: None,
            target: 0.0,
            own: None,
            last_order: None,
            ib_stop: None,
            wish: None,
            pace: 1.0,
            kept: vec![],
            origin: 0.0,
            beat: Instant::now(),
            wall: now(),
            quiet: false,
            good: None,
            again: None,
            tries: 0,
        }
    }

    pub fn warm(&self) -> f32 {
        if self.eng.ready() { 1.0 } else { (self.eng.now as f32 / (WARM + 60) as f32).min(0.99) }
    }

    /// Minutes of prices the models still need.
    pub fn minutes(&self) -> usize {
        (WARM + 60).saturating_sub(self.eng.now).div_ceil(60).max(1)
    }

    /// Start a new simulated day with the user's settings kept.
    pub fn new_day(&mut self, seed: u32) {
        self.start(seed, Source::Sim);
    }

    fn start(&mut self, seed: u32, src: Source) {
        self.disconnect();
        self.follow(src, 10000.0);
        let was = std::mem::replace(self, World::new(seed, Maker::default(), vec![]));
        (self.orders, self.src, self.eng, self.kept, self.speed) = (was.orders, was.src, was.eng, was.kept, was.speed);
    }

    /// An engine for these prices, with the user's settings.
    fn engine(&self, src: &Source, rules: Vec<Rule>, price: f64) -> Engine {
        Engine::new(self.eng.maker, rules, price).at(src)
    }

    /// A new engine for prices from `src`. Alerts that belong to a stock wait while the prices are for another. One that
    /// trades and names no stock was set for whatever was on, so it is switched off when that changes. Returns the engine
    /// before.
    fn follow(&mut self, src: Source, price: f64) -> Engine {
        let (was, same) = (self.src.home(), self.src.home() == src.home());
        let (left, traded) = (self.eng.rules.iter().filter(|r| r.on && r.home == was).count(), self.trades());
        let mut rules = self.eng.rules.clone();
        let off = rules.iter_mut().filter(|r| !same && r.home == Ticker::ANY && r.on && r.act.trades()).map(|r| r.on = false).count();
        // How they stand on live prices outlasts a look at others.
        if self.src.live() {
            self.kept = self.eng.stand(same && src.live());
        }
        let mut e = self.engine(&src, rules, price);
        if src.live() {
            e.resume(&self.kept);
        }
        if off > 0 {
            e.say("Alert", format!("Alerts that trade are switched off, because the prices are now for {}. Tick them again to use them", src.symbol()));
        }
        if self.src.live() && !same && left > 0 {
            let text = format!("{} until {} prices are on again", if left == 1 { "One alert waits".into() } else { format!("{left} alerts wait") }, was.name());
            if traded {
                self.orders.warn(text.clone(), Until::Read);
            }
            e.say("Alert", text);
        }
        (self.src, self.orders.blind) = (src, false);
        std::mem::replace(&mut self.eng, e)
    }

    /// Which alerts have fired on live prices and not been back inside their limit since, to be saved.
    pub fn fired(&self) -> Vec<bool> {
        let e = &self.eng;
        e.rules.iter().enumerate().map(|(i, r)| if self.src.live() { e.spent(i) } else { self.kept.iter().any(|(k, a)| k == r && matches!(a, Arm::Spent(_))) }).collect()
    }

    /// Live prices take the place of whatever was on. The same ones go on after a short break.
    pub fn go_live(&mut self, src: Source, mid: f64) {
        self.forget("The connection to its prices was replaced while it waited");
        if src == self.src {
            let away = self.idle() * self.pace;
            let s = self.eng.now as f64 + away;
            self.missed(away);
            self.origin = -s;
            if away > GAP {
                self.renew(s, 0.0, mid, "The models start again, because prices were away for a while");
            }
        } else {
            self.follow(src, mid);
            (self.origin, self.last_order) = (0.0, None);
        }
        (self.beat, self.wall, self.quiet) = (Instant::now(), now(), false);
        (self.tape, self.own, self.over, self.link) = (None, None, false, Link::Live);
    }

    /// Real seconds since live prices last moved on. A clock can stand still while the computer sleeps, so it takes both.
    fn idle(&self) -> f64 {
        self.beat.elapsed().as_secs_f64().max((now() - self.wall) as f64 - 1.0)
    }

    /// The engine's time at second `t` of the live stream. After a long break, and when the market opens, the models start
    /// again first: they were only ever tested on a session of their own.
    fn at(&mut self, t: f64) -> f64 {
        let (idle, slept) = (self.idle(), self.idle() - self.beat.elapsed().as_secs_f64());
        if slept > 60.0 {
            self.origin -= slept;
        }
        let s = t - self.origin;
        let (gap, opened) = (s - self.eng.now as f64, self.eng.shut && !self.shut);
        if !std::mem::take(&mut self.quiet) || idle > 60.0 {
            self.missed(gap);
        }
        (self.beat, self.wall) = (Instant::now(), now());
        if gap > GAP || opened {
            self.renew(s, t, self.eng.mid(), if opened { "The market opened, so the models start again" } else { "The models start again, because prices were away for a while" });
        }
        t - self.origin
    }

    /// Start the models again, at second `s` of the engine and `t` of the live stream. What is the user's goes on.
    fn renew(&mut self, s: f64, t: f64, mid: f64, why: &str) {
        let mut old = self.follow(self.src.clone(), if mid.is_finite() { mid } else { 10000.0 });
        self.eng.inherit(&mut old, s);
        self.eng.shut = self.shut;
        (self.clock0, self.origin) = (self.clock0 + s, t);
        self.eng.say("Market", why.into());
    }

    /// Tell the user of a time that nothing was seen of, if anything needed the price then and the market was open.
    fn missed(&mut self, secs: f64) {
        if secs < SILENT as f64 || self.shut && self.eng.shut || !self.relied_on() {
            return;
        }
        let to = self.clock0 + self.eng.now as f64 + secs;
        let when = if secs < 43_200.0 { format!("from {} to {}", fmt::hour(to - secs), fmt::hour(to)) } else { format!("for {} hours", fmt::num(secs / 3600.0, 0)) };
        self.orders.warn(format!("No {} prices came {when}, so your alerts saw nothing of that time", self.src.symbol()), Until::Read);
    }

    /// A live quote, `t` seconds after the connection came up.
    pub fn quote(&mut self, t: f64, b: Book) {
        (self.heard, self.orders.blind) = (Instant::now(), false);
        let t = self.at(t);
        self.sync();
        self.eng.quote(t, b);
        self.fresh = !self.shut && !self.orders.cut;
        self.react();
    }

    /// A live trade.
    pub fn trade(&mut self, t: f64, px: f64, lots: f64) {
        (self.heard, self.orders.blind) = (Instant::now(), false);
        let t = self.at(t);
        self.eng.trade(t, px, lots);
    }

    /// On live prices, tell the engine whose profit counts, and what closing a position has to wait for.
    fn sync(&mut self) {
        let o = &self.orders;
        let paper = o.way_out().paper();
        self.eng.whose(paper.then_some(o.pnl));
        self.fresh &= !self.shut && !o.cut;
        self.eng.shut = self.shut;
        self.eng.barred = match o.away() {
            _ if !paper => None,
            _ if self.shut => Some("the market to open"),
            Some(_) if o.cut => Some("TWS to reach IBKR again"),
            Some(_) => Some("the paper account"),
            // The last one can be hours old, and far from where the market opened.
            None if !self.fresh => Some("a new price"),
            None => None,
        };
    }

    /// Time passing on live prices, with or without a new one.
    pub fn pass(&mut self, t: f64) {
        // While the market is closed and nothing is quoted, the models would only learn that nothing moves.
        if self.shut && self.eng.shut && self.heard.elapsed().as_secs() >= 60 {
            (self.beat, self.wall, self.quiet) = (Instant::now(), now(), true);
            self.sync();
        } else {
            let t = self.at(t);
            self.sync();
            self.eng.advance(t);
        }
        self.react();
        if !self.orders.blind && !self.shut && self.heard.elapsed().as_secs() >= SILENT && self.relied_on() {
            self.orders.blind = true;
            self.orders.warn(format!("No new {} price for {} minutes, so your alerts can't see the market", self.src.symbol(), SILENT / 60), Until::Priced);
        }
    }

    /// Play a recorded day from its opening bell.
    pub fn replay(&mut self, tape: Tape) {
        self.start(self.seed, Source::Tape { symbol: tape.head.symbol.clone(), day: tape.head.day.clone() });
        self.clock0 = tape.head.start;
        self.tape = Some(tape);
    }

    /// The day that is over, once more.
    pub fn play_again(&mut self) {
        match self.tape.take() {
            Some(t) => self.replay(t.again()),
            None => self.new_day(self.seed),
        }
    }

    /// Seconds into the simulated or recorded day.
    fn t(&self) -> f64 {
        self.tape.as_ref().map_or(self.sim.t, |t| t.t())
    }

    /// Turn the rules that just fired into signals, and send each down the chosen route.
    fn react(&mut self) {
        let (now, with) = (self.eng.now, self.orders.with);
        if std::mem::take(&mut self.orders.stopped) {
            self.forget("Everything was stopped while it waited for a better moment");
        }
        for (r, why) in std::mem::take(&mut self.eng.owed) {
            // The market's hours are no news, and an account that can be reached lists its positions in a moment.
            let up = matches!(self.orders.paper, Paper::Live { .. }) && !self.orders.cut;
            if let Some(what) = self.eng.barred.filter(|_| !up) {
                self.orders.warn(format!("{why}, but {} can't be sold yet. Northbook waits for {what}", self.src.symbol()), Until::Able(r));
            }
        }
        self.orders.owing = self.eng.owing();
        for f in std::mem::take(&mut self.eng.fired) {
            if with.wait && !with.options && self.orders.route != Route::Tell && matches!(f.act, Act::Buy | Act::Sell) {
                self.later.push((f, now));
            } else {
                self.signal(f);
            }
        }
        let book = self.eng.signals()[3];
        let ready = |(f, since): &(Fired, usize)| now >= since + WAIT || leans(book, f.act == Act::Buy);
        let (go, stay) = std::mem::take(&mut self.later).into_iter().partition(ready);
        self.later = stay;
        for (f, since) in go as Vec<(Fired, usize)> {
            self.signal(Fired { why: format!("{}. Waited {} s", f.why, now - since), ..f });
        }
        if let Some(b) = self.eng.book {
            self.orders.carry_on(self.src.symbol(), self.src.price(), b.pb / 100.0, b.pa / 100.0);
        }
    }

    /// Drop the signals that wait for a better moment, and say why.
    fn forget(&mut self, why: &str) {
        for (f, _) in std::mem::take(&mut self.later) {
            let s = self.wants(&f, if f.act == Act::Buy { f.lots } else { -f.lots });
            self.orders.remark(&s, State::Skipped, why);
        }
    }

    /// Seconds since the last live quote or trade, once that is long enough to doubt the price.
    pub fn silence(&self) -> Option<u64> {
        let s = self.heard.elapsed().as_secs();
        (self.src.live() && self.link == Link::Live && s >= OLD).then_some(s)
    }

    /// Whether an alert that is on trades in the paper account at these prices.
    pub fn trades(&self) -> bool {
        self.src.live() && self.orders.way_out().paper() && self.eng.rules.iter().any(|r| r.on && r.act.trades() && !self.eng.elsewhere(r))
    }

    /// Whether anything of the user's depends on the price: an alert for this stock, or a position on its way out.
    fn relied_on(&self) -> bool {
        self.eng.rules.iter().any(|r| r.on && !self.eng.elsewhere(r)) || !self.orders.closing().is_empty()
    }

    /// Whether this computer has to stay awake: something watches the open market, or a position is on its way out.
    pub fn needed(&self) -> bool {
        self.src.live() && self.link != Link::Off && !self.shut && self.relied_on() || !self.orders.closing().is_empty()
    }

    /// Whether a practice order can be filled now. A live price that stopped is no price to trade at.
    pub fn tradable(&self) -> bool {
        self.eng.ready() && !self.over && !self.waiting() && (!self.src.live() || self.link == Link::Live && self.silence().is_none())
    }

    /// How many signals are waiting for a better moment, and the seconds left for the first.
    pub fn later(&self) -> Option<(usize, usize)> {
        self.later.first().map(|(_, since)| (self.later.len(), (since + WAIT).saturating_sub(self.eng.now)))
    }

    /// A signal at the quote now, for so many hundred shares.
    fn wants(&self, f: &Fired, lots: f64) -> Signal {
        let (bid, ask) = self.eng.book.map_or((0.0, 0.0), |b| (b.pb / 100.0, b.pa / 100.0));
        let edge = (f.act == Act::Follow).then_some(self.eng.quotes.alpha.abs() / 100.0);
        Signal { symbol: self.src.symbol().into(), shares: (100.0 * lots).round(), why: f.why.clone(), price: self.src.price(), bid, ask, edge }
    }

    /// Send one signal down the chosen route.
    fn signal(&mut self, f: Fired) {
        // A close still goes out once the loss limit has stopped everything else.
        let route = if f.act == Act::Close { self.orders.way_out() } else { self.orders.route };
        let practice = route == Route::Practice;
        let edge = self.eng.quotes.alpha / 100.0;
        let old = self.silence().filter(|_| route != Route::Tell);
        if f.act == Act::Close {
            self.forget("The position is being closed");
        }
        if f.act == Act::Close && !practice {
            let s = self.wants(&f, 0.0);
            self.orders.close(&s.symbol, &f.why, s.price, s.bid, s.ask);
            if let Some(n) = old {
                self.orders.warn(format!("The last {} price is {n} s old, so its sale may not fill", s.symbol), Until::Sold(s.symbol, None));
            }
            return;
        }
        let lots = match f.act {
            Act::Buy => f.lots,
            Act::Sell => -f.lots,
            Act::Follow => if edge == 0.0 { 0.0 } else { f.lots * edge.signum() },
            _ => -self.eng.you.q,
        };
        if f.act == Act::Close && !self.eng.you.opts.is_empty() {
            self.sell_options();
            if lots == 0.0 {
                return;
            }
        }
        let s = self.wants(&f, lots);
        if f.act == Act::Follow && lots == 0.0 {
            self.orders.remark(&s, State::Skipped, "There is no forecast either way");
            return;
        }
        // Getting out is still tried at an old price. Getting in is not.
        if let Some(n) = old.filter(|_| f.act != Act::Close) {
            self.orders.remark(&s, State::Refused, &format!("The last price is {n} s old"));
            return;
        }
        if practice && self.orders.with.options && f.act != Act::Close && !self.eng.ready() {
            self.orders.remark(&s, State::Skipped, "The model can't price options until it has half an hour of prices");
            return;
        }
        let key = self.orders.act(&s);
        if self.orders.find(&key).is_some_and(|o| o.state == State::Practised) {
            if self.orders.with.options && f.act != Act::Close {
                self.buy_option(&key, lots);
            } else {
                self.due.push(key);
                self.order(lots);
            }
        }
    }

    /// Practice: buy calls (or puts, for negative `lots`) at the model's price and half the spread.
    fn buy_option(&mut self, key: &str, lots: f64) {
        let (e, with) = (&mut self.eng, self.orders.with);
        let (spot, vol, t) = (e.mid() / 100.0, e.option_vol(), e.now as f64);
        let step = options::strike_step(spot);
        let base = (spot / step).round();
        let call = lots > 0.0;
        let strike = options::pick((-40..=40).map(|k| (base + k as f64) * step), spot, with.away, call).unwrap_or(base * step);
        let lot = Lot { call, strike, days: with.days as f64, t, n: lots.abs().max(1.0).round() };
        let g = lot.worth(t, e.mid(), vol);
        let gap = options::spread(self.src.symbol(), g.price, lot.inside(e.mid()));
        let paid = g.price + 0.5 * gap;
        let fee = options::fee(lot.n, paid);
        let day = time::OffsetDateTime::now_utc().date() + time::Duration::days(with.days as i64);
        let opt = Opt { expiry: format!("{}{:02}{:02}", day.year(), day.month() as u8, day.day()), strike, call };
        self.orders.edit(key, |o| (o.buy, o.qty, o.limit, o.opt) = (true, lot.n, paid, Some(opt.clone())));
        if self.orders.dear(key, paid, gap, g.delta) {
            return;
        }
        e.you.cash -= 100.0 * lot.n * paid;
        e.you.fees += fee;
        e.you.opts.push(lot);
        e.you.mark(t, e.mid(), vol);
        e.say("You", format!("Bought {} {} at {} (model price)", fmt::num(lot.n, 0), options::label(&opt), fmt::usd(paid, 2)));
        self.orders.edit(key, |o| {
            (o.filled, o.paid, o.fees) = (lot.n, lot.n * paid, fee);
            o.note = format!("Model price, for {} a year of movement. Moves {}¢ per dollar", fmt::pct(vol, 0), fmt::num(100.0 * g.delta.abs(), 0));
        });
    }

    /// Practice: sell every option held, at the model's price less half the spread.
    pub fn sell_options(&mut self) {
        let e = &mut self.eng;
        let (vol, t, mid) = (e.option_vol(), e.now as f64, e.mid());
        let (mut n, mut got) = (0.0, 0.0);
        for o in std::mem::take(&mut e.you.opts) {
            let v = o.worth(t, mid, vol).price;
            let px = (v - 0.5 * options::spread(self.src.symbol(), v, o.inside(mid))).max(0.0);
            e.you.cash += 100.0 * o.n * px;
            e.you.fees += options::fee(o.n, px);
            (n, got) = (n + o.n, got + 100.0 * o.n * px);
        }
        e.you.opt = 0.0;
        e.say("You", format!("Sold {} options for {} (model price)", fmt::num(n, 0), fmt::usd(got, 0)));
    }

    pub fn shocked(&self) -> bool {
        self.src == Source::Sim && self.sim.shocked()
    }

    pub fn shock(&mut self) {
        self.sim.start_shock(300.0);
        self.eng.say("You", "Set off a liquidity shock: for five minutes 80% of resting orders are gone and sellers rush in".into());
    }

    /// Queue a practice market order. Only one can be waiting.
    pub fn order(&mut self, lots: f64) {
        if self.src == Source::Sim {
            self.own = Some(self.own.unwrap_or(0.0) + lots).filter(|v| *v != 0.0);
            if self.own.is_none() {
                for k in std::mem::take(&mut self.due) {
                    self.orders.set(&k, State::Skipped, "It and an order the other way cancelled out, so neither was traded");
                }
            }
        } else if let Some(b) = self.eng.book {
            // Live prices: assume the order walks one tick for each extra quote's worth of size.
            let (px, q) = if lots > 0.0 { (b.pa, b.qa) } else { (b.pb, b.qb) };
            let extra = (lots.abs() - q).max(0.0) / q.max(1.0) / 2.0;
            self.filled(lots, px + extra * lots.signum(), b.mid());
        }
    }

    pub fn waiting(&self) -> bool {
        self.own.is_some()
    }

    fn filled(&mut self, lots: f64, px: f64, mid: f64) {
        let e = &mut self.eng;
        let fees = e.you.fees;
        e.you.fill(e.now as f64, lots, px);
        let cost = lots * (px - mid) + e.you.fees - fees;
        self.last_order = Some(LastOrder { lots, px, cost });
        for k in std::mem::take(&mut self.due) {
            self.orders.edit(&k, |o| {
                (o.filled, o.paid, o.limit) = (o.qty, o.qty * px / 100.0, px / 100.0);
                o.fees = crate::rules::Fees::TIERED.order(o.qty, px / 100.0, !o.buy, true);
            });
        }
        e.say("You", format!("{} {} shares at {}", if lots > 0.0 { "Bought" } else { "Sold" }, fmt::num(100.0 * lots.abs(), 0), fmt::usd(px / 100.0, 3)));
    }

    /// The next recorded quote or trade.
    fn roll(&mut self) -> bool {
        let Some((t, tick)) = self.tape.as_mut().and_then(|t| t.next()) else {
            self.over = true;
            self.play = false;
            self.eng.say("Market", "The recorded day is over".into());
            return false;
        };
        match tick {
            Tick::Quote(b) => {
                if self.eng.book.is_none() {
                    // The size of the fee on sales depends on the price.
                    let e = self.engine(&self.src, self.eng.rules.clone(), b.mid());
                    self.eng.log = std::mem::replace(&mut self.eng, e).log;
                }
                self.eng.quote(t, b);
            }
            Tick::Trade { px, lots } => self.eng.trade(t, px, lots),
        }
        self.react();
        true
    }

    fn step(&mut self) -> bool {
        if self.tape.is_some() {
            return self.roll();
        }
        let own = self.own.map(|n| (self.sim.t, n));
        let mid = self.eng.mid();
        let Some(Event { t, kind, book, size, own: px, .. }) = self.sim.next(own) else {
            self.over = true;
            self.play = false;
            self.eng.say("Market", "The simulated day is over".into());
            return false;
        };
        let b = self.old.unwrap_or(book);
        if kind <= 1 {
            self.eng.trade(t, if kind == 0 { b.pa } else { b.pb }, size);
        }
        self.eng.quote(t, book);
        self.old = Some(book);
        if let Some(p) = px {
            self.own = None;
            self.filled(if kind == 0 { size } else { -size }, p, mid);
        }
        self.react();
        true
    }

    /// Move the simulated market on by `dt` real seconds, stopping early after `budget`.
    /// Returns true if anything changed.
    pub fn tick(&mut self, dt: f64, budget: Duration) -> bool {
        if self.src.live() || self.over {
            return false;
        }
        let t0 = Instant::now();
        let warming = !self.eng.ready();
        if warming {
            self.target = f64::INFINITY;
        } else if self.target.is_infinite() {
            self.target = self.t();
        }
        if self.play {
            self.target += dt * self.speed;
        } else if !warming && self.own.is_none() {
            return false;
        }
        let mut any = false;
        while self.t() < self.target || self.own.is_some() {
            if !self.step() {
                return true;
            }
            any = true;
            if warming && self.eng.ready() || self.eng.pause {
                break;
            }
            if t0.elapsed() > budget {
                break;
            }
        }
        if self.eng.pause {
            self.eng.pause = false;
            self.play = false;
        }
        // Do not build up a backlog when the computer cannot keep up.
        if !warming && self.target - self.t() > self.speed * 0.25 {
            self.target = self.t();
        }
        any
    }

    /// Run the warm-up at once. Used by tests and when a new day starts.
    pub fn warm_up(&mut self) {
        while !self.eng.ready() && self.tick(0.0, Duration::from_secs(5)) {}
    }

    pub fn run_for(&mut self, secs: f64) {
        self.play = true;
        self.target = self.target.min(self.t());
        let end = self.t() + secs;
        while self.t() < end && self.play {
            if !self.step() {
                break;
            }
            if std::mem::take(&mut self.eng.pause) {
                self.play = false;
            }
        }
        self.target = self.t();
    }

    /// The user is done with live prices.
    pub fn disconnect(&mut self) {
        self.unplug();
        self.good = None;
    }

    fn unplug(&mut self) {
        if let Some(s) = self.ib_stop.take() {
            s.store(true, Relaxed);
        }
        (self.link, self.again) = (Link::Off, None);
        self.forget("Its prices were switched off while it waited for a better moment");
    }

    /// Live prices ended by themselves, or never came. Go back to the last ones that worked, again and again.
    fn broken(&mut self, symbol: &str, why: String) {
        if self.link == Link::Live {
            self.forget("Its prices stopped while it waited for a better moment");
        }
        let mut why = why;
        if let Some(good) = self.good.clone() {
            if good.1 != symbol {
                why += &format!(". Going back to {}", good.1);
            }
            if !self.orders.blind && !self.shut && self.relied_on() {
                self.orders.blind = true;
                self.orders.warn(format!("{} prices stopped, so your alerts can't see the market. Northbook keeps trying to get them back", good.1), Until::Priced);
            }
            self.again = Some(Retry::after(good, self.tries));
            self.tries += 1;
        }
        self.link = Link::Failed(why);
    }
}

/// Lock the market, even if another thread failed while holding it.
pub fn take(w: &Mutex<World>) -> std::sync::MutexGuard<'_, World> {
    w.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Seconds since local midnight.
fn time_of_day() -> f64 {
    let t = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc()).time();
    t.hour() as f64 * 3600.0 + t.minute() as f64 * 60.0 + t.second() as f64
}

/// What a part of the program says when it failed on a mistake of its own. The panic hook in main.rs wrote down the rest.
pub const MISTAKE: &str = "Northbook made a mistake. What happened is in crash.txt, beside your settings";

/// Drives the simulator in the background, lets orders age, asks for lost connections again, and asks for a repaint when
/// something changed.
pub fn spawn(world: Arc<Mutex<World>>, wake: impl Fn() + Send + Sync + Clone + 'static) {
    std::thread::Builder::new()
        .name("market".into())
        .spawn(move || {
            let (mut last, mut beat) = (Instant::now(), Instant::now());
            loop {
                let dt = last.elapsed().as_secs_f64().min(0.1);
                last = Instant::now();
                let moved = catch_unwind(AssertUnwindSafe(|| take(&world).tick(dt, Duration::from_millis(9))));
                if moved.is_err() {
                    let mut w = take(&world);
                    (w.play, w.over) = (false, true);
                    w.orders.warn(format!("The market on the Desk stopped. {MISTAKE}. Start a new day"), Until::Read);
                }
                // Orders have to age whatever becomes of the market.
                if catch_unwind(AssertUnwindSafe(|| take(&world).orders.age(now()))).is_err() {
                    take(&world).orders.warn(format!("Northbook no longer follows its orders properly, so look in TWS. {MISTAKE}"), Until::Read);
                    std::thread::sleep(Duration::from_secs(5));
                }
                if moved.unwrap_or(true) {
                    wake();
                }
                if beat.elapsed() > Duration::from_secs(1) {
                    beat = Instant::now();
                    let (prices, paper) = {
                        let mut w = take(&world);
                        crate::win::stay_awake(w.needed());
                        (w.again.take_if(|a| a.due()), w.orders.again.take_if(|a| a.due()))
                    };
                    if let Some(a) = prices {
                        begin(world.clone(), a.what.0, a.what.1, wake.clone());
                    }
                    if let Some(a) = paper {
                        crate::broker::begin(world.clone(), a.what, wake.clone());
                    }
                }
                let w = take(&world);
                let warming = !w.src.live() && !w.eng.ready() && !w.over;
                drop(w);
                std::thread::sleep(Duration::from_millis(if warming { 1 } else { 16 }));
            }
        })
        .unwrap();
}

/// Connect to TWS or IB Gateway on this computer and stream one US stock, because the user asked for it.
pub fn connect(world: Arc<Mutex<World>>, port: u16, symbol: String, wake: impl Fn() + Send + 'static) {
    take(&world).tries = 0;
    begin(world, port, symbol, wake);
}

fn begin(world: Arc<Mutex<World>>, port: u16, symbol: String, wake: impl Fn() + Send + 'static) {
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut w = take(&world);
        w.unplug();
        w.ib_stop = Some(stop.clone());
        w.link = Link::Busy(format!("Looking for IBKR on port {port}"));
    }
    std::thread::Builder::new()
        .name("ibkr".into())
        .spawn(move || {
            let say = |l: Link| {
                if !stop.load(Relaxed) {
                    take(&world).link = l;
                    wake();
                }
            };
            let r = catch_unwind(AssertUnwindSafe(|| stream(&world, port, &symbol, &stop, &say, &wake)));
            if let Err(e) = r.unwrap_or_else(|_| Err(MISTAKE.into())) {
                let mut w = take(&world);
                if !stop.load(Relaxed) {
                    w.broken(&symbol, e);
                }
            }
            wake();
        })
        .unwrap();
}

/// IBKR allows one new tick request for the same stock every 15 seconds. When each was last asked for, on any connection
/// to the same port.
const TURN: Duration = Duration::from_millis(15_100);
static ASKED: Mutex<BTreeMap<(u16, String), Instant>> = Mutex::new(BTreeMap::new());

fn asked(port: u16, symbol: &str) {
    ASKED.lock().unwrap().insert((port, symbol.into()), Instant::now());
}

const LOST: &str = "The connection to IBKR was lost. Check that TWS or IB Gateway is still running";

/// Connect as client number `id`. The connection this one replaces may still be closing and hold the same number, so a
/// refusal is not final at once. No answer at all is.
pub fn dial(addr: &str, id: i32) -> Result<Client, String> {
    let mut tries = 0;
    loop {
        let t = Instant::now();
        match Client::connect(addr, id) {
            Ok(c) => return Ok(c),
            Err(_) if t.elapsed().as_secs() > 5 => return Err("TWS or IB Gateway is there but doesn't answer. Look whether it asks about the connection, or restart it if it hangs. Then connect again".into()),
            Err(_) if tries < 6 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(500));
            }
            Err(e) => return Err(format!("IBKR refused the connection: {e}")),
        }
    }
}

fn stream(world: &Mutex<World>, port: u16, symbol: &str, stop: &AtomicBool, say: &dyn Fn(Link), wake: &dyn Fn()) -> Result<(), String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|_| format!("Nothing is listening on port {port}. Start TWS or IB Gateway, sign in to a paper account and turn on API connections"))?;
    let client = dial(&addr.to_string(), 61)?;
    let accounts = client.handshake_managed_accounts().to_vec();
    if accounts.is_empty() || !accounts.iter().all(|a| a.starts_with("DU") || a.starts_with("DF")) {
        return Err("This is not a paper account. Northbook only connects to paper accounts".into());
    }
    let stand_in = accounts.iter().any(|a| a == "DUSTANDIN");
    say(Link::Busy(format!("Looking up {symbol}")));
    let ask = Contract::stock(symbol).on_exchange("SMART").in_currency("USD").build();
    let found = client.contract_details(&ask).subscribe().and_then(|s| s.collect_to_end_within(Duration::from_secs(20))).map_err(|e| format!("IBKR could not look up {symbol}: {e}"))?;
    let d = found.into_iter().next().ok_or_else(|| format!("IBKR has no US-dollar stock called {symbol}"))?;
    // Without them the market counts as open, and an order meets its own check of them.
    let hours = d.liquid_sessions().unwrap_or_default();
    let shut = || !hours.is_empty() && !session(&hours, new_york(now())).0;
    let next = || session(&hours, new_york(now())).1.map_or(String::new(), |d| format!(" on {}", fmt::date(&d.to_string())));
    let c = d.contract;
    let home = c.primary_exchange.to_string();
    if !VENUES.iter().any(|v| !v.2 && v.1 == home) {
        return Err(format!("{symbol} is listed on {home}. Northbook follows US listings only"));
    }
    let bad = |e: ibapi::Error| {
        if client.is_connected() {
            format!("IBKR would not send {symbol} prices: {e}. Tick data usually needs a US market data subscription")
        } else {
            LOST.into()
        }
    };
    let left = || TURN.saturating_sub(ASKED.lock().unwrap().get(&(port, symbol.to_string())).map_or(TURN, |t| t.elapsed()));
    while !left().is_zero() {
        if stop.load(Relaxed) {
            return Ok(());
        }
        say(Link::Busy(format!("IBKR allows a new stream of {symbol} prices every 15 seconds. {} s to go", left().as_secs() + 1)));
        std::thread::sleep(Duration::from_millis(250));
    }
    asked(port, symbol);
    let mut quotes = client.tick_by_tick(&c).bid_ask(IgnoreSize::No).map_err(bad)?;
    let (t0, pace) = (Instant::now(), take(world).pace);
    let clock = || t0.elapsed().as_secs_f64() * pace;
    // Whether there were prices before, and whether a quote has come since they were last asked for.
    let (mut up, mut proven) = (false, false);
    let mut trades: Option<Subscription<TickLast>> = None;
    let (mut heard, mut losses, vain) = (Instant::now(), 0, Cell::new(0));
    // IBKR refuses a request that comes too early, as one can when TWS was slow with the last. It is made again.
    let refused = |e: ibapi::Error, up: bool| {
        vain.set(vain.get() + 1);
        if up && vain.get() < 3 && client.is_connected() { Ok(()) } else { Err(bad(e)) }
    };
    let lot = |v: f64| v / 100.0;
    while !stop.load(Relaxed) {
        let link = client.link_state();
        if left().is_zero() && !matches!(link.tws, TwsLink::Lost { .. }) {
            // After some outages IBKR no longer serves what was asked for before them, and says so.
            if quotes.is_terminated() || link.data_losses > losses {
                asked(port, symbol);
                quotes = client.tick_by_tick(&c).bid_ask(IgnoreSize::No).map_err(bad)?;
                (trades, proven, losses) = (None, false, link.data_losses);
                take(world).eng.say("IBKR", format!("{symbol} quotes ended. Asked for them again"));
            } else if proven && trades.as_ref().is_none_or(|t| t.is_terminated()) {
                asked(port, symbol);
                // The all_last stream adds derivatives, combinations and average prices, which are not trades at this price.
                trades = Some(client.tick_by_tick(&c).last().map_err(bad)?);
            }
        }
        let mut got = false;
        let next_trade = |w: &mut World, up: bool| -> Result<bool, String> {
            let Some(item) = trades.as_ref().and_then(|s| s.try_next()) else { return Ok(false) };
            let item = match item {
                Ok(i) => i,
                Err(e) => return refused(e, up).map(|_| false),
            };
            if let SubscriptionItem::Data(t) = item {
                vain.set(0);
                if t.size > 0.0 && t.price > 0.0 {
                    w.trade(clock(), 100.0 * t.price, lot(t.size));
                }
            }
            Ok(true)
        };
        {
            let mut w = take(world);
            if stop.load(Relaxed) {
                break;
            }
            // A trade and the quote it leaves arrive on two channels. Any trade sent before a quote
            // is already waiting when that quote is, so trades go first.
            while let Some(item) = quotes.try_next() {
                while next_trade(&mut w, up)? {}
                let item = match item {
                    Ok(i) => i,
                    Err(e) => {
                        refused(e, up)?;
                        break;
                    }
                };
                if let SubscriptionItem::Data(q) = item {
                    if q.price_bid <= 0.0 || q.price_ask <= 0.0 {
                        continue;
                    }
                    let b = Book { pb: 100.0 * q.price_bid, qb: lot(q.size_bid), pa: 100.0 * q.price_ask, qa: lot(q.size_ask) };
                    if !proven {
                        // The next request counts from when this one reached IBKR.
                        asked(port, symbol);
                        proven = true;
                        vain.set(0);
                    }
                    if !up {
                        w.shut = shut();
                        w.go_live(Source::Ib { symbol: symbol.into(), stand_in }, b.mid());
                        w.clock0 = time_of_day() - (clock() - w.origin);
                        (w.good, w.tries) = (Some((port, symbol.into())), 0);
                        w.eng.say("IBKR", format!("Receiving {symbol} quotes{}", if stand_in { " from the stand-in gateway" } else { "" }));
                        up = true;
                    }
                    w.quote(clock(), b);
                    got = true;
                }
            }
            if up {
                while next_trade(&mut w, up)? {
                    got = true;
                }
                let secs = w.eng.now;
                w.shut = shut();
                w.pass(clock());
                got |= w.eng.now != secs;
            }
        }
        if got {
            heard = Instant::now();
            wake();
        } else if !client.is_connected() {
            return Err(LOST.into());
        } else if !up && heard.elapsed() > Duration::from_secs(20) {
            if !shut() {
                return Err(format!("Connected, but no {symbol} quotes arrived. Check that the account has US market data"));
            }
            // Its prices come by themselves when it opens.
            say(Link::Busy(format!("The US market is closed. {symbol} prices come when it opens{}", next())));
            heard = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    client.disconnect();
    Ok(())
}
