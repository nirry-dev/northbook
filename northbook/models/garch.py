"""2. GARCH(1,1).   s2_t = w + a e2_{t-1} + b s2_{t-1}

Quasi-maximum likelihood, optimised over (unconditional variance, persistence,
ARCH share) so that w > 0 and a + b < 1 hold by construction.
"""
from dataclasses import dataclass
import math
import numpy as np
from numba import njit
from scipy.optimize import minimize


@njit(cache=True)
def _filter(e, w, a, b, s0):
    """Variance forecasts: out[t] uses shocks up to t-1 only; out[n] is the next-step forecast."""
    n = e.size
    out = np.empty(n + 1)
    out[0] = s0
    for t in range(n):
        out[t + 1] = w + a * e[t] * e[t] + b * out[t]
    return out


@njit(cache=True)
def _nll(e, w, a, b, s0):
    v, s = s0, 0.0
    for t in range(e.size):
        if v <= 1e-300:
            return 1e12
        s += math.log(v) + e[t] * e[t] / v
        v = w + a * e[t] * e[t] + b * v
    return 0.5 * (s + e.size * 1.8378770664093453)


@dataclass
class Garch:
    omega: float
    alpha: float
    beta: float
    mean: float
    s0: float
    loglik: float

    @property
    def persistence(self):
        return self.alpha + self.beta

    @property
    def long_run(self):
        return self.omega / max(1e-12, 1 - self.persistence)

    @property
    def half_life(self):
        return math.log(0.5) / math.log(min(self.persistence, 1 - 1e-9))

    def variances(self, r):
        """n+1 causal variances; the last one is the forecast for the next step."""
        return _filter(np.asarray(r, float) - self.mean, self.omega, self.alpha, self.beta, self.s0)

    def step(self, var, r):
        e = r - self.mean
        return self.omega + self.alpha * e * e + self.beta * var

    def forecast(self, next_var, h):
        """Variance forecasts for steps 1..h."""
        return self.long_run + self.persistence ** np.arange(h) * (next_var - self.long_run)


_sig = lambda x: 1 / (1 + math.exp(min(max(-x, -40), 40)))
_logit = lambda p: math.log(p / (1 - p))


def fit(r, start=None):
    r = np.asarray(r, float)
    mu, sd = float(r.mean()), float(r.std())
    if sd <= 0:
        raise ValueError("constant series")
    e = (r - mu) / sd
    s0 = 1.0

    def unpack(x):
        v, p, s = math.exp(min(max(x[0], -6), 6)), 0.9995 * _sig(x[1]), _sig(x[2])
        return v * (1 - p), p * s, p * (1 - s)

    best = None
    starts = [(0.95, 0.08), (0.80, 0.25), (0.985, 0.04)]
    if start is not None:
        p = min(max(start.persistence, 0.05), 0.999)
        starts = [(p, min(max(start.alpha / p, 0.005), 0.9)), starts[0]]
    for p, s in starts:
        res = minimize(lambda x: _nll(e, *unpack(x), s0), [0.0, _logit(min(p / 0.9995, 0.9999)), _logit(s)],
                       method="L-BFGS-B", options=dict(maxiter=200))
        if best is None or res.fun < best.fun:
            best = res
    w, a, b = unpack(best.x)
    return Garch(w * sd * sd, a, b, mu, s0 * sd * sd, -float(best.fun) - r.size * math.log(sd))


def simulate(omega, alpha, beta, n, rng, burn=500):
    z = rng.standard_normal(n + burn)
    out = np.empty(n + burn)
    v = omega / (1 - alpha - beta)
    for t in range(n + burn):
        out[t] = math.sqrt(v) * z[t]
        v = omega + alpha * out[t] ** 2 + beta * v
    return out[burn:]
