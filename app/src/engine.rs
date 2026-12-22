//! The ten models running online from one stream of quotes and trades. Port of terminal/engine.py.
//!
//! Two shadow market makers run side by side on the same market: one with the user's settings, one
//! with the defaults, so every change has something to be judged against. Neither sends orders. A rule
//! that asks for a trade only says so here; `World::react` decides what becomes of it.

use crate::math::*;
use crate::models::*;
use crate::mt::Mt;
use crate::options;
use crate::rules::Fees;
use crate::sim::Book;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

pub const FEE_ADD: f64 = 100.0 * (0.0035 * 1.000735 + 0.0002 + 0.000003);
pub const FEE_TAKE: f64 = FEE_ADD + 100.0 * 0.0030;
const LATENCY: f64 = 0.15;
const H: usize = 30;
const MARK: usize = 10;
pub const PARENT: f64 = 1200.0;
const KEEP: usize = 7200;
/// How many orders the trade-burst model can look back on.
const TRADES: usize = 20000;
/// A trade further outside the quote than this share of the price, and than five spreads, was agreed elsewhere or earlier
/// and is only reported now. On recorded days none of IEX's own 613,000 trades strayed so far, and 20 of Nasdaq's 3.4
/// million. Of those reported nationwide one in 5,000 did, by up to 9.7%, and would pull the price level and the forecast.
const FAR: f64 = 0.001;
pub const REGIMES: [&str; 3] = ["calm", "active", "stress"];

/// Regulatory fees on a sale, ticks a share, at a given price in ticks.
pub fn fee_sell(px: f64) -> f64 {
    100.0 * (0.0000206 * px / 100.0 + 0.000195)
}

#[derive(Clone, Debug)]
pub struct Fill {
    pub t: f64,
    pub side: f64,
    pub px: f64,
    pub lots: f64,
    pub fee: f64,
}

/// Two resting orders with queue positions, driven by quotes and trades.
#[derive(Clone, Debug)]
pub struct Shadow {
    px: [Option<f64>; 2],
    ahead: [f64; 2],
    left: [f64; 2],
    want: [Option<f64>; 2],
    due: f64,
    hit: Option<usize>,
    lots: f64,
    fee_sell: f64,
    pub q: f64,
    pub cash: f64,
    pub fees: f64,
    pub fills: Vec<Fill>,
}

/// A price in cents, without the noise that turning dollars into cents leaves: 100 × 270.03 is a hair under 27,003, and
/// prices are compared exactly here.
fn cents(v: f64) -> f64 {
    (100.0 * v).round() / 100.0
}

/// The likeliest of the three states of the market, and the calmest of equals.
pub fn likeliest(p: &V3) -> usize {
    let top = p.iter().copied().fold(0.0, f64::max);
    p.iter().position(|v| *v >= top - 1e-9).unwrap_or(0)
}

/// The longest an order waits for a better moment, in seconds.
pub const WAIT: usize = 60;

/// Whether the price is about to move against an order, by the balance of the book: 70% of the shares at the best prices are
/// on the order's own side. northbook/real/desk.py tested exactly this, and its forecasts did no better.
pub fn leans(book: f64, buy: bool) -> bool {
    0.4 <= if buy { book } else { -book }
}

/// A buy and a sell made up at the start of a minute, which wait like the user's orders.
#[derive(Clone, Debug)]
struct Pair {
    since: usize,
    /// Each one's price a second later, whether it goes in the next second, and what waiting saved it in cents a share.
    now: [f64; 2],
    go: [bool; 2],
    saved: [Option<f64>; 2],
}

/// What waiting for a better moment would have done today, tried on a pair of orders every minute.
#[derive(Clone, Default, Debug)]
pub struct Trial {
    open: Vec<Pair>,
    pub n: usize,
    sum: f64,
    squares: f64,
}

impl Trial {
    fn second(&mut self, t: usize, b: &Book, book: f64, open: bool) {
        let px = [b.pa, b.pb];
        for p in &mut self.open {
            if t == p.since + 1 {
                p.now = px;
            }
            for i in 0..2 {
                if p.go[i] && p.saved[i].is_none() {
                    p.saved[i] = Some([p.now[0] - px[0], px[1] - p.now[1]][i]);
                }
                p.go[i] |= leans(book, i == 0) || t >= p.since + WAIT;
            }
        }
        // The two orders share the minute's price moves, so they count as one.
        for v in self.open.extract_if(.., |p| p.saved.iter().all(|v| v.is_some())).map(|p| 0.5 * p.saved.iter().flatten().sum::<f64>()) {
            (self.n, self.sum, self.squares) = (self.n + 1, self.sum + v, self.squares + v * v);
        }
        if open && t % 60 == 0 {
            self.open.push(Pair { since: t, now: px, go: [leans(book, true), leans(book, false)], saved: [None; 2] });
        }
    }

    /// Cents a share saved on average, and how far luck alone could have moved that. None for the first half hour.
    pub fn saved(&self) -> Option<(f64, f64)> {
        let n = self.n as f64;
        let mean = self.sum / n;
        (self.n >= 30).then(|| (mean, 2.0 * ((self.squares / n - mean * mean).max(0.0) / (n - 1.0)).sqrt()))
    }
}

/// A trade reported so far from the quotes that it says nothing about the market now.
pub fn far(b: &Book, px: f64) -> bool {
    (px - b.pa).max(b.pb - px) > (FAR * b.mid()).max(5.0 * (b.pa - b.pb))
}

fn side(b: &Book, d: usize) -> (f64, f64) {
    if d == 0 { (b.pb, b.qb) } else { (b.pa, b.qa) }
}

impl Shadow {
    pub fn new(fee_sell: f64) -> Self {
        Shadow { px: [None; 2], ahead: [0.0; 2], left: [0.0; 2], want: [None; 2], due: f64::INFINITY, hit: None, lots: 3.0, fee_sell, q: 0.0, cash: 0.0, fees: 0.0, fills: vec![] }
    }

    pub fn ask_for(&mut self, t: f64, bid: Option<f64>, ask: Option<f64>, lots: f64) {
        self.want = [bid, ask];
        self.lots = lots;
        self.due = t + LATENCY;
    }

    fn place(&mut self, b: &Book) {
        for d in 0..2 {
            if self.want[d] != self.px[d] {
                self.px[d] = self.want[d];
                self.left[d] = if self.px[d].is_some() { self.lots } else { 0.0 };
                if let Some(p) = self.px[d] {
                    let (best, size) = side(b, d);
                    let better = if d == 0 { p > best } else { p < best };
                    self.ahead[d] = if p == best { size } else if better { 0.0 } else { f64::INFINITY };
                }
            }
        }
        self.due = f64::INFINITY;
    }

