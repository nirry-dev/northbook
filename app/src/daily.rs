//! Orders for one of the lab's daily ideas: what it wants to hold after the next open, against what the
//! paper account holds. northbook/lab/signal.py writes the file this reads.

use crate::fmt;
use crate::orders::{Orders, Price, Signal, State};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read};
use std::ops::Deref;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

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

/// A run of the lab: each line it prints, then how it ended. It stops when this is dropped, or a download could go on for
/// an hour after the window has closed.
pub struct Update {
    lines: Receiver<Result<String, Option<String>>>,
    lab: Arc<Mutex<Option<Child>>>,
}

impl Deref for Update {
    type Target = Receiver<Result<String, Option<String>>>;
    fn deref(&self) -> &Self::Target {
        &self.lines
    }
}

impl Drop for Update {
    fn drop(&mut self) {
        if let Some(c) = self.lab.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            let _ = c.kill();
        }
    }
}

/// Have the lab fetch new prices and work the ideas out again.
pub fn update(lab: PathBuf, wake: impl Fn() + Send + 'static) -> Update {
    start(Command::new(lab.join(".venv/Scripts/python.exe")).args(["-m", "northbook.lab.signal", "--update"]).current_dir(&lab), wake)
}

pub fn start(what: &mut Command, wake: impl Fn() + Send + 'static) -> Update {
    const NO_WINDOW: u32 = 0x0800_0000;
    let (tx, lines) = channel();
    // Python writes in the computer's old character set unless told otherwise, and stops at a letter that is not in it.
    let run = what.env("PYTHONUTF8", "1").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(NO_WINDOW).spawn();
    let (mut out, mut err, mut end, mut child) = (None, None, None, None);
    match run {
        Err(e) => end = Some(format!("Could not start the lab's Python: {e}")),
        Ok(mut c) => (out, err, child) = (c.stdout.take(), c.stderr.take(), Some(c)),
    }
    let lab = Arc::new(Mutex::new(child));
    let mine = lab.clone();
    std::thread::spawn(move || {
        let text = |b: &[u8]| String::from_utf8_lossy(b).trim().to_string();
        // Read side by side, or a full pipe of errors would stop it.
        let err = err.map(|mut e| std::thread::spawn(move || { let mut b = vec![]; let _ = e.read_to_end(&mut b); b }));
        for l in out.into_iter().flat_map(|o| BufReader::new(o).split(b'\n')).map_while(Result::ok) {
            let _ = tx.send(Ok(text(&l)));
            wake();
        }
        let err = text(&err.and_then(|e| e.join().ok()).unwrap_or_default());
        if let Some(c) = mine.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
            end = (!c.wait().is_ok_and(|s| s.success())).then(|| err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("The lab stopped without saying why").trim().to_string());
        }
        let _ = tx.send(Err(end));
        wake();
    });
    Update { lines, lab }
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

    /// "Buy 28 XLB", "Sell all 10 SPY".
    pub fn says(&self) -> String {
        let t = self.trade();
        format!("{} {}{} {}", if t > 0.0 { "Buy" } else { "Sell" }, if self.want == 0.0 && self.have > 0.0 { "all " } else { "" }, fmt::num(t.abs(), 0), self.symbol)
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

    /// Why its orders can't be made any more at this time, or none: they were for one day's open.
    pub fn over(&self, at: i64) -> Option<String> {
        let t = crate::broker::new_york(at);
        let day = t.date().to_string();
        (self.trade_on < day || self.trade_on == day && t.hour() >= 16).then(|| format!("These orders were for {}, which has passed. Press Update for new ones", fmt::date(&self.trade_on)))
    }

    /// Every fund the idea wants or the account holds, whole shares.
    pub fn lines(&self, idea: &Idea, capital: f64, orders: &Orders) -> Vec<Line> {
        self.close.iter().filter_map(|(s, c)| {
            let want = (idea.weights.get(s).copied().unwrap_or(0.0) * capital / c).round();
            let have = orders.exposure(s);
            (want != 0.0 || have != 0.0).then(|| Line { symbol: s.clone(), want, have, close: *c })
        }).collect()
    }

    /// The orders it takes to get there, without holdings that are only a little off.
    pub fn trades(&self, idea: &Idea, capital: f64, orders: &Orders) -> Vec<Line> {
        self.lines(idea, capital, orders).into_iter().filter(|l| l.trade() != 0.0 && (l.want == 0.0 || l.trade().abs() * l.close >= BAND * capital)).collect()
    }

    /// Put the idea's orders in the waiting list, sales first. Returns how many, or why it can't.
    pub fn prepare(&self, idea: &Idea, capital: f64, orders: &mut Orders, at: i64) -> Result<usize, String> {
        if let Some(why) = self.over(at) {
            return Err(why);
        }
        if !orders.positions_in {
            return Err("Connect the paper account first. The orders start from what it holds".into());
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
        Ok(t.len())
    }

    /// The same orders as a file TWS can import: File, Import, Basket.
    pub fn basket(&self, idea: &Idea, capital: f64, orders: &Orders, dir: &Path, at: i64) -> Result<PathBuf, String> {
        if let Some(why) = self.over(at) {
            return Err(why);
        }
        let mut out = String::from("Action,Quantity,Symbol,SecType,Exchange,Currency,TimeInForce,OrderType,LmtPrice,OutsideRth,BasketTag\n");
        for l in self.trades(idea, capital, orders) {
            out += &format!("{},{},{},STK,SMART,USD,DAY,LMT,{:.2},FALSE,NB-{}-{}\n", if l.trade() > 0.0 { "BUY" } else { "SELL" }, l.trade().abs(), l.symbol, limit(&l), idea.id, self.trade_on);
        }
        let f = dir.join(format!("basket-{}-{}.csv", self.trade_on, idea.id));
        std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&f, out)).map_err(|e| format!("Could not save it: {e}"))?;
        Ok(f)
    }
}

fn limit(l: &Line) -> f64 {
    let v = l.close * if l.trade() > 0.0 { 1.0 + COLLAR } else { 1.0 - COLLAR };
    (v * 100.0).round() / 100.0
}
