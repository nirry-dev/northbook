"""Positive control for the smoothing test; K-state HMM match; G50 extras; PBO sensitivity; hidden-cost sensitivity."""
import json
import numpy as np
from math import sqrt
from numba import njit
from verify import compute, normal_book, beta_adjust, sharpe, pbo, psr0, OVERNIGHT, E, RUNS
d = compute()
ids, o, c, rf, half, m, res, vault, dates = (d[k] for k in ("ids", "o", "c", "rf", "half", "m", "res", "vault", "dates"))
T = len(o); K = {n: i for i, n in enumerate(ids)}
r = np.zeros(T); r[1:] = np.log(c[1:, 0] / c[:-1, 0]); x = r[1:]
win = np.arange(res.start, T - 2); out = d["held"][K["G50"]][:, 0] == 0

@njit
def fbk(x, mu, sd, P, pi):
    n, k = len(x), len(mu); a = np.zeros((n, k)); b = np.ones((n, k)); s = np.zeros(n); L = np.zeros((n, k)); xi = np.zeros((k, k))
    for j in range(k): L[:, j] = np.exp(-0.5 * ((x - mu[j]) / sd[j]) ** 2) / sd[j] + 1e-300
    for t in range(n):
        for j in range(k):
            q = pi[j] if t == 0 else 0.0
            if t: 
                for i in range(k): q += a[t-1, i] * P[i, j]
            a[t, j] = L[t, j] * q
        s[t] = a[t].sum(); a[t] /= s[t]
    for t in range(n - 2, -1, -1):
        for i in range(k):
            q = 0.0
            for j in range(k):
                w = P[i, j] * L[t+1, j] * b[t+1, j] / s[t+1]; q += w; xi[i, j] += a[t, i] * w
            b[t, i] = q
    return a, a * b, xi
def fitk(x, k, it, start=None):
    if start is None:
        s = x.std(); mu = np.full(k, x.mean()); sd = s * np.geomspace(.5, 2.2, k); P = np.full((k, k), .03 / max(k - 1, 1)) + np.eye(k) * (.97 - .03 / max(k - 1, 1)); pi = np.full(k, 1 / k)
    else: mu, sd, P, pi = [q.copy() for q in start]
    for _ in range(it):
        a, g, xi = fbk(x, mu, sd, P, pi); w = g.sum(0)
        mu = (g * x[:, None]).sum(0) / w; sd = np.sqrt((g * (x[:, None] - mu) ** 2).sum(0) / w); P = xi / xi.sum(1, keepdims=True); pi = g[0]
    q = np.argsort(sd); return mu[q].copy(), sd[q].copy(), P[q][:, q].copy(), pi[q].copy()
def report(nm, state):
    same = (state[win] == out[win]).mean(); both = (state[win] & out[win]).sum() / max((state[win] | out[win]).sum(), 1)
    print(f"  {nm:34} days out {state[win].mean():.3f} agree {same:.4f} overlap(Jaccard) {both:.3f}")
z = np.zeros(T)
for t in range(64, T): z[t] = abs(r[t]) / r[t-63:t].std()
def event(nm, st):
    ex = np.flatnonzero(st[1:] & ~st[:-1]) + 1; ex = ex[(ex > res.start) & (ex < T - 6)]
    print(f"  {nm:34} {len(ex):3} exits", " ".join(f"{j:+d}:{z[ex+j].mean():.2f}" for j in range(-3, 4)))
print("A. K-state HMMs vs G50's out-days (state decided on close t-1)")
ev = [("G50 actual", out)]
for k in (2, 3):
    full = fitk(x, k, 400); a, g, _ = fbk(x, *full)
    lag = lambda p: np.r_[0, 0, p[:-1]] if len(p) == T - 1 else p
    ff, sm = np.r_[0, 0, a[:-1, -1]] > .5, np.r_[0, 0, g[:-1, -1]] > .5
    ex = np.zeros(T); par = None
    for t0 in range(500, T - 1, 21):
        par = fitk(x[:t0], k, 25 if par else 200, par); aa, _, _ = fbk(x[: t0 + 21], *par); e = min(t0 + 21, T - 1); ex[t0 + 1 : e + 1] = aa[t0:e, -1]
    ex = np.r_[0, ex[:-1]] > .5
    for nm, s in ((f"{k}-state expanding, filtered", ex), (f"{k}-state full-sample params, filt", ff), (f"{k}-state smoothed (LOOKAHEAD)", sm)):
        report(nm, s); ev.append((nm, s))
