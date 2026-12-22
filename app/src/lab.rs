//! The 31 daily ideas, judged live. Returns come from the Python campaign; everything after them
//! (costs, hedge, Sharpe ratios, gates, overfit risk) is recomputed here so it can be changed.
//!
//! The returns are read from this computer. They are not part of the app, because the prices they were worked out from
//! may not be passed on. Without them the registered results show, and only the pass marks can change.
//!
//! Held-back years are only present for ideas that passed research. The others were never exported.

use crate::fmt::num;
use crate::math::*;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::Path;

/// What recorded days say about a claim. It holds if it held in every recording and is false if it failed in every one, each
/// time with less than one chance in a thousand of luck. Anything else is open.
#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Proof {
    Holds,
    False,
    Open,
}

impl Proof {
    pub const ALL: [Proof; 3] = [Proof::Holds, Proof::False, Proof::Open];
    pub fn name(self) -> &'static str {
        ["Holds", "False", "Not settled"][self as usize]
    }
}

/// One recording: its result and the range around it.
#[derive(Deserialize, Clone, Debug)]
pub struct Seen {
    pub name: String,
    pub low: f64,
    pub mean: f64,
    pub high: f64,
    pub verdict: Proof,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Claim {
    pub claim: String,
    pub result: String,
    pub verdict: Proof,
    pub seen: Vec<Seen>,
    /// What a range had to clear, or the two values it had to stay between.
    pub marks: Vec<f64>,
    pub unit: String,
    pub digits: usize,
}

impl Claim {
    /// A value of this claim's results, as in "0.15¢" or "$605".
    pub fn show(&self, v: f64) -> String {
        if self.unit == "$" { crate::fmt::usd(v, self.digits) } else { format!("{}{}", num(v, self.digits), self.unit) }
    }
}

#[derive(Deserialize, Clone, Debug)]
pub struct Section {
    pub title: String,
    pub data: String,
    pub rows: Vec<Claim>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Older {
    pub sharpe: f64,
    pub verdict: Proof,
    /// The cost of a trade, as a share of it, at which nothing was left.
    pub breakeven: f64,
}

/// How a claim or one of the desk's models did on recorded days, in a sentence.
#[derive(Deserialize, Clone, Debug)]
pub struct Tile {
    pub verdict: Proof,
    pub text: String,
}

/// Settings of the market maker that did best on some recorded days, and how they did on others.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Tuned {
    pub gamma: f64,
    pub lots: f64,
    pub text: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Saved {
    pub saved: f64,
    pub low: f64,
    pub high: f64,
}

/// What waiting for a better moment saved on recorded days, in cents a share.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Waiting {
    /// The least and the most that it saved in one of the recordings.
    pub all: [f64; 2],
    pub number: usize,
    /// At the best national prices.
    pub funds: BTreeMap<String, Saved>,
}

impl Waiting {
    pub fn says(&self, symbol: &str) -> String {
        let one = match self.funds.get(symbol) {
            Some(f) if f.low > 0.0 => format!(" For {symbol} it was {}.", num(f.saved, 2)),
            Some(_) => format!(" For {symbol} it made no difference that luck couldn't explain."),
            None => String::new(),
        };
        format!("On recorded days it saved {} to {} cents a share on average over {} funds.{one}", num(self.all[0], 2), num(self.all[1], 2), self.number)
    }
}

#[derive(Deserialize, Clone, Debug, Default)]
pub struct Real {
    /// What it all comes to, in a few sentences.
    pub answer: String,
    pub sections: Vec<Section>,
    /// How each daily idea did on prices from before the first study.
    pub ideas: BTreeMap<String, Older>,
    pub years: [String; 2],
    /// The desk's ten models, in the order of their tiles.
    pub tiles: Vec<Tile>,
    pub tuned: Tuned,
    pub waiting: Waiting,
    pub beside: Beside,
}

/// What recorded days said about a choice, to show beside it.
#[derive(Deserialize, Clone, Debug, Default)]
pub struct Beside {
    pub forecast: String,
    pub options: String,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Official {
    pub sharpe: f64,
    pub beats_luck: f64,
    pub double_cost: f64,
    pub regimes: usize,
    pub cost_year: f64,
    pub verdict: String,
    pub vault: Option<Vault>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Vault {
    pub sharpe: f64,
    pub psr: f64,
    pub interval: [f64; 2],
}
#[derive(Deserialize, Clone, Debug)]
pub struct Idea {
    pub id: String,
    pub family: String,
    /// Short enough for a table column.
    pub name: String,
    pub claim: String,
    pub model: String,
    pub days: usize,
    pub official: Official,
    #[serde(skip)]
    pub gross: Vec<f64>,
    #[serde(skip)]
    pub cost: Vec<f64>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Power {
    pub sharpe: f64,
    pub found: f64,
    pub n: usize,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Strat {
    pub name: String,
    pub mean: f64,
    pub se: f64,
    pub sd: f64,
    pub es: f64,
}
#[derive(Deserialize, Clone, Debug)]
pub struct ExecFacts {
    pub sigma: f64,
    pub eta: f64,
    pub normal: Vec<Strat>,
    pub shock: Vec<Strat>,
}
#[derive(Deserialize, Clone, Debug)]
pub struct Lab {
    /// Tests on real data, from northbook/real.
    #[serde(skip)]
    pub real: Real,
    pub ideas: Vec<Idea>,
    pub dates: Vec<String>,
    pub start: usize,
    pub split: usize,
    pub bar: Vec<f64>,
    pub worlds: usize,
    pub accept_rate: f64,
    pub naive_rate: f64,
    pub power: Vec<Power>,
    pub pbo: f64,
    pub source: String,
    pub exec: ExecFacts,
    pub kyle_left: f64,
    /// Every day's returns are there, so costs, hedge and years can change.
    #[serde(skip)]
    pub daily: bool,
    #[serde(skip)]
    pub market: Vec<f64>,
    #[serde(skip)]
    pub regime: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Hedge {
    Trailing,
    Fixed,
    None,
}

impl Hedge {
    pub const ALL: [Hedge; 3] = [Hedge::Trailing, Hedge::Fixed, Hedge::None];
    pub fn name(self) -> &'static str {
        ["Past year", "Fixed", "None"][self as usize]
    }
}

/// The rules an idea is judged by. `Rules::official()` is what was registered.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Judge {
    pub costs: f64,
    pub hedge: Hedge,
    /// Yearly charge for carrying the market hedge, as a fraction of its size.
    pub carry: f64,
    pub luck: f64,
    pub regimes: usize,
    pub pbo: f64,
    pub from: usize,
    pub to: usize,
    pub winners_only: bool,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub sharpe: f64,
    pub luck: f64,
    pub double: f64,
    pub regimes: usize,
    pub cost_year: f64,
    pub ok: [bool; 4],
    pub pass: bool,
}

impl Idea {
    pub fn official_words(&self) -> &'static str {
        match self.official.verdict.as_str() {
            "rejected" => "Rejected in research",
            "failed vault" => "Failed in the held-back years",
            _ => "Passed",
        }
    }
}

impl Row {
    pub fn why(&self) -> &'static str {
        match self.ok {
            _ if self.sharpe <= 0.0 => "No profit after costs",
            [false, ..] => "Within the range of luck",
            [_, false, ..] => "Too thin for its costs",
            [_, _, false, _] => "Works in too few states",
            [_, _, _, false] => "Search looks overfitted",
            _ => "Passes",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Verdict {
    pub rows: Vec<Row>,
    pub pbo: f64,
    pub pbo_of: usize,
    pub bar: f64,
}

const YEAR: f64 = 252.0;

pub fn sharpe(x: &[f64]) -> f64 {
    let n = x.len() as f64;
    if n < 2.0 {
        return 0.0;
    }
    let s = (var(x) * n / (n - 1.0)).sqrt();
    if s > 1e-12 { mean(x) / s } else { 0.0 }
}

/// Probability that the true Sharpe is above zero, allowing for skew and fat tails.
pub fn psr(x: &[f64]) -> f64 {
    let (m, s) = (mean(x), var(x).sqrt());
    let sr = sharpe(x);
    if sr == 0.0 {
        return 0.5;
    }
    let mom = |k: i32| x.iter().map(|v| ((v - m) / s).powi(k)).sum::<f64>() / x.len() as f64;
    let v = (1.0 - mom(3) * sr + (mom(4) - 1.0) / 4.0 * sr * sr).max(1e-12);
    norm_cdf(sr * (x.len() as f64 - 1.0).sqrt() / v.sqrt())
}

/// How often the in-sample winner lands in the bottom half out of sample, over all splits of 12 blocks.
pub fn pbo(r: &[&[f64]]) -> f64 {
    let k = r.len();
    if k < 2 || r[0].len() < 120 {
        return f64::NAN;
    }
    let len = r[0].len() / 12;
    let off = r[0].len() - 12 * len;
    let sums: Vec<[(f64, f64); 12]> = r
        .iter()
        .map(|x| std::array::from_fn(|b| x[off + b * len..off + (b + 1) * len].iter().fold((0.0, 0.0), |a, v| (a.0 + v, a.1 + v * v))))
        .collect();
    let n = 6.0 * len as f64;
    let sr = |s: &[(f64, f64); 12], mask: u32| {
        let (a, b) = (0..12).filter(|i| mask >> i & 1 == 1).fold((0.0, 0.0), |q, i| (q.0 + s[i].0, q.1 + s[i].1));
        let mu = a / n;
        mu / (b / n - mu * mu).max(1e-18).sqrt()
    };
    let (mut bad, mut all) = (0, 0);
    for mask in 0u32..4096 {
        if mask.count_ones() != 6 {
            continue;
        }
        let best = (0..k).map(|i| (i, sr(&sums[i], mask))).fold((0, f64::NEG_INFINITY), |a, b| if b.1 > a.1 { b } else { a }).0;
        let out: Vec<f64> = sums.iter().map(|s| sr(s, !mask & 4095)).collect();
        let below = out.iter().filter(|v| **v < out[best]).count() as f64;
        let ties = out.iter().filter(|v| **v == out[best]).count() as f64 - 1.0;
        if (below + 0.5 * ties + 1.0) / (k as f64 + 1.0) <= 0.5 {
            bad += 1;
        }
        all += 1;
    }
    bad as f64 / all as f64
}

impl Lab {
    /// `returns` is the file that `northbook.terminal.export_app` writes.
    pub fn load(returns: Option<&Path>) -> Lab {
        let mut l: Lab = serde_json::from_slice(include_bytes!("../assets/lab.json")).expect("embedded results");
        l.real = serde_json::from_slice(include_bytes!("../assets/real.json")).expect("embedded results on real data");
        if let Some(raw) = returns.and_then(|p| std::fs::read(p).ok()) {
            l.daily = l.read(&raw);
        }
        l
    }

    /// What the study found, in one line.
    pub fn finding(&self) -> String {
        let words = |n: usize| match n {
            0 => "None".to_string(),
            1 => "One".into(),
            n => n.to_string(),
        };
        let count = |f: fn(&Idea) -> bool| self.ideas.iter().filter(|i| f(i)).count();
        let (passed, kept) = (count(|i| i.official.vault.is_some()), count(|i| i.official.verdict == "accepted"));
        let rest = if passed > 0 { format!(" {} survived the held-back years.", words(kept)) } else { String::new() };
        format!("{} of {} ideas passed research.{rest}", words(passed), self.ideas.len())
    }

    /// Take in every day's returns. False if they don't belong to these results.
    fn read(&mut self, raw: &[u8]) -> bool {
        let days = self.dates.len() + self.ideas.iter().map(|i| 2 * i.days).sum::<usize>();
        if raw.len() != 8 * days + self.split - self.start {
            return false;
        }
        let mut at = 0;
        let mut take = |n: usize| -> Vec<f64> {
            let v = raw[at..at + 8 * n].chunks_exact(8).map(|c| f64::from_le_bytes(c.try_into().unwrap())).collect();
            at += 8 * n;
            v
        };
        self.market = take(self.dates.len());
        for i in &mut self.ideas {
            i.gross = take(i.days);
            i.cost = take(i.days);
        }
        self.regime = raw[at..].to_vec();
        let j = self.official();
        self.ideas.iter().enumerate().all(|(i, d)| (sharpe(&self.net(i, j.costs, j.hedge, j.carry)[j.from..j.to]) * YEAR.sqrt() - d.official.sharpe).abs() < 1e-3)
    }

    pub fn official(&self) -> Judge {
        Judge { costs: 1.0, hedge: Hedge::Trailing, carry: 0.0, luck: 0.95, regimes: 2, pbo: 0.20, from: self.start, to: self.split, winners_only: false }
    }

    /// Daily returns after costs and the chosen market hedge.
    pub fn net(&self, i: usize, costs: f64, hedge: Hedge, carry: f64) -> Vec<f64> {
        let d = &self.ideas[i];
        let x: Vec<f64> = d.gross.iter().zip(&d.cost).map(|(g, c)| g - costs * c).collect();
        let m = &self.market[..x.len()];
        let beta: Vec<f64> = match hedge {
            Hedge::None => return x,
            Hedge::Fixed => {
                let (a, b) = (&x[self.start..self.split], &m[self.start..self.split]);
                let (ma, mb) = (mean(a), mean(b));
                let c = a.iter().zip(b).map(|(p, q)| (p - ma) * (q - mb)).sum::<f64>() / b.iter().map(|q| (q - mb) * (q - mb)).sum::<f64>();
                vec![c; x.len()]
            }
            Hedge::Trailing => {
                let run = |f: &dyn Fn(usize) -> f64| {
                    let mut c = vec![0.0];
                    for t in 0..x.len() {
                        c.push(c[t] + f(t));
                    }
                    c
                };
                let (sx, sm, sxm, smm) = (run(&|t| x[t]), run(&|t| m[t]), run(&|t| x[t] * m[t]), run(&|t| m[t] * m[t]));
                let n = 252.0;
                (0..x.len())
                    .map(|t| {
                        if t < 254 {
                            return 0.0;
                        }
                        let (a, b) = (t - 253, t - 1);
                        let (mx, mm) = ((sx[b] - sx[a]) / n, (sm[b] - sm[a]) / n);
                        ((sxm[b] - sxm[a]) / n - mx * mm) / ((smm[b] - smm[a]) / n - mm * mm)
                    })
                    .collect()
            }
        };
        (0..x.len()).map(|t| x[t] - beta[t] * m[t] - beta[t].abs() * carry / YEAR).collect()
    }

    pub fn judge(&self, j: &Judge) -> Verdict {
        let (a, b) = (j.from, j.to);
        let nets: Vec<Vec<f64>> = (0..self.ideas.len()).filter(|_| self.daily).map(|i| self.net(i, j.costs, j.hedge, j.carry)).collect();
        let bar = sorted(&self.bar);
        let measure = |(i, d): (usize, &Idea)| {
            let Some(n) = nets.get(i) else {
                let o = &d.official;
                return (o.sharpe, o.double_cost, o.regimes, o.cost_year);
            };
            let double = sharpe(&self.net(i, 2.0 * j.costs, j.hedge, j.carry)[a..b]) * YEAR.sqrt();
            let regimes = (0..3u8)
                .filter(|s| {
                    let v: Vec<f64> = (a..b).filter(|t| self.regime[t - self.start] == *s).map(|t| n[t]).collect();
                    v.len() > 60 && sharpe(&v) > 0.0
                })
                .count();
            (sharpe(&n[a..b]) * YEAR.sqrt(), double, regimes, j.costs * mean(&d.cost[a..b]) * YEAR)
        };
        let mut rows: Vec<Row> = self
            .ideas
            .iter()
            .enumerate()
            .map(measure)
            .map(|(sharpe, double, regimes, cost_year)| {
                let luck = bar.iter().filter(|v| **v < sharpe).count() as f64 / bar.len() as f64;
                Row { sharpe, luck, double, regimes, cost_year, ok: [luck >= j.luck, double > 0.0, regimes >= j.regimes, true], pass: false }
            })
            .collect();
        let pool: Vec<&[f64]> = nets.iter().zip(&rows).filter(|(_, r)| !j.winners_only || r.sharpe > 0.0).map(|(n, _)| &n[a..b]).collect();
        let (p, of) = if self.daily { (pbo(&pool), pool.len()) } else { (self.pbo, rows.len()) };
        for r in &mut rows {
            r.ok[3] = !(p > j.pbo);
            r.pass = r.ok.iter().all(|v| *v);
        }
        Verdict { rows, pbo: p, pbo_of: of, bar: quantile(&bar, j.luck) }
    }

    /// Running total of returns at 10% volatility from `from`, sampled weekly: (day index, total).
    pub fn curve(&self, i: usize, j: &Judge) -> Vec<(usize, f64)> {
        if !self.daily {
            return vec![];
        }
        let n = self.net(i, j.costs, j.hedge, j.carry);
        let s = (var(&n[self.start..self.split]) * YEAR).sqrt().max(1e-9) / 0.10;
        let mut c = 0.0;
        (self.start..n.len())
            .filter_map(|t| {
                c += n[t] / s;
                ((t - self.start) % 5 == 0).then_some((t, c))
            })
            .collect()
    }
}
