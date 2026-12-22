"""Daily research engine: every registered hypothesis on one set of prices.

Timing: a decision uses prices up to the close of day t, trades at the open of
t+1 and earns open-to-open from there. (Overnight trades enter at a close that
was scheduled the day before.) Positions are whole shares on a fixed US$ equity.
"""
from dataclasses import dataclass
import math
import numpy as np
from numba import njit
from ..models import garch, hmm, hawkes, kalman, bayes
from . import registry
from .prices import SECTORS, UNIVERSE

N = len(UNIVERSE)
SPY = UNIVERSE.index("SPY")
SEC = np.array([UNIVERSE.index(s) for s in SECTORS])
PAIRS = [(UNIVERSE.index(a), UNIVERSE.index(b)) for a, b in (("EWA", "EWC"), ("SLV", "GLD"), ("LQD", "IEF"), ("QQQ", "SPY"))]
WARM, REFIT, WINDOW, START = 500, 252, 1000, 756      # START: first day that counts, three years in
EQUITY = 100_000.0
# Half-spread paid at the open, as a fraction. An assumption, wider than midday quotes on purpose.
HALF = np.array([1e-4 if s in ("SPY", "QQQ", "IWM", "TLT", "GLD") else 4e-4 if s in ("EWC", "EWA", "DBC", "SLV") else 2e-4 for s in UNIVERSE])
SHORT_DRAG = 0.01 / 252                                # borrow fee and lost interest on short proceeds, 1% a year


@dataclass
class World:
    O: np.ndarray
    C: np.ndarray
    V: np.ndarray
    rf: np.ndarray           # cash return per day
    month: np.ndarray        # calendar month of each day

    def __post_init__(self):
        self.r = np.vstack([np.zeros(N), self.C[1:] / self.C[:-1] - 1])
        self.oo = np.vstack([self.O[1:] / self.O[:-1] - 1, np.zeros(N)])      # open t -> open t+1
        self.mkt = self.oo[:, SPY] - self.rf


def real_world():
    from .prices import load
    o, c, v = load()
    u = list(UNIVERSE)
    return World(o[u].to_numpy(), c[u].to_numpy(), v[u].to_numpy(), c["^IRX"].to_numpy() / 100 / 252, c.index.month.to_numpy()), c.index


@njit(cache=True)
def _plant(on, day, sec, c):
    """Add a true sector-reversal edge to the intraday half of each day, strength c (in daily s.d.)."""
    T = on.shape[0]
    k = sec.size
    tot = np.zeros((T, k))
    sd = np.array([day[:, s].std() for s in sec])
    for t in range(T):
        if t > 5:
            f = np.zeros(k)
            for j in range(k):
                for u in range(t - 5, t):
                    f[j] += tot[u, j]
            f = (f - f.mean()) / (f.std() + 1e-12)
            for j in range(k):
                day[t, sec[j]] -= c * sd[j] * f[j]
        for j in range(k):
            tot[t, j] = (1 + on[t, sec[j]]) * (1 + day[t, sec[j]]) - 1


def fake_world(w, seed, edge=0.0):
    """Real volatility, correlations and fat tails with no predictability: each half-day's
    returns are demeaned and multiplied by one coin flip shared by all funds."""
    g = np.random.default_rng(seed)
    T = len(w.O)
    on = np.vstack([np.zeros(N), w.O[1:] / w.C[:-1] - 1])
    day = w.C / w.O - 1
    on = (on - on.mean(0)) * g.choice([-1.0, 1.0], (T, 1))
    day = (day - day.mean(0)) * g.choice([-1.0, 1.0], (T, 1))
    if edge:
        _plant(on, day, SEC, edge)
    C = 100 * np.cumprod((1 + on) * (1 + day), 0)
    return World(C / (1 + day), C, w.V, np.zeros(T), w.month)


# --- causal model panels -------------------------------------------------------

def blocks(T):
    """(fit window start, block start, block end): models are refit yearly on past data only."""
    return [(max(0, b - WINDOW), b, min(T, b + REFIT)) for b in range(WARM, T, REFIT)]


def garch_vol(w):
    """Next-day volatility forecast made at each close."""
    out = np.full(w.r.shape, np.nan)
    for i in range(N):
        m = None
        for a, b, e in blocks(len(w.r)):
            m = garch.fit(w.r[max(a, 1):b, i], start=m)
            out[b:e, i] = np.sqrt(m.variances(w.r[max(a, 1):e, i])[1:][-(e - b):])
    return out


