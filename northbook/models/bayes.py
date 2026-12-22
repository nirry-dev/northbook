"""5. Bayesian inference.   P(th | D) = P(D | th) P(th) / P(D)

Normal-inverse-gamma prior on (mean, variance) of the edge per observation. It
is conjugate, so the posterior is exact and updating one point at a time gives
the same answer as updating on everything at once.
"""
from dataclasses import dataclass
import math
import numpy as np
from scipy import stats


@dataclass
class Edge:
    m: float = 0.0       # prior mean edge: none
    k: float = 20.0      # prior weight, in observations: a sceptic worth 20 trades
    a: float = 2.0
    b: float = 1.0
    n: int = 0

    def update(self, x):
        x = np.atleast_1d(np.asarray(x, float))
        n, xb = x.size, float(x.mean())
        s = float(((x - xb) ** 2).sum())
        k = self.k + n
        return Edge((self.k * self.m + n * xb) / k, k, self.a + n / 2,
                    self.b + 0.5 * s + 0.5 * self.k * n * (xb - self.m) ** 2 / k, self.n + n)

    @property
    def scale(self):
        return math.sqrt(self.b / (self.a * self.k))

    @property
    def dist(self):
        return stats.t(2 * self.a, self.m, self.scale)

    @property
    def p_positive(self):
        return float(self.dist.sf(0.0))

    def interval(self, q=0.95):
        return tuple(float(v) for v in self.dist.interval(q))

    @property
    def kelly(self):
        """Posterior mean of mean/variance, the growth-optimal fraction."""
        return self.m * self.a / self.b

    def size(self, fraction=0.25, cap=1.0):
        """Fractional Kelly, shrunk to zero as P(edge > 0) falls to a coin flip."""
        return float(np.clip(fraction * self.kelly * max(0.0, 2 * self.p_positive - 1), 0.0, cap))


def prior_for(scale, k=20.0):
    """Zero-edge prior whose expected variance matches the scale of the data."""
    return Edge(0.0, k, 2.0, float(scale) ** 2)
