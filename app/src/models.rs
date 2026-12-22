//! The ten models. Ports of northbook/models/*.py; the formulas are documented there.

use crate::math::*;
use crate::mt::Mt;
use std::f64::consts::PI;

const LN_2PI: f64 = 1.8378770664093453;

// ---------- 1. Monte Carlo expected shortfall ----------

/// Mean loss in the worst 2.5%, the loss at its edge, and the standard error of the mean.
pub fn es_var(losses: &[f64]) -> (f64, f64, f64) {
    let mut x = sorted(losses);
    x.reverse();
    let m = ((0.025 * x.len() as f64 - 1e-9).ceil() as usize).max(1);
    let tail = &x[..m];
    let (es, v) = (mean(tail), tail[m - 1]);
    (es, v, ((var(tail) + 0.975 * (es - v) * (es - v)) / m as f64).sqrt())
}

/// Cumulative paths, row by row, from shocks resampled out of the model's own residuals.
pub fn fhs_paths(g: &Garch, next_var: f64, resid: &[f64], h: usize, n: usize, rng: &mut Mt) -> Vec<f64> {
    let (m, s) = (mean(resid), var(resid).sqrt().max(1e-9));
    let z: Vec<f64> = resid.iter().map(|v| (v - m) / s).collect();
    let mut out = Vec::with_capacity(n * h);
    for _ in 0..n {
        let (mut v, mut c) = (next_var, 0.0);
        for _ in 0..h {
            let e = v.sqrt() * z[rng.below(z.len())];
            c += e;
            out.push(c);
            v = g.omega + g.alpha * e * e + g.beta * v;
        }
    }
    out
}

// ---------- 2. GARCH(1,1) ----------

#[derive(Clone, Debug)]
pub struct Garch {
    pub omega: f64,
    pub alpha: f64,
    pub beta: f64,
    pub mean: f64,
    pub s0: f64,
    pub loglik: f64,
}

impl Garch {
    pub fn persistence(&self) -> f64 {
        self.alpha + self.beta
    }
    pub fn long_run(&self) -> f64 {
        self.omega / (1.0 - self.persistence()).max(1e-12)
    }
    pub fn half_life(&self) -> f64 {
        0.5f64.ln() / self.persistence().min(1.0 - 1e-9).ln()
    }
    pub fn step(&self, var: f64, r: f64) -> f64 {
        let e = r - self.mean;
        self.omega + self.alpha * e * e + self.beta * var
    }
    /// n+1 causal variances; the last is the forecast for the next step.
    pub fn variances(&self, r: &[f64]) -> Vec<f64> {
        let mut v = vec![self.s0];
        for x in r {
            v.push(self.step(*v.last().unwrap(), *x));
        }
        v
    }
    pub fn forecast(&self, next_var: f64, h: usize) -> Vec<f64> {
        (0..h).map(|k| self.long_run() + self.persistence().powi(k as i32) * (next_var - self.long_run())).collect()
    }

