//! Sell a large position many times over in simulated markets, three ways.

use crate::math::*;
use crate::models::{Schedule, schedule};
use crate::sim::{Shock, Sim};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::Sender;

pub const NAMES: [&str; 3] = ["All at once", "Even slices", "Your plan"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Plan {
    pub lots: f64,
    pub minutes: f64,
    /// Kappa times the horizon. 2 is Almgren-Chriss as tested; 0 is even slices.
    pub urgency: f64,
    pub shock: bool,
    pub runs: usize,
}

impl Plan {
    pub fn schedule(&self, sigma: f64, eta: f64) -> Schedule {
        schedule(self.lots, 60.0 * self.minutes, 40, sigma, eta, self.urgency)
    }
    /// Whole-lot child sales for each method, as (seconds, lots), starting five minutes in.
    pub fn orders(&self, sigma: f64, eta: f64) -> [Vec<(f64, f64)>; 3] {
        let cut = |s: &[f64]| {
            let (mut c, mut last, mut out) = (0.0, 0.0, vec![]);
            for (k, v) in s.iter().enumerate() {
                c += v;
                let r = f64::round_ties_even(c);
                if r > last {
                    out.push((300.0 + k as f64 * 60.0 * self.minutes / 40.0, -(r - last)));
                }
                last = r;
            }
            out
        };
        [vec![(300.0, -self.lots)], cut(&[self.lots / 40.0; 40]), cut(&self.schedule(sigma, eta).slices)]
    }
}

/// One sale: dollars lost against the arrival price, raw and with the drift of fair value removed.
fn sell(seed: u32, end: f64, shock: bool, orders: &[(f64, f64)]) -> (f64, f64) {
    let sh = if shock { Shock::liquidity(600.0, 300.0) } else { Shock::NONE };
    let jump = |t: f64| if shock && t >= 600.0 { sh.jump } else { 0.0 };
    let mut s = Sim::new(end, seed, 1.0, sh.clone());
    let (mut j, mut mid, mut fair) = (0, s.book.mid(), s.fair);
    let (mut arrive, mut f0, mut raw, mut adj) = (0.0, 0.0, 0.0, 0.0);
    while j < orders.len() {
        let Some(e) = s.next(Some(orders[j])) else { break };
        if let Some(px) = e.own {
            let f = fair - jump(orders[j].0);
            if j == 0 {
                (arrive, f0) = (mid, f);
            }
            let n = orders[j].1.abs();
            raw += n * (arrive - px);
            adj += n * (arrive - px) - n * (f0 - f);
            j += 1;
        }
        (mid, fair) = (e.book.mid(), e.fair);
    }
    (raw, adj)
}

#[derive(Clone, Debug)]
pub struct Outcome {
    pub mean: f64,
    pub se: f64,
    pub sd: f64,
    pub worst: f64,
    pub all: Vec<f64>,
}

#[derive(Default)]
pub struct Job {
    pub done: AtomicUsize,
    pub stop: AtomicBool,
}

/// Run every method on the same simulated days. Sends the result once unless stopped.
pub fn run(plan: Plan, sigma: f64, eta: f64, job: Arc<Job>, tx: Sender<(Plan, [Outcome; 3])>, wake: impl Fn() + Send + Sync + 'static) {
    let orders = Arc::new(plan.orders(sigma, eta));
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).div_ceil(2);
    let next = Arc::new(AtomicUsize::new(0));
    std::thread::spawn(move || {
        let parts: Vec<Vec<(usize, [(f64, f64); 3])>> = std::thread::scope(|sc| {
            let hs: Vec<_> = (0..threads)
                .map(|_| {
                    sc.spawn(|| {
                        let mut out = vec![];
                        loop {
                            let i = next.fetch_add(1, Relaxed);
                            if i >= plan.runs || job.stop.load(Relaxed) {
                                return out;
                            }
                            let end = 60.0 * plan.minutes + 900.0;
                            out.push((i, std::array::from_fn(|k| sell(5000 + i as u32, end, plan.shock, &orders[k]))));
                            job.done.fetch_add(1, Relaxed);
                            wake();
                        }
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        if job.stop.load(Relaxed) {
            return;
        }
        let mut z: Vec<_> = parts.into_iter().flatten().collect();
        z.sort_by_key(|q| q.0);
        let res = std::array::from_fn(|k| {
            let raw: Vec<f64> = z.iter().map(|q| q.1[k].0).collect();
            let adj: Vec<f64> = z.iter().map(|q| q.1[k].1).collect();
            let mut s = sorted(&raw);
            s.reverse();
            let n = raw.len() as f64;
            Outcome { mean: mean(&adj), se: (var(&adj) / n).sqrt(), sd: var(&raw).sqrt(), worst: mean(&s[..((0.025 * n).ceil() as usize).max(1)]), all: raw }
        });
        let _ = tx.send((plan, res));
        wake();
    });
}
