"""Timing forensics: does any position use information from after the open it traded at?"""
import numpy as np
from math import sqrt
from verify import compute, normal_book, beta_adjust, sharpe, OVERNIGHT, E
d = compute()
ids, o, c, rf, half, m, res = (d[k] for k in ("ids", "o", "c", "rf", "half", "m", "res"))
T, sym = len(o), d["symbols"]
full = slice(res.start, T)

def shifted(h, s):
    out = np.zeros_like(h)
    if s > 0: out[s:] = h[:-s]
    elif s < 0: out[:s] = h[-s:]
    else: out[:] = h
    return out

print("1. beta-adjusted GROSS Sharpe, research, positions shifted (lead = traded a day EARLIER)")
print(f"{'id':6}{'lead2':>8}{'lead1':>8}{'asis':>8}{'lag1':>8}{'lag2':>8}{'lag5':>8}   raw: lead1 asis lag1")
for k, n in enumerate(ids):
    if n in OVERNIGHT: continue
    row, raw = [], []
    for s in (-2, -1, 0, 1, 2, 5):
        g, _ = normal_book(shifted(d["held"][k], s), o, rf, half)
        row.append(sharpe(beta_adjust(g, m)[0][res])); raw.append(sharpe(g[res]))
    print(f"{n:6}" + "".join(f"{x:8.2f}" for x in row) + "   " + " ".join(f"{raw[i]:6.2f}" for i in (1, 2, 3)))

print("\n2. P&L of the day's TRADE (dheld) by segment, bp of equity per trading day and t-stat (dates 756..end)")
seg = {"C-1>O": (c[:-3], o[1:-2]), }
print(f"{'id':6}{'O-1>C-1':>16}{'C-1>O':>16}{'O>C (first 6.5h)':>18}{'C>O+1':>16}{'O+1>C+1':>16}{'C+1>O+2':>16}{'O+2>O+3':>16}")
for k, n in enumerate(ids):
    if n in OVERNIGHT: continue
    h = d["held"][k].astype(float)
    dh = np.diff(h, axis=0, prepend=0 * h[:1])
    t = np.arange(res.start, T - 4)
    q = dh[t] / E
    legs = [c[t-1]-o[t-1], o[t]-c[t-1], c[t]-o[t], o[t+1]-c[t], c[t+1]-o[t+1], o[t+2]-c[t+1], o[t+3]-o[t+2]]
    s = ""
    for l in legs:
        p = (q * l).sum(1) * 1e4
        s += f"{p.mean():9.2f} ({p.mean()/p.std(ddof=1)*sqrt(len(p)):5.1f})"
    print(f"{n:6}{s}")

print("\n3. Which price sizes the shares?  SPY-only books: spread of held*price/E on days a full position was opened from flat")
for n in ("G30", "G50", "G70", "H80", "H90", "M1"):
    h = d["held"][ids.index(n)][:, 0].astype(float)
    e = np.flatnonzero((h[1:] > 0) & (h[:-1] == 0)) + 1
    print(n, len(e), {name: f"{(h[e]*p/E).mean():.5f}+-{(h[e]*p/E).std():.5f}" for name, p in
          (("C-1", c[e-1, 0]), ("O", o[e, 0]), ("C", c[e, 0]), ("O-1", o[e-1, 0]))})