print("  |SPY move| in sd around exits: real filtered books peak at -1; a smoothed (cheating) one spreads into 0,+1..")
for nm, s in ev: event(nm, s)
sm0 = np.r_[0, g[:, -1]] > .5
event("3-state smoothed, no lag (LOOKAHEAD)", sm0)
for nm, s in ev + [("3-state smoothed no lag", sm0)]:
    h = np.zeros((T, 22)); h[501:T-1, 0] = np.where(s[501:T-1], 0, np.round(E / o[501:T-1, 0])); gg, kk = normal_book(h, o, rf, half)
    print(f"  synthetic SPY gate from {nm:34} net research Sharpe {sharpe(beta_adjust(gg-kk, m)[0][res]):+.2f}")

print("\nB. G50"); k = K["G50"]; n50 = d["net"][k]; raw = d["gross"][k] - d["cost"][k]
g50 = json.loads((RUNS / "audit.json").read_text())["g50"]; print(json.dumps(g50, indent=0)[:6000])
w = d["held"][k][:, 0] * o[:, 0] / E
exits = np.flatnonzero((w[1:] == 0) & (w[:-1] > 0)) + 1; exits = exits[(exits >= res.start) & (exits < res.stop)]
print("research exits", len(exits), "days out", int((w[res] == 0).sum()), "of", res.stop - res.start)
spells = []
for e in exits:
    b = e
    while w[b] == 0 and b < res.stop: b += 1
    spells.append((str(dates[e]), str(dates[b]), b - e, float((-m[e:b]).sum())))
