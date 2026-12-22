"""1. Monte Carlo expected shortfall.   ES_97.5 ~ (L_1 + ... + L_m) / m

Paths are filtered historical simulation: GARCH sets the scale of each step and
the shocks are resampled from the model's own standardised residuals, so fat
tails come from the data rather than from an assumed distribution.
"""
import math
import numpy as np
from numba import njit
from scipy import stats


def es_var(losses, level=0.975):
    """Mean of the worst (1-level) share of losses, the VaR at its edge, and the ES standard error."""
    x = np.sort(np.asarray(losses, float))[::-1]
    n = x.size
    m = max(1, int(math.ceil((1 - level) * n - 1e-9)))
    tail = x[:m]
    es, var = float(tail.mean()), float(tail[-1])
    se = math.sqrt((tail.var() + level * (es - var) ** 2) / m)
    return es, var, se


@njit(cache=True)
def _fhs(omega, alpha, beta, s2, z, idx):
    n, h = idx.shape
    out = np.empty((n, h))
    for i in range(n):
        v, c = s2, 0.0
        for j in range(h):
            e = math.sqrt(v) * z[idx[i, j]]
            c += e
            out[i, j] = c
            v = omega + alpha * e * e + beta * v
    return out


def fhs_paths(omega, alpha, beta, next_var, resid, horizon, n, rng):
    """Cumulative return paths (n, horizon) from GARCH-filtered resampled shocks."""
    z = np.asarray(resid, float)
    z = (z - z.mean()) / z.std()
    return _fhs(omega, alpha, beta, float(next_var), z, rng.integers(0, z.size, (n, horizon)))


def normal_es(sigma, level=0.975):
    return sigma * stats.norm.pdf(stats.norm.ppf(level)) / (1 - level)


def student_es(scale, nu, level=0.975):
    q = stats.t.ppf(level, nu)
    return scale * stats.t.pdf(q, nu) / (1 - level) * (nu + q * q) / (nu - 1)


def kupiec(breaches, n, p):
    """Proportion-of-failures test: p-value that breaches happen at rate p."""
    x = int(breaches)
    ph = x / n
    ll = lambda q: (x * math.log(q) if x else 0.0) + ((n - x) * math.log(1 - q) if n - x else 0.0)
    return float(stats.chi2.sf(max(0.0, -2 * (ll(p) - (ll(ph) if 0 < ph < 1 else 0.0))), 1))
