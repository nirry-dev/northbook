"""The first study's daily ideas on the 79 years before its prices begin.

  python -m northbook.real.old
  python -m northbook.real.old --check            the same on shuffled days, which must find nothing (about a minute)

Ken French's files may be used for statistics and charts but not passed on, so they are downloaded and never stored in
the repository: https://mba.tuck.dartmouth.edu/pages/faculty/ken.french/data_library.html
"""
import io
import json
import math
import re
import sys
import zipfile
from concurrent.futures import ProcessPoolExecutor
import numpy as np
import pandas as pd
from numba import njit
from ..lab import daily, registry, stats
from ..collect.public import fed_fx, fed_rates, get
from ..lab.prices import ROOT
from ..models import garch, hawkes, hmm
from . import plan

FRENCH = "https://mba.tuck.dartmouth.edu/pages/faculty/ken.french/ftp/"
END = "2005-05-31"
WARM, REFIT, WINDOW, START, BAND, COST = daily.WARM, daily.REFIT, daily.WINDOW, daily.START, 0.01, 3e-4


def french(name, url):
    z = zipfile.ZipFile(io.BytesIO(get(name, url)))
    lines = z.read(z.namelist()[0]).decode("latin-1").splitlines()
    i = next(k for k, l in enumerate(lines) if l.startswith(",") and re.match(r"\s*\d{8},", lines[k + 1]))
    j = next((k for k in range(i + 1, len(lines)) if not re.match(r"\s*\d{8},", lines[k])), len(lines))
    d = pd.read_csv(io.StringIO("\n".join(lines[i:j])), index_col=0, skipinitialspace=True)
    d.index = pd.to_datetime(d.index.astype(str))
    return d.where(d > -99) / 100


def treasury(y, years):
    """Daily return of a par bond repriced at the next day's yield, plus a day's interest."""
    y0, y1, n = y.shift() / 200, y / 200, 2 * years
    price = y0 * (1 - (1 + y1) ** -n) / y1 + (1 + y1) ** -n
    return price - 1 + y0 * 2 / 252


def rate(k, days):
    """Daily change of a currency against the US dollar, on the given days."""
    c = fed_fx()[0][k].dropna()
    c.index = pd.to_datetime(c.index)
    return c.reindex(c.index.union(days)).ffill().reindex(days).pct_change(fill_method=None)


def load(end=END):
    f = french("ff3.zip", FRENCH + "F-F_Research_Data_Factors_daily_CSV.zip")
    ind = french("ind10.zip", FRENCH + "10_Industry_Portfolios_daily_CSV.zip").reindex(f.index)
    y = fed_rates()[0]
    y.index = pd.to_datetime(y.index)
    on = lambda d: d.reindex(d.index.union(f.index)).ffill().reindex(f.index)
    more = {f"UST{n}": treasury(on(y[f"{n}-year"].astype(float).dropna()), n) - f.RF for n in (2, 5, 10)}
    c = fed_fx()[0][["CAD", "GBP", "JPY", "CHF"]]
    c.index = pd.to_datetime(c.index)
    fx = on(c).pct_change(fill_method=None)
    x = pd.concat([f["Mkt-RF"].rename("MKT"), ind.sub(f.RF, axis=0), pd.DataFrame(more), fx], axis=1)
    return f[:end], ind[:end], x[:end]


# --- the lab's models, on any set of columns

def garch_vol(R):
    out = np.full(R.shape, np.nan)
    for i in range(R.shape[1]):
        r = R[:, i]
        s = int(np.argmax(np.isfinite(r)))
        r, m = np.nan_to_num(r[s:]), None
        for a, b, e in daily.blocks(len(r)):
            m = garch.fit(r[max(a, 1):b], start=m)
            out[s + b:s + e, i] = np.sqrt(m.variances(r[max(a, 1):e])[1:][-(e - b):])
    return out


def roll_vol(R, n=63):
    return pd.DataFrame(R).pow(2).rolling(n).mean().pow(.5).to_numpy()