    pub fn fit(r: &[f64], start: Option<&Garch>) -> Garch {
        let (mu, sd) = (mean(r), var(r).sqrt().max(1e-9));
        let e: Vec<f64> = r.iter().map(|v| (v - mu) / sd).collect();
        let sig = |x: f64| 1.0 / (1.0 + (-x).clamp(-40.0, 40.0).exp());
        let logit = |p: f64| (p / (1.0 - p)).ln();
        let unpack = |x: &[f64]| {
            let (v, p, s) = (x[0].clamp(-6.0, 6.0).exp(), 0.9995 * sig(x[1]), sig(x[2]));
            (v * (1.0 - p), p * s, p * (1.0 - s))
        };
        let nll = |x: &[f64]| {
            let (w, a, b) = unpack(x);
            let (mut v, mut s) = (1.0, 0.0);
            for q in &e {
                s += f64::ln(v) + q * q / v;
                v = w + a * q * q + b * v;
            }
            0.5 * (s + e.len() as f64 * LN_2PI)
        };
        let grad = |x: &[f64], g: &mut [f64]| {
            let mut y = x.to_vec();
            for i in 0..x.len() {
                let h = 1e-5;
                y[i] = x[i] + h;
                let up = nll(&y);
                y[i] = x[i] - h;
                g[i] = (up - nll(&y)) / (2.0 * h);
                y[i] = x[i];
            }
            nll(x)
        };
        let starts = match start {
            Some(s) => {
                let p = s.persistence().clamp(0.05, 0.999);
                vec![(p, (s.alpha / p).clamp(0.005, 0.9)), (0.95, 0.08)]
            }
            None => vec![(0.95, 0.08), (0.80, 0.25), (0.985, 0.04)],
        };
        let (x, f) = starts
            .iter()
            .map(|(p, s)| bfgs(grad, &[0.0, logit((p / 0.9995).min(0.9999)), logit(*s)], 200))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        let (w, a, b) = unpack(&x);
        Garch { omega: w * sd * sd, alpha: a, beta: b, mean: mu, s0: sd * sd, loglik: -f - r.len() as f64 * sd.ln() }
    }
}

// ---------- 3. Three-state hidden Markov model ----------

pub type V3 = [f64; 3];
pub type M3 = [[f64; 3]; 3];

#[derive(Clone, Debug)]
pub struct Hmm {
    pub mu: V3,
    pub var: V3,
    pub a: M3,
    pub pi: V3,
}

impl Hmm {
    fn emit(&self, x: f64) -> V3 {
        std::array::from_fn(|j| ((-0.5 * (x - self.mu[j]).powi(2) / self.var[j]).exp() / (2.0 * PI * self.var[j]).sqrt()).max(1e-290))
    }

    fn norm(p: V3) -> (V3, f64) {
        let s: f64 = p.iter().sum();
        (p.map(|v| v / s), s)
    }

    pub fn step(&self, p: V3, x: f64) -> V3 {
        let b = self.emit(x);
        Self::norm(std::array::from_fn(|j| (0..3).map(|i| p[i] * self.a[i][j]).sum::<f64>() * b[j])).0
    }

    /// Causal probabilities and the normalisers.
    fn forward(&self, x: &[f64]) -> (Vec<V3>, Vec<f64>) {
        let (mut f, mut c) = (Vec::with_capacity(x.len()), Vec::with_capacity(x.len()));
        for (t, v) in x.iter().enumerate() {
            let b = self.emit(*v);
            let p: V3 = std::array::from_fn(|j| if t == 0 { self.pi[j] } else { (0..3).map(|i| { let q: &V3 = &f[t - 1]; q[i] * self.a[i][j] }).sum() } * b[j]);
            let (p, s) = Self::norm(p);
            f.push(p);
            c.push(s);
        }
        (f, c)
    }

    pub fn filter(&self, x: &[f64]) -> Vec<V3> {
        self.forward(x).0
    }

