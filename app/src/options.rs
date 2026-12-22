//! Calls and puts: what one is worth, how it reacts, and what IBKR Canada charges.

use crate::orders::Opt;

/// Trading seconds in a year of 252 sessions.
pub const YEAR: f64 = 252.0 * 23400.0;

/// How much more movement options are priced for than follows. S&P 500 options implied 19% a year where 15.7% followed,
/// 1990 to 2007 (Eraker, The Volatility Premium).
pub const RICH: f64 = 1.2;

/// Bid-ask spread a practice order pays on an option worth `price`, dollars a share; `inside` is in the money.
/// For SPY it covers the worst of the twelve choices on a real day (northbook/real/options.py). The rest is assumed.
pub fn spread(symbol: &str, price: f64, inside: bool) -> f64 {
    match (symbol, inside) {
        ("SPY", false) => (0.01 * price).max(0.01),
        ("SPY", true) => (0.03 * price).max(0.01),
        _ => (0.02 * price).max(0.02),
    }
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
