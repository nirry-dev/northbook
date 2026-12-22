//! Runs recorded days through the desk's models and writes what they said, second by second.
//!
//!   cargo run --release --bin replay -- <output folder> <tape.nbt>...
//!
//! One file per tape: rows of 32-bit floats in the order of COLUMNS, from the first second after 9:30.
//! The second maker runs without the stress rule, so the two can be compared. GAMMA and LOTS in the
//! environment change that second maker.

use northbook::engine::{Engine, Maker};
use northbook::tape::{Tape, Tick};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

const COLUMNS: &str = "t bid ask qb qa px ofi flow level alpha fr2 stress sigma gate_q gate_net gate_fees gate_fills free_q free_net free_fees free_fills hawkes kyle ofi_r2 ofi_next_r2 half_life noise es edge maker_bid maker_ask";

fn run(tape: Tape, mine: Maker) -> (Vec<f32>, f64) {
    let t0 = std::time::Instant::now();
    let (mut e, mut out): (Option<Engine>, Vec<f32>) = (None, Vec::with_capacity(23400 * 31));
    let mut done = 0;
    let record = |e: &Engine, done: &mut usize, out: &mut Vec<f32>| {
        while *done < e.now {
            *done += 1;
            let k = e.now - *done;
            if k >= e.h.mid.len() {
                continue;
            }
            let b = e.book.unwrap();
            let g = e.garch.as_ref();
            let row = [
                *done as f64, b.pb, b.pa, b.qb, b.qa, e.h.px.back(k), e.h.ofi.back(k), e.h.flow.back(k), e.h.level.back(k), e.h.alpha.back(k), e.fr2, e.state[2], e.var.sqrt(),
                e.base.q, e.base.net(b.mid()), e.base.fees, e.base.fills.len() as f64, e.mine.q, e.mine.net(b.mid()), e.mine.fees, e.mine.fills.len() as f64,
                e.hawkes.as_ref().map_or(f64::NAN, |h| h.branching()), e.kyle.b, e.ofi.r2, e.ofi_next.r2, g.map_or(f64::NAN, |g| g.half_life()), e.level.map_or(f64::NAN, |l| l.r.sqrt()),
                e.tail.as_ref().map_or(f64::NAN, |t| t.es), e.raw.m, e.quotes.bid.unwrap_or(f64::NAN), e.quotes.ask.unwrap_or(f64::NAN),
            ];
            out.extend(row.map(|v| v as f32));
        }
    };
    for (t, tick) in tape {
        match tick {
            Tick::Quote(b) => {
                let e = e.get_or_insert_with(|| Engine::new(mine, vec![], b.mid()));
                // Close the seconds before this event with the quote that stood then.
                e.advance(t);
                record(e, &mut done, &mut out);
                e.quote(t, b);
            }
            Tick::Trade { px, lots } => {
                if let Some(e) = &mut e {
                    e.advance(t);
                    record(e, &mut done, &mut out);
                    e.trade(t, px, lots);
                }
            }
        }
    }
    (out, t0.elapsed().as_secs_f64())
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
    let (next, say) = (AtomicUsize::new(0), Mutex::new(std::io::stdout()));
    std::thread::scope(|s| {
        for _ in 0..12.min(files.len()) {
            s.spawn(|| {
                while let Some(f) = files.get(next.fetch_add(1, Relaxed)) {
                    let line = match Tape::open(f) {
                        Ok(t) => {
                            let h = t.head.clone();
                            let (rows, secs) = run(t, mine);
                            let bytes: Vec<u8> = rows.iter().flat_map(|v| v.to_le_bytes()).collect();
                            let name = f.file_stem().unwrap().to_string_lossy();
                            std::fs::write(folder.join(format!("{name}.f32")), bytes).unwrap();
                            format!("{} {} {} seconds in {secs:.1} s", h.symbol, h.day, rows.len() / COLUMNS.split(' ').count())
                        }
                        Err(e) => e,
                    };
                    let _ = writeln!(say.lock().unwrap(), "{line}");
                }
            });
        }
    });
}