    /// EM, states ordered by mean (the input is log volatility).
    pub fn fit(x: &[f64], iters: usize, start: Option<&Hmm>) -> Hmm {
        let scale2 = var(x).max(1e-12);
        let mut m = start.cloned().unwrap_or_else(|| {
            let s = sorted(x);
            let e = [quantile(&s, 1.0 / 3.0), quantile(&s, 2.0 / 3.0)];
            let g: [Vec<f64>; 3] = std::array::from_fn(|j| x.iter().copied().filter(|v| e.iter().filter(|q| *q < v).count() == j).collect());
            Hmm {
                mu: std::array::from_fn(|j| mean(&g[j])),
                var: std::array::from_fn(|j| var(&g[j]) + 1e-4 * scale2),
                a: std::array::from_fn(|i| std::array::from_fn(|j| if i == j { 0.95 } else { 0.025 })),
                pi: [1.0 / 3.0; 3],
            }
        });
        let mut last = f64::NEG_INFINITY;
        for it in 0..iters {
            let (f, c) = m.forward(x);
            let ll: f64 = c.iter().map(|v| v.ln()).sum();
            let n = x.len();
            let mut g = f.clone();
            let (mut xi, mut beta) = ([[0.0; 3]; 3], [1.0; 3]);
            for t in (0..n - 1).rev() {
                let b = m.emit(x[t + 1]);
                let mut nb = [0.0; 3];
                for i in 0..3 {
                    for j in 0..3 {
                        let v = m.a[i][j] * b[j] * beta[j] / c[t + 1];
                        nb[i] += v;
                        xi[i][j] += f[t][i] * v;
                    }
                }
                beta = nb;
                g[t] = std::array::from_fn(|i| f[t][i] * beta[i]);
            }
            for i in 0..3 {
                for j in 0..3 {
                    xi[i][j] += 0.1 + if i == j { 2.0 } else { 0.0 }; // weak sticky prior: regimes persist
                }
                let s: f64 = xi[i].iter().sum();
                m.a[i] = xi[i].map(|v| v / s);
            }
            for j in 0..3 {
                let w: f64 = g.iter().map(|p| p[j]).sum();
                m.mu[j] = g.iter().zip(x).map(|(p, v)| p[j] * v).sum::<f64>() / w;
                m.var[j] = (g.iter().zip(x).map(|(p, v)| p[j] * (v - m.mu[j]).powi(2)).sum::<f64>() / w).max(1e-3 * scale2);
            }
            m.pi = Self::norm(g[0]).0;
            if ll - last < 1e-6 * ll.abs() && it > 3 {
                break;
            }
            last = ll;
        }
        let mut o = [0, 1, 2];
        o.sort_by(|a, b| m.mu[*a].total_cmp(&m.mu[*b]));
        Hmm { mu: o.map(|i| m.mu[i]), var: o.map(|i| m.var[i]), a: o.map(|i| o.map(|j| m.a[i][j])), pi: o.map(|i| m.pi[i]) }
    }
}

// ---------- 4. Hawkes process, two sides, one decay ----------

/// Trades closer than this share a network packet and cannot excite each other.
const TIE: f64 = 1e-3;

#[derive(Clone, Debug)]
pub struct Hawkes {
    pub mu: [f64; 2],
    pub al: [[f64; 2]; 2],
    pub beta: f64,
    pub nll: f64,
}

impl Hawkes {
    fn from(x: &[f64]) -> Hawkes {
        let p: Vec<f64> = x.iter().map(|v| v.clamp(-18.0, 10.0).exp()).collect();
        Hawkes { mu: [p[0], p[1]], al: [[p[2], p[3]], [p[4], p[5]]], beta: p[6], nll: 0.0 }
    }

    /// Negative log-likelihood; fills the gradient in log-parameters.
    fn nll_grad(z: &[(f64, usize)], tt: f64, x: &[f64], out: &mut [f64]) -> f64 {
        let h = Self::from(x);
        let (b, al) = (h.beta, h.al);
        let (mut r, mut s, mut p) = ([0.0; 2], [0.0; 2], [0.0; 2]);
        let (mut gm, mut ga, mut gb) = ([0.0; 2], [[0.0; 2]; 2], 0.0);
        let (mut ll, mut last) = (0.0, 0.0);
        for &(t, d) in z {
            let dt = t - last;
            if dt >= TIE {
                let k = (-b * dt).exp();
                for q in 0..2 {
                    r[q] += p[q];
                    p[q] = 0.0;
                    s[q] = k * (s[q] + dt * r[q]);
                    r[q] *= k;
                }
                last = t;
            }
            let lam = h.mu[d] + al[d][0] * r[0] + al[d][1] * r[1];
            ll += lam.ln();
            gm[d] += 1.0 / lam;
            ga[d][0] += r[0] / lam;
            ga[d][1] += r[1] / lam;
            gb -= (al[d][0] * s[0] + al[d][1] * s[1]) / lam;
            p[d] += 1.0;
        }
        for &(t, m) in z {
            let u = tt - t;
            let k = (-b * u).exp();
            let c = (1.0 - k) / b;
            let dc = u * k / b - (1.0 - k) / (b * b);
            for d in 0..2 {
                ll -= al[d][m] * c;
                ga[d][m] -= c;
                gb -= al[d][m] * dc;
            }
        }
        for d in 0..2 {
            ll -= h.mu[d] * tt;
            gm[d] -= tt;
        }
        for (i, g) in [gm[0] * h.mu[0], gm[1] * h.mu[1], ga[0][0] * al[0][0], ga[0][1] * al[0][1], ga[1][0] * al[1][0], ga[1][1] * al[1][1], gb * b].into_iter().enumerate() {
            out[i] = -g;
        }
        -ll
    }