    fn fill(&mut self, t: f64, d: usize, n: f64) {
        let Some(px) = self.px[d] else { return };
        if n <= 0.0 {
            return;
        }
        let s = if d == 0 { 1.0 } else { -1.0 };
        let fee = FEE_ADD + if d == 1 { self.fee_sell } else { 0.0 };
        self.q += s * n;
        self.cash -= s * n * px;
        self.fees += n * fee;
        self.left[d] -= n;
        let mut lots = n;
        if self.fills.last().is_some_and(|f| f.t == t && f.side == s) {
            lots += self.fills.pop().unwrap().lots;
        }
        self.fills.push(Fill { t, side: s, px, lots, fee });
        if self.left[d] <= 0.0 {
            self.px[d] = None;
        }
    }

    /// A market order of `size` hit side `d` of `b`, the quotes before it.
    pub fn trade(&mut self, t: f64, b: &Book, d: usize, size: f64) {
        if t >= self.due {
            self.place(b);
        }
        self.hit = Some(d);
        let Some(p) = self.px[d] else { return };
        let best = side(b, d).0;
        if p == best {
            let n = self.left[d].min((size - self.ahead[d]).max(0.0));
            self.ahead[d] = (self.ahead[d] - size).max(0.0);
            self.fill(t, d, n);
        } else if (p > best) == (d == 0) {
            self.fill(t, d, self.left[d].min(size));
        }
    }

    pub fn quote(&mut self, t: f64, old: &Book, new: &Book) {
        if t >= self.due {
            self.place(old);
        }
        for d in 0..2 {
            let Some(p) = self.px[d] else { continue };
            let ((b0, q0), (b1, q1)) = (side(old, d), side(new, d));
            if self.hit == Some(d) {
                if if d == 0 { b1 < p && p <= b0 } else { b1 > p && p >= b0 } {
                    self.fill(t, d, self.left[d]);
                    continue;
                }
            } else if self.hit.is_none() && p == b0 && q0 > 0.0 {
                let gone = if b1 != b0 { if (b1 < b0) == (d == 0) { q0 } else { 0.0 } } else { (q0 - q1).max(0.0) };
                self.ahead[d] *= 1.0 - gone / q0;
            }
            if self.ahead[d] == f64::INFINITY && p == b1 {
                self.ahead[d] = q1;
            }
        }
        self.hit = None;
    }

    pub fn flatten(&mut self, b: &Book) {
        let n = self.q.abs();
        if n > 0.0 {
            self.cash += self.q * if self.q > 0.0 { b.pb } else { b.pa };
            self.fees += n * (FEE_TAKE + if self.q > 0.0 { self.fee_sell } else { 0.0 });
            self.q = 0.0;
        }
    }

    pub fn net(&self, mid: f64) -> f64 {
        self.cash + self.q * mid - self.fees
    }
}

/// What the user can change about their market maker.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Maker {
    pub on: bool,
    pub gamma: f64,
    pub lots: f64,
    pub budget: f64,
    pub forecast: bool,
    pub gate: bool,
}

impl Default for Maker {
    fn default() -> Self {
        Maker { on: true, gamma: 0.01, lots: 3.0, budget: 400.0, forecast: true, gate: true }
    }
}

/// What a market maker goes by when it sets its quotes.
#[derive(Clone, Copy, Debug)]
pub struct View {
    pub b: Book,
    /// Expected move of the mid over the next 30 seconds.
    pub alpha: f64,
    /// Variance of the mid a second.
    pub var: f64,
    /// How fast fills thin out with distance from the mid.
    pub k: f64,
    /// Worst-case loss of 100 shares over half an hour.
    pub es: f64,
    /// Chance that the market is not in stress.
    pub calm: f64,
}

impl Maker {
    /// The most it may hold, in hundreds of shares.
    fn limit(&self, es: f64) -> f64 {
        (self.budget / es).clamp(0.0, 15.0 * (self.budget / 400.0).max(1.0))
    }

    /// The same in whole orders. It always takes one, however small the budget.
    pub fn most(&self, es: f64) -> f64 {
        self.lots.max((self.limit(es) / self.lots).floor() * self.lots)
    }

    /// Avellaneda-Stoikov quotes around the mid, leaning with the forecast and away from the `q` it holds.
    pub fn quotes(&self, q: f64, v: &View) -> Quotes {
        let gate = if self.gate { v.calm } else { 1.0 };
        let lean = if self.forecast { gate * v.alpha } else { 0.0 };
        let cap = self.most(v.es);
        let r = v.b.mid() + lean - q / self.lots * self.gamma * v.var * 600.0;
        let half = if self.gamma > 0.0 { (self.gamma / v.k).ln_1p() / self.gamma } else { 1.0 / v.k } + 0.5 * self.gamma * v.var * 60.0;
        let bid = (r - half + 0.5).floor().min(v.b.pa - 1.0);
        let ask = (r + half - 0.5).ceil().max(v.b.pb + 1.0);
        let quiet = gate < 0.5;
        Quotes {
            r,
            bid: (self.on && !(q >= cap || quiet && q >= 0.0)).then_some(bid),
            ask: (self.on && !(q <= -cap || quiet && q <= 0.0)).then_some(ask),
            half,
            gate,
            alpha: v.alpha,
        }
    }
}

/// The practice account: the user's own market orders.
#[derive(Clone, Debug, Default)]
pub struct Account {
    pub q: f64,
    pub cash: f64,
    pub fees: f64,
    pub fills: Vec<(f64, f64, f64)>,
    pub opts: Vec<Lot>,
    /// What the options are worth now, in dollars.
    pub opt: f64,
}

/// Practice options, priced by the model since no market quotes them here.
#[derive(Clone, Copy, Debug)]
pub struct Lot {
    pub call: bool,
    pub strike: f64,
    /// Days to expiry when bought, and when that was.
    pub days: f64,
    pub t: f64,
    pub n: f64,
}

impl Lot {
    /// Model value in dollars a share. `mid` is in cents and `vol` is yearly.
    pub fn worth(&self, t: f64, mid: f64, vol: f64) -> options::Greeks {
        options::price(mid / 100.0, self.strike, (self.days - (t - self.t) / 86400.0) / 365.0, vol, self.call)
    }
    /// More than 1% in the money, halfway between the choices the app offers.
    pub fn inside(&self, mid: f64) -> bool {
        let s = mid / 100.0;
        (if self.call { s - self.strike } else { self.strike - s }) > 0.01 * s
    }
}

