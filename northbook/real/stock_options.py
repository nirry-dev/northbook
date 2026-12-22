"""What options on other stocks cost to trade, against what the app's practice orders charge.

  python -m northbook.collect.orats
  python -m northbook.real.stock_options
"""
import json
import math
import numpy as np
import pandas as pd
from . import plan
from .options import AWAY, DAYS, nearest, option_fee, share_fees
from ..collect.options import OUT as DATA
from ..collect.orats import DAY, LATER
from ..lab.prices import ROOT

OUT = ROOT / "runs" / "real" / "stock_options.json"


def chosen(d, day):
    """The contracts the app would pick from one moment's quotes: 24 for each symbol, if they have a bid."""
    rows = []
    for sym, x in d.groupby("symbol", observed=True):
        have = {e: (e - pd.Timestamp(day)).days for e in x.expiry.unique() if (e - pd.Timestamp(day)).days > 0}
        for target in DAYS:
            e = nearest(have, target)
            y = x[x.expiry == e]
            for away in AWAY:
                for call in (True, False):
                    z = y[y.call == call]
                    q = z.loc[(z.strike - z.spot * (1 + (away if call else -away))).abs().idxmin()]
                    rows.append(dict(symbol=sym, days=target, real_days=have[e], away=away, call=call, spot=q.spot, bid=q.bid, ask=q.ask, delta=abs(q.delta)))
    t = pd.DataFrame(rows)
    t["price"], t["spread"] = (t.bid + t.ask) / 2, t.ask - t.bid
    return t


def cover(t, share, floor):
    """How many of these contracts trade for no more than an assumed spread."""
    return float((np.maximum(share * t.price, floor) >= t.spread - 1e-9).mean())


def fit(t):
    """The smallest whole percent of the price that covers 90% of the contracts, and at least the smallest spread seen."""
    floor = round(float(t.spread.min()), 2)
    return next(p / 100 for p in range(1, 400) if cover(t, p / 100, floor) >= 0.9), floor


def main():
    t = chosen(pd.read_parquet(DATA / "orats_day.parquet"), DAY)
    t = t[t.symbol != "SPY"]
    dead = int((t.bid <= 0).sum())
    t = t[t.bid > 0].copy()
    n = (100 * t.delta).round()
    t["option_cost"] = 100 * t.spread + 2 * option_fee(1)
    t["share_cost"] = np.maximum(0.01, 0.0002 * t.spot) * n + share_fees(n, t.spot)
    held, dearer = cover(t, 0.02, 0.02), float((t.option_cost > t.share_cost).mean())
    table = {s: fit(x) for s, x in t.groupby("symbol")}
    rest = next(p / 100 for p in range(1, 400) if cover(t, p / 100, 0.02) >= 0.9)

    # AAPL in 2026: each minute's contracts, then each contract's typical minute.
    a = pd.read_parquet(DATA / "orats_aapl.parquet")
    a = pd.concat([chosen(x, LATER).assign(minute=m) for m, x in a[a.minute.between(15, 385)].groupby("minute")])
    a = a[a.bid > 0].groupby(["days", "away", "call"], as_index=False)[["price", "spread", "real_days"]].median()
    share, floor = table["AAPL"]
    still = cover(a, share, floor)
    # The plan gives each stock what 2024 showed. AAPL has a second day, so it gets the wider of the two: added after the result.
    table["AAPL"] = tuple(max(x) for x in zip(table["AAPL"], fit(a)))
    by = t.assign(part=t.spread / t.price).groupby("symbol").agg(contracts=("spread", "size"), price=("price", "median"), spread=("spread", "median"), part=("part", "median"))
    res = dict(others=dict(passes=held >= 0.9, covered=held, contracts=len(t), symbols=int(t.symbol.nunique()), without_bid=dead, spread=float(t.spread.median()), part=float((t.spread / t.price).median())),
               others_dearer=dict(passes=dearer >= 0.9, dearer=dearer, times=float((t.option_cost / t.share_cost).median()), option=float(t.option_cost.median()), shares=float(t.share_cost.median())),
               still=dict(passes=still >= 0.9, covered=still, contracts=len(a), spread=float(a.spread.median()), part=float((a.spread / a.price).median())))
    OUT.write_text(json.dumps(dict(plan=plan.digest(), day=DAY, later=LATER, results=res, rest=rest, table={s: dict(share=p, floor=f, **by.loc[s].round(4).to_dict()) for s, (p, f) in table.items()}), indent=1))
    print(json.dumps(res, indent=1))
    print("any other stock:", rest)
    print(by.assign(share=[table[s][0] for s in by.index], floor=[table[s][1] for s in by.index]).round(3).to_string())
    print(a.round(3).to_string(index=False))


if __name__ == "__main__":
    main()
