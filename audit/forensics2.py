"""Second-round forensics: volatility-type lookahead (HMM smoothing), sizing at the open, endpoint of each signal."""
import numpy as np
from math import sqrt
from numba import njit
from verify import compute, normal_book, beta_adjust, sharpe, OVERNIGHT, E
d = compute()
ids, o, c, rf, half, m, res, dates = (d[k] for k in ("ids", "o", "c", "rf", "half", "m", "res", "dates"))
T = len(o); K = {n: i for i, n in enumerate(ids)}
r = np.zeros(T); r[1:] = np.log(c[1:, 0] / c[:-1, 0])

@njit
def fb(x, mu, sd, P, pi):
    n = len(x); a = np.zeros((n, 2)); b = np.ones((n, 2)); s = np.zeros(n); L = np.zeros((n, 2))
    for j in range(2): L[:, j] = np.exp(-0.5 * ((x - mu[j]) / sd[j]) ** 2) / sd[j] + 1e-300
    for t in range(n):
        for j in range(2):
            a[t, j] = L[t, j] * (pi[j] if t == 0 else a[t-1, 0] * P[0, j] + a[t-1, 1] * P[1, j])
        s[t] = a[t].sum(); a[t] /= s[t]
    for t in range(n - 2, -1, -1):
        for i in range(2):
            b[t, i] = (P[i, 0] * L[t+1, 0] * b[t+1, 0] + P[i, 1] * L[t+1, 1] * b[t+1, 1]) / s[t+1]
    g = a * b
    xi = np.zeros((2, 2))
    for t in range(n - 1):
        for i in range(2):
            for j in range(2): xi[i, j] += a[t, i] * P[i, j] * L[t+1, j] * b[t+1, j] / s[t+1]
    return a, g, xi

def fit(x, it=150, start=None):
    if start is None:
        s = x.std(); mu = np.array([x.mean(), x.mean()]); sd = np.array([0.6 * s, 1.8 * s]); P = np.array([[.98, .02], [.05, .95]]); pi = np.array([.7, .3])
    else: mu, sd, P, pi = [q.copy() for q in start]
    for _ in range(it):
        a, g, xi = fb(x, mu, sd, P, pi)
        w = g.sum(0); mu = (g * x[:, None]).sum(0) / w; sd = np.sqrt((g * (x[:, None] - mu) ** 2).sum(0) / w)
        P = xi / xi.sum(1, keepdims=True); pi = g[0]
    if sd[0] > sd[1]: mu, sd, P, pi = mu[::-1].copy(), sd[::-1].copy(), P[::-1, ::-1].copy(), pi[::-1].copy()
    return mu, sd, P, pi

# expanding fits every 21 days (my own choice), filtered; vs full-sample smoothed
x = r[1:]
flt = np.zeros(T); par = None
for t0 in range(500, T, 21):
    par = fit(x[:t0], 40 if par else 200, par)
    a, _, _ = fb(x[: min(t0 + 21, T - 1)], *par)
    flt[t0 + 1 : min(t0 + 22, T)] = a[t0 : min(t0 + 21, T - 1), 1]
full = fit(x, 300)
af, gf, _ = fb(x, *full)
smooth, filt_full = np.r_[0, gf[:, 1]], np.r_[0, af[:, 1]]
win = np.arange(res.start, T - 2)
print("A. G-gates: share of days whose in/out state matches my 2-state HMM on SPY close-to-close returns")
for n, th in (("G30", .3), ("G50", .5), ("G70", .7)):
    out = d["held"][K[n]][:, 0] == 0
    f = lambda p, lag: (out[win] == (p[win - lag] > th)).mean()
    print(n, "days out %.3f" % out[win].mean(), {f"{nm} info to close t{-l:+d}": round(f(p, l), 4) for nm, p in (("filtered/expanding", flt), ("filtered/full-params", filt_full), ("smoothed/full", smooth)) for l in (0, 1, 2)})