spells.sort(key=lambda s: -s[3]); tot = sum(s[3] for s in spells)
print("market excess return avoided by out-spells, total %.4f; top:" % tot, spells[:6], "bottom:", spells[-5:])
pos = np.sort([s[3] for s in spells])[::-1]; print("spells", len(pos), "winning", int((pos > 0).sum()), "total without best 1/2/3:", [round(float(pos[j:].sum()), 4) for j in (1, 2, 3)])
print("GFC warm-up (scored nowhere) %s..%s: G50 raw sum %.3f, SPY excess sum %.3f, days out %.2f" % (dates[501], dates[755], raw[501:756].sum(), m[501:756].sum(), (w[501:756] == 0).mean()))
inn, ou = res, w[res] == 0
print("net when OUT: sum %.4f  when IN: %.4f (days %d/%d)" % (n50[res][ou].sum(), n50[res][~ou].sum(), ou.sum(), (~ou).sum()))
rng = np.random.default_rng(0); y = n50[res]; n = len(y); bs = []
for _ in range(4000):
    s = rng.integers(0, n, n // 21 + 1); i = ((s[:, None] + np.arange(21)) % n).ravel()[:n]; bs.append(sharpe(y[i]))
print("block-bootstrap (21d) research Sharpe 2.5/50/97.5:", np.round(np.percentile(bs, [2.5, 50, 97.5]), 3), "P(<=0)", np.mean(np.array(bs) <= 0))
v = n50[vault]; bs = []; nv = len(v)
for _ in range(4000):
    s = rng.integers(0, nv, nv // 21 + 1); i = ((s[:, None] + np.arange(21)) % nv).ravel()[:nv]; bs.append(sharpe(v[i]))
print("vault Sharpe percentiles 2.5/5/10/90/95/97.5:", np.round(np.percentile(bs, [2.5, 5, 10, 90, 95, 97.5]), 3), "days", nv, "claimed interval", json.loads((RUNS / "daily.json").read_text(encoding="utf-8"))["trials"][12]["vault"]["interval"])
mv, rv = m[vault], raw[vault]
print("vault: raw G50 Sharpe %.3f vs SPY %.3f" % (sharpe(rv), sharpe(mv)))

print("\nC. residual market beta left in 'beta-adjusted' research returns")
for n_ in ids:
    y = d["net"][K[n_]][res]; b = np.cov(y, m[res])[0, 1] / m[res].var(ddof=1); a = y - b * m[res]
    if abs(b) > .03 or n_ in ("G30", "G50", "G70"): print(f"  {n_}: beta {b:+.3f}, corr {np.corrcoef(y, m[res])[0,1]:+.2f}, Sharpe {sharpe(y):+.2f} -> static-hedged {sharpe(a):+.2f}")

print("\nD. PBO with hopeless strategies removed")
R = d["net"][:, res].T; S = np.array([sharpe(R[:, j]) for j in range(31)])
def pbo_sub(cols):
    p, lam = pbo(R[:, cols]); return round(p, 4), len(cols), round(float(np.median(lam)), 3)
print("all", pbo_sub(np.arange(31)), "research Sharpe>0", pbo_sub(np.flatnonzero(S > 0)), ">0.2", pbo_sub(np.flatnonzero(S > .2)), "gross only, all 31", end=" ")
G = np.array([beta_adjust(d["gross"][j], m)[0][res] for j in range(31)]).T; print(round(pbo(G)[0], 4))

print("\nE. costs the definitions leave out, G50")
beta = d["beta"][k]; hedge_sh = np.round(beta * E / o[:, 0]); dq = np.abs(np.diff(hedge_sh, prepend=0))
hc = np.where(dq > 0, np.maximum(.35, .0035 * dq) + dq * .0032 + dq * o[:, 0] * half[0], 0) / E
wht = .15 * .018 * w / 252; whh = 0
for nm, q in (("as claimed", n50), ("+ daily-rebalanced SPY hedge costs", n50 - hc), ("+ 1%/yr borrow on hedge", n50 - hc - np.maximum(beta, 0) * .01 / 252), ("+ 15% US dividend withholding on 1.8% yield", n50 - hc - np.maximum(beta, 0) * .01 / 252 - wht)):
    print(f"  {nm:48} research {sharpe(q[res]):+.3f} vault {sharpe(q[vault]):+.3f}")
bar = np.array(json.loads((RUNS / "daily.json").read_text(encoding="utf-8"))["controls"]["bar"])
print("bar: 95%% quantile %.3f, max %.3f; G50 beats %.3f; if its Sharpe lost 0.05: %.3f, 0.10: %.3f" % (np.quantile(bar, .95), bar.max(), *(float((bar < s).mean()) for s in (S[k], S[k] - .05, S[k] - .1))))
for n_ in ("N1", "N3"):
    v_ = (d["held"][K[n_]] * c).sum(1) / E; q = d["gross"][K[n_]] - d["cost"][K[n_]]; print(n_, "with one night of cash interest charged:", round(sharpe(beta_adjust(q - v_ * rf, m)[0][res]), 3), "claimed", round(S[K[n_]], 3))
print("\nF. margin spread: +1.5%/yr on the debit when net exposure > 1 (IBKR-style), research Sharpe")
for n_ in ("T63G", "T63S", "T126S", "VG", "VS", "B1"):
    j = K[n_]; v_ = (d["held"][j] * o).sum(1) / E; q = d["gross"][j] - d["cost"][j] - np.maximum(v_ - 1, 0) * .015 / 252
    gr = (np.abs(d["held"][j]) * o).sum(1) / E
    print(f"  {n_}: {S[j]:+.3f} -> {sharpe(beta_adjust(q, m)[0][res]):+.3f}; net exposure>1 on {(v_[res] > 1.02).mean():.0%} of days, gross>2.05 on {(gr[res] > 2.05).mean():.0%}, max gross {gr.max():.2f}")
j = np.flatnonzero(dates == np.datetime64("2026-01-30"))[0]
print("2026-01-30:", {s: round(float(c[j, i] / c[j-1, i] - 1), 4) for i, s in enumerate(d["symbols"])})
