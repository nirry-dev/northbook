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

pub fn pct(v: f64, dp: usize) -> String {
    format!("{}%", num(100.0 * v, dp))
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