print("\nB. |SPY close-to-close| in trailing-63d s.d. around gate switches (day 0 = day of the opening trade). Filtered => spike at -1, none needed at 0+")
z = np.zeros(T)
for t in range(64, T): z[t] = abs(r[t]) / r[t-63:t].std()
base = z[res.start:].mean()
for n in ("G30", "G50", "G70", "H80", "H90"):
    h = d["held"][K[n]][:, 0] > 0
    ex = np.flatnonzero(~h[1:] & h[:-1]) + 1; en = np.flatnonzero(h[1:] & ~h[:-1]) + 1
    ex, en = [q[(q > res.start) & (q < T - 6)] for q in (ex, en)]
    print(n, f"base {base:.2f} exits {len(ex)}", [f"{j:+d}:{z[ex + j].mean():.2f}" for j in range(-4, 5)], f"entries {len(en)}", [f"{j:+d}:{z[en + j].mean():.2f}" for j in range(-4, 5)])

print("\nC. exposure change vs |r|: corr(d exposure_t, |z|) by day offset, vol-timers + gates")
for n in ("G50", "VG", "VS", "H80", "H90"):
    w = d["held"][K[n]][:, 0] * o[:, 0] / E; dw = np.diff(w, prepend=0)
    t = np.arange(res.start, T - 4)
    print(n, [f"{j:+d}:{np.corrcoef(dw[t], z[t + j])[0, 1]:+.3f}" for j in range(-3, 4)])

print("\nD. resize every trade at yesterday's close instead of today's open: net research Sharpe")
prev = np.vstack([o[:1], c[:-1]])
for n in ids:
    if n in OVERNIGHT: continue
    h = d["held"][K[n]].astype(float); alt = h.copy(); ch = np.diff(h, axis=0, prepend=0 * h[:1]) != 0
    tgt = np.round(h * o / prev)
    for t in range(1, T): alt[t] = np.where(ch[t], tgt[t], alt[t-1])
    g, k = normal_book(alt, o, rf, half); s = sharpe(beta_adjust(g - k, m)[0][res]); s0 = sharpe(d["net"][K[n]][res])
    print(f"{n}:{s0:+.3f}->{s:+.3f}", end="  ")

print("\n\nE. trend/reversal signal endpoints: agreement with my own signal ending at different prices")
sec = list(range(13, 22))
def daily_corr(h, sig, days):
    out = []
    for t in days:
        a, b = h[t], sig[t]
        if a.std() > 0 and b.std() > 0: out.append(np.corrcoef(a, b)[0, 1])
    return np.mean(out)
days = np.arange(res.start, T - 2)
for n, L in (("R1", 1), ("R5", 5), ("R10", 10), ("S126", 126), ("S252", 252)):
    hv = (d["held"][K[n]] * o)[:, sec]; row = {}
    for nm, end, st in (("C-2", 2, 0), ("C-1", 1, 0), ("C (peek)", 0, 0)):
        s = np.zeros((T, 9)); e = np.arange(L + 3, T); s[e] = c[e - end][:, sec] / c[e - end - L][:, sec] - 1
        row[nm] = round(daily_corr(hv, s, days), 4)
    s = np.zeros((T, 9)); s[e] = o[e][:, sec] / c[e - 1 - L][:, sec] - 1; row["O (gap incl.)"] = round(daily_corr(hv, s, days), 4)
    print(n, row)
for n, L in (("T63S", 63), ("T126S", 126), ("T252S", 252)):
    h = np.sign(d["held"][K[n]]); row = {}
    for nm, end in (("C-2", 2), ("C-1", 1), ("C (peek)", 0)):
        s = np.sign(c[days - end] / c[days - end - L] - 1); ok = h[days] != 0
        row[nm] = round((s[ok] == h[days][ok]).mean(), 5)
    s = np.sign(o[days] / c[days - 1 - L] - 1); row["O"] = round((s[ok] == h[days][ok]).mean(), 5)
    print(n, row)
