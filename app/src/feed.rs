//! Where prices come from: the built-in simulator, or ticks from IBKR on this computer.
//! The IBKR side only reads. It never sends an order.

use crate::engine::{Engine, Maker, Rule, fee_sell};
use crate::fmt;
use crate::rules::VENUES;
use crate::sim::{Book, Event, Shock, Sim};
use ibapi::client::blocking::Client;
use ibapi::contracts::Contract;
use ibapi::market_data::IgnoreSize;
use ibapi::subscriptions::SubscriptionItem;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Simulated session length: 9:30 to 16:00.
const DAY: f64 = 23400.0;
/// The models need half an hour of prices before the first fit.
pub const WARM: usize = 1860;

#[derive(Clone, PartialEq, Debug)]
pub enum Source {
    Sim,
    Ib { symbol: String, stand_in: bool },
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
}

#[derive(Clone, Copy, Debug)]
pub struct LastOrder {
    pub lots: f64,
    pub px: f64,
    /// Dollars lost against the mid just before the order, fees included.
    pub cost: f64,
}

impl World {
    pub fn new(seed: u32, maker: Maker, rules: Vec<Rule>) -> Self {
        World {
            eng: Engine::new(maker, rules, 10000.0),
            src: Source::Sim,
            link: Link::Off,
            play: true,
            speed: 10.0,
            clock0: 34200.0,
            seed,
            over: false,
            sim: Sim::new(DAY, seed, 1.0, Shock::NONE),
            old: None,
            target: 0.0,
            own: None,
            last_order: None,
            ib_stop: None,
            wish: None,
            pace: 1.0,
        }
    }

    pub fn warm(&self) -> f32 {
        if self.eng.ready() { 1.0 } else { (self.eng.now as f32 / (WARM + 60) as f32).min(0.99) }
    }

    /// Start a new simulated day with the user's settings kept.
    pub fn new_day(&mut self, seed: u32) {
        self.disconnect();
        let (maker, rules, speed) = (self.eng.maker, self.eng.rules.clone(), self.speed);
        *self = World::new(seed, Maker { on: true, ..maker }, rules);
        self.speed = speed;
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
        e.say("You", format!("{} {} shares at {}", if lots > 0.0 { "Bought" } else { "Sold" }, fmt::num(100.0 * lots.abs(), 0), fmt::usd(px / 100.0, 3)));
    }

    fn step(&mut self) -> bool {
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
        true
    }

