//! Runs recorded days through the desk's models and writes what they said, second by second.
//!
//!   cargo run --release --bin replay -- <output folder> <tape.nbt>...
//!
//! For each tape: `.f32`, rows of 32-bit floats in the order of COLUMNS, one for every second since 9:30 that had prices;
//! `.fills`, the second maker's fills (second, side, price, lots, fee); `.sales`, the desk's rolling sales that ended
//! (second it began, lots, cost and margin the plan gave, dollars it brought, mid price at its start).
//! The second maker runs without the stress rule, so the two can be compared. GAMMA and LOTS in the environment change
//! it. `pause0` to `pause5` are the result of the default maker with its pauses moved round the day in six equal steps.

use northbook::engine::{Engine, Maker, Shadow, View, far};
use northbook::tape::{Tape, Tick};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const COLUMNS: &str = "t bid ask qb qa px ofi flow level alpha fit stress sigma gate_q gate_net gate_fees gate_fills free_q free_net free_fees free_fills hawkes kyle ofi_r2 ofi_next_r2 half_life noise es edge maker_bid maker_ask \
line band rate_b rate_s buys sells ofi_b edge_n edge_b f0 f1 f2 f3 next_b next_s pause0 pause1 pause2 pause3 pause4 pause5";
const SHIFTS: usize = 6;
const BASE: usize = 46;

struct Day {
    rows: Vec<f32>,
    views: Vec<Option<View>>,
    fills: Vec<f32>,
    sales: Vec<f32>,
    fee: f64,
}

fn run(tape: Tape, mine: Maker) -> Day {
    let mut e: Option<Engine> = None;
    let mut o = Day { rows: Vec::with_capacity(23400 * (BASE + SHIFTS)), views: vec![], fills: vec![], sales: vec![], fee: 0.0 };
    let mut sold = -1.0;
    // One second at a time, so that each row holds what was known in its own second.
    let mut step = |e: &mut Engine, t: f64, o: &mut Day| {
        while (e.now + 1) as f64 <= t {
            e.advance((e.now + 1) as f64);
            let Some(b) = e.book else { continue };
            let (last, f) = (|s: &northbook::engine::Series| s.last(), e.signals());
            let came = |m: usize| e.trades.iter().rev().take_while(|q| q.0 > (e.now - 1) as f64).filter(|q| q.1 == m).count() as f64;
            let next = e.hawkes.as_ref().map_or([f64::NAN; 2], |h| h.expected([last(&e.h.lb), last(&e.h.ls)], 1.0));
            let row = [
                e.now as f64, b.pb, b.pa, b.qb, b.qa, last(&e.h.px), last(&e.h.ofi), last(&e.h.flow), last(&e.h.level), last(&e.h.alpha), e.fit() as f64, e.state[2], e.var.sqrt(),
                e.base.q, e.base.net(b.mid()), e.base.fees, e.base.fills.len() as f64, e.mine.q, e.mine.net(b.mid()), e.mine.fees, e.mine.fills.len() as f64,
                e.hawkes.as_ref().map_or(f64::NAN, |h| h.branching()), e.kyle.b, e.ofi.r2, e.ofi_next.r2, e.garch.as_ref().map_or(f64::NAN, |g| g.half_life()), e.level.map_or(f64::NAN, |l| l.r.sqrt()),
                e.tail.as_ref().map_or(f64::NAN, |t| t.es), e.raw.m, e.quotes.bid.unwrap_or(f64::NAN), e.quotes.ask.unwrap_or(f64::NAN),
                e.tail.as_ref().map_or(f64::NAN, |t| t.var), last(&e.h.band), last(&e.h.lb), last(&e.h.ls), came(0), came(1), e.ofi.b, e.raw.n as f64, e.raw.b, f[0], f[1], f[2], f[3], next[0], next[1],
            ];
            assert_eq!(row.len(), BASE);
            o.rows.extend(row.map(|v| v as f32));
            o.rows.extend([f32::NAN; SHIFTS]);
            o.views.push(e.view);
            if let Some(s) = e.sale.as_ref().filter(|s| s.done == s.plan.slices.len() && s.t0 != sold) {
                sold = s.t0;
                o.sales.extend([s.t0, s.x, s.expect, s.plan.sd, s.cash, s.arrive].map(|v| v as f32));
            }
        }
    };
    for (t, tick) in tape {
        match tick {
            Tick::Quote(b) => {
                let e = e.get_or_insert_with(|| Engine::new(mine, vec![], b.mid()));
                // Close the seconds before this event with the quote that stood then.
                step(e, t, &mut o);
                e.quote(t, b);
            }
            Tick::Trade { px, lots } => {
                if let Some(e) = &mut e {
                    step(e, t, &mut o);
                    e.trade(t, px, lots);
                }
            }
        }
    }
    if let Some(e) = e {
        o.fee = e.fees_on_sale();
        o.fills = e.mine.fills.iter().flat_map(|f| [f.t, f.side, f.px, f.lots, f.fee].map(|v| v as f32)).collect();
    }
    o
}

