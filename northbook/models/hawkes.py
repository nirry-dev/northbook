"""4. Hawkes process.   l_d(t) = m_d + sum_k a_dk * sum_{t_i<t, mark k} exp(-b (t - t_i))

D-dimensional with one shared decay; D=1 is the equation in the brief. a_dk / b
is the mean number of type-d orders that one type-k order triggers directly.

The sum runs over strictly earlier events. Trades delivered in one network packet
share an arrival time, so events within TIE seconds cannot excite one another;
otherwise the fit explains every tie with an infinitely fast decay.
"""
from dataclasses import dataclass
import math
import numpy as np
from numba import njit
from scipy.optimize import minimize

TIE = 1e-3


@njit(cache=True)
def _nll_grad(t, m, T, D, mu, al, b):
    """Negative log-likelihood and its gradient in (mu, al, b), in O(n D)."""
    R = np.zeros(D)    # sum exp(-b dt)
    S = np.zeros(D)    # sum dt exp(-b dt)
    P = np.zeros(D)    # events at the current instant, not yet able to excite
    gm, ga, gb = np.zeros(D), np.zeros((D, D)), 0.0
    ll, last = 0.0, 0.0
    for i in range(t.size):
        dt = t[i] - last
        if dt >= TIE:
            k = math.exp(-b * dt)
            for d in range(D):
                R[d] += P[d]
                P[d] = 0.0
                S[d] = k * (S[d] + dt * R[d])
                R[d] *= k
            last = t[i]
        d = m[i]
        lam = mu[d]
        ds = 0.0
        for q in range(D):
            lam += al[d, q] * R[q]
            ds += al[d, q] * S[q]
        ll += math.log(lam)
        gm[d] += 1 / lam
        for q in range(D):
            ga[d, q] += R[q] / lam
        gb -= ds / lam
        P[m[i]] += 1.0
    for i in range(t.size):
        u = T - t[i]
        k = math.exp(-b * u)
        c = (1 - k) / b
        dc = u * k / b - (1 - k) / (b * b)
        for d in range(D):
            ll -= al[d, m[i]] * c
            ga[d, m[i]] -= c
            gb -= al[d, m[i]] * dc
    for d in range(D):
        ll -= mu[d] * T
        gm[d] -= T
    return -ll, -gm, -ga, -gb


@njit(cache=True)
def _residuals(t, m, D, mu, al, b):
    """Compensator increments between successive events of each type (Exp(1) if the model is right)."""
    R, acc = np.zeros(D), np.zeros(D)
    out = np.empty(t.size)
    last = 0.0
    for i in range(t.size):
        dt = t[i] - last
        k = math.exp(-b * dt)
        for d in range(D):
            s = mu[d] * dt
            for q in range(D):
                s += al[d, q] * R[q] * (1 - k) / b
            acc[d] += s
        for q in range(D):
            R[q] *= k
        out[i] = acc[m[i]]
        acc[m[i]] = 0.0
        R[m[i]] += 1.0
        last = t[i]
    return out


@njit(cache=True)
def _simulate(mu, al, b, T, seed, cap):
    np.random.seed(seed)
    D = mu.size
    R = np.zeros(D)
    ts, ms = np.empty(cap), np.empty(cap, np.int64)
    n, t = 0, 0.0
    while n < cap:
        top = 0.0
        for d in range(D):
            top += mu[d]
            for q in range(D):
                top += al[d, q] * R[q]
        dt = np.random.exponential(1 / top)
        t += dt
        if t >= T:
            break
        R *= math.exp(-b * dt)
        u = np.random.random() * top
        c = 0.0
        for d in range(D):
            c += mu[d]
            for q in range(D):
                c += al[d, q] * R[q]
            if u < c:
                ts[n], ms[n] = t, d
                n += 1
                R[d] += 1
                break
    return ts[:n], ms[:n]


@dataclass
class Hawkes:
    mu: np.ndarray
    alpha: np.ndarray
    beta: float
    loglik: float
    n: int

    @property
    def branching(self):
        """Spectral radius of a/b; below 1 the process is stable."""
        return float(np.max(np.abs(np.linalg.eigvals(self.alpha / self.beta))))

    def residuals(self, t, m=None):
        t = np.asarray(t, float)
        m = np.zeros(t.size, np.int64) if m is None else np.asarray(m, np.int64)
        return _residuals(t, m, self.mu.size, self.mu, self.alpha, self.beta)

    def intensity(self, R):
        return self.mu + self.alpha @ R


def fit(t, m=None, T=None, D=1, start=None):
    t = np.asarray(t, float)
    m = np.zeros(t.size, np.int64) if m is None else np.asarray(m, np.int64)
    T = float(T if T is not None else t[-1])
    rate = np.maximum(np.bincount(m, minlength=D), 1) / T

    def f(x):
        p = np.exp(np.clip(x, -20, 12))
        mu, al, b = p[:D], p[D:D + D * D].reshape(D, D), p[-1]
        v, gm, ga, gb = _nll_grad(t, m, T, D, mu, al, b)
        return v, np.concatenate([gm, ga.ravel(), [gb]]) * p

    starts = [np.log(np.concatenate([rate * (1 - n0), np.full(D * D, n0 * b0 / D), [b0]]))
              for n0, b0 in ((0.5, 1.0), (0.4, 5.0), (0.6, 0.2))]
    if start is not None:
        starts = [np.log(np.concatenate([start.mu, start.alpha.ravel() + 1e-9, [start.beta]]))] + starts[:1]
    best = min((minimize(f, s, jac=True, method="L-BFGS-B", bounds=[(-18, 10)] * s.size) for s in starts),
               key=lambda r: r.fun)
    p = np.exp(best.x)
    return Hawkes(p[:D], p[D:D + D * D].reshape(D, D), float(p[-1]), -float(best.fun), t.size)


def simulate(mu, alpha, beta, T, seed, cap=2_000_000):
    mu = np.atleast_1d(np.asarray(mu, float))
    return _simulate(mu, np.asarray(alpha, float).reshape(mu.size, mu.size), float(beta), float(T), int(seed), cap)