def past(R, n, skip=0):
    """Growth over n days, leaving out the last `skip`."""
    p = np.vstack([np.zeros(R.shape[1]), np.cumsum(np.log1p(np.nan_to_num(R)), 0)])
    out = np.full(R.shape, np.nan)
    out[n - 1:] = np.exp(p[n - skip:len(p) - skip] - p[:len(p) - n]) - 1
    live = np.cumsum(np.isfinite(R), 0) >= n
    return np.where(live, out, np.nan)


def cross(s):
    s = s - s.mean(1, keepdims=True)
    return np.nan_to_num(s / (np.abs(s).sum(1, keepdims=True) + 1e-12))


def regimes(m):
    x, out = 100 * m, np.full((len(m), 3), np.nan)
    for a, b, e in daily.blocks(len(x)):
        a = max(1, b - 2 * WINDOW)
        out[b:e] = hmm.fit(x[a:b], iters=60).filter(x[a:e])[-(e - b):]
    return out


def shock_rank(m, sd):
    r, hit, out = np.abs(m), np.zeros(len(m)), np.full(len(m), np.nan)
    hit[64:] = r[64:] > 1.5 * sd[63:-1]
    for a, b, e in daily.blocks(len(r)):
        a = max(64, b - 2 * WINDOW)
        t = np.flatnonzero(hit[a:b]) + 1.0
        h = hawkes.fit(t, T=b - a) if t.size > 10 else hawkes.Hawkes(np.array([.1]), np.zeros((1, 1)), 1., 0, 0)
        lam = daily._intensity(hit[a:e], h.mu[0], h.alpha[0, 0], h.beta)
        out[b:e] = np.searchsorted(np.sort(lam[:b - a]), lam[b - a:]) / (b - a)
    return out


@njit(cache=True)
def _run(W, R):
    """Positions decided at t are bought at the close of t+1. Returns gross and turnover by day."""
    T, n = W.shape
    gross, turn, h = np.zeros(T), np.zeros(T), np.zeros(n)
    for t in range(T - 2):
        for i in range(n):
            d = W[t, i] - h[i]
            if d != 0 and (abs(d) >= 0.01 or W[t, i] == 0):
                turn[t + 1] += abs(d)
                h[i] = W[t, i]
            gross[t + 2] += h[i] * R[t + 2, i]
    return gross, turn


def targets(f, ind, x):
    m = f["Mkt-RF"].to_numpy()
    I, X = ind.to_numpy(), x.to_numpy()
    mk = m[:, None]
    gi, gm, sm = garch_vol(I), garch_vol(mk)[:, 0], roll_vol(mk)[:, 0]
    gx, sx = garch_vol(X), roll_vol(X)
    P, shock = regimes(m), shock_rank(m, sm)
    month = f.index.month.to_numpy()
    new = np.r_[True, month[1:] != month[:-1]]
    pos = np.arange(len(m)) - np.maximum.accumulate(np.where(new, np.arange(len(m)), 0))
    W = {}
    for i, fam, _, _, p in registry.DAILY:
        if i not in plan.OLD["ideas"]:
            continue
        if fam == "Trend":
            v = gx if p["vol"] == "garch" else sx
            live = np.isfinite(v) & np.isfinite(past(X, p["n"]))
            u = np.nan_to_num(np.sign(past(X, p["n"])) * np.minimum(0.10 / 15.87 / v, 1.5)) * live * 3 / np.maximum(1, live.sum(1, keepdims=True))
            W[i] = u / np.maximum(1, np.abs(u).sum(1, keepdims=True) / 2), X
        elif fam == "Sector reversal":
            W[i] = cross(-past(I, p["n"]) / gi), I
        elif fam == "Sector momentum":
            W[i] = cross(pd.DataFrame(np.nan_to_num(past(I, p["n"], 21) / gi)).rolling(5).mean().to_numpy()), I
        elif fam == "Regime gate":
            W[i] = (P[:, 2:] < p["p"]) * 1.0, mk
        elif fam == "Volatility timing":
            v = gm if p["vol"] == "garch" else roll_vol(mk, 21)[:, 0]
            W[i] = np.nan_to_num(np.minimum(0.12 / 15.87 / v, 1.5))[:, None], mk
        elif fam == "Turn of month":
            W[i] = (((pos <= 1) | (pos >= 20)) * 1.0)[:, None], mk
        elif fam == "Shock clustering":
            W[i] = (shock < p["q"])[:, None] * 1.0, mk
        W[i][0][:WARM] = 0
    return W, m


