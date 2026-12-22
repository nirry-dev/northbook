"""Check the app's option costs against one real day of SPY options.

  python -m northbook.collect.options
  python -m northbook.real.options

A price for SPY comes out of the options themselves: a call less the put at the same strike is worth SPY less what the
strike is worth today.
"""
import json
import numpy as np
import pandas as pd
from scipy.stats import norm
from . import plan
from ..collect.options import DAY, load
from ..lab.prices import FILE, ROOT

DAYS, AWAY = (7, 30, 60, 90), (-0.02, 0.0, 0.02)
BILLS = 0.0549                      # the one-month Treasury yield on 5 February 2024 (Federal Reserve, H.15)
OUT = ROOT / "runs" / "real" / "options.json"


def option_fee(n):
    """IBKR Canada on an order of n contracts over ten cents, with the app's assumed exchange fees."""
    return max(0.65 * n, 1.0) + 0.10 * n


def share_fees(n, px):
    """Buying and selling n shares as a taker, tiered, with the fees on sales. As in the app."""
    return 2 * (np.maximum(0.35, 0.0035 * n) * 1.000735 + 0.0032 * n) + n * (px * 0.0000206 + 0.000195)


def black(s, k, years, rate, vol, call):
    """Black-Scholes price and delta, with interest and no dividend."""
    w, sd = np.where(call, 1.0, -1.0), vol * np.sqrt(years)
    d1 = (np.log(s / k) + rate * years) / sd + sd / 2
    return w * (s * norm.cdf(w * d1) - k * np.exp(-rate * years) * norm.cdf(w * (d1 - sd))), w * norm.cdf(w * d1)


def implied(s, k, years, rate, premium, call):
    lo, hi = np.full(len(s), 1e-3), np.full(len(s), 5.0)
    for _ in range(60):
        m = (lo + hi) / 2
        low = black(s, k, years, rate, m, call)[0] < premium
        lo, hi = np.where(low, m, lo), np.where(low, hi, m)
    return (lo + hi) / 2


def pairs(d, expiry, years, n=6):
    """Calls beside puts for the n strikes nearest the money each minute, with the price for SPY each pair gives, before dividends."""
    x = d[d.expiry == expiry]
    p = x[x.call].merge(x[~x.call], on=["minute", "strike"], suffixes=("_c", "_p"))
    p["spot"] = p.strike * np.exp(-BILLS * years) + p.mid_c - p.mid_p
    p["gap"] = (p.mid_c - p.mid_p).abs()
    return p.sort_values(["minute", "gap"]).groupby("minute").head(n)


def nearest(have, target):
    return min(have, key=lambda e: (abs(have[e] - target), have[e]))


def main():
    d = load()
    d["mid"], d["spread"], d["strike"] = (d.bid + d.ask) / 2, d.ask - d.bid, d.strike.round(3)
    crossed = float((d.spread <= 0).mean())
    d = d[(d.spread > 0) & (d.root == "SPY")]
    today = pd.Timestamp(DAY)
    have = {e: (pd.Timestamp(e) - today).days for e in d.expiry.unique()}
    years = {e: (n + 0.25) / 365 for e, n in have.items()}
    both = {e: have[e] for e in d[~d.call].expiry.unique()}

    # SPY each minute, from calls and puts about 30 days out. The next dividend came after they expired.
    p = pairs(d, nearest(both, 30), years[nearest(both, 30)])
    spot, width = p.groupby("minute").spot.median(), p.groupby("minute").spot.agg(np.ptp)
    daily = pd.read_parquet(FILE)
    check = dict(strikes_agree=float((width / spot).loc[15:385].median()), crossed=crossed, minutes=len(spot), low=float(spot.min()), high=float(spot.max()),
                 from_931_to_close=float(spot.loc[390] / spot.loc[1] - 1), from_open_to_close_daily=float(daily["close"]["SPY"].loc[today] / daily["open"]["SPY"].loc[today] - 1))

    # Interest less dividends to each expiry, from those with puts, in a straight line between them.
    d = d[d.minute.between(15, 385)]
    held = {0.0: 0.0}
    for e in both:
        q = pairs(d, e, years[e]).groupby("minute").spot.median()
        held[years[e]] = BILLS * years[e] + float(np.log(q / spot.reindex(q.index)).median())
    carry = lambda y: float(np.interp(y, sorted(held), [held[k] for k in sorted(held)]))

    rows = []
    for target in DAYS:
        e = nearest(have, target)
        rate, x = carry(years[e]) / years[e], d[d.expiry == e].copy()
        x["spot"] = x.minute.map(spot)
        for away in AWAY:
            for call in (True, False) if e in both else (True,):
                y = x[x.call == call].copy()
                y["off"] = (y.strike - y.spot * (1 + (away if call else -away))).abs()
                y = y.sort_values(["minute", "off"]).groupby("minute").head(1)
                s, k, m = y.spot.to_numpy(), y.strike.to_numpy(), y.mid.to_numpy()
                vol = implied(s, k, years[e], rate, m, call)
                delta = np.abs(black(s, k, years[e], rate, vol, call)[1])
                n = np.round(100 * delta)
                rows.append(dict(days=target, real_days=have[e], away=away, call=call, minutes=len(y), price=float(np.median(m)), spread=float(np.median(y.spread)), spread_share=float(np.median(y.spread / m)),
                                 assumed=float(np.median(np.maximum(0.02 * m, 0.02))), vol=float(np.median(vol)), delta=float(np.median(delta)), rate=rate,
                                 option_cost=float(np.median(100 * y.spread + 2 * option_fee(1))), share_cost=float(np.median(0.01 * n + share_fees(n, s)))))
    t = pd.DataFrame(rows)
    # A choice passes only if its call and its put both do.
    every = lambda ok: ok.groupby([t.days, t.away]).all()
    enough, more = every(t.assumed >= t.spread), every(t.option_cost > t.share_cost)
    worst = t.loc[(t.spread / t.assumed).idxmax()]
    res = dict(practice=dict(passes=bool(enough.all()), choices=int(enough.sum()), of=len(enough), contracts=len(t), too_wide=int((t.assumed > 2 * t.spread).sum()), worst=dict(spread=float(worst.spread), assumed=float(worst.assumed)),
                             typical=dict(spread=float(t.spread.median()), assumed=float(t.assumed.median()))),
               dearer=dict(passes=bool(more.all()), choices=int(more.sum()), of=len(more), times=float((t.option_cost / t.share_cost).median()), option=float(t.option_cost.median()), shares=float(t.share_cost.median())))
    OUT.write_text(json.dumps(dict(plan=plan.digest(), day=DAY, check=check, results=res, contracts=rows), indent=1))
    print(json.dumps(check, indent=1))
    print(t.drop(columns=["minutes"]).round(4).to_string(index=False))
    print(res)


if __name__ == "__main__":
    main()
