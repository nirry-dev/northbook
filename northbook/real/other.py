"""Do Wikipedia readers or published futures positions say anything about next week's returns?

  python -m northbook.real.other
"""
import json
import numpy as np
import pandas as pd
from ..collect.public import OPEN
from . import old, plan

SHUT = [("2013-10-01", "2013-10-31"), ("2018-12-22", "2019-03-08"), ("2025-10-01", "2026-01-31")]


def weekly(r):
    """Return from each Monday's close (or the next trading day's) to the following one, by Monday."""
    r = r.dropna()
    level = (1 + r).cumprod()
    days = pd.date_range(r.index[0], r.index[-1], freq="W-MON")
    at = level.index.searchsorted(days)
    ok = at < len(level)
    p = pd.Series(level.to_numpy()[at[ok]], days[ok])
    return p.shift(-1) / p - 1


def readers(pages):
    v = pd.read_csv(OPEN / "wikipedia_views.csv", index_col=0, parse_dates=True)[pages].sum(axis=1)
    w = v.resample("W-SUN").sum(min_count=7).dropna()
    s = (w > w.shift().rolling(3).mean()).astype(float).where(w.shift(3).notna())
    s.index += pd.Timedelta(days=1)                              # known on Sunday night, used at Monday's close
    return s.dropna()


def positions(who, market):
    d = pd.read_csv(OPEN / "cftc_positions.csv", parse_dates=["date"])
    d = d[d.market == market].set_index("date").sort_index()
    x = (d[f"{who}_long"] - d[f"{who}_short"]) / d["open_interest"]
    s = (x > x.shift().rolling(156).median()).astype(float).where(x.shift(156).notna()).dropna()
    s.index = [t + pd.Timedelta(days=(7 - t.weekday())) for t in s.index]
    for a, b in SHUT:
        s = s[(s.index < a) | (s.index > b)]
    return s[~s.index.duplicated()]


def compare(pairs, lags=4):
    """Difference in mean weekly return with and without the signal, and its t-statistic. Several assets share their weeks."""
    e, n = {}, 0
    num = den = 0.0
    rows = []
    for s, r in pairs:
        j = pd.concat([s.rename("s"), r.rename("r")], axis=1).dropna()
        x = j.s - j.s.mean()
        rows.append((x, j.r - j.r.mean()))
        num, den, n = num + (x * j.r).sum(), den + (x * x).sum(), n + len(j)
    b = num / den
    for x, y in rows:
        for t, v in (x * (y - b * x)).items():
            e[t] = e.get(t, 0.0) + v
    v = pd.Series(e).sort_index().to_numpy()
    var = v @ v + 2 * sum((1 - k / (lags + 1)) * (v[k:] @ v[:-k]) for k in range(1, lags + 1))
    return float(b), float(b * den / np.sqrt(var)), n


def main():
    f, _, x = old.load(end=None)
    c = x[["CAD"]].assign(EUR=old.rate("EUR", f.index), JPY=x.JPY)
    R = dict(shares=f["Mkt-RF"], bonds=x.UST10)
    out = []
    for name, t in plan.OTHER["tests"].items():
        if "pages" in t:
            pairs = [(readers(t["pages"]), weekly(R["shares"]))]
        elif t["asset"] == "currencies":
            pairs = [(positions(t["who"], m), weekly(c[k])) for k, m in (("CAD", "Canadian dollar"), ("EUR", "Euro"), ("JPY", "Yen"))]
        else:
            pairs = [(positions(t["who"], t["market"]), weekly(R[t["asset"]]))]
        b, z, n = compare(pairs)
        out.append(dict(id=name, claim=t["claim"], difference=b, t=z, weeks=n, passes=bool(z * t["sign"] > 2.4)))
        print(f"{name:12} {1e4 * b:6.1f} bp a week, t {z:5.2f} (claimed {'+' if t['sign'] > 0 else '-'}), {n} weeks {'PASS' if out[-1]['passes'] else ''}")
    (old.ROOT / "runs" / "real" / "other.json").write_text(json.dumps(dict(plan=plan.digest(), tests=out), indent=1))


if __name__ == "__main__":
    main()
