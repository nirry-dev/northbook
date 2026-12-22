//! Orders for one of the lab's daily ideas: what it wants to hold after the next open, against what the
//! paper account holds. northbook/lab/signal.py writes the file this reads.

use crate::orders::{Orders, Price, Signal, State};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{Receiver, channel};

#[derive(Deserialize, Clone, Debug)]
pub struct Idea {
    pub id: String,
    pub family: String,
    pub claim: String,
    pub verdict: String,
    /// Share of the capital in each fund, negative when short.
    pub weights: BTreeMap<String, f64>,
}

#[derive(Deserialize, Clone, Debug)]
pub struct Daily {
    /// The close the ideas used, and the session their orders are for. Both YYYY-MM-DD.
    pub asof: String,
    pub trade_on: String,
    pub close: BTreeMap<String, f64>,
    pub ideas: Vec<Idea>,
}

/// The lab folder this program was built from, while it is still there.
pub fn lab() -> Option<PathBuf> {
    let d = Path::new(env!("CARGO_MANIFEST_DIR")).parent()?.to_path_buf();
    d.join("northbook/lab/signal.py").exists().then_some(d)
}

/// Have the lab fetch new prices and work the ideas out again. Sends each line it prints, then how it ended.
pub fn update(lab: PathBuf, wake: impl Fn() + Send + 'static) -> Receiver<Result<String, Option<String>>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        const NO_WINDOW: u32 = 0x0800_0000;
        let run = Command::new(lab.join(".venv/Scripts/python.exe")).args(["-m", "northbook.lab.signal", "--update"]).current_dir(&lab).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(NO_WINDOW).spawn();
        let end = match run {
            Err(e) => Some(format!("Could not start the lab's Python: {e}")),
            Ok(mut c) => {
                let err = c.stderr.take().map(|mut e| std::thread::spawn(move || { let mut s = String::new(); let _ = e.read_to_string(&mut s); s }));
                for l in c.stdout.take().into_iter().flat_map(|o| BufReader::new(o).lines()).map_while(Result::ok) {
                    let _ = tx.send(Ok(l));
                    wake();
                }
                let err = err.and_then(|e| e.join().ok()).unwrap_or_default();
                let ok = c.wait().is_ok_and(|s| s.success());
                (!ok).then(|| err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("The lab stopped without saying why").trim().to_string())
            }
        };
        let _ = tx.send(Err(end));
        wake();
    });
    rx
}

pub struct Line {
    pub symbol: String,
    pub want: f64,
    pub have: f64,
    pub close: f64,
}

impl Line {
    /// Whole shares only: a fraction can be held, but not traded here.
    pub fn trade(&self) -> f64 {
        (self.want - self.have).trunc()
    }
}

/// Room around the last close for the opening price.
const COLLAR: f64 = 0.01;
/// Leave a holding alone when it is off by less than this share of the capital. The lab does the same.
const BAND: f64 = 0.005;

impl Daily {
    pub fn load(path: Option<PathBuf>) -> Option<Daily> {
        let d: Daily = serde_json::from_slice(&std::fs::read(path?).ok()?).ok()?;
        let day = |s: &str| s.len() == 10 && s.is_ascii();
        (day(&d.asof) && day(&d.trade_on) && d.close.values().all(|v| *v > 0.0) && d.ideas.iter().all(|i| i.weights.iter().all(|w| w.1.is_finite() && d.close.contains_key(w.0)))).then_some(d)
    }

    /// Every fund the idea wants or the account holds, whole shares.
    pub fn lines(&self, idea: &Idea, capital: f64, orders: &Orders) -> Vec<Line> {
        self.close.iter().filter_map(|(s, c)| {
            let want = (idea.weights.get(s).copied().unwrap_or(0.0) * capital / c).round();
            let have = orders.exposure(s);
            (want != 0.0 || have != 0.0).then(|| Line { symbol: s.clone(), want, have, close: *c })
        }).collect()
    }

    fn trades(&self, idea: &Idea, capital: f64, orders: &Orders) -> Vec<Line> {
        self.lines(idea, capital, orders).into_iter().filter(|l| l.trade() != 0.0 && (l.want == 0.0 || l.trade().abs() * l.close >= BAND * capital)).collect()
    }

    /// Put the idea's orders in the waiting list, sales first. Returns how many, or none before the account's positions are known.
    pub fn prepare(&self, idea: &Idea, capital: f64, orders: &mut Orders) -> Option<usize> {
        if !orders.positions_in {
            return None;
        }
        for k in orders.list.iter().filter(|o| o.state == State::Waiting && o.basket.is_some()).map(|o| o.key.clone()).collect::<Vec<_>>() {
            orders.set(&k, State::Skipped, "Replaced by newer orders");
        }
        let mut t = self.trades(idea, capital, orders);
        t.sort_by(|a, b| a.trade().total_cmp(&b.trade()));
        for l in &t {
            let s = Signal { symbol: l.symbol.clone(), shares: l.trade(), why: format!("{}: {}", idea.family, idea.claim), price: Price::Close, bid: l.close, ask: l.close, edge: None };
            let k = orders.add(&s, limit(l), State::Waiting, Some((idea.id.clone(), self.trade_on.clone())));
            let mut o = orders.find(&k).unwrap().clone();
            o.from = Some(l.have);
            // Say what stands in its way now, but let the user fix the limit or the connection and try again.
            o.note = orders.refuse(&o).unwrap_or_default();
            orders.save(&o);
            *orders.find(&k).unwrap() = o;
        }
        Some(t.len())
    }

    /// The same orders as a file TWS can import: File, Import, Basket.
    pub fn basket(&self, idea: &Idea, capital: f64, orders: &Orders, dir: &Path) -> std::io::Result<PathBuf> {
        let mut out = String::from("Action,Quantity,Symbol,SecType,Exchange,Currency,TimeInForce,OrderType,LmtPrice,OutsideRth,BasketTag\n");
        for l in self.trades(idea, capital, orders) {
            out += &format!("{},{},{},STK,SMART,USD,DAY,LMT,{:.2},FALSE,NB-{}-{}\n", if l.trade() > 0.0 { "BUY" } else { "SELL" }, l.trade().abs(), l.symbol, limit(&l), idea.id, self.trade_on);
        }
        std::fs::create_dir_all(dir)?;
        let f = dir.join(format!("basket-{}-{}.csv", self.trade_on, idea.id));
        std::fs::write(&f, out)?;
        Ok(f)
    }
}

fn limit(l: &Line) -> f64 {
    let v = l.close * if l.trade() > 0.0 { 1.0 + COLLAR } else { 1.0 - COLLAR };
    (v * 100.0).round() / 100.0
}
