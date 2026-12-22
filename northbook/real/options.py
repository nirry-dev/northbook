"""Check the app's option costs against one real day of SPY options.

  python -m northbook.collect.options
  python -m northbook.real.options

A price for SPY comes out of the options themselves: a call less the put at the same strike is worth SPY less the strike.
"""
import json
import numpy as np
import pandas as pd
from scipy.stats import norm
from . import plan
from ..collect.options import DAY, OUT as RAW
from ..lab.prices import FILE, ROOT

DAYS, AWAY = (7, 30, 60, 90), (-0.02, 0.0, 0.02)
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


def pairs(d, expiry):
    """Calls beside puts at the same minute and strike, with what each pair says the forward price is."""
    x = d[d.expiry == expiry]
    p = x[x.call].merge(x[~x.call], on=["minute", "strike"], suffixes=("_c", "_p"))
    p["forward"] = p.strike + p.mid_c - p.mid_p
    p["gap"] = (p.mid_c - p.mid_p).abs()
    return p


def near(p, n=6):
    return p.sort_values(["minute", "gap"]).groupby("minute").head(n)


def main():
    d = pd.read_parquet(RAW / f"{DAY}.parquet")
    d["mid"], d["spread"] = (d.bid + d.ask) / 2, d.ask - d.bid
    d["strike"] = d.strike.round(3)
    crossed = float((d.spread <= 0).mean())
    d = d[(d.spread > 0) & (d.root == "SPY")]

    # SPY's price each minute from the options that expire the same evening, where interest hardly matters.
    p = near(pairs(d, DAY))
    spot, spread = p.groupby("minute").forward.median(), p.groupby("minute").forward.agg(np.ptp)
    daily = pd.read_parquet(FILE)
    day = pd.Timestamp(DAY)
    move = lambda a, b: float(b / a - 1)
    check = dict(strikes_agree=float((spread / spot).loc[15:385].median()), low=float(spot.min()), high=float(spot.max()), crossed=crossed, minutes=len(spot),
                 open_to_close_here=move(spot.loc[1:3].mean(), spot.iloc[-3:].mean()), open_to_close_daily=move(daily["open"]["SPY"].loc[day], daily["close"]["SPY"].loc[day]))

    today, rows = pd.Timestamp(DAY), []
    have = {e: (pd.Timestamp(e) - today).days for e in d.expiry.unique()}
    d = d[d.minute.between(15, 385)]
    for target in DAYS:
        e = min(have, key=lambda x: (abs(have[x] - target), have[x]))
        years = (have[e] + 0.25) / 365
        q = near(pairs(d, e))
        fwd = q.groupby("minute").forward.median()
        rate = float(np.log(fwd / spot.reindex(fwd.index)).median() / years)
        x = d[d.expiry == e].copy()
        x["spot"] = x.minute.map(spot)
        for away in AWAY:
            for call in (True, False):
                y = x[x.call == call].copy()
                y["off"] = (y.strike - y.spot * (1 + (away if call else -away))).abs()
                y = y.sort_values("off").groupby("minute").head(1).sort_values("minute")
                s, k, m = y.spot.to_numpy(), y.strike.to_numpy(), y.mid.to_numpy()
                vol = implied(s, k, years, rate, m, call)
                delta = np.abs(black(s, k, years, rate, vol, call)[1])
                flat = black(s, k, years, 0.0, vol, call)
                n = np.round(100 * delta)
                rows.append(dict(days=target, real_days=have[e], away=away, call=call, minutes=len(y), price=float(np.median(m)), spread=float(np.median(y.spread)), spread_share=float(np.median(y.spread / m)),
                                 assumed=float(np.median(np.maximum(0.02 * m, 0.02))), vol=float(np.median(vol)), delta=float(np.median(delta)), rate=rate, flat_price=float(np.median(flat[0])), flat_delta=float(np.median(np.abs(flat[1]))),
                                 option_cost=float(np.median(100 * y.spread + 2 * option_fee(1))), share_cost=float(np.median(0.01 * n + share_fees(n, s)))))
    t = pd.DataFrame(rows)
    g = t.groupby(["days", "away"])[["spread", "assumed", "option_cost", "share_cost"]].mean()
    res = dict(practice=dict(passes=bool((g.assumed >= g.spread).all()), choices=int((g.assumed >= g.spread).sum()), too_wide=int((g.assumed > 2 * g.spread).sum())),
               dearer=dict(passes=bool((g.option_cost > g.share_cost).all()), choices=int((g.option_cost > g.share_cost).sum()), times=float((g.option_cost / g.share_cost).median())))
    OUT.write_text(json.dumps(dict(plan=plan.digest(), day=DAY, check=check, results=res, contracts=rows), indent=1))
    print(json.dumps(check, indent=1))
    print(t.drop(columns=["minutes"]).round(4).to_string(index=False))
    print(res)


if __name__ == "__main__":
    main()
