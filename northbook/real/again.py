"""The second plan's stricter tests of the daily ideas, the options and the live crypto trades.

  python -m northbook.real.again            writes runs/real/again.json from results and samples that are on this PC
"""
import json
import numpy as np
import pandas as pd
from scipy import stats
from . import desk, live, old, plan
from .options import option_fee, share_fees
from .stock_options import chosen, cover
from ..collect.options import OUT as DATA
from ..collect.orats import DAY, LATER
from ..lab import daily

RUNS = desk.OUT
Z = float(stats.norm.ppf(.999))


def judge(lo, hi):
    return "holds" if lo > 0 else "false" if hi < 0 else "open"


def ideas():
    """Each daily idea in both periods. A Sharpe ratio's range is the ratio times 1 plus or minus Z over its t-statistic."""
    was = {i["id"]: i for i in json.loads((RUNS / "old.json").read_text())["ideas"]}
    since = {i["id"]: i for i in json.loads((desk.ROOT / "runs" / "daily.json").read_text())["trials"]}
    f, ind, x = old.load()
    W, m = old.targets(f, ind, x)
    out = []
    for i, a in was.items():
        w, R = (np.nan_to_num(np.ascontiguousarray(v)) for v in W[i])
        g, turn = old._run(w, R)
        raw = daily.beta_adjust(g, m)[old.START:]
        seen = []
        for name, q in (("1929 to 2005", a), ("since 2009", since[i])):
            r, t = q["sharpe"], q["t"]
            half = abs(Z * r / t)
            seen.append(dict(name=name, mean=r, low=r - half, high=r + half, verdict=judge(r - half, r + half)))
        # The cost of trading at which nothing is left, in hundredths of a percent of every dollar traded.
        out.append(dict(id=i, family=a["family"], seen=seen, eras=a["eras"], verdict=desk.together([s["verdict"] for s in seen]), breakeven=float(1e4 * raw.mean() / turn[old.START:].mean())))
    return out


# The app's practice spreads for SPY options, as shares of the price in the money and otherwise: those that covered 5 February,
# and those since both days are known (app/src/options.rs).
SPY = dict(covered=(0.03, 0.01), covered_now=(0.045, 0.0125))


def spy(price, inside, which="covered"):
    a, b = SPY[which]
    return np.maximum(np.where(inside, a, b) * price, 0.01)


def options():
    """SPY's options on another day than the one the app's spreads come from, and both days' costs beside shares."""
    t = chosen(pd.read_parquet(DATA / "orats_day.parquet"), DAY)
    t = t[t.symbol == "SPY"].copy()
    a = pd.DataFrame(json.loads((RUNS / "options.json").read_text())["contracts"])
    days = {}
    for name, d, px in (("2024-01-03", t, t.spot), ("2024-02-05", a, None)):
        assumed = spy(d.price.to_numpy(), d.away.to_numpy() < 0)
        r = dict(contracts=len(d), choices=int(d.groupby(["days", "away"]).ngroups), **{k: int((spy(d.price.to_numpy(), d.away.to_numpy() < 0, k) >= d.spread - 1e-9).sum()) for k in SPY}, spread=float(d.spread.median()), assumed=float(np.median(assumed)),
                 worst=dict(d.assign(assumed=assumed).assign(gap=lambda q: q.spread / q.assumed).sort_values("gap").iloc[-1][["days", "away", "price", "spread", "assumed"]].astype(float)))
        for n in (1, 10):
            s = d.spot.to_numpy() if px is not None else np.full(len(d), 492.5)         # SPY's middle price that day, from its options
            k = np.round(100 * n * d.delta.to_numpy())
            cost, shares = 100 * n * d.spread.to_numpy() + 2 * option_fee(n), 0.01 * k + share_fees(k, s)
            r[f"dearer_{n}"] = dict(contracts=int((cost > shares).sum()), times=float(np.median(cost / shares)), option=float(np.median(cost)), shares=float(np.median(shares)))
        days[name] = r
    return days


def others():
    """What acting with options costs beside shares on other stocks: 31 of them on one day, and AAPL on another."""
    a = pd.read_parquet(DATA / "orats_aapl.parquet")
    a = pd.concat([chosen(x, LATER).assign(minute=m) for m, x in a[a.minute.between(15, 385)].groupby("minute")])
    a = a[a.bid > 0].groupby(["symbol", "days", "away", "call"], as_index=False)[["price", "spread", "spot", "delta"]].median()
    n = (100 * a.delta).round()
    cost, shares = 100 * a.spread + 2 * option_fee(1), np.maximum(0.01, 0.0002 * a.spot) * n + share_fees(n, a.spot)
    return dict(day=LATER, contracts=len(a), dearer=float((cost > shares).mean()), times=float((cost / shares).median()), covered_by_2=cover(a, 0.02, 0.02))


def strict(rows):
    """`desk.strict` for the rows of a crypto session, which is one day of half-hour blocks that can pass midnight."""
    if not rows:
        return dict(mean=None, low=None, high=None, blocks=0)
    r = np.array(rows, float)
    _, at = np.unique(r[:, 1] // 1800, return_inverse=True)
    v, w = np.bincount(at, r[:, 2]), np.bincount(at, r[:, 3])
    m = v.sum() / w.sum()
    return desk.interval(m, (v - m * w) / w.sum())


def main():
    f = RUNS / "again.json"
    out = json.loads(f.read_text()) if f.exists() else {}
    out |= dict(plan=plan.digest2(), ideas=ideas(), options=options(), others=others())
    if live.SECOND.exists() and '"stop"' in live.SECOND.read_text().splitlines()[-1]:
        out["crypto"] = [live.score(s, strict) for s in (1, 2)]
    f.write_text(json.dumps(out, indent=1))
    for i in out["ideas"]:
        print(i["id"], i["family"], i["verdict"], [(s["name"], round(s["low"], 2), round(s["mean"], 2), round(s["high"], 2), s["verdict"]) for s in i["seen"]], "nothing left at", round(i["breakeven"], 1), "bp")
    print(json.dumps([out["options"], out["others"], out.get("crypto")], indent=1))


if __name__ == "__main__":
    main()
