"""10. Almgren-Chriss.   x(t) = X sinh(k (T - t)) / sinh(k T)

Discrete-time version: cost = permanent + spread + temporary impact, risk = price
variance while holding. `urgency` is the risk aversion that trades one for the other.
"""
from dataclasses import dataclass
import math
import numpy as np


@dataclass
class Schedule:
    t: np.ndarray        # N+1 times
    hold: np.ndarray     # shares still held at each time
    slices: np.ndarray   # shares traded in each of the N intervals
    kappa: float
    cost: float
    sd: float


def cost_var(slices, tau, sigma, eta, gamma=0.0, eps=0.0):
    """Expected cost and variance of any schedule (sigma is price s.d. per sqrt(time))."""
    n = np.asarray(slices, float)
    X = n.sum()
    x = X - np.cumsum(n)
    eta_t = eta - 0.5 * gamma * tau
    return (0.5 * gamma * X * X + eps * np.abs(n).sum() + eta_t / tau * float((n * n).sum()),
            sigma * sigma * tau * float((x * x).sum()))


def schedule(X, T, N, sigma, eta, urgency, gamma=0.0, eps=0.0):
    tau = T / N
    eta_t = eta - 0.5 * gamma * tau
    if eta_t <= 0:
        raise ValueError("temporary impact must exceed half the permanent impact per slice")
    t = np.linspace(0, T, N + 1)
    k = math.acosh(1 + 0.5 * tau * tau * urgency * sigma * sigma / eta_t) / tau
    if k * T < 1e-6:
        hold = X * (1 - t / T)
    else:                                    # ratio of sinh written with exponentials so it cannot overflow
        hold = X * np.exp(-k * t) * -np.expm1(-2 * k * (T - t)) / -math.expm1(-2 * k * T)
    hold[-1] = 0.0
    n = -np.diff(hold)
    c, v = cost_var(n, tau, sigma, eta, gamma, eps)
    return Schedule(t, hold, n, k, c, math.sqrt(v))


def frontier(X, T, N, sigma, eta, urgencies, **kw):
    s = [schedule(X, T, N, sigma, eta, u, **kw) for u in urgencies]
    return np.array([[q.sd, q.cost] for q in s])
