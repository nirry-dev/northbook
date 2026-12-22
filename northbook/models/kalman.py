"""6. Kalman filter.   th_t = th_{t-1} + K_t e_t

Local level (fair value is a random walk seen through noise) and a two-state
version for a pairs hedge ratio that drifts. Noise variances come from maximum
likelihood on the one-step prediction errors.
"""
from dataclasses import dataclass
import math
import numpy as np
from numba import njit
from scipy.optimize import minimize


@njit(cache=True)
def _level(y, q, r, x0, p0):
    n = y.size
    x, p = x0, p0
    xs, ks, es, ss = np.empty(n), np.empty(n), np.empty(n), np.empty(n)
    nll = 0.0
    for t in range(n):
        p += q
        s = p + r
        if y[t] != y[t]:          # nothing observed: carry the level, let its uncertainty grow
            xs[t], ks[t], es[t], ss[t] = x, 0.0, 0.0, s
            continue
        e = y[t] - x
        k = p / s
        x += k * e
        p *= 1 - k
        xs[t], ks[t], es[t], ss[t] = x, k, e, s
        if t:                     # the first point only sets the level
            nll += 0.5 * (math.log(6.283185307179586 * s) + e * e / s)
    return xs, ks, es, ss, nll


@njit(cache=True)
def _regress(y, x, q, r, p0):
    """y_t = a_t + b_t x_t + noise, with (a, b) a random walk. e_t is a true one-step-ahead error."""
    n = y.size
    a, b = 0.0, 1.0
    P00, P01, P11 = p0, 0.0, p0
    A, B, E, S = np.empty(n), np.empty(n), np.empty(n), np.empty(n)
    nll = 0.0
    for t in range(n):
        P00 += q
        P11 += q
        h = x[t]
        e = y[t] - a - b * h
        c0 = P00 + P01 * h
        c1 = P01 + P11 * h
        s = c0 + c1 * h + r
        k0, k1 = c0 / s, c1 / s
        a += k0 * e
        b += k1 * e
        P00, P01, P11 = P00 - k0 * c0, P01 - k0 * c1, P11 - k1 * c1
        A[t], B[t], E[t], S[t] = a, b, e, s
        if t > 20:
            nll += 0.5 * (math.log(6.283185307179586 * s) + e * e / s)
    return A, B, E, S, nll


@dataclass
class Level:
    q: float
    r: float

    def run(self, y):
        """Filtered level, gain, one-step error, and error variance at each step."""
        y = np.asarray(y, float)
        return _level(y, self.q, self.r, _first(y), self.r)[:4]

    @property
    def steady_gain(self):
        z = self.q / self.r
        p = (z + math.sqrt(z * z + 4 * z)) / 2       # prior variance / r in steady state
        return p / (p + 1)


def _first(y):
    return float(y[np.flatnonzero(np.isfinite(y))[0]])


def fit_level(y):
    """Gaps (NaN) are allowed; they carry no information about the level."""
    y = np.asarray(y, float)
    d = float(np.var(np.diff(y[np.isfinite(y)]))) or 1e-12
    y0 = _first(y)
    f = lambda z: _level(y, math.exp(z[0]), math.exp(z[1]), y0, math.exp(z[1]))[4]
    best = min((minimize(f, [math.log(d * a), math.log(d * b)], method="Nelder-Mead",
                         options=dict(xatol=1e-3, fatol=1e-5, maxiter=400))
                for a, b in ((0.5, 0.25), (0.05, 0.5))), key=lambda r: r.fun)
    return Level(math.exp(best.x[0]), math.exp(best.x[1]))


def fit_pair(y, x):
    y, x = np.asarray(y, float), np.asarray(x, float)
    d = float(np.var(np.diff(y))) or 1e-12
    f = lambda z: _regress(y, x, math.exp(z[0]), math.exp(z[1]), 1.0)[4]
    z = minimize(f, [math.log(d * 1e-3), math.log(d)], method="Nelder-Mead",
                 options=dict(xatol=1e-2, fatol=1e-3, maxiter=250)).x
    return math.exp(z[0]), math.exp(z[1])


def run_pair(y, x, q, r):
    return _regress(np.asarray(y, float), np.asarray(x, float), q, r, 1.0)[:4]
