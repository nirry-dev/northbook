"""9. Avellaneda-Stoikov.   r = S - q g s2 (T - t)

Quotes sit a half-spread either side of the reservation price r:
half = g s2 (T-t) / 2 + ln(1 + g/k) / g, where fills arrive at rate A exp(-k d).
"""
import math
import numpy as np
from numba import njit


def quotes(mid, q, gamma, s2, tau, k):
    r = mid - q * gamma * s2 * tau
    h = 0.5 * gamma * s2 * tau + math.log1p(gamma / k) / gamma
    return r, r - h, r + h


def estimate_k(reach, lo=0.0):
    """MLE of k from how far trades reach past the touch: exceedances over `lo` are Exp(k)."""
    d = np.asarray(reach, float)
    d = d[d > lo] - lo
    return 1 / d.mean() if d.size else float("nan")


@njit(cache=True)
def _paper(n, S0, T, sigma, dt, gamma, k, A, inventory, seed):
    np.random.seed(seed)
    pnl, qT = np.empty(n), np.empty(n)
    steps = int(round(T / dt))
    base = math.log(1 + gamma / k) / gamma
    avg = sum([0.5 * gamma * sigma ** 2 * (T - i * dt) for i in range(steps)]) / steps
    for i in range(n):
        s, x, q = S0, 0.0, 0
        for j in range(steps):
            tau = T - j * dt
            if inventory:
                r = s - q * gamma * sigma ** 2 * tau
                h = 0.5 * gamma * sigma ** 2 * tau + base
            else:
                r, h = s, avg + base          # same average spread, centred on the mid
            db, da = s - (r - h), (r + h) - s
            if np.random.random() < A * math.exp(-k * db) * dt:
                x -= s - db
                q += 1
            if np.random.random() < A * math.exp(-k * da) * dt:
                x += s + da
                q -= 1
            s += sigma * math.sqrt(dt) * (1.0 if np.random.random() < 0.5 else -1.0)
        pnl[i], qT[i] = x + q * s, q
    return pnl, qT


def paper_experiment(n=4000, gamma=0.1, inventory=True, seed=1):
    """The experiment in section 3.3 of the 2008 paper (S=100, T=1, s=2, k=1.5, A=140)."""
    return _paper(n, 100.0, 1.0, 2.0, 0.005, gamma, 1.5, 140.0, inventory, seed)