    pub fn fit(z: &[(f64, usize)], tt: f64, start: Option<&Hawkes>) -> Hawkes {
        let rate = [0, 1].map(|d| (z.iter().filter(|q| q.1 == d).count().max(1)) as f64 / tt);
        let fresh = |n0: f64, b0: f64| -> Vec<f64> {
            [rate[0] * (1.0 - n0), rate[1] * (1.0 - n0), n0 * b0 / 2.0, n0 * b0 / 2.0, n0 * b0 / 2.0, n0 * b0 / 2.0, b0].iter().map(|v| v.ln()).collect()
        };
        let starts = match start {
            Some(h) => vec![[h.mu[0], h.mu[1], h.al[0][0] + 1e-9, h.al[0][1] + 1e-9, h.al[1][0] + 1e-9, h.al[1][1] + 1e-9, h.beta].iter().map(|v| v.ln()).collect(), fresh(0.5, 1.0)],
            None => vec![fresh(0.5, 1.0), fresh(0.4, 5.0), fresh(0.6, 0.2)],
        };
        let (x, f) = starts.iter().map(|s| bfgs(|x, g| Self::nll_grad(z, tt, x, g), s, 300)).min_by(|a, b| a.1.total_cmp(&b.1)).unwrap();
        Hawkes { nll: f, ..Self::from(&x) }
    }

    /// Trades set off directly by each trade: the spectral radius of a/b.
    /// Orders to expect in the next `t` seconds when the rates now are `l`: each order raises the rates, and they fade back.
    pub fn expected(&self, l: [f64; 2], t: f64) -> [f64; 2] {
        let [[a, b], [c, d]] = self.al;
        // The mean rates follow l' = beta (mu - l) + al l. Its matrix has two real eigenvalues, as no entry of `al` is negative.
        let (mid, gap) = (0.5 * (a + d), (0.25 * (a - d) * (a - d) + b * c).sqrt());
        let f = |z: f64| -> (f64, f64) {
            let m = z - self.beta;
            let g = if (m * t).abs() < 1e-6 { t } else { (m * t).exp_m1() / m };
            (g, if (m * t).abs() < 1e-3 { t * t * (0.5 + m * t / 6.0) } else { (g - t) / m })
        };
        let ((g1, k1), (g2, k2)) = (f(mid + gap), f(mid - gap));
        // f(al) = (f1 + f2) / 2 + (f1 - f2) / (2 gap) (al - mid)
        let on = |h: f64, s: f64, v: [f64; 2]| [h * v[0] + s * ((a - mid) * v[0] + b * v[1]), h * v[1] + s * (c * v[0] + (d - mid) * v[1])];
        let by = |x: f64, y: f64| if gap > 1e-12 { (x - y) / (2.0 * gap) } else { 0.0 };
        let (x, y) = (on(0.5 * (g1 + g2), by(g1, g2), l), on(0.5 * (k1 + k2), by(k1, k2), self.mu.map(|m| self.beta * m)));
        [x[0] + y[0], x[1] + y[1]]
    }

