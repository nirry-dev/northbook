import json, numpy as np
from verify import compute, sharpe, RUNS, E
d = compute(); k = d["ids"].index("G50"); res, v = d["res"], d["vault"]; m = d["m"]; w = d["held"][k][:, 0] * d["o"][:, 0] / E; b = d["beta"][k]; n = d["net"][k]
bar = np.array(json.loads((RUNS / "daily.json").read_text(encoding="utf-8"))["controls"]["bar"])
print({s: float((bar < s).mean()) for s in (.681, .575, .563, .505, .48, .43)}, "worlds above G50", int((bar >= sharpe(n[res])).sum()))
i = (w[res] > 0); lo = i & (b[res] < .8)
print("in-days beta<0.8:", lo.sum(), "mean beta", b[res][lo].mean(), "SPY excess ann", m[res][lo].mean()*252, "SPY sharpe there", sharpe(m[res][lo]))
print("in-days beta>=0.8 net sum", n[res][i & (b[res] >= .8)].sum(), "Sharpe", sharpe(n[res][i & (b[res] >= .8)]))
print("approx check net ~ (w-b)*m:", np.corrcoef(n[res], ((w-b)*m)[res])[0,1], ((w-b)*m)[res].sum(), n[res].sum())
print("ann: G50 unhedged", (d['gross'][k]-d['cost'][k])[res].mean()*252, "SPY", m[res].mean()*252, "vol", (d['gross'][k]-d['cost'][k])[res].std()*252**.5, m[res].std()*252**.5, "SPY on out days ann", m[res][~i].mean()*252, "vol", m[res][~i].std()*252**.5)
print("last row held zero for all:", bool((d['held'][:, -1] == 0).all()), "vault days out", int((w[v][:-1] == 0).sum()), "corr of the four 'G/H/V' nets with G50:", {s: round(float(np.corrcoef(n[res], d['net'][d['ids'].index(s)][res])[0,1]), 2) for s in ("G30","G70","VG","VS","H80","H90")})
