//! Synthetic order book, event by event. A port of northbook/market/sim.py, made steppable so a
//! person can trade into it and shock it while it runs.
//!
//! Prices are in ticks ($0.01), sizes in round lots (100 shares); one tick on one lot is $1.

use crate::mt::Mt;

#[derive(Clone, Debug)]
pub struct Shock {
    pub start: f64,
    pub end: f64,
    pub depth: f64,
    pub refill: f64,
    pub jump: f64,
    pub sell: f64,
}

impl Shock {
    pub const NONE: Shock = Shock { start: 0.0, end: 0.0, depth: 1.0, refill: 1.0, jump: 0.0, sell: 1.0 };

    /// The liquidity shock used in the execution study: depth and refill fall 80%, fair value drops 25 ticks.
    pub fn liquidity(start: f64, secs: f64) -> Shock {
        Shock { start, end: start + secs, depth: 0.2, refill: 0.2, jump: -25.0, sell: 4.0 }
    }
}

const MO: [f64; 3] = [0.09, 0.22, 0.45];
const A_SELF: f64 = 0.90;
const A_CROSS: f64 = 0.24;
const BETA: f64 = 2.0;
const ADD: [f64; 3] = [2.2, 3.6, 5.0];
const DEPTH: [f64; 3] = [22.0, 15.0, 6.0];
const REFILL: [f64; 3] = [4.0, 3.0, 1.2];
const VOL: [f64; 3] = [0.45, 0.90, 2.4];
const HAZARD: [f64; 4] = [1.0 / 1500.0, 1.0 / 900.0, 1.0 / 1500.0, 1.0 / 300.0];

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Book {
    pub pb: f64,
    pub qb: f64,
    pub pa: f64,
    pub qa: f64,
}