    pub fn branching(&self) -> f64 {
        let [[a, b], [c, d]] = self.al.map(|r| r.map(|v| v / self.beta));
        let (t, q) = (a + d, a * d - b * c);
        0.5 * (t + (t * t - 4.0 * q).max(0.0).sqrt())
    }

    pub fn intensity(&self, r: [f64; 2]) -> [f64; 2] {
        [0, 1].map(|d| self.mu[d] + self.al[d][0] * r[0] + self.al[d][1] * r[1])
    }

    /// Mean time-rescaled gap; 1 if the model fits.
    pub fn residual_mean(&self, z: &[(f64, usize)]) -> f64 {
        let (mut r, mut acc, mut last, mut sum) = ([0.0; 2], [0.0; 2], 0.0, 0.0);
        for &(t, m) in z {
            let dt = t - last;
            let k = (-self.beta * dt).exp();
            for d in 0..2 {
                acc[d] += self.mu[d] * dt + (self.al[d][0] * r[0] + self.al[d][1] * r[1]) * (1.0 - k) / self.beta;
            }
            r = r.map(|v| v * k);
            sum += acc[m];
            acc[m] = 0.0;
            r[m] += 1.0;
            last = t;
        }
        sum / z.len().max(1) as f64
    }
}

// ---------- 5. Bayesian edge ----------

#[derive(Clone, Debug)]
pub struct Edge {
    pub m: f64,
    pub k: f64,
    pub a: f64,
    pub b: f64,
    pub n: usize,
}

impl Edge {
    /// Prior with no edge, worth 50 observations.
    pub fn sceptic() -> Edge {
        Edge { m: 0.0, k: 50.0, a: 2.0, b: 1.0, n: 0 }
    }
    pub fn update(&mut self, x: f64) {
        let k = self.k + 1.0;
        self.b += 0.5 * self.k * (x - self.m) * (x - self.m) / k;
        self.m = (self.k * self.m + x) / k;
        self.k = k;
        self.a += 0.5;
        self.n += 1;
    }
    pub fn scale(&self) -> f64 {
        (self.b / (self.a * self.k)).sqrt()
    }
    /// The plain average of what came in, without the doubt it started with.
    pub fn mean(&self) -> f64 {
        self.m * self.k / self.n.max(1) as f64
    }
    pub fn p_positive(&self) -> f64 {
        t_sf(-self.m / self.scale(), 2.0 * self.a)
    }
    /// Quarter Kelly, shrunk to zero as P(edge > 0) falls to a coin flip.
    pub fn size(&self) -> f64 {
        (0.25 * self.m * self.a / self.b * (2.0 * self.p_positive() - 1.0).max(0.0)).clamp(0.0, 1.0)
    }
}

// ---------- 6. Kalman local level ----------

#[derive(Clone, Copy, Debug)]
pub struct Level {
    pub q: f64,
    pub r: f64,
}

impl Level {
    pub fn steady_gain(&self) -> f64 {
        let z = self.q / self.r;
        let p = (z + (z * z + 4.0 * z).sqrt()) / 2.0;
        p / (p + 1.0)
    }

    /// Maximum likelihood on one-step errors. Gaps are NaN.
    pub fn fit(y: &[f64]) -> Level {
        let ok: Vec<f64> = y.iter().copied().filter(|v| v.is_finite()).collect();
        if ok.len() < 3 {
            return Level { q: 0.25, r: 0.25 };
        }
        let d = var(&ok.windows(2).map(|w| w[1] - w[0]).collect::<Vec<_>>()).max(1e-12);
        let nll = |z: &[f64]| {
            let (q, r) = (z[0].exp(), z[1].exp());
            let (mut x, mut p, mut s) = (ok[0], r, 0.0);
            for (t, v) in y.iter().enumerate() {
                p += q;
                if v.is_nan() {
                    continue;
                }
                let (e, f) = (v - x, p + r);
                x += p / f * e;
                p *= 1.0 - p / f;
                if t > 0 {
                    s += 0.5 * ((2.0 * PI * f).ln() + e * e / f);
                }
            }
            s
        };
        let (z, _) = [(0.5, 0.25), (0.05, 0.5)]
            .iter()
            .map(|(a, b)| nelder_mead(nll, &[f64::ln(d * a), f64::ln(d * b)], 1e-3, 1e-5, 400))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .unwrap();
        Level { q: z[0].exp(), r: z[1].exp() }
    }
}

