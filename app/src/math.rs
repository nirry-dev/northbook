//! Optimisers and distribution functions.

pub fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len().max(1) as f64
}

/// Population variance, as numpy's default.
pub fn var(x: &[f64]) -> f64 {
    let m = mean(x);
    x.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / x.len().max(1) as f64
}

pub fn quantile(sorted: &[f64], q: f64) -> f64 {
    let p = q * (sorted.len() - 1) as f64;
    let i = p.floor() as usize;
    let j = (i + 1).min(sorted.len() - 1);
    sorted[i] + (p - i as f64) * (sorted[j] - sorted[i])
}

pub fn sorted(x: &[f64]) -> Vec<f64> {
    let mut v = x.to_vec();
    v.sort_by(f64::total_cmp);
    v
}

/// Nelder-Mead with scipy's coefficients and starting simplex.
pub fn nelder_mead(f: impl Fn(&[f64]) -> f64, x0: &[f64], xtol: f64, ftol: f64, iters: usize) -> (Vec<f64>, f64) {
    let n = x0.len();
    let mut s: Vec<(Vec<f64>, f64)> = (0..=n)
        .map(|k| {
            let mut x = x0.to_vec();
            if k > 0 {
                x[k - 1] = if x[k - 1] != 0.0 { x[k - 1] * 1.05 } else { 0.00025 };
            }
            let v = f(&x);
            (x, v)
        })
        .collect();
    let order = |s: &mut Vec<(Vec<f64>, f64)>| s.sort_by(|a, b| a.1.total_cmp(&b.1));
    order(&mut s);
    for _ in 1..iters {
        let dx = s[1..].iter().flat_map(|p| p.0.iter().zip(&s[0].0).map(|(a, b)| (a - b).abs())).fold(0.0, f64::max);
        let df = s[1..].iter().map(|p| (p.1 - s[0].1).abs()).fold(0.0, f64::max);
        if dx <= xtol && df <= ftol {
            break;
        }
        let c: Vec<f64> = (0..n).map(|j| s[..n].iter().map(|p| p.0[j]).sum::<f64>() / n as f64).collect();
        let at = |k: f64| -> (Vec<f64>, f64) {
            let x: Vec<f64> = (0..n).map(|j| (1.0 + k) * c[j] - k * s[n].0[j]).collect();
            let v = f(&x);
            (x, v)
        };
        let r = at(1.0);
        let mut shrink = false;
        if r.1 < s[0].1 {
            let e = at(2.0);
            s[n] = if e.1 < r.1 { e } else { r };
        } else if r.1 < s[n - 1].1 {
            s[n] = r;
        } else if r.1 < s[n].1 {
            let k = at(0.5);
            if k.1 <= r.1 { s[n] = k } else { shrink = true }
        } else {
            let k = at(-0.5);
            if k.1 < s[n].1 { s[n] = k } else { shrink = true }
        }
        if shrink {
            let b = s[0].0.clone();
            for p in &mut s[1..] {
                for j in 0..n {
                    p.0[j] = b[j] + 0.5 * (p.0[j] - b[j]);
                }
                p.1 = f(&p.0);
            }
        }
        order(&mut s);
    }
    s.swap_remove(0)
}

/// BFGS for small smooth problems. `f` returns the value and fills the gradient.
pub fn bfgs(f: impl Fn(&[f64], &mut [f64]) -> f64, x0: &[f64], iters: usize) -> (Vec<f64>, f64) {
    let n = x0.len();
    let (mut x, mut g) = (x0.to_vec(), vec![0.0; n]);
    let mut v = f(&x, &mut g);
    let mut h = vec![0.0; n * n];
    let reset = |h: &mut Vec<f64>, s: f64| {
        h.fill(0.0);
        for i in 0..n {
            h[i * n + i] = s;
        }
    };
    let norm = |g: &[f64]| g.iter().map(|q| q * q).sum::<f64>().sqrt();
    reset(&mut h, 1.0 / norm(&g).max(1.0));
    let mut small = 0;
    for it in 0..iters {
        let mut d: Vec<f64> = (0..n).map(|i| -(0..n).map(|j| h[i * n + j] * g[j]).sum::<f64>()).collect();
        let mut slope: f64 = d.iter().zip(&g).map(|(a, b)| a * b).sum();
        if slope >= 0.0 {
            reset(&mut h, 1.0 / norm(&g).max(1.0));
            d = g.iter().map(|q| -q * h[0]).collect();
            slope = -h[0] * norm(&g).powi(2);
        }
        let big = d.iter().fold(0.0f64, |m, q| m.max(q.abs()));
        let mut a = if big > 3.0 { 3.0 / big } else { 1.0 };
        let mut g1 = vec![0.0; n];
        let mut next = None;
        for _ in 0..40 {
            let x1: Vec<f64> = x.iter().zip(&d).map(|(p, q)| p + a * q).collect();
            let v1 = f(&x1, &mut g1);
            if v1.is_finite() && v1 <= v + 1e-4 * a * slope {
                next = Some((x1, v1));
                break;
            }
            a *= 0.4;
        }
        let Some((x1, v1)) = next else { break };
        let s: Vec<f64> = x1.iter().zip(&x).map(|(p, q)| p - q).collect();
        let y: Vec<f64> = g1.iter().zip(&g).map(|(p, q)| p - q).collect();
        let sy: f64 = s.iter().zip(&y).map(|(p, q)| p * q).sum();
        if sy > 1e-12 {
            if it == 0 {
                reset(&mut h, sy / y.iter().map(|q| q * q).sum::<f64>());
            }
            let hy: Vec<f64> = (0..n).map(|i| (0..n).map(|j| h[i * n + j] * y[j]).sum()).collect();
            let yhy: f64 = y.iter().zip(&hy).map(|(p, q)| p * q).sum();
            for i in 0..n {
                for j in 0..n {
                    h[i * n + j] += (1.0 + yhy / sy) * s[i] * s[j] / sy - (hy[i] * s[j] + s[i] * hy[j]) / sy;
                }
            }
        }
        small = if (v - v1).abs() <= 1e-9 * (1.0 + v.abs()) { small + 1 } else { 0 };
        (x, v, g) = (x1, v1, g1);
        if small >= 2 || norm(&g) < 1e-6 {
            break;
        }
    }
    (x, v)
}

