"""Statistics that account for how many ideas were tried (Bailey and Lopez de Prado)."""
import itertools
import math
import numpy as np
from scipy import stats

EULER = 0.5772156649015329


def sharpe(x, axis=0):
    """Per-period Sharpe ratio (0 where a series never moves)."""
    x = np.asarray(x, float)
    s = x.std(axis=axis, ddof=1)
    return np.divide(x.mean(axis=axis), s, out=np.zeros_like(np.asarray(s, float)), where=np.asarray(s) > 1e-12)


def psr(x, bench=0.0):
    """Probability that the true Sharpe exceeds `bench` (per period), allowing for skew and fat tails."""
    x = np.asarray(x, float)
    sr = float(sharpe(x))
    if sr == 0:
        return 0.5 if bench == 0 else 0.0
    g3, g4 = stats.skew(x), stats.kurtosis(x, fisher=False)
    v = max(1e-12, 1 - g3 * sr + (g4 - 1) / 4 * sr * sr)
    return float(stats.norm.cdf((sr - bench) * math.sqrt(x.size - 1) / math.sqrt(v)))


def luck_bar(trial_sharpes):
    """Expected best Sharpe among N worthless trials with this spread of results."""
    s = np.asarray(trial_sharpes, float)
    n = max(2, s.size)
    z = stats.norm.ppf
    return float(s.std(ddof=1) * ((1 - EULER) * z(1 - 1 / n) + EULER * z(1 - 1 / (n * math.e))))


def dsr(x, trial_sharpes):
    """Deflated Sharpe: PSR against the best result luck alone would produce."""
    return psr(x, luck_bar(trial_sharpes))


def pbo(R, blocks=12):
    """Probability of backtest overfitting: how often the in-sample winner lands in the
    bottom half out of sample, over every way of splitting time into two halves."""
    R = np.asarray(R, float)
    n = R.shape[0] // blocks * blocks
    B = R[-n:].reshape(blocks, -1, R.shape[1])
    m, s1, s2 = B.shape[1], B.sum(1), (B ** 2).sum(1)
    combos = np.array(list(itertools.combinations(range(blocks), blocks // 2)))
    mask = np.zeros((len(combos), blocks))
    np.put_along_axis(mask, combos, 1, 1)

    def sr(w):
        k = m * blocks / 2
        mu = w @ s1 / k
        return mu / np.sqrt(np.maximum(w @ s2 / k - mu ** 2, 1e-18))
    a, b = sr(mask), sr(1 - mask)
    best = a.argmax(1)
    pick = b[np.arange(len(best)), best]
    rank = ((b < pick[:, None]).sum(1) + 0.5 * ((b == pick[:, None]).sum(1) - 1) + 1) / (R.shape[1] + 1)
    return float((rank <= 0.5).mean()), np.log(rank / (1 - rank))


def sharpe_interval(x, per_year=252, q=0.95, n=2000, block=20, seed=0):
    """Stationary-bootstrap interval for the annualised Sharpe."""
    x = np.asarray(x, float)
    g, T = np.random.default_rng(seed), x.size
    jump = g.random((n, T)) < 1 / block
    jump[:, 0] = True
    start = g.integers(0, T, (n, T))
    at = np.maximum.accumulate(np.where(jump, np.arange(T), 0), 1)
    idx = (np.take_along_axis(start, at, 1) + np.arange(T) - at) % T
    s = sharpe(x[idx], axis=1) * math.sqrt(per_year)
    return tuple(float(v) for v in np.quantile(s, [(1 - q) / 2, (1 + q) / 2]))