impl Book {
    pub fn mid(&self) -> f64 {
        0.5 * (self.pb + self.pa)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Event {
    pub t: f64,
    /// 0 market buy, 1 market sell, 2-3 adds, 4-5 cancels, 6-7 orders inside the spread.
    pub kind: usize,
    pub book: Book,
    pub size: f64,
    pub fair: f64,
    pub regime: usize,
    /// Average price if this was an injected order.
    pub own: Option<f64>,
}

pub struct Sim {
    pub coupling: f64,
    pub shock: Shock,
    pub t: f64,
    pub book: Book,
    pub fair: f64,
    pub regime: usize,
    end: f64,
    rng: Mt,
    hb: f64,
    hs: f64,
    jumped: bool,
}

fn geo(rng: &mut Mt, mean: f64) -> f64 {
    1.0 + ((1.0 - rng.uniform()).ln() / (1.0 - 1.0 / mean.max(1.0001)).ln()).floor()
}

impl Sim {
    pub fn new(end: f64, seed: u32, coupling: f64, shock: Shock) -> Self {
        let p = 10000.0;
        let q = DEPTH[0];
        Sim {
            coupling,
            shock,
            t: 0.0,
            book: Book { pb: p, qb: q, pa: p + 1.0, qa: q },
            fair: p + 0.5,
            regime: 0,
            end,
            rng: Mt::new(seed),
            hb: 0.0,
            hs: 0.0,
            jumped: false,
        }
    }

    pub fn start_shock(&mut self, secs: f64) {
        self.shock = Shock::liquidity(self.t, secs);
        self.jumped = false;
    }

    pub fn shocked(&self) -> bool {
        self.shock.start <= self.t && self.t < self.shock.end
    }

    /// The next event. `own` is an order to send at a given time: (time, signed lots).
    pub fn next(&mut self, own: Option<(f64, f64)>) -> Option<Event> {
        loop {
            let z = self.regime;
            let on = self.shocked();
            if on && !self.jumped {
                self.fair += self.shock.jump;
                self.jumped = true;
            }
            let b = &mut self.book;
            let gap = self.fair - 0.5 * (b.pb + b.pa);
            let c = self.coupling;
            let lean = (0.30 * (c * gap.clamp(-4.0, 4.0))).exp();
            let d_ = DEPTH[z] * if on { self.shock.depth } else { 1.0 };
            let rf = REFILL[z] * if on { self.shock.refill } else { 1.0 } * (b.pa - b.pb - 1.0);
            let base_b = MO[z] + c * 0.16 * (gap - 0.5).clamp(0.0, 5.0);
            let base_s = (MO[z] + c * 0.16 * (-gap - 0.5).clamp(0.0, 5.0)) * if on { self.shock.sell } else { 1.0 };
            let mut r = [
                base_b + A_SELF * self.hb + A_CROSS * self.hs,
                base_s + A_SELF * self.hs + A_CROSS * self.hb,
                ADD[z] * lean,
                ADD[z] / lean,
                ADD[z] * 1.05 * b.qb / d_ / lean,
                ADD[z] * 1.05 * b.qa / d_ * lean,
                rf * lean,
                rf / lean,
            ];
            let tot: f64 = r.iter().sum();
            let mut dt = self.rng.exponential(1.0 / tot);
            let mine = own.filter(|o| o.0 <= self.t + dt);
            if let Some(o) = mine {
                dt = (o.0 - self.t).max(0.0);
            }
            self.t += dt;
            if self.t >= self.end {
                return None;
            }
            self.fair += VOL[z] * dt.sqrt() * self.rng.normal();
            let u = self.rng.uniform();
            self.regime = match z {
                0 if u < HAZARD[0] * dt => 1,
                1 if u < HAZARD[1] * dt => 0,
                1 if u < (HAZARD[1] + HAZARD[2]) * dt => 2,
                2 if u < HAZARD[3] * dt => 1,
                _ => z,
            };
            let d = (-BETA * dt).exp();
            let drop = (A_SELF + A_CROSS) * (self.hb + self.hs) * (1.0 - d);
            self.hb *= d;
            self.hs *= d;

            let (kind, mut size);
            if let Some(o) = mine {
                kind = if o.1 > 0.0 { 0 } else { 1 };
                size = o.1.abs();
            } else {
                let u = self.rng.uniform() * tot;
                if u >= tot - drop {
                    continue; // thinning: the Hawkes part decayed while we waited
                }
                if d > 0.0 {
                    r[0] -= (A_SELF * self.hb + A_CROSS * self.hs) * (1.0 / d - 1.0);
                    r[1] -= (A_SELF * self.hs + A_CROSS * self.hb) * (1.0 / d - 1.0);
                }
                let (mut k, mut c) = (0, r[0]);
                while u > c && k < 7 {
                    k += 1;
                    c += r[k];
                }
                kind = k;
                size = geo(&mut self.rng, 2.2);
            }
            let mut avg = None;
            match kind {
                0 | 1 => {
                    let (mut left, mut cash) = (size, 0.0);
                    while left > 0.0 {
                        let (q, p) = if kind == 0 { (&mut b.qa, &mut b.pa) } else { (&mut b.qb, &mut b.pb) };
                        let x = left.min(*q);
                        cash += x * *p;
                        left -= x;
                        *q -= x;
                        if *q <= 0.0 {
                            *p += if kind == 0 { 1.0 } else { -1.0 };
                            *q = geo(&mut self.rng, 0.6 * d_);
                        }
                    }
                    if mine.is_some() {
                        avg = Some(cash / size);
                    }
                    if kind == 0 { self.hb += 1.0 } else { self.hs += 1.0 }
                }
                2 => b.qb += size,
                3 => b.qa += size,
                4 => {
                    size = size.min(b.qb);
                    b.qb -= size;
                    if b.qb <= 0.0 {
                        b.pb -= 1.0;
                        b.qb = geo(&mut self.rng, 0.6 * d_);
                    }
                }
                5 => {
                    size = size.min(b.qa);
                    b.qa -= size;
                    if b.qa <= 0.0 {
                        b.pa += 1.0;
                        b.qa = geo(&mut self.rng, 0.6 * d_);
                    }
                }
                6 => {
                    b.pb += 1.0;
                    b.qb = size;
                }
                _ => {
                    b.pa -= 1.0;
                    b.qa = size;
                }
            }
            return Some(Event { t: self.t, kind, book: *b, size, fair: self.fair, regime: self.regime, own: avg });
        }
    }
}