def roll_vol(w, n=63):
    c = np.cumsum(np.vstack([np.zeros(N), w.r ** 2]), 0)
    out = np.full(w.r.shape, np.nan)
    out[n:] = np.sqrt((c[n + 1:] - c[1:-n]) / n)
    return out


def regimes(w):
    x = 100 * w.r[:, SPY]
    out = np.full((len(x), 3), np.nan)
    for a, b, e in blocks(len(x)):
        a = max(1, b - 2 * WINDOW)
        out[b:e] = hmm.fit(x[a:b], iters=60).filter(x[a:e])[-(e - b):]
    return out


@njit(cache=True)
def _intensity(hit, mu, al, be):
    out, R = np.empty(hit.size), 0.0
    for t in range(hit.size):
        R = R * math.exp(-be) + hit[t]
        out[t] = mu + al * R
    return out


def shock_rank(w, sd):
    """Where today's Hawkes intensity of large S&P moves sits in its own past (0 to 1)."""
    r = np.abs(w.r[:, SPY])
    hit = np.zeros(len(r))
    hit[64:] = r[64:] > 1.5 * sd[63:-1, SPY]
    out = np.full(len(r), np.nan)
    for a, b, e in blocks(len(r)):
        a = max(64, b - 2 * WINDOW)
        t = np.flatnonzero(hit[a:b]) + 1.0
        m = hawkes.fit(t, T=b - a) if t.size > 10 else hawkes.Hawkes(np.array([.1]), np.zeros((1, 1)), 1., 0, 0)
        lam = _intensity(hit[a:e], m.mu[0], m.alpha[0, 0], m.beta)
        out[b:e] = np.searchsorted(np.sort(lam[:b - a]), lam[b - a:]) / (b - a)
    return out


def pair_signals(w):
    """For each pair: standardised one-step error and hedge ratio at each close."""
    lp = np.log(w.C)
    z, h = np.full((len(lp), len(PAIRS)), np.nan), np.full((len(lp), len(PAIRS)), np.nan)
    for k, (y, x) in enumerate(PAIRS):
        for a, b, e in blocks(len(lp)):
            Y, X = lp[a:e, y] - lp[a, y], lp[a:e, x] - lp[a, x]
            q, r = kalman.fit_pair(Y[:b - a], X[:b - a])
            _, B, E, S = kalman.run_pair(Y, X, q, r)
            z[b:e, k], h[b:e, k] = (E / np.sqrt(S))[-(e - b):], B[-(e - b):]
    return z, h


# --- positions ---------------------------------------------------------------

def past(w, n):
    out = np.full(w.C.shape, np.nan)
    out[n:] = w.C[n:] / w.C[:-n] - 1
    return out


def cross(score, cols, gross=1.0):
    """Dollar-neutral weights from a score, across `cols`."""
    s = score[:, cols]
    s = s - s.mean(1, keepdims=True)
    W = np.zeros((len(score), N))
    W[:, cols] = gross * s / (np.abs(s).sum(1, keepdims=True) + 1e-12)
    return W


def smooth(x, n):
    c = np.cumsum(np.nan_to_num(np.vstack([np.zeros((1, x.shape[1])), x])), 0)
    out = np.zeros(x.shape)
    out[n - 1:] = (c[n:] - c[:-n]) / n
    return out


@njit(cache=True)
def _pairs(z, enter, leave):
    s = np.zeros(z.shape)
    for k in range(z.shape[1]):
        p = 0.0
        for t in range(z.shape[0]):
            v = z[t, k]
            if v != v:
                p = 0.0
            elif abs(v) > enter:
                p = -1.0 if v > 0 else 1.0
            elif p * v > -leave:          # back through the middle
                p = 0.0
            s[t, k] = p
    return s


def ridge_scores(w, gv, flow, penalties):
    f = np.stack([past(w, 63) / gv / 8, past(w, 252) / gv / 16, past(w, 5) / gv / 2.2, w.r / gv, flow,
                  gv / roll_vol(w, 252) - 1], 2)
    f = np.clip(f, -5, 5)
    T = len(w.r)
    y = np.full((T, N), np.nan)
    y[:-6] = (w.O[6:] / w.O[1:-5] - 1) / gv[:-6] / 2.2       # open t+1 to open t+6, what a decision at t can earn
    y[:-6] -= y[:-6].mean(1, keepdims=True)
    ok = np.isfinite(f).all(2) & np.isfinite(y)
    out = [np.zeros((T, N)) for _ in penalties]
    for a, b, e in blocks(T):
        if b < START:
            continue
        m = ok[:b - 6]                                       # purge: no label may reach into the block
        X, Y = f[:b - 6][m], y[:b - 6][m]
        A, c = X.T @ X, X.T @ Y
        for o, l in zip(out, penalties):
            o[b:e] = np.nan_to_num(f[b:e]) @ np.linalg.solve(A + l * np.eye(f.shape[2]), c)
    return out


