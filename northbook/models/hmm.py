"""3. Hidden Markov model.   a_t(j) = b_j(r_t) * sum_i a_{t-1}(i) A_ij

Gaussian emissions, fitted by EM. `filter` is the forward recursion only, so a
probability at t never sees data after t. The smoother (which does look ahead)
is used inside EM and is deliberately not part of the public trading path.
"""
from dataclasses import dataclass
import math
import numpy as np
from numba import njit

NAMES = ("calm", "active", "stress")


@njit(cache=True)
def _emit(x, mu, var):
    n, k = x.size, mu.size
    b = np.empty((n, k))
    for t in range(n):
        for j in range(k):
            b[t, j] = max(math.exp(-0.5 * (x[t] - mu[j]) ** 2 / var[j]) / math.sqrt(6.283185307179586 * var[j]), 1e-290)
    return b


@njit(cache=True)
def _forward(b, A, pi):
    n, k = b.shape
    f = np.empty((n, k))
    c = np.empty(n)
    for t in range(n):
        s = 0.0
        for j in range(k):
            p = pi[j] if t == 0 else 0.0
            if t:
                for i in range(k):
                    p += f[t - 1, i] * A[i, j]
            f[t, j] = p * b[t, j]
            s += f[t, j]
        c[t] = s
        for j in range(k):
            f[t, j] /= s
    return f, c


@njit(cache=True)
def _estep(b, A, f, c):
    n, k = b.shape
    g = np.empty((n, k))
    xi = np.zeros((k, k))
    beta = np.ones(k)
    g[n - 1] = f[n - 1]
    for t in range(n - 2, -1, -1):
        nb = np.zeros(k)
        for i in range(k):
            for j in range(k):
                v = A[i, j] * b[t + 1, j] * beta[j] / c[t + 1]
                nb[i] += v
                xi[i, j] += f[t, i] * v
        beta = nb
        for i in range(k):
            g[t, i] = f[t, i] * beta[i]
    return g, xi


@dataclass
class HMM:
    mu: np.ndarray
    var: np.ndarray
    A: np.ndarray
    pi: np.ndarray
    loglik: float
    iters: int = 0

    def filter(self, x):
        """Causal P(state_t | x_1..x_t)."""
        return _forward(_emit(np.asarray(x, float), self.mu, self.var), self.A, self.pi)[0]

    def step(self, p, x):
        q = (p @ self.A) * _emit(np.array([float(x)]), self.mu, self.var)[0]
        return q / q.sum()

    def score(self, x):
        return float(np.log(_forward(_emit(np.asarray(x, float), self.mu, self.var), self.A, self.pi)[1]).sum())


def fit(x, k=3, iters=200, tol=1e-6, order="var", start=None, sticky=20.0):
    """order='var' sorts states by variance (returns); order='mean' by level (log volatility)."""
    x = np.asarray(x, float)
    scale = x.std() or 1.0
    if start is not None:
        mu, var, A, pi = start.mu.copy(), start.var.copy(), start.A.copy(), start.pi.copy()
    else:
        key = np.abs(x - x.mean()) if order == "var" else x
        edges = np.quantile(key, np.linspace(0, 1, k + 1)[1:-1])
        lab = np.searchsorted(edges, key)
        mu = np.array([x[lab == j].mean() if order == "mean" else x.mean() for j in range(k)])
        var = np.array([((x[lab == j] - mu[j]) ** 2).mean() + 1e-4 * scale ** 2 for j in range(k)])
        A = np.full((k, k), 0.05 / (k - 1))
        np.fill_diagonal(A, 0.95)
        pi = np.full(k, 1 / k)
    floor, last = 1e-3 * scale ** 2, -np.inf
    for it in range(iters):
        b = _emit(x, mu, var)
        f, c = _forward(b, A, pi)
        ll = float(np.log(c).sum())
        g, xi = _estep(b, A, f, c)
        w = g.sum(0)
        A = xi + 0.1
        A[np.diag_indices(k)] += sticky * 0.1   # weak sticky prior: regimes persist
        A /= A.sum(1, keepdims=True)
        mu = (g * x[:, None]).sum(0) / w
        var = np.maximum((g * (x[:, None] - mu) ** 2).sum(0) / w, floor)
        pi = g[0] / g[0].sum()
        if ll - last < tol * abs(ll) and it > 3:
            break
        last = ll
    o = np.argsort(var if order == "var" else mu)
    m = HMM(mu[o], var[o], A[np.ix_(o, o)], pi[o], 0.0, it + 1)
    m.loglik = m.score(x)
    return m


def simulate(mu, var, A, n, rng):
    k = len(mu)
    z = np.empty(n, int)
    z[0] = 0
    cum = np.cumsum(A, 1)
    u = rng.random(n)
    for t in range(1, n):
        z[t] = min(k - 1, np.searchsorted(cum[z[t - 1]], u[t]))
    return np.asarray(mu)[z] + np.sqrt(np.asarray(var))[z] * rng.standard_normal(n), z
