//! Calls and puts: what one is worth, how it reacts, and what IBKR Canada charges.

use crate::orders::Opt;

/// Trading seconds in a year of 252 sessions.
pub const YEAR: f64 = 252.0 * 23400.0;

/// How much more movement options are priced for than follows. S&P 500 options implied 19% a year where 15.7% followed,
/// 1990 to 2007 (Eraker, The Volatility Premium).
pub const RICH: f64 = 1.2;

/// What the options of 31 stocks and funds cost to trade on 3 January 2024: the share of the price that covers 90% of the
/// contracts offered here, and the smallest spread seen, in dollars a share. AAPL's are from 1 October 2026, when they were
/// wider (northbook/real/stock_options.py).
pub const SPREADS: [(&str, f64, f64); 31] = [
    ("AAPL", 0.10, 0.11), ("AMD", 0.04, 0.02), ("AMZN", 0.03, 0.01), ("DBC", 0.67, 0.05), ("EEM", 0.07, 0.02),
    ("EFA", 0.11, 0.02), ("EWA", 0.36, 0.10), ("EWC", 0.12, 0.03), ("GLD", 0.04, 0.02), ("IEF", 0.25, 0.04),
    ("IWM", 0.03, 0.02), ("JPM", 0.04, 0.03), ("LQD", 0.10, 0.03), ("META", 0.03, 0.02), ("MSFT", 0.03, 0.02),
    ("NVDA", 0.02, 0.10), ("QQQ", 0.02, 0.01), ("SHOP", 0.03, 0.02), ("SLV", 0.03, 0.01), ("TLT", 0.04, 0.01),
    ("TSLA", 0.02, 0.05), ("XLB", 0.16, 0.05), ("XLE", 0.04, 0.01), ("XLF", 0.05, 0.01), ("XLI", 0.13, 0.02),
    ("XLK", 0.05, 0.03), ("XLP", 0.27, 0.02), ("XLU", 0.08, 0.02), ("XLV", 0.09, 0.01), ("XLY", 0.06, 0.03),
    ("XOM", 0.04, 0.02),
];
/// The same share over all of them together, for any other stock.
pub const REST: f64 = 0.14;

/// Bid-ask spread a practice order pays on an option worth `price`, dollars a share; `inside` is in the money.
/// For SPY it covers every contract offered here on two real days in 2024 (northbook/real/again.py).
pub fn spread(symbol: &str, price: f64, inside: bool) -> f64 {
    if symbol == "SPY" {
        return ((if inside { 0.045 } else { 0.0125 }) * price).max(0.01);
    }
    let (share, least) = SPREADS.iter().find(|s| s.0 == symbol).map_or((REST, 0.02), |s| (s.1, s.2));
    (share * price).max(least)
}

/// Clearing, regulatory and exchange fees per contract, US$. Assumed: they vary by exchange.
const OTHER: f64 = 0.10;

/// IBKR Canada's commission for US options up to 10,000 contracts a month, plus the assumed fees.
/// `premium` is dollars a share.
pub fn fee(contracts: f64, premium: f64) -> f64 {
    let each = if premium < 0.05 { 0.25 } else if premium < 0.10 { 0.50 } else { 0.65 };
    if contracts <= 0.0 { 0.0 } else { (each * contracts).max(1.0) + OTHER * contracts }
}

fn cdf(x: f64) -> f64 {
    0.5 * erfc(-x / std::f64::consts::SQRT_2)
}

/// Complementary error function, to about 1e-7 (Numerical Recipes' Chebyshev fit).
fn erfc(x: f64) -> f64 {
    let z = x.abs();
    let t = 1.0 / (1.0 + 0.5 * z);
    let c = [-1.26551223, 1.00002368, 0.37409196, 0.09678418, -0.18628806, 0.27886807, -1.13520398, 1.48851587, -0.82215223, 0.17087277];
    let r = t * (-z * z + c.iter().rev().fold(0.0, |a, b| a * t + b)).exp();
    if x >= 0.0 { r } else { 2.0 - r }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Greeks {
    pub price: f64,
    pub delta: f64,
    pub gamma: f64,
    /// For one volatility point, and for one calendar day.
    pub vega: f64,
    pub theta: f64,
}

/// Black-Scholes with no interest or dividends: `s` spot, `k` strike, `years` left, `vol` a year.
pub fn price(s: f64, k: f64, years: f64, vol: f64, call: bool) -> Greeks {
    let w = if call { 1.0 } else { -1.0 };
    let sd = vol * years.max(0.0).sqrt();
    if sd < 1e-9 || s <= 0.0 {
        let v = (w * (s - k)).max(0.0);
        return Greeks { price: v, delta: if v > 0.0 { w } else { 0.0 }, ..Default::default() };
    }
    let d1 = (s / k).ln() / sd + 0.5 * sd;
    let n = (-0.5 * d1 * d1).exp() / (2.0 * std::f64::consts::PI).sqrt();
    Greeks {
        price: w * (s * cdf(w * d1) - k * cdf(w * (d1 - sd))),
        delta: w * cdf(w * d1),
        gamma: n / (s * sd),
        vega: 0.01 * s * n * years.sqrt(),
        theta: -s * n * vol / (2.0 * years.sqrt()) / 365.0,
    }
}

/// The volatility at which the model gives `premium`, or none if no volatility does.
pub fn implied(s: f64, k: f64, years: f64, premium: f64, call: bool) -> Option<f64> {
    let f = |v: f64| price(s, k, years, v, call).price - premium;
    let (mut lo, mut hi) = (1e-4, 8.0);
    if f(lo) > 0.0 || f(hi) < 0.0 {
        return None;
    }
    for _ in 0..80 {
        let m = 0.5 * (lo + hi);
        if f(m) < 0.0 { lo = m } else { hi = m }
    }
    Some(0.5 * (lo + hi))
}

/// Yearly volatility from the spread of 30-second moves, both in the same price unit.
pub fn yearly(sigma30: f64, price: f64) -> f64 {
    sigma30 / price * (YEAR / 30.0).sqrt()
}

/// Gap between strikes that US exchanges usually list near the money.
pub fn strike_step(s: f64) -> f64 {
    if s < 25.0 { 0.5 } else if s < 200.0 { 1.0 } else if s < 1000.0 { 5.0 } else { 10.0 }
}

/// The strike in `list` nearest to `away` past the money: positive is further out, for a call or a put.
pub fn pick(list: impl IntoIterator<Item = f64>, s: f64, away: f64, call: bool) -> Option<f64> {
    let want = s * (1.0 + if call { away } else { -away });
    list.into_iter().min_by(|a, b| (a - want).abs().total_cmp(&(b - want).abs()))
}

/// How the contract is written on a row: "Jan 15 605 call".
pub fn label(o: &Opt) -> String {
    let m = o.expiry.get(4..6).and_then(|m| m.parse::<usize>().ok()).unwrap_or(1).clamp(1, 12);
    let d = o.expiry.get(6..8).and_then(|d| d.parse::<u32>().ok()).unwrap_or(0);
    let k = if o.strike.fract() == 0.0 { format!("{:.0}", o.strike) } else { format!("{:.2}", o.strike) };
    format!("{} {d} {k} {}", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m - 1], if o.call { "call" } else { "put" })
}
