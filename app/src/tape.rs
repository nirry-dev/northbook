//! A recorded market day: one stock's quotes and trades on IEX, packed by northbook/collect/tape.py.

use crate::sim::Book;
use serde::Deserialize;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

#[derive(Deserialize, Clone, Debug, PartialEq)]
pub struct Head {
    pub symbol: String,
    pub day: String,
    pub quotes: usize,
    pub trades: usize,
    /// Seconds after midnight, New York time, when the tape begins.
    pub start: f64,
    pub credit: String,
}

#[derive(Clone, Copy, Debug)]
pub enum Tick {
    Quote(Book),
    Trade { px: f64, lots: f64 },
}

/// Plays a tape from its beginning. Cloning is cheap.
#[derive(Clone)]
pub struct Tape {
    pub head: Head,
    data: Arc<Vec<u8>>,
    at: usize,
    us: u64,
    last: [i64; 3],
}

/// 1/100 of a cent to cents, and shares to lots of 100.
const CENTS: f64 = 0.01;

fn split(raw: &[u8]) -> Option<(Head, &[u8])> {
    let n = u32::from_le_bytes(raw.get(4..8)?.try_into().ok()?) as usize;
    (raw.starts_with(b"NBT1")).then_some(())?;
    Some((serde_json::from_slice(raw.get(8..8 + n)?).ok()?, raw.get(8 + n..)?))
}

impl Tape {
    pub fn open(path: &Path) -> Result<Tape, String> {
        let raw = std::fs::read(path).map_err(|e| format!("Could not read {}: {e}", path.display()))?;
        let (head, zip) = split(&raw).ok_or_else(|| format!("{} is not a recorded day", path.display()))?;
        let mut data = vec![];
        flate2::read::GzDecoder::new(zip).read_to_end(&mut data).map_err(|e| format!("{} is damaged: {e}", path.display()))?;
        Ok(Tape { head, data: Arc::new(data), at: 0, us: 0, last: [0; 3] })
    }

    /// The same day from its beginning.
    pub fn again(self) -> Tape {
        Tape { at: 0, us: 0, last: [0; 3], ..self }
    }

    /// Seconds since the tape began.
    pub fn t(&self) -> f64 {
        self.us as f64 * 1e-6
    }

    fn uint(&mut self) -> Option<u64> {
        let (mut v, mut s) = (0u64, 0);
        loop {
            let b = *self.data.get(self.at)?;
            self.at += 1;
            v |= ((b & 127) as u64).checked_shl(s)?;
            if b < 128 {
                return Some(v);
            }
            s += 7;
        }
    }

    fn step(&mut self, k: usize) -> Option<f64> {
        let v = self.uint()?;
        self.last[k] += (v >> 1) as i64 ^ -((v & 1) as i64);
        Some(self.last[k] as f64 * CENTS)
    }
}

impl Iterator for Tape {
    type Item = (f64, Tick);
    fn next(&mut self) -> Option<(f64, Tick)> {
        let v = self.uint()?;
        self.us += v >> 1;
        let tick = if v & 1 == 1 {
            Tick::Trade { px: self.step(2)?, lots: self.uint()? as f64 / 100.0 }
        } else {
            let (pb, pa) = (self.step(0)?, self.step(1)?);
            Tick::Quote(Book { pb, pa, qb: self.uint()? as f64 / 100.0, qa: self.uint()? as f64 / 100.0 })
        };
        Some((self.t(), tick))
    }
}

/// Where the lab keeps recorded days.
pub fn folder() -> Option<PathBuf> {
    Some(crate::daily::lab()?.join("data").join("tapes"))
}

/// Recorded days on this computer, newest first, without unpacking them.
pub fn found(folder: Option<PathBuf>) -> Vec<(PathBuf, Head)> {
    let mut out: Vec<_> = folder
        .and_then(|d| std::fs::read_dir(d).ok())
        .into_iter()
        .flatten()
        .filter_map(|f| {
            let p = f.ok()?.path();
            (p.extension()? == "nbt").then_some(())?;
            let mut raw = vec![0; 4096];
            let n = std::fs::File::open(&p).ok()?.read(&mut raw).ok()?;
            Some((p, split(&raw[..n])?.0))
        })
        .collect();
    out.sort_by(|a, b| b.1.day.cmp(&a.1.day).then(a.1.symbol.cmp(&b.1.symbol)));
    out
}