def targets(w):
    """Desired weights at each close for every registered trial, and the regime panel."""
    T = len(w.r)
    gv, sv = garch_vol(w), roll_vol(w)
    P, shock = regimes(w), shock_rank(w, sv)
    z, h = pair_signals(w)
    day = w.C / w.O - 1
    av = np.vstack([np.full((20, N), np.nan), smooth(w.V, 20)[19:-1]])
    flow = np.clip(day / sv * np.sqrt(w.V / av), -5, 5)
    spy = np.zeros((T, N)); spy[:, SPY] = 1
    x = [p["ridge"] for i, *_, p in registry.DAILY if i[0] == "X"]
    ridge = dict(zip([i for i, *_ in registry.DAILY if i[0] == "X"], ridge_scores(w, gv, flow, x)))
    days_left = np.zeros(T)                                  # is the next session in the last-1 / first-3 window?
    new = np.r_[True, w.month[1:] != w.month[:-1]]
    pos = np.arange(T) - np.maximum.accumulate(np.where(new, np.arange(T), 0))
    days_left[(pos <= 1)] = 1                                # hold after trading days 1 and 2
    days_left[pos >= 20] = 1                                 # month end by count, since the true last day is not known ahead
    W = {}
    for i, fam, _, _, p in registry.DAILY:
        if fam == "Trend":
            v = gv if p["vol"] == "garch" else sv
            u = np.sign(past(w, p["n"])) * np.minimum(0.10 / 15.87 / v, 1.5) * 3 / N
            W[i] = u / np.maximum(1, np.abs(u).sum(1, keepdims=True) / 2)
        elif fam == "Sector reversal":
            W[i] = cross(-past(w, p["n"]) / gv, SEC)
        elif fam == "Sector momentum":
            m = np.full(w.C.shape, np.nan)
            m[p["n"]:] = w.C[p["n"] - 21:-21] / w.C[:-p["n"]] - 1
            W[i] = cross(smooth(m / gv, 5), SEC)
        elif fam == "Regime gate":
            W[i] = spy * (P[:, 2:] < p["p"])
        elif fam == "Volatility timing":
            v = (gv if p["vol"] == "garch" else roll_vol(w, 21))[:, SPY]
            W[i] = spy * np.minimum(0.12 / 15.87 / v, 1.5)[:, None]
        elif fam == "Kalman pairs":
            s, U = _pairs(z, p["z"], 0.0), np.zeros((T, N))
            for k, (y, c) in enumerate(PAIRS):
                g = 1 + np.abs(h[:, k])
                U[:, y] += s[:, k] / g / len(PAIRS) * 2
                U[:, c] -= s[:, k] * h[:, k] / g / len(PAIRS) * 2
            W[i] = U
        elif fam == "Overnight":
            U = np.zeros((T, N))
            c = [SPY] if p["set"] == "spy" else [UNIVERSE.index(s) for s in ("SPY", "QQQ", "IWM")]
            U[:, c] = 1 / len(c)
            W[i] = U
        elif fam == "Turn of month":
            W[i] = spy * days_left[:, None]
        elif fam == "Order flow":
            W[i] = cross(p["sign"] * smooth(flow, p["n"]), np.arange(N))
        elif fam == "Shock clustering":
            W[i] = spy * (shock < p["q"])[:, None]
        elif fam == "Ridge blend":
            W[i] = cross(ridge[i], np.arange(N))
        W[i] = np.nan_to_num(W[i], posinf=0, neginf=0) if i in W else None
        if W[i] is not None:
            W[i][:WARM] = 0
    return W, P


# --- execution ---------------------------------------------------------------

@njit(cache=True)
def _fee(n, px, sell):
    if n <= 0:
        return 0.0
    v = n * px
    c = min(max(0.35, 0.0035 * n), 0.01 * v)
    c = c * 1.000735 + 0.0002 * n + 0.0030 * n + 0.000003 * n
    return c + (0.0000206 * v + 0.000195 * n if sell else 0.0)