/// The default maker again, `SHIFTS` times, each told of stress that came at another time of day.
fn shams(tape: Tape, o: &mut Day) {
    let on: Vec<usize> = (0..o.views.len()).filter(|i| o.views[*i].is_some()).collect();
    let (Some(&a), Some(&z)) = (on.first(), on.last()) else { return };
    let (n, d) = (z + 1 - a, Maker::default());
    let mut s = vec![Shadow::new(o.fee); SHIFTS];
    let (mut book, mut row, mut now): (Option<northbook::sim::Book>, usize, usize) = (None, 0, 0);
    let mut step = |s: &mut Vec<Shadow>, book: &Option<northbook::sim::Book>, t: f64, o: &mut Day| {
        while (now + 1) as f64 <= t {
            now += 1;
            let Some(b) = book else { continue };
            for (j, s) in s.iter_mut().enumerate() {
                if let Some(v) = o.views[row] {
                    let calm = o.views[a + (row - a + j * n / SHIFTS) % n].unwrap().calm;
                    let q = d.quotes(s.q, &View { calm, ..v });
                    s.ask_for(now as f64, q.bid, q.ask, d.lots);
                }
                o.rows[row * (BASE + SHIFTS) + BASE + j] = s.net(b.mid()) as f32;
            }
            row += 1;
        }
    };
    for (t, tick) in tape {
        step(&mut s, &book, t, o);
        match tick {
            Tick::Quote(b) => {
                if let Some(old) = book {
                    s.iter_mut().for_each(|s| s.quote(t, &old, &b));
                }
                book = Some(b);
            }
            Tick::Trade { px, lots } => {
                let Some(b) = book else { continue };
                if px != b.mid() && !far(&b, px) {
                    s.iter_mut().for_each(|s| s.trade(t, &b, (px > b.mid()) as usize, lots));
                }
            }
        }
    }
}

fn save(folder: &Path, name: String, v: &[f32]) {
    std::fs::write(folder.join(name), v.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<u8>>()).unwrap();
}

fn main() {
    let mut a = std::env::args().skip(1);
    let folder = PathBuf::from(a.next().expect("an output folder"));
    let files: Vec<PathBuf> = a.map(PathBuf::from).collect();
    let set = |name: &str, or: f64| std::env::var(name).map_or(or, |v| v.parse().expect("a number"));
    let base = Maker::default();
    let mine = Maker { gate: false, gamma: set("GAMMA", base.gamma), lots: set("LOTS", base.lots), ..base };
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("columns.txt"), COLUMNS).unwrap();
    assert_eq!(COLUMNS.split(' ').count(), BASE + SHIFTS);
    let (next, say) = (AtomicUsize::new(0), Mutex::new(std::io::stdout()));
    std::thread::scope(|s| {
        for _ in 0..12.min(files.len()) {
            s.spawn(|| {
                while let Some(f) = files.get(next.fetch_add(1, Relaxed)) {
                    let t0 = std::time::Instant::now();
                    let line = match Tape::open(f).and_then(|t| Ok((t, Tape::open(f)?))) {
                        Ok((t, again)) => {
                            let h = t.head.clone();
                            let mut d = run(t, mine);
                            shams(again, &mut d);
                            let name = f.file_stem().unwrap().to_string_lossy();
                            save(&folder, format!("{name}.fills"), &d.fills);
                            save(&folder, format!("{name}.sales"), &d.sales);
                            save(&folder, format!("{name}.f32"), &d.rows);
                            format!("{} {} {} seconds in {:.1} s", h.symbol, h.day, d.rows.len() / (BASE + SHIFTS), t0.elapsed().as_secs_f64())
                        }
                        Err(e) => e,
                    };
                    let _ = writeln!(say.lock().unwrap(), "{line}");
                }
            });
        }
    });
}
