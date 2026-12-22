"""7. Kyle (1985).   dP = l (X + U)

The equilibrium (one auction and N auctions) and the estimate of l from data.
"""
from dataclasses import dataclass
import math
import numpy as np
from scipy.optimize import brentq


def one_auction(sigma_v, sigma_u):
    """l = sv / 2su,  insider trades b (v - p0) with b = su / sv, half the information is revealed."""
    return sigma_v / (2 * sigma_u), sigma_u / sigma_v


@dataclass
class Sequential:
    lam: np.ndarray      # price impact at each auction
    beta: np.ndarray     # insider intensity per unit time
    sigma: np.ndarray    # variance of value still unrevealed, length N+1


def sequential(sigma_v, sigma_u, N):
    """Backward recursion from the last auction. The system is homogeneous in the
    terminal variance, so one pass from an arbitrary value plus a rescale is exact."""
    dt, su2 = 1.0 / N, sigma_u ** 2
    lam, bet, sig = np.empty(N), np.empty(N), np.empty(N + 1)
    a, S = 0.0, 1.0
    sig[N] = S
    for n in range(N - 1, -1, -1):
        if a == 0:
            l = math.sqrt(S / (2 * su2 * dt))
        else:
            g = lambda l: 2 * su2 * dt * l * l * (1 - a * l) - S * (1 - 2 * a * l)
            l = brentq(g, 0.0, 1 / (2 * a), xtol=1e-15, rtol=1e-13)
        b = (1 - 2 * a * l) / (2 * l * (1 - a * l) * dt)
        S = S / (1 - b * l * dt)
        a = 1 / (4 * l * (1 - a * l))
        lam[n], bet[n], sig[n] = l, b, S
    c = sigma_v ** 2 / sig[0]
    return Sequential(lam * math.sqrt(c), bet / math.sqrt(c), sig * c)


def newey_west(x, y, lags=None):
    """OLS of y on (1, x): slope, its autocorrelation-robust s.e., intercept, R2."""
    x, y = np.asarray(x, float), np.asarray(y, float)
    n = x.size
    X = np.column_stack([np.ones(n), x])
    XtX = np.linalg.pinv(X.T @ X)
    b = XtX @ (X.T @ y)
    e = y - X @ b
    L = int(4 * (n / 100) ** (2 / 9)) if lags is None else lags
    u = X * e[:, None]
    M = u.T @ u
    for j in range(1, L + 1):
        G = u[j:].T @ u[:-j]
        M += (1 - j / (L + 1)) * (G + G.T)
    V = XtX @ M @ XtX
    tot = float(((y - y.mean()) ** 2).sum())                  # where nothing moved there is nothing to explain
    return float(b[1]), math.sqrt(max(V[1, 1], 0)), float(b[0]), 1 - float((e ** 2).sum()) / tot if tot > 1e-12 else 0.0


def estimate(signed_volume, dp):
    """l-hat, s.e. and R2 from price change on net order flow."""
    l, se, _, r2 = newey_west(signed_volume, dp)
    return l, se, r2


def simulate_auctions(sigma_v, sigma_u, n, rng):
    """n independent one-shot auctions played at equilibrium: returns flow and price change."""
    lam, b = one_auction(sigma_v, sigma_u)
    v, u = rng.normal(0, sigma_v, n), rng.normal(0, sigma_u, n)
    f = b * v + u
    return f, lam * f, v