impl Account {
    pub fn fill(&mut self, t: f64, lots: f64, px: f64) {
        self.q += lots;
        self.cash -= lots * px;
        self.fees += Fees::TIERED.order(lots.abs() * 100.0, px / 100.0, lots < 0.0, true);
        self.fills.push((t, lots, px));
    }
    pub fn mark(&mut self, t: f64, mid: f64, vol: f64) {
        self.opt = self.opts.iter().map(|o| 100.0 * o.n * o.worth(t, mid, vol).price).sum();
    }
    pub fn net(&self, mid: f64) -> f64 {
        self.cash + self.q * mid + self.opt - self.fees
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Metric {
    Stress,
    Shortfall,
    Position,
    MakerPnl,
    YourPnl,
    Forecast,
    Spread,
    Price,
}

/// What an alert waits for when its value comes from the models, and when it was set for another stock.
pub const MODELS: &str = "the models";
pub const ELSEWHERE: &str = "its own prices";

impl Metric {
    pub const ALL: [Metric; 8] = [Metric::Stress, Metric::Shortfall, Metric::Position, Metric::MakerPnl, Metric::YourPnl, Metric::Forecast, Metric::Spread, Metric::Price];
    pub fn name(self) -> &'static str {
        match self {
            Metric::Stress => "Chance of stress",
            Metric::Shortfall => "Loss in a bad half hour",
            Metric::Position => "Maker's position",
            Metric::MakerPnl => "Maker's profit after fees",
            Metric::YourPnl => "Your profit after fees",
            Metric::Forecast => "Forecast size",
            Metric::Spread => "Spread",
            Metric::Price => "Price",
        }
    }
    /// Unit shown after a value, and the step for editing it.
    pub fn unit(self) -> (&'static str, &'static str, f64) {
        match self {
            Metric::Stress => ("", "%", 1.0),
            Metric::Shortfall | Metric::MakerPnl | Metric::YourPnl => ("$", "", 5.0),
            Metric::Position => ("", " shares", 100.0),
            Metric::Spread => ("", "¢", 0.1),
            Metric::Forecast => ("", "¢", 0.01),
            Metric::Price => ("$", "", 0.01),
        }
    }
    /// A value with its unit: "$590.00", "−$12", "0.31¢". `more` adds decimals.
    pub fn text(self, v: f64, more: usize) -> String {
        let (a, b, step) = self.unit();
        let s = crate::fmt::num(v, more + if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else { 2 });
        match s.strip_prefix('−') {
            Some(r) => format!("−{a}{r}{b}"),
            None => format!("{a}{s}{b}"),
        }
    }
    /// A value and the limit it has passed, with as many decimals as it takes to tell them apart.
    fn against(self, v: f64, level: f64) -> [String; 2] {
        (0..4).map(|n| [self.text(v, n), self.text(level, n)]).find(|s| s[0] != s[1]).unwrap_or_else(|| [self.text(v, 4), self.text(level, 4)])
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Act {
    Tell,
    StopQuoting,
    Pause,
    Buy,
    Sell,
    /// Buy if the forecast is up, sell if it is down.
    Follow,
    Close,
}

impl Act {
    pub const ALL: [Act; 7] = [Act::Tell, Act::StopQuoting, Act::Pause, Act::Buy, Act::Sell, Act::Follow, Act::Close];
    /// A signal to trade, handled by the route on the Orders page.
    pub fn trades(self) -> bool {
        matches!(self, Act::Buy | Act::Sell | Act::Follow | Act::Close)
    }
    pub fn name(self) -> &'static str {
        match self {
            Act::Tell => "tell me",
            Act::StopQuoting => "stop the maker",
            Act::Pause => "pause the market",
            Act::Buy => "buy",
            Act::Sell => "sell",
            Act::Follow => "trade the forecast",
            Act::Close => "close my position",
        }
    }
}

/// The stock an alert was set for, or `ANY` when it fits whatever prices are on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub struct Ticker([u8; 12]);

impl Ticker {
    pub const ANY: Ticker = Ticker([0; 12]);
    pub fn new(s: &str) -> Ticker {
        let mut t = [0; 12];
        t.iter_mut().zip(s.bytes().filter(u8::is_ascii_graphic)).for_each(|(t, b)| *t = b);
        Ticker(t)
    }
    pub fn name(&self) -> &str {
        std::str::from_utf8(&self.0).unwrap_or_default().trim_end_matches('\0')
    }
}

impl From<String> for Ticker {
    fn from(s: String) -> Ticker {
        Ticker::new(&s)
    }
}

impl From<Ticker> for String {
    fn from(t: Ticker) -> String {
        t.name().into()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Rule {
    pub on: bool,
    pub metric: Metric,
    pub above: bool,
    pub level: f64,
    pub act: Act,
    /// Hundreds of shares, or option contracts, for a rule that trades.
    pub lots: f64,
    /// A rule that trades, or watches the price, means the stock it was set for and waits while other prices are on.
    pub home: Ticker,
}

impl Default for Rule {
    fn default() -> Self {
        Rule { on: false, metric: Metric::Price, above: true, level: 0.0, act: Act::Tell, lots: 1.0, home: Ticker::ANY }
    }
}

/// A rule that wants a trade.
#[derive(Clone, Debug)]
pub struct Fired {
    pub act: Act,
    pub lots: f64,
    pub why: String,
}

#[derive(Clone, Debug)]
pub struct Note {
    pub t: f64,
    pub who: &'static str,
    pub text: String,
    /// Set when an alert has fired.
    pub alert: Option<Alarm>,
}

/// An alert that has fired: its serial number, and what it did.
#[derive(Clone, Copy, Debug)]
pub struct Alarm {
    pub id: u64,
    pub act: Act,
}

#[derive(Clone, Debug, Default)]
pub struct Series(VecDeque<f64>);

impl Series {
    pub fn push(&mut self, v: f64) {
        if self.0.len() == KEEP {
            self.0.pop_front();
        }
        self.0.push_back(v);
    }
    pub fn tail(&self, n: usize) -> Vec<f64> {
        self.0.iter().skip(self.0.len().saturating_sub(n)).copied().collect()
    }
    pub fn last(&self) -> f64 {
        self.0.back().copied().unwrap_or(f64::NAN)
    }
    /// `k` steps back from the end (0 is the last value).
    pub fn back(&self, k: usize) -> f64 {
        self.0.get(self.0.len().saturating_sub(k + 1)).copied().unwrap_or(f64::NAN)
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Clone, Debug, Default)]
pub struct History {
    pub mid: Series,
    pub px: Series,
    pub ofi: Series,
    pub flow: Series,
    pub level: Series,
    pub band: Series,
    pub lb: Series,
    pub ls: Series,
    pub alpha: Series,
    pub depth: Series,
    pub bid: Series,
    pub ask: Series,
    pub r: Series,
    pub q: Series,
    pub yours: Series,
    pub gross: Series,
    pub net: Series,
    pub base: Series,
    pub you: Series,
    pub stress: Series,
}

#[derive(Clone, Debug, Default)]
pub struct Tail {
    pub es: f64,
    pub var: f64,
    pub se: f64,
    pub hist: Vec<f64>,
    pub lo: f64,
    pub hi: f64,
    pub paths: Vec<Vec<f64>>,
    pub q: [Vec<f64>; 3],
}

#[derive(Clone, Debug)]
pub struct Sale {
    pub t0: f64,
    pub x: f64,
    pub plan: Schedule,
    pub done: usize,
    pub sold: f64,
    pub cash: f64,
    pub arrive: f64,
    /// What the plan expects the sale to cost, with half the spread and the fees.
    pub expect: f64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Quotes {
    pub r: f64,
    pub bid: Option<f64>,
    pub ask: Option<f64>,
    pub half: f64,
    pub gate: f64,
    pub alpha: f64,
}

#[derive(Clone, Default)]
struct Second {
    ofi: f64,
    buy: f64,
    sell: f64,
    px: f64,
}

/// How many alerts have fired. New prices start a new engine, and what the user has dismissed goes by this number.
static ALERTS: AtomicU64 = AtomicU64::new(0);

/// Where an alert stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arm {
    Ready,
    /// Its value went past the limit while it could do nothing, and the user knows. It fires once it can, if the value is
    /// past it then. Back inside from this second on, it is ready again.
    Owed(usize),
    /// It fired, or was past its limit from the start. Back inside from this second on, it is ready again.
    Spent(usize),
}

pub struct Engine {
    pub book: Option<Book>,
    pub now: usize,
    sec: Second,
    pub h: History,
    f: VecDeque<[f64; 4]>,
    pub trades: VecDeque<(f64, usize)>,
    r: [f64; 2],
    rt: f64,
    fee_sell: f64,
    pub maker: Maker,
    pub mine: Shadow,
    pub base: Shadow,
    pub you: Account,
    pub level: Option<Level>,
    pub hawkes: Option<Hawkes>,
    pub hawkes_fit: (f64, usize),
    pub garch: Option<Garch>,
    pub hmm: Option<Hmm>,
    pub x: f64,
    pub p: f64,
    pub bars: Vec<f64>,
    pub sig: Vec<f64>,
    pub rv: Vec<f64>,
    pub reg: Vec<V3>,
    pub var: f64,
    pub state: V3,
    pub k: f64,
    /// Weights of the four signals: from the fit with all of them, and from the one with the balance of the book alone.
    pub w: [[f64; 4]; 2],
    /// Moves larger than this count as this much in the fits.
    clip: f64,
    /// Both forecasts of each of the last 30 seconds and the one in use, their squared misses so far, and the squared moves.
    said: VecDeque<[f64; 3]>,
    miss: [f64; 3],
    moves: f64,
    /// Seconds whose forecast has been held against what the price did.
    pub scored: usize,
    typical: f64,
    pub edge: Edge,
    pub raw: Edge,
    marked: usize,
    ew: f64,
    pub cap: f64,
    pub tail: Option<Tail>,
    pub sale: Option<Sale>,
    pub kyle: Slope,
    pub kyle_xy: [Vec<f64>; 2],
    pub ofi: Slope,
    pub ofi_next: Slope,
    pub ofi_xy: [Vec<f64>; 2],
    pub quotes: Quotes,
    /// What the makers went by in the last second.
    pub view: Option<View>,
    pub trial: Trial,
    pub rules: Vec<Rule>,
    /// Where each rule stands.
    arms: Vec<Arm>,
    /// Alerts that went past their limit just now and have to wait, and what there is to say about each.
    pub owed: Vec<(Rule, String)>,
    /// The paper account's profit today, when that is the one that counts, and none in it while IBKR has not sent it.
    pub account: Option<Option<f64>>,
    /// What closing a position has to wait for.
    pub barred: Option<&'static str>,
    /// Prices come as fast as the market makes them, so the models take half an hour to get ready.
    pub live: bool,
    /// The market is closed.
    pub shut: bool,
    /// The stock that the prices are for.
    pub home: Ticker,
    pub pause: bool,
    pub fired: Vec<Fired>,
    pub log: VecDeque<Note>,
    pub signed: usize,
    rng: Mt,
}

impl Engine {
    /// `price` in ticks sets the size of the regulatory fee on sales.
    pub fn new(maker: Maker, rules: Vec<Rule>, price: f64) -> Self {
        let fs = fee_sell(price);
        Engine {
            book: None, now: 0, sec: Second { px: f64::NAN, ..Default::default() }, h: History::default(), f: VecDeque::new(), trades: VecDeque::new(), r: [0.0; 2], rt: 0.0,
            fee_sell: fs, maker, mine: Shadow::new(fs), base: Shadow::new(fs), you: Account::default(), level: None, hawkes: None, hawkes_fit: (1.0, 0), garch: None, hmm: None,
            x: 0.0, p: 0.0, bars: vec![], sig: vec![], rv: vec![], reg: vec![], var: 0.0, state: [1.0, 0.0, 0.0], k: 1.5, w: [[0.0; 4]; 2], clip: 0.0, said: VecDeque::new(), miss: [0.0; 3], moves: 0.0, scored: 0, typical: 15.0,
            edge: Edge::sceptic(), raw: Edge::sceptic(), marked: 0, ew: 0.0, cap: 9.0, tail: None, sale: None, kyle: Slope::default(), kyle_xy: Default::default(),
            ofi: Slope::default(), ofi_next: Slope::default(), ofi_xy: Default::default(), quotes: Quotes::default(), view: None, trial: Trial::default(), arms: vec![Arm::Ready; rules.len()], owed: vec![], account: None, barred: None, rules, live: false, shut: false, home: Ticker::ANY,
            pause: false, fired: vec![], log: VecDeque::new(), signed: 0, rng: Mt::new(1),
        }
    }

    pub fn say(&mut self, who: &'static str, text: String) {
        self.note(who, text, None);
    }

    fn note(&mut self, who: &'static str, text: String, alert: Option<Alarm>) {
        if self.log.len() == 400 {
            self.log.pop_front();
        }
        self.log.push_back(Note { t: self.now as f64, who, text, alert });
    }

    /// Replace every alert. Each can fire as soon as its limit is passed.
    pub fn set_rules(&mut self, rules: Vec<Rule>) {
        self.arms = vec![Arm::Ready; rules.len()];
        self.rules = rules;
    }

    pub fn add_rule(&mut self, r: Rule) {
        self.rules.push(Rule { home: self.place(&r), ..r });
        self.arms.push(Arm::Ready);
    }

    /// The stock that a rule belongs to. It keeps the one it has.
    fn place(&self, r: &Rule) -> Ticker {
        match r.act.trades() || r.metric == Metric::Price {
            false => Ticker::ANY,
            true if r.home == Ticker::ANY => self.home,
            true => r.home,
        }
    }

    /// Whether a rule was set for another stock than the one whose prices are on.
    pub fn elsewhere(&self, r: &Rule) -> bool {
        ![Ticker::ANY, self.home].contains(&r.home) && self.home != Ticker::ANY
    }

    /// Move an alert to the stock whose prices are on. If it is past its limit there, that has to be crossed first.
    pub fn adopt(&mut self, i: usize) {
        self.rules[i].home = self.home;
        self.arms[i] = self.fresh(&self.rules[i]);
    }

    pub fn remove_rule(&mut self, i: usize) {
        self.rules.remove(i);
        self.arms.remove(i);
    }

    /// Edit one alert and leave the others as they are. One that trades is switched off by any change but its own
    /// tick, so it cannot act half finished, and once ticked it waits for its limit to be crossed. If its value is not
    /// known yet there is nothing to cross, so it fires as soon as that turns out to be past the limit.
    pub fn change_rule(&mut self, i: usize, r: Rule) {
        let old = self.rules[i];
        let ticked = !old.on && r == Rule { on: true, home: r.home, ..old };
        let r = Rule { home: self.place(&r), ..r };
        self.rules[i] = r;
        if r.act.trades() {
            self.rules[i].on = ticked;
            if ticked {
                self.arms[i] = self.fresh(&r);
            }
        } else if r.metric != old.metric || r.above != old.above {
            self.arms[i] = Arm::Ready;
        }
    }

    fn fresh(&self, r: &Rule) -> Arm {
        if self.known(r) && self.past(r) { Arm::Spent(self.now) } else { Arm::Ready }
    }

    /// Whose profit "your profit" is: the paper account's today, or the practice account's. An alert that is past its limit
    /// only because this changed has not been crossed. One that only tells may still say so when a profit comes in.
    pub fn whose(&mut self, account: Option<Option<f64>>) {
        let other = account.is_some() != self.account.is_some();
        self.account = account;
        for i in (0..self.rules.len()).filter(|_| other) {
            let r = self.rules[i];
            if r.metric == Metric::YourPnl {
                // Not known yet, it may turn out to be past the limit.
                self.arms[i] = if r.act.trades() && !self.known(&r) { Arm::Spent(self.now) } else { self.fresh(&r) };
            }
        }
    }

    /// Whether an alert has to see its value back inside the limit before it can fire.
    pub fn spent(&self, i: usize) -> bool {
        matches!(self.arms[i], Arm::Spent(_))
    }

    /// Alerts that would have closed a position, and wait until that can be done.
    pub fn owing(&self) -> Vec<Rule> {
        self.rules.iter().zip(&self.arms).filter(|(_, a)| matches!(a, Arm::Owed(_))).map(|(r, _)| *r).collect()
    }

    /// How the alerts stand, for an engine whose clock starts again. When the next prices are for another stock, only those
    /// that belong to one keep their place, and what they waited for is over.
    pub fn stand(&self, same: bool) -> Vec<(Rule, Arm)> {
        self.rules.iter().zip(&self.arms).filter(|(r, _)| same || r.home != Ticker::ANY).map(|(r, a)| (*r, match a {
            Arm::Spent(_) => Arm::Spent(60),
            Arm::Owed(_) if same => Arm::Owed(60),
            _ => Arm::Ready,
        })).collect()
    }

    /// Alerts go on from where they stood.
    pub fn resume(&mut self, kept: &[(Rule, Arm)]) {
        for (r, a) in self.rules.iter().zip(&mut self.arms) {
            *a = kept.iter().find(|k| k.0 == *r).map_or(*a, |k| k.1);
        }
    }

    /// Take over what is the user's from the engine before, for the same stock: the journal and the practice account. Its
    /// clock was `ahead` seconds ahead of this one.
    pub fn inherit(&mut self, old: &mut Engine, ahead: f64) {
        (self.log, self.you, self.account) = (std::mem::take(&mut old.log), std::mem::take(&mut old.you), old.account);
        self.log.iter_mut().for_each(|n| n.t -= ahead);
        self.you.fills.iter_mut().for_each(|f| f.0 -= ahead);
        self.you.opts.iter_mut().for_each(|o| o.t -= ahead);
    }

    /// Whether an alert's value is known. Live prices, their spread and your own profit are from the first quote on.
    /// Everything else, and any trade on the forecast, needs the models. The simulator and recorded days race through
    /// their first half hour, and nothing fires in it.
    pub fn known(&self, r: &Rule) -> bool {
        !self.elsewhere(r)
            && (r.metric != Metric::YourPnl || self.account != Some(None))
            && (self.ready() || self.live && self.book.is_some() && r.act != Act::Follow && matches!(r.metric, Metric::Price | Metric::Spread | Metric::YourPnl))
    }

    /// What an alert has to wait for before it can fire, or none.
    pub fn waits(&self, r: &Rule) -> Option<&'static str> {
        if !self.known(r) {
            return Some(match r.metric {
                _ if self.elsewhere(r) => ELSEWHERE,
                Metric::YourPnl if self.account == Some(None) => "the paper account",
                Metric::Price | Metric::Spread | Metric::YourPnl if self.live && r.act != Act::Follow => "a new price",
                _ => MODELS,
            });
        }
        self.barred.filter(|_| r.act == Act::Close)
    }

    pub fn ready(&self) -> bool {
        self.garch.is_some() && self.hmm.is_some() && self.tail.is_some() && self.sale.is_some()
    }

    pub fn mid(&self) -> f64 {
        self.book.map_or(f64::NAN, |b| b.mid())
    }

    /// The volatility model's forecast as a yearly rate. This session's moves, stretched to a year.
    pub fn vol(&self) -> f64 {
        options::yearly(self.var.sqrt(), self.mid()).clamp(0.02, 3.0)
    }

    /// What a practice option is priced at: dearer than the forecast, as real ones have been.
    pub fn option_vol(&self) -> f64 {
        self.vol() * options::RICH
    }

    /// Set both shadow makers back to zero and start the comparison again.
    pub fn restart_makers(&mut self) {
        (self.mine, self.base) = (Shadow::new(self.fee_sell), Shadow::new(self.fee_sell));
        (self.edge, self.raw, self.marked) = (Edge::sceptic(), Edge::sceptic(), 0);
        self.say("You", "Started the maker comparison over".into());
    }

    /// The four signals of the last second: distance to fair value, order flow, trade bursts and the balance of the book.
    pub fn signals(&self) -> [f64; 4] {
        self.f.back().copied().unwrap_or_default()
    }

    pub fn fees_on_sale(&self) -> f64 {
        self.fee_sell
    }

    // --- input ---

    pub fn quote(&mut self, t: f64, b: Book) {
        self.advance(t);
        let b = Book { pb: cents(b.pb), pa: cents(b.pa), ..b };
        if let Some(o) = self.book {
            let mut e = 0.0;
            if b.pb >= o.pb { e += b.qb }
            if b.pb <= o.pb { e -= o.qb }
            if b.pa <= o.pa { e -= b.qa }
            if b.pa >= o.pa { e += o.qa }
            self.sec.ofi += e;
            self.mine.quote(t, &o, &b);
            self.base.quote(t, &o, &b);
        }
        self.book = Some(b);
    }

    pub fn trade(&mut self, t: f64, px: f64, lots: f64) {
        self.advance(t);
        let Some(b) = self.book else { return };
        let (mid, px) = (b.mid(), cents(px));
        if far(&b, px) {
            return;
        }
        self.sec.px = px;
        if px == mid {
            return;
        }
        let buy = px > mid;
        if buy { self.sec.buy += lots } else { self.sec.sell += lots }
        let m = if buy { 0 } else { 1 };
        self.signed += 1;
        // Prints from one sweep arrive together and are one order.
        if !self.trades.back().is_some_and(|q| q.1 == m && t - q.0 < 1e-3) {
            if let Some(h) = &self.hawkes {
                let k = (-h.beta * (t - self.rt)).exp();
                self.r = self.r.map(|v| v * k);
            }
            self.rt = t;
            self.r[m] += 1.0;
            if self.trades.len() == TRADES {
                self.trades.pop_front();
            }
            self.trades.push_back((t, m));
        }
        let d = if buy { 1 } else { 0 };
        self.mine.trade(t, &b, d, lots);
        self.base.trade(t, &b, d, lots);
    }

    pub fn advance(&mut self, t: f64) {
        while (self.now + 1) as f64 <= t {
            self.now += 1;
            if self.book.is_some() {
                self.second();
            }
        }
    }

    // --- once a second ---

    fn second(&mut self) {
        let (t, b) = (self.now, self.book.unwrap());
        let mid = b.mid();
        let s = std::mem::replace(&mut self.sec, Second { px: f64::NAN, ..Default::default() });
        let h = &mut self.h;
        h.mid.push(mid);
        h.px.push(s.px);
        h.ofi.push(s.ofi);
        h.flow.push(s.buy - s.sell);
        h.depth.push(0.5 * (b.qb + b.qa));
        if let Some(l) = self.level {
            self.p += l.q;
            if s.px.is_finite() {
                let k = self.p / (self.p + l.r);
                self.x += k * (s.px - self.x);
                self.p *= 1.0 - k;
            }
        }
        let lvl = if self.level.is_some() { self.x } else { mid };
        h.level.push(lvl);
        h.band.push(2.0 * self.p.sqrt());
        let lam = match &self.hawkes {
            Some(q) => {
                let k = (-q.beta * (t as f64 - self.rt)).exp();
                q.intensity(self.r.map(|v| v * k))
            }
            None => [1.0; 2],
        };
        // Without a fit there is no rate to show.
        let seen = if self.hawkes.is_some() { lam } else { [f64::NAN; 2] };
        h.lb.push(seen[0]);
        h.ls.push(seen[1]);
        self.ew += (1.0 - (-0.2f64).exp()) * (s.ofi - self.ew);
        let f = [lvl - mid, self.ew / self.typical, (lam[0] - lam[1]) / (lam[0] + lam[1]), (b.qb - b.qa) / (b.qb + b.qa).max(1e-9)];
        if self.f.len() == KEEP {
            self.f.pop_front();
        }
        self.f.push_back(f);
        self.trial.second(t, &b, f[3], !self.shut);
        let n = h.mid.len();
        if n > 30 && t % 30 == 0 {
            let r = mid - h.mid.back(30);
            self.bars.push(r);
            self.sig.push(self.var.sqrt());
            if let Some(g) = &self.garch {
                self.var = g.step(self.var, r);
            }
        }
        if n > 60 && t % 60 == 0 {
            let m = h.mid.tail(61);
            let v = (m.windows(2).map(|w| (w[1] - w[0]).powi(2)).sum::<f64>() + 1.0).ln();
            self.rv.push(v);
            if let Some(q) = &self.hmm {
                let was = likeliest(&self.state);
                self.state = q.step(self.state, v);
                self.reg.push(self.state);
                let is = likeliest(&self.state);
                if is != was {
                    self.say("Market", format!("It moved from {} to {}", REGIMES[was], REGIMES[is]));
                }
            }
        }
        if n >= 1800 {
            self.refit(t);
        }
        let alpha = self.fuse(mid, &f);
        self.h.alpha.push(alpha);
        if self.garch.is_some() && self.hmm.is_some() {
            self.policy(t, mid, alpha);
        }
        let vol = self.option_vol();
        self.you.mark(t as f64, mid, vol);
        let h = &mut self.h;
        h.bid.push(self.quotes.bid.unwrap_or(f64::NAN));
        h.ask.push(self.quotes.ask.unwrap_or(f64::NAN));
        h.r.push(if self.quotes.r > 0.0 { self.quotes.r } else { mid });
        h.q.push(self.mine.q);
        h.yours.push(self.you.q);
        h.net.push(self.mine.net(mid));
        h.gross.push(self.mine.net(mid) + self.mine.fees);
        h.base.push(self.base.net(mid));
        h.you.push(self.you.net(mid));
        h.stress.push(self.state[2]);
        self.watch();
    }

    fn refit(&mut self, t: usize) {
        let first = self.level.is_none();
        if first || t % 120 == 0 {
            self.typical = mean(&self.h.depth.tail(1800)).max(1e-6);
            let l = Level::fit(&self.h.px.tail(1800));
            if first {
                (self.x, self.p) = (self.h.mid.last(), l.r);
            }
            self.level = Some(l);
        }
        if first || t % 120 == 40 {
            // In a busy stock the trades that are kept don't reach back that far.
            let full = self.trades.len() == TRADES;
            let t0 = (t as f64 - 1500.0).max(if full { self.trades[0].0 } else { 0.0 });
            let len = t as f64 - t0;
            let z: Vec<_> = self.trades.iter().filter(|q| q.0 > t0).map(|q| (q.0 - t0, q.1)).collect();
            if z.len() > 50 {
                let h = Hawkes::fit(&z, len, self.hawkes.as_ref());
                self.r = [0.0; 2];
                for &(a, m) in &z {
                    self.r[m] += (-h.beta * (len - a)).exp();
                }
                self.rt = t as f64;
                self.hawkes_fit = (h.residual_mean(&z), z.len());
                self.hawkes = Some(h);
            }
        }
        if self.bars.len() > 60 && (self.garch.is_none() || t % 300 == 0) {
            let r = &self.bars[self.bars.len().saturating_sub(800)..];
            let g = Garch::fit(r, self.garch.as_ref());
            let v = g.variances(r);
            self.var = *v.last().unwrap();
            if self.garch.is_none() {
                self.sig = v[..r.len()].iter().map(|q| q.sqrt()).collect();
            }
            self.garch = Some(g);
        }
        if self.rv.len() > 30 && (self.hmm.is_none() || t % 600 == 60) {
            let x = &self.rv[self.rv.len().saturating_sub(600)..];
            let m = Hmm::fit(x, 60, self.hmm.as_ref());
            let all = m.filter(x);
            self.state = *all.last().unwrap();
            // What was said of the past stays as it was said, or alerts would look late or early beside it.
            if self.hmm.is_none() {
                self.reg = all;
            } else if let Some(r) = self.reg.last_mut() {
                *r = self.state;
            }
            self.hmm = Some(m);
        }
        if first || t % 30 == 0 {
            let m = self.h.mid.tail(3601);
            let n = (m.len() - 1) / 10;
            let m10 = &m[m.len() - 1 - 10 * n..];
            let dp: Vec<f64> = (0..n).map(|i| m10[10 * i + 10] - m10[10 * i]).collect();
            let sum = |s: &Series| -> Vec<f64> { s.tail(10 * n).chunks(10).map(|c| c.iter().sum()).collect() };
            let (o, v) = (sum(&self.h.ofi), sum(&self.h.flow));
            self.ofi = slope(&o, &dp);
            self.ofi_next = slope(&o[..n - 1], &dp[1..]);
            self.kyle = slope(&v, &dp);
            let k = n.saturating_sub(120);
            self.ofi_xy = [o[k..].to_vec(), dp[k..].to_vec()];
            self.kyle_xy = [v[k..].to_vec(), dp[k..].to_vec()];
            // How fast fills thin out with distance: slope of log P(move >= d).
            let mv: Vec<f64> = m.windows(2).map(|w| (w[1] - w[0]).abs()).collect();
            let d = [1.0, 1.5, 2.0, 2.5, 3.0];
            let y: Vec<f64> = d.iter().map(|q| (mv.iter().filter(|v| **v >= q - 0.5).count() as f64 / mv.len() as f64 + 1e-5).ln()).collect();
            // Where the price hardly ever moves, a quote away from the best price is hardly ever reached.
            let moves = mv.iter().filter(|v| **v >= 0.5).count();
            self.k = if moves < 10 { 4.0 } else { (-slope(&d, &y).b).clamp(0.4, 4.0) };
        }
        if first || t % 120 == 80 {
            self.ridge();
        }
    }

    /// Two forecasts of the mid move over the next 30 s: from all four signals, and from the balance of the book alone.
    /// The last 30 s have no label yet.
    fn ridge(&mut self) {
        let n = self.f.len().min(3600);
        if n < 900 {
            return;
        }
        let x: Vec<[f64; 4]> = self.f.iter().skip(self.f.len() - n).take(n - H).copied().collect();
        let m = self.h.mid.tail(n);
        let mut y: Vec<f64> = (0..n - H).map(|i| m[i + H] - m[i]).collect();
        // One jump can outweigh an hour of ordinary moves, so the largest 1% count as the move just below them.
        let size = sorted(&y.iter().map(|v| v.abs()).collect::<Vec<_>>());
        self.clip = size[(0.99 * (size.len() - 1) as f64) as usize];
        y.iter_mut().for_each(|v| *v = v.clamp(-self.clip, self.clip));
        let (xy, xx) = x.iter().zip(&y).fold((0.0, 50.0), |(a, b), (f, v)| (a + f[3] * v, b + f[3] * f[3]));
        self.w = [ridge4(&x, &y, 50.0), [0.0, 0.0, 0.0, xy / xx]];
    }

    /// The forecast from whichever fit has been closer so far. On recorded days the balance of the book alone did best, as
    /// the other signals added more noise than they told. In the simulated market all four did.
    fn fuse(&mut self, mid: f64, f: &[f64; 4]) -> f64 {
        if self.said.is_empty() && self.w == [[0.0; 4]; 2] {
            return 0.0;
        }
        if self.said.len() == H {
            let (y, then) = ((mid - self.h.mid.back(H)).clamp(-self.clip, self.clip), self.said.pop_front().unwrap());
            for (m, a) in self.miss.iter_mut().zip(then) {
                *m += (y - a) * (y - a);
            }
            self.moves += y * y;
            self.scored += 1;
        }
        let [all, one] = self.w.map(|w| (0..4).map(|i| w[i] * f[i]).sum::<f64>());
        let alpha = [all, one][self.fit()];
        self.said.push_back([all, one, alpha]);
        alpha
    }

    /// Which fit the forecast uses: 0 for all four signals, 1 for the balance of the book alone.
    pub fn fit(&self) -> usize {
        (self.miss[0] >= self.miss[1]) as usize
    }

    /// Share of the 30-second moves that the forecasts have explained since the first of them.
    pub fn explained(&self) -> f64 {
        1.0 - self.miss[2] / self.moves.max(1e-9)
    }

    fn policy(&mut self, t: usize, mid: f64, alpha: f64) {
        let g = self.garch.clone().unwrap();
        let var = self.var / 30.0;
        if self.tail.is_none() || t % 15 == 0 {
            let r = &self.bars[self.bars.len().saturating_sub(800)..];
            let v = g.variances(r);
            let z: Vec<f64> = r.iter().zip(&v).map(|(a, b)| (a - g.mean) / b.sqrt()).collect();
            let p = fhs_paths(&g, self.var, &z, 60, 4000, &mut self.rng);
            let end: Vec<f64> = p.chunks(60).map(|c| c[59]).collect();
            let (es, v, se) = es_var(&end.iter().map(|q| -q).collect::<Vec<_>>());
            let sd = crate::math::var(&end).sqrt().max(1e-9);
            let mut hist = vec![0.0; 41];
            for q in &end {
                let i = ((q + 4.0 * sd) / (8.0 * sd) * 41.0).floor();
                if (0.0..41.0).contains(&i) {
                    hist[i as usize] += 1.0;
                }
            }
            let mut qs: [Vec<f64>; 3] = Default::default();
            for j in (4..60).step_by(5) {
                let col = sorted(&p.chunks(60).map(|c| c[j]).collect::<Vec<_>>());
                for (k, a) in [0.025, 0.5, 0.975].iter().enumerate() {
                    qs[k].push(quantile(&col, *a));
                }
            }
            let paths = p.chunks(60).take(24).map(|c| c.iter().skip(4).step_by(5).copied().collect()).collect();
            self.tail = Some(Tail { es, var: v, se, hist, lo: -4.0 * sd, hi: 4.0 * sd, paths, q: qs });
        }
        let es = self.tail.as_ref().unwrap().es.max(1e-6);
        self.cap = self.maker.limit(es);

        // Bayes: what each fill was worth ten seconds later, before and after fees.
        while self.marked < self.mine.fills.len() && self.mine.fills[self.marked].t + MARK as f64 <= t as f64 {
            let f = &self.mine.fills[self.marked];
            let at = self.h.mid.back(t - (f.t as usize + MARK));
            let e = f.side * (at - f.px);
            self.raw.update(e);
            self.edge.update(e - f.fee);
            self.marked += 1;
        }

        let b = self.book.unwrap();
        let v = View { b, alpha, var, k: self.k, es, calm: 1.0 - self.state[2] };
        self.view = Some(v);
        let mine = self.maker.quotes(self.mine.q, &v);
        let d = Maker::default();
        let base = d.quotes(self.base.q, &v);
        self.mine.ask_for(t as f64, mine.bid, mine.ask, self.maker.lots);
        self.base.ask_for(t as f64, base.bid, base.ask, d.lots);
        self.quotes = mine;

        // Almgren-Chriss: a rolling 20-minute sale of a tenth of recent volume, played against live quotes.
        if self.sale.as_ref().is_none_or(|s| t as f64 - s.t0 >= PARENT) {
            let vol: f64 = self.h.flow.tail(1200).iter().map(|v| v.abs()).sum();
            let x = ((0.10 * vol / 10.0).round_ties_even() * 10.0).max(20.0);
            let plan = schedule(x, PARENT, 40, var.sqrt(), 30.0 * self.kyle.b.max(1e-3), 2.0);
            let expect = plan.cost + x * (0.5 * (b.pa - b.pb) + FEE_TAKE + self.fee_sell);
            self.sale = Some(Sale { t0: t as f64, x, plan, done: 0, sold: 0.0, cash: 0.0, arrive: mid, expect });
        }
        let s = self.sale.as_mut().unwrap();
        while s.done < 40 && t as f64 >= s.t0 + s.done as f64 * s.plan.step {
            let n = s.plan.slices[s.done];
            let extra = (n - b.qb).max(0.0) / b.qb.max(1.0) / 2.0;
            s.cash += n * (b.pb - extra - FEE_TAKE - self.fee_sell);
            s.sold += n;
            s.done += 1;
        }
    }

    // --- alerts ---

    pub fn metric(&self, m: Metric) -> f64 {
        let mid = self.mid();
        match m {
            Metric::Stress => 100.0 * self.state[2],
            Metric::Shortfall => self.tail.as_ref().map_or(0.0, |t| t.es),
            Metric::Position => 100.0 * self.mine.q.abs(),
            Metric::MakerPnl => self.mine.net(mid),
            Metric::YourPnl => self.account.map_or_else(|| self.you.net(mid), |p| p.unwrap_or(0.0)),
            Metric::Forecast => self.quotes.alpha.abs(),
            Metric::Spread => self.book.map_or(0.0, |b| b.pa - b.pb),
            Metric::Price => mid / 100.0,
        }
    }

    fn past(&self, r: &Rule) -> bool {
        let v = self.metric(r.metric);
        if r.above { v > r.level } else { v < r.level }
    }

    /// Fire each rule once when it becomes true. It re-arms after a minute back inside its limit, so a
    /// value hovering at the limit does not fire over and over.
    fn watch(&mut self) {
        for i in 0..self.rules.len() {
            let r = self.rules[i];
            if !self.known(&r) {
                continue;
            }
            let hit = r.on && self.past(&r);
            if hit && !self.spent(i) {
                let [is, limit] = r.metric.against(self.metric(r.metric), r.level);
                let text = format!("{} is {is}, {} your {limit} limit", r.metric.name(), if r.above { "above" } else { "below" });
                if self.waits(&r).is_some() {
                    if self.arms[i] == Arm::Ready {
                        self.owed.push((r, text));
                    }
                    self.arms[i] = Arm::Owed(self.now + 60);
                    continue;
                }
                let done = match r.act {
                    Act::StopQuoting => {
                        self.maker.on = false;
                        ". The maker was stopped"
                    }
                    // Nobody can pause the real one.
                    Act::Pause if !self.live => {
                        self.pause = true;
                        ". Market paused"
                    }
                    Act::Tell | Act::Pause => "",
                    Act::Buy => ". It asked to buy",
                    Act::Sell => ". It asked to sell",
                    Act::Follow => ". It asked to trade the forecast",
                    Act::Close => ". It asked to close your position",
                };
                if r.act.trades() {
                    self.fired.push(Fired { act: r.act, lots: r.lots, why: text.clone() });
                }
                self.note("Alert", text + done, Some(Alarm { id: ALERTS.fetch_add(1, Relaxed) + 1, act: r.act }));
            }
            self.arms[i] = match self.arms[i] {
                _ if hit => Arm::Spent(self.now + 60),
                a @ (Arm::Spent(t) | Arm::Owed(t)) if self.now < t => a,
                _ => Arm::Ready,
            };
        }
    }
}

fn ridge4(x: &[[f64; 4]], y: &[f64], lam: f64) -> [f64; 4] {
    let mut a = [[0.0; 5]; 4];
    for (r, v) in x.iter().zip(y) {
        for i in 0..4 {
            for j in 0..4 {
                a[i][j] += r[i] * r[j];
            }
            a[i][4] += r[i] * v;
        }
    }
    for i in 0..4 {
        a[i][i] += lam;
    }
    for i in 0..4 {
        for k in i + 1..4 {
            let f = a[k][i] / a[i][i];
            for j in i..5 {
                a[k][j] -= f * a[i][j];
            }
        }
    }
    let mut w = [0.0; 4];
    for i in (0..4).rev() {
        w[i] = (a[i][4] - (i + 1..4).map(|j| a[i][j] * w[j]).sum::<f64>()) / a[i][i];
    }
    w
}
