//! What an IBKR Canada account may do through the API, and what it costs. Port of ibkr/rules.py.
//! The Costs page tries these checks on an order you describe. orders.rs runs them on every real one.

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fees {
    pub tiered: bool,
    /// Venue fee for taking liquidity, US$ a share. Assumed, and only passed through on tiered pricing.
    pub venue: f64,
}

impl Fees {
    pub const TIERED: Fees = Fees { tiered: true, venue: 0.0030 };

    /// The parts of one order's cost: commission, venue fee, and clearing and regulatory fees.
    pub fn parts(&self, n: f64, px: f64, sell: bool, taker: bool) -> [f64; 3] {
        let v = n * px;
        let c = if self.tiered { (0.0035 * n).max(0.35).min(0.01 * v) } else { (0.005 * n).max(1.0).min(0.01 * v) };
        let venue = if self.tiered && taker { self.venue * n } else { 0.0 };
        let t = self.order(n, px, sell, taker);
        [c, venue, t - c - venue]
    }

    pub fn order(&self, n: f64, px: f64, sell: bool, taker: bool) -> f64 {
        if n <= 0.0 {
            return 0.0;
        }
        let v = n * px;
        let c = if self.tiered {
            (0.0035 * n).max(0.35).min(0.01 * v) * (1.0 + 0.000175 + 0.00056) + 0.0002 * n + if taker { self.venue * n } else { 0.0 }
        } else {
            (0.005 * n).max(1.0).min(0.01 * v)
        };
        c + 0.000003 * n + if sell { 0.0000206 * v + 0.000195 * n } else { 0.0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Fx {
    Held,
    Spot,
    Auto,
}

impl Fx {
    pub const ALL: [Fx; 3] = [Fx::Held, Fx::Spot, Fx::Auto];
    pub fn name(self) -> &'static str {
        ["Already hold US dollars", "Convert at spot", "Automatic conversion"][self as usize]
    }
    /// Cost of one conversion of `usd`.
    pub fn cost(self, usd: f64) -> f64 {
        match self {
            _ if usd == 0.0 => 0.0,
            Fx::Held => 0.0,
            Fx::Spot => (0.00002 * usd.abs()).max(2.0),
            Fx::Auto => 0.0003 * usd.abs(),
        }
    }
}

/// Listing exchanges offered in the order check: label, IBKR code, Canadian.
pub const VENUES: [(&str, &str, bool); 9] = [
    ("NYSE", "NYSE", false),
    ("Nasdaq", "NASDAQ", false),
    ("NYSE Arca", "ARCA", false),
    ("NYSE American", "AMEX", false),
    ("Cboe BZX", "BATS", false),
    ("Toronto (TSX)", "TSE", true),
    ("TSX Venture", "VENTURE", true),
    ("Cboe Canada", "AEQNEO", true),
    ("CSE", "CSE2", true),
];

pub const PROFILES: [&str; 4] = ["Margin", "Cash", "TFSA", "RRSP"];
pub const MAX_NOTIONAL: f64 = 25_000.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Ticket {
    pub symbol: String,
    pub venue: usize,
    pub usd: bool,
    pub paper: bool,
    pub profile: usize,
    pub sell: bool,
    pub qty: f64,
    pub limit: f64,
    /// Negative when short.
    pub held: f64,
}

pub struct Check {
    pub ok: bool,
    pub what: &'static str,
    pub why: String,
}

impl Ticket {
    /// Every check, in the order the Python guard applies them.
    pub fn checks(&self) -> Vec<Check> {
        let (label, _, canadian) = VENUES[self.venue];
        let sym = if self.symbol.trim().is_empty() { "This" } else { self.symbol.trim() };
        let v = self.qty * self.limit;
        let short = self.sell && self.qty > self.held.max(0.0);
        let out = if self.sell { self.held >= self.qty } else { -self.held >= self.qty };
        let c = |ok: bool, what, good: String, bad: String| Check { ok, what, why: if ok { good } else { bad } };
        vec![
            c(self.paper, "Paper account", "Paper port and account".into(), "Live accounts are refused. The lab only accepts paper accounts".into()),
            c(!canadian && self.usd, "US listing in US dollars", format!("{sym} trades on {label}"),
              if canadian { format!("{sym} is listed on {label}. IBKR Canada does not accept API orders for products on a Canadian exchange. Enter it by hand in TWS") }
              else { "Only orders in US dollars are supported".into() }),
            c(self.qty > 0.0 && self.qty.fract() == 0.0, "Whole shares", format!("{} shares", crate::fmt::num(self.qty, 0)), "Quantity must be a whole number of shares".into()),
            c(self.limit > 0.0, "Limit price", "Limit order".into(), "Only limit orders are supported".into()),
            c(out || v <= MAX_NOTIONAL, "Order size", if v > MAX_NOTIONAL { "Getting out of a position has no cap".into() } else { format!("{} of the {} cap", crate::fmt::usd(v, 0), crate::fmt::usd(MAX_NOTIONAL, 0)) },
              format!("{} is over the {} cap for one order", crate::fmt::usd(v, 0), crate::fmt::usd(MAX_NOTIONAL, 0))),
            c(self.profile == 0 || !short, "Short selling", if short { "Allowed in a margin account".into() } else { "Not a short sale".into() }, format!("A {} account cannot sell short", if self.profile == 1 { "cash" } else { PROFILES[self.profile] })),
        ]
    }
}