fn ln_gamma(x: f64) -> f64 {
    const C: [f64; 9] = [
        0.99999999999980993, 676.5203681218851, -1259.1392167224028, 771.32342877765313, -176.61502916214059,
        12.507343278686905, -0.13857109526572012, 9.9843695780195716e-6, 1.5056327351493116e-7,
    ];
    let x = x - 1.0;
    let t = x + 7.5;
    let a = C[0] + (1..9).map(|i| C[i] / (x + i as f64)).sum::<f64>();
    0.5 * (2.0 * std::f64::consts::PI).ln() + (x + 0.5) * t.ln() - t + a.ln()
}

/// Regularised incomplete beta function (continued fraction).
fn inc_beta(a: f64, b: f64, x: f64) -> f64 {
    if x <= 0.0 {
        return 0.0;
    }
    if x >= 1.0 {
        return 1.0;
    }
    if x > (a + 1.0) / (a + b + 2.0) {
        return 1.0 - inc_beta(b, a, 1.0 - x);
    }
    let front = (ln_gamma(a + b) - ln_gamma(a) - ln_gamma(b) + a * x.ln() + b * (1.0 - x).ln()).exp() / a;
    let guard = |v: f64| if v.abs() < 1e-300 { 1e-300 } else { v };
    let (mut c, mut d) = (1.0, 1.0 / guard(1.0 - (a + b) * x / (a + 1.0)));
    let mut h = d;
    for m in 1..2000 {
        let m = m as f64;
        for num in [m * (b - m) * x / ((a + 2.0 * m - 1.0) * (a + 2.0 * m)), -(a + m) * (a + b + m) * x / ((a + 2.0 * m) * (a + 2.0 * m + 1.0))] {
            d = 1.0 / guard(1.0 + num * d);
            c = guard(1.0 + num / c);
            h *= c * d;
        }
        if (c * d - 1.0).abs() < 1e-14 {
            break;
        }
    }
    front * h
}

/// P(T > t) for Student's t.
pub fn t_sf(t: f64, nu: f64) -> f64 {
    let p = 0.5 * inc_beta(0.5 * nu, 0.5, nu / (nu + t * t));
    if t >= 0.0 { p } else { 1.0 - p }
}

pub fn norm_cdf(x: f64) -> f64 {
    let a = x.abs();
    let tail = if a > 38.0 {
        0.0
    } else if a < 3.0 {
        let (mut s, mut k, mut i) = (a, a, 1.0);
        while k > 1e-17 {
            k *= a * a / (2.0 * i + 1.0);
            s += k;
            i += 1.0;
        }
        0.5 - s * (-0.5 * a * a).exp() / (2.0 * std::f64::consts::PI).sqrt()
    } else {
        let mut f = 0.0;
        for i in (1..120).rev() {
            f = i as f64 / (a + f);
        }
        (-0.5 * a * a).exp() / (2.0 * std::f64::consts::PI).sqrt() / (a + f)
    };
    if x > 0.0 { 1.0 - tail } else { tail }
}

/// Largest absolute value, ignoring the most extreme 2% so one print does not squash a chart.
pub fn span_of(v: &[f64]) -> f64 {
    let a = sorted(&v.iter().map(|q| q.abs()).collect::<Vec<_>>());
    if a.is_empty() { 0.0 } else { quantile(&a, 0.98) }
}