// ---------- 7 and 8. Kyle's lambda and order-flow imbalance ----------

#[derive(Clone, Copy, Debug, Default)]
pub struct Slope {
    pub b: f64,
    pub se: f64,
    pub r2: f64,
}

/// Regression of y on (1, x) with Newey-West errors.
pub fn slope(x: &[f64], y: &[f64]) -> Slope {
    let n = x.len().min(y.len());
    let (x, y) = (&x[..n], &y[..n]);
    let (mx, my) = (mean(x), mean(y));
    let sxx: f64 = x.iter().map(|v| (v - mx) * (v - mx)).sum();
    if n < 5 || sxx <= 0.0 {
        return Slope::default();
    }
    let b = x.iter().zip(y).map(|(p, q)| (p - mx) * (q - my)).sum::<f64>() / sxx;
    let e: Vec<f64> = x.iter().zip(y).map(|(p, q)| q - my - b * (p - mx)).collect();
    let u: Vec<f64> = x.iter().zip(&e).map(|(p, q)| (p - mx) * q).collect(); // influence on the slope
    let lags = (4.0 * (n as f64 / 100.0).powf(2.0 / 9.0)) as usize;
    let mut m: f64 = u.iter().map(|v| v * v).sum();
    for j in 1..=lags {
        m += 2.0 * (1.0 - j as f64 / (lags as f64 + 1.0)) * u[j..].iter().zip(&u).map(|(p, q)| p * q).sum::<f64>();
    }
    // Where nothing moved there is nothing to explain.
    let tot: f64 = y.iter().map(|v| (v - my) * (v - my)).sum();
    Slope { b, se: m.max(0.0).sqrt() / sxx, r2: if tot > 1e-12 { 1.0 - e.iter().map(|v| v * v).sum::<f64>() / tot } else { 0.0 } }
}

// ---------- 10. Almgren-Chriss ----------

#[derive(Clone, Debug)]
pub struct Schedule {
    pub hold: Vec<f64>,
    pub slices: Vec<f64>,
    pub step: f64,
    pub cost: f64,
    pub sd: f64,
}

/// `kt` is kappa times the horizon: 0 sells evenly, larger values sell sooner.
pub fn schedule(x: f64, horizon: f64, n: usize, sigma: f64, eta: f64, kt: f64) -> Schedule {
    let tau = horizon / n as f64;
    // Same discrete kappa as the Python: acosh(1 + (tau k)^2 / 2) / tau for continuous k.
    let k = (1.0 + 0.5 * (kt / n as f64).powi(2)).acosh() / tau;
    let mut hold: Vec<f64> = (0..=n)
        .map(|i| {
            let t = i as f64 * tau;
            if k * horizon < 1e-6 { x * (1.0 - t / horizon) } else { x * (-k * t).exp() * (-2.0 * k * (horizon - t)).exp_m1() / (-2.0 * k * horizon).exp_m1() }
        })
        .collect();
    hold[n] = 0.0;
    let slices: Vec<f64> = hold.windows(2).map(|w| w[0] - w[1]).collect();
    let cost = eta / tau * slices.iter().map(|v| v * v).sum::<f64>();
    let sd = (sigma * sigma * tau * hold[1..].iter().map(|v| v * v).sum::<f64>()).sqrt();
    Schedule { hold, slices, step: tau, cost, sd }
}