def newey_west(x, lags=10):
    x = np.asarray(x, float)
    e = x - x.mean()
    v = (e @ e + 2 * sum((1 - k / (lags + 1)) * (e[k:] @ e[:-k]) for k in range(1, lags + 1))) / len(x)
    return float(x.mean() / math.sqrt(v / len(x)))


def shuffled(seed):
    """t-statistics before costs when the days are put in random order. Nothing is left to find, so they should average zero."""
    f, ind, x = load()
    g = np.random.default_rng(seed)
    p = g.permutation(len(f))
    f, ind = (pd.DataFrame(d.to_numpy()[p], d.index, d.columns) for d in (f, ind))
    for c in x:
        v = x[c].to_numpy().copy()
        ok = np.flatnonzero(np.isfinite(v))
        v[ok] = v[p] if len(ok) == len(v) else v[g.permutation(ok)]
        x[c] = v
    W, m = targets(f, ind, x)
    return [newey_west(daily.beta_adjust(_run(np.ascontiguousarray(w), np.nan_to_num(np.ascontiguousarray(R)))[0], m)[START:]) for w, R in W.values()]


def check():
    with ProcessPoolExecutor(8) as ex:
        t = np.array(list(ex.map(shuffled, range(16))))
    out = ROOT / "runs" / "real" / "old.json"
    d = json.loads(out.read_text())
    d["shuffled"] = dict(tests=t.size, mean_t=float(t.mean()), sd_t=float(t.std()), above_bar=int((t > 2.8).sum()))
    out.write_text(json.dumps(d, indent=1))
    print(d["shuffled"])


def main():
    f, ind, x = load()
    W, m = targets(f, ind, x)
    span = f.index[START:]
    year = len(span) / ((span[-1] - span[0]).days / 365.25)
    known = {t["id"]: t for t in json.loads((ROOT / "runs" / "daily.json").read_text())["trials"]}
    rows = []
    for i, (w, R) in W.items():
        g, turn = _run(np.ascontiguousarray(w), np.nan_to_num(np.ascontiguousarray(R)))
        net, raw = daily.beta_adjust(g - COST * turn, m)[START:], daily.beta_adjust(g, m)[START:]
        sr = lambda v: float(stats.sharpe(v)) * math.sqrt(year)
        eras = [sr(e) for e in np.array_split(net, 3)]
        lo, hi = stats.sharpe_interval(net, per_year=year, n=400)
        t = newey_west(net)
        rows.append(dict(id=i, family=known[i]["family"], claim=known[i]["claim"], sharpe=sr(net), low=lo, high=hi, t=t, before_costs=sr(raw), eras=eras, turnover=float(turn[START:].mean() * year),
                         passes=bool(t > 2.8 and sum(e > 0 for e in eras) >= 2), since_2009=known[i]["sharpe"]))
        r = rows[-1]
        print(f"{i:5} Sharpe {r['sharpe']:5.2f} [{lo:5.2f}, {hi:5.2f}]  t {t:5.1f}  before costs {r['before_costs']:5.2f}  eras {' '.join(f'{e:5.2f}' for e in eras)}  since 2009 {r['since_2009']:5.2f}  {'PASS' if r['passes'] else ''}")
    cut = [str(e[0].date()) for e in np.array_split(span, 3)]
    out = ROOT / "runs" / "real"
    out.mkdir(parents=True, exist_ok=True)
    (out / "old.json").write_text(json.dumps(dict(plan=plan.digest(), first=str(span[0].date()), last=str(span[-1].date()), days=len(span), eras_from=cut, ideas=rows), indent=1))


if __name__ == "__main__":
    check() if "--check" in sys.argv else main()