@njit(cache=True)
def execute(W, O, rf, half, equity, band, drag):
    """Trade targets at the next open. Returns gross and cost return per day, and shares held."""
    T, n = W.shape
    gross, cost = np.zeros(T), np.zeros(T)
    held = np.zeros((T, n))
    h = np.zeros(n)
    for t in range(T - 2):
        o, nx = O[t + 1], O[t + 2]
        for i in range(n):
            q = np.round(W[t, i] * equity / o[i])
            d = q - h[i]
            if d != 0 and (abs(d) * o[i] >= band * equity or q == 0):
                cost[t + 1] += (_fee(abs(d), o[i], d < 0) + abs(d) * o[i] * half[i]) / equity
                h[i] = q
            v = h[i] * o[i] / equity
            gross[t + 1] += h[i] * (nx[i] - o[i]) / equity - v * rf[t + 1] - (drag * -v if v < 0 else 0.0)
            held[t + 1, i] = h[i]
    for i in range(n):                     # close whatever is left at the last open, and pay for it
        if h[i] != 0:
            cost[T - 1] += (_fee(abs(h[i]), O[T - 1, i], h[i] > 0) + abs(h[i]) * O[T - 1, i] * half[i]) / equity
    return gross, cost, held


@njit(cache=True)
def overnight(W, O, C, half, equity):
    """Buy at the close of t (decided the day before), sell at the open of t+1."""
    T, n = W.shape
    gross, cost = np.zeros(T), np.zeros(T)
    held = np.zeros((T, n))
    for t in range(1, T - 1):
        for i in range(n):
            q = np.round(W[t - 1, i] * equity / C[t, i])
            if q > 0:
                gross[t] += q * (O[t + 1, i] - C[t, i]) / equity
                cost[t] += (_fee(q, C[t, i], False) + _fee(q, O[t + 1, i], True) + q * half[i] * (C[t, i] + O[t + 1, i])) / equity
                held[t, i] = q
    return gross, cost, held


def beta_adjust(x, m, n=252):
    """Subtract market beta estimated on the previous n days, lagged so it was known at the time."""
    c = lambda v: np.cumsum(np.r_[0, v])
    sx, sm, sxm, smm = c(x), c(m), c(x * m), c(m * m)
    out = x.copy()
    t = np.arange(n + 2, len(x))
    a, b = t - 1 - n, t - 1                                 # days t-1-n .. t-2
    mx, mm = (sx[b] - sx[a]) / n, (sm[b] - sm[a]) / n
    beta = ((sxm[b] - sxm[a]) / n - mx * mm) / ((smm[b] - smm[a]) / n - mm ** 2)
    out[t] = x[t] - beta * m[t]
    return out


def run(w, keep=False):
    """All trials on one world: beta-adjusted net returns (T x trials), the same at double cost, regimes."""
    W, P = targets(w)
    ids = [i for i, *_ in registry.DAILY]
    A, D, books = {}, {}, {}
    for i, fam, *_ in registry.DAILY:
        if W[i] is None:
            continue
        g, c, held = overnight(W[i], w.O, w.C, HALF, EQUITY) if fam == "Overnight" else execute(W[i], w.O, w.rf, HALF, EQUITY, 0.01, SHORT_DRAG)
        A[i], D[i] = beta_adjust(g - c, w.mkt), beta_adjust(g - 2 * c, w.mkt)
        if keep:
            books[i] = dict(gross=g, cost=c, held=held)
    # Bayes blend: monthly, size each daily-rebalanced trial by its posterior edge over the last three years
    pool = [i for i, fam, *_ in registry.DAILY if fam not in ("Overnight", "Bayes blend")]
    M = np.column_stack([A[i] for i in pool])
    U, s = np.zeros(w.C.shape), np.zeros(len(pool))
    for t in range(START, len(M)):
        if (t - START) % 21 == 0:
            H = M[max(WARM, t - 756):t - 1]                  # the return for day t-1 ends at the open of t
            s = np.array([bayes.prior_for(max(x.std(), 1e-6), 252).update(x).size(0.25, 2.0) for x in H.T])
            s = s / max(1.0, s.sum() / 2)
        if s.any():
            for k in np.flatnonzero(s):
                U[t] += s[k] * W[pool[k]][t]
    W["B1"] = U
    g, c, held = execute(U, w.O, w.rf, HALF, EQUITY, 0.01, SHORT_DRAG)
    A["B1"], D["B1"] = beta_adjust(g - c, w.mkt), beta_adjust(g - 2 * c, w.mkt)
    if keep:
        books["B1"] = dict(gross=g, cost=c, held=held)
    out = dict(ids=ids, net=np.column_stack([A[i] for i in ids]), dear=np.column_stack([D[i] for i in ids]), regime=P)
    return (out, W, books) if keep else out
