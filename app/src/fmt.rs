//! Number formatting: thousands separators and a real minus sign.

pub fn num(v: f64, dp: usize) -> String {
    if !v.is_finite() {
        return "–".into();
    }
    let s = format!("{:.*}", dp, v.abs());
    let (i, f) = s.split_once('.').unwrap_or((&s, ""));
    let mut o = String::new();
    if v < 0.0 && s.bytes().any(|c| (b'1'..=b'9').contains(&c)) {
        o.push('−');
    }
    for (k, c) in i.chars().enumerate() {
        if k > 0 && (i.len() - k) % 3 == 0 {
            o.push(',');
        }
        o.push(c);
    }
    if !f.is_empty() {
        o.push('.');
        o.push_str(f);
    }
    o
}

pub fn signed(v: f64, dp: usize) -> String {
    let s = num(v, dp);
    if v > 0.0 && !s.starts_with('−') && s.bytes().any(|c| (b'1'..=b'9').contains(&c)) { format!("+{s}") } else { s }
}

pub fn usd(v: f64, dp: usize) -> String {
    let s = num(v, dp);
    match s.strip_prefix('−') {
        Some(r) => format!("−${r}"),
        None => format!("${s}"),
    }
}

/// A price given in cents, in dollars. Under a dollar, cents are too coarse.
pub fn price(cents: f64, dp: usize) -> String {
    usd(cents / 100.0, if cents.abs() < 100.0 { 4 } else { dp })
}

/// An amount in an account's own currency: "−$12.34", "−C$12.34", "−12.34 EUR".
pub fn money(v: f64, currency: &str, dp: usize) -> String {
    let s = num(v, dp);
    let (sign, s) = s.strip_prefix('−').map_or(("", s.as_str()), |r| ("−", r));
    match currency {
        "USD" => format!("{sign}${s}"),
        "CAD" => format!("{sign}C${s}"),
        c => format!("{sign}{s} {c}"),
    }
}

pub fn pct(v: f64, dp: usize) -> String {
    format!("{}%", num(100.0 * v, dp))
}

/// "2026-12-18" or "20261218" as "18 Dec 2026".
pub fn date(s: &str) -> String {
    let d: String = s.chars().filter(char::is_ascii_digit).collect();
    let part = |a: usize, b: usize| d.get(a..b).and_then(|v| v.parse::<usize>().ok());
    match (part(0, 4), part(4, 6), part(6, 8)) {
        (Some(y), Some(m @ 1..=12), Some(day)) => format!("{day} {} {y}", ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][m - 1]),
        _ => s.into(),
    }
}

/// Seconds since midnight as a clock time.
pub fn clock(t: f64) -> String {
    let s = t as i64;
    format!("{}:{:02}:{:02}", s / 3600 % 24, s / 60 % 60, s % 60)
}

pub fn hour(t: f64) -> String {
    let s = t as i64;
    format!("{}:{:02}", s / 3600 % 24, s / 60 % 60)
}

/// "12 min ago", for chart readouts.
pub fn ago(s: usize) -> String {
    match s {
        0 => "now".into(),
        1..120 => format!("{s} s ago"),
        _ => format!("{} min ago", s / 60),
    }
}