    /// Move the simulated market on by `dt` real seconds, stopping early after `budget`.
    /// Returns true if anything changed.
    pub fn tick(&mut self, dt: f64, budget: Duration) -> bool {
        if self.src != Source::Sim || self.over {
            return false;
        }
        let t0 = Instant::now();
        let warming = !self.eng.ready();
        if warming {
            self.target = f64::INFINITY;
        } else if self.target.is_infinite() {
            self.target = self.sim.t;
        }
        if self.play {
            self.target += dt * self.speed;
        } else if !warming && self.own.is_none() {
            return false;
        }
        let mut any = false;
        while self.sim.t < self.target || self.own.is_some() {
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
        if !warming && self.target - self.sim.t > self.speed * 0.25 {
            self.target = self.sim.t;
        }
        any
    }

    /// Run the warm-up at once. Used by tests and when a new day starts.
    pub fn warm_up(&mut self) {
        while !self.eng.ready() && self.tick(0.0, Duration::from_secs(5)) {}
    }

    pub fn run_for(&mut self, secs: f64) {
        self.play = true;
        self.target = self.target.min(self.sim.t);
        let end = self.sim.t + secs;
        while self.sim.t < end && self.play {
            if !self.step() {
                break;
            }
            if std::mem::take(&mut self.eng.pause) {
                self.play = false;
            }
        }
        self.target = self.sim.t;
    }

    pub fn disconnect(&mut self) {
        if let Some(s) = self.ib_stop.take() {
            s.store(true, Relaxed);
        }
        self.link = Link::Off;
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

/// Drives the simulator in the background and asks for a repaint when something changed.
pub fn spawn(world: Arc<Mutex<World>>, wake: impl Fn() + Send + 'static) {
    std::thread::Builder::new()
        .name("market".into())
        .spawn(move || {
            let mut last = Instant::now();
            loop {
                let dt = last.elapsed().as_secs_f64().min(0.1);
                last = Instant::now();
                let warming = {
                    let mut w = take(&world);
                    if w.tick(dt, Duration::from_millis(9)) {
                        wake();
                    }
                    w.src == Source::Sim && !w.eng.ready() && !w.over
                };
                std::thread::sleep(Duration::from_millis(if warming { 1 } else { 16 }));
            }
        })
        .unwrap();
}

/// Connect to TWS or IB Gateway on this computer and stream one US stock into a fresh engine.
pub fn connect(world: Arc<Mutex<World>>, port: u16, symbol: String, wake: impl Fn() + Send + 'static) {
    let stop = Arc::new(AtomicBool::new(false));
    {
        let mut w = take(&world);
        w.disconnect();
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
            if let Err(e) = stream(&world, port, &symbol, &stop, &say, &wake) {
                say(Link::Failed(e));
            }
        })
        .unwrap();
}

const LOST: &str = "The connection to IBKR was lost. Check that TWS or IB Gateway is still running";

fn stream(world: &Mutex<World>, port: u16, symbol: &str, stop: &AtomicBool, say: &dyn Fn(Link), wake: &dyn Fn()) -> Result<(), String> {
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, Duration::from_secs(3))
        .map_err(|_| format!("Nothing is listening on port {port}. Start TWS or IB Gateway, sign in to a paper account and turn on API connections"))?;
    let client = Client::connect(&addr.to_string(), 61).map_err(|e| format!("IBKR refused the connection: {e}"))?;
    let accounts = client.handshake_managed_accounts().to_vec();
    if accounts.is_empty() || !accounts.iter().all(|a| a.starts_with("DU") || a.starts_with("DF")) {
        return Err("This is not a paper account. Northbook only connects to paper accounts".into());
    }
    let stand_in = accounts.iter().any(|a| a == "DUSTANDIN");
    say(Link::Busy(format!("Looking up {symbol}")));
    let ask = Contract::stock(symbol).on_exchange("SMART").in_currency("USD").build();
    let found = client.contract_details(&ask).fetch().map_err(|e| format!("IBKR could not look up {symbol}: {e}"))?;
    let c = found.into_iter().next().ok_or_else(|| format!("IBKR has no US-dollar stock called {symbol}"))?.contract;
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
    let quotes = client.tick_by_tick(&c).bid_ask(IgnoreSize::No).map_err(bad)?;
    let (t0, pace) = (Instant::now(), take(world).pace);
    let clock = || t0.elapsed().as_secs_f64() * pace;
    let (mut trades, mut begun, mut heard) = (None, false, Instant::now());
    let lot = |v: f64| v / 100.0;
    while !stop.load(Relaxed) {
        // IBKR allows one new tick request for the same stock every 15 seconds.
        if trades.is_none() && begun && t0.elapsed() > Duration::from_millis(15100) {
            trades = Some(client.tick_by_tick(&c).all_last().map_err(bad)?);
        }
        let mut got = false;
        let next_trade = |w: &mut World| -> Result<bool, String> {
            let Some(item) = trades.as_ref().and_then(|s| s.try_next()) else { return Ok(false) };
            if let SubscriptionItem::Data(t) = item.map_err(bad)? {
                if t.size > 0.0 && t.price > 0.0 {
                    w.eng.trade(clock(), 100.0 * t.price, lot(t.size));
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
                let item = item.map_err(bad)?;
                if begun {
                    while next_trade(&mut w)? {}
                }
                if let SubscriptionItem::Data(q) = item {
                    if q.price_bid <= 0.0 || q.price_ask <= 0.0 {
                        continue;
                    }
                    let b = Book { pb: 100.0 * q.price_bid, qb: lot(q.size_bid), pa: 100.0 * q.price_ask, qa: lot(q.size_ask) };
                    if !begun {
                        let (maker, rules) = (w.eng.maker, w.eng.rules.clone());
                        w.eng = Engine::new(maker, rules, b.mid());
                        debug_assert!(w.eng.fees_on_sale() == fee_sell(b.mid()));
                        w.src = Source::Ib { symbol: symbol.into(), stand_in };
                        w.link = Link::Live;
                        w.clock0 = time_of_day() - clock();
                        w.last_order = None;
                        w.own = None;
                        w.over = false;
                        w.eng.say("IBKR", format!("Receiving {symbol} quotes{}", if stand_in { " from the stand-in gateway" } else { "" }));
                        begun = true;
                    }
                    w.eng.quote(clock(), b);
                    got = true;
                }
            }
            if begun {
                while next_trade(&mut w)? {
                    got = true;
                }
                let now = w.eng.now;
                w.eng.advance(clock());
                got |= w.eng.now != now;
                w.eng.pause = false;
            }
        }
        if got {
            heard = Instant::now();
            wake();
        } else if !client.is_connected() {
            return Err(LOST.into());
        } else if !begun && heard.elapsed() > Duration::from_secs(20) {
            return Err(format!("Connected, but no {symbol} quotes arrived. Check the market is open and the account has US market data"));
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    client.disconnect();
    Ok(())
}
