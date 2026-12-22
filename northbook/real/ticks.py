"""Score the ten models on recorded market days.

  cargo run --release --manifest-path app/Cargo.toml --bin replay -- data/replay data/tapes/*.nbt
  the same again with GAMMA=0.1 LOTS=1 set and data/replay_tuned as the folder
  python -m northbook.real.ticks --explore
  python -m northbook.real.ticks                 the held-back days, once the plan is committed
"""
import argparse
import json
import pathlib
import numpy as np
from . import plan

ROOT = pathlib.Path(__file__).resolve().parents[2]
REPLAY = ROOT / "data" / "replay"
OUT = ROOT / "runs" / "real"
HOLD = 30
FEE = 0.65                                              # cents a share to take, one way
SALE = 0.00206                                          # percent of the price on sales, plus 0.0195 cents a share


def day(sym, d, folder=REPLAY):
    """One replayed fund-day as columns of doubles, or None if it is not there."""
    f = folder / f"{sym}_{d}.f32"
    if not f.exists():
        return None
    names = (folder / "columns.txt").read_text().split()
    a = np.fromfile(f, "<f4").reshape(-1, len(names)).astype(float)
    return {n: a[:, i] for i, n in enumerate(names)}


def ahead(m, n):
    return np.r_[m[n:] - m[:-n], np.full(n, np.nan)]


def trade(x):
    """Trade 100 shares whenever the forecast is larger than the cost of getting in and out. Cents a share, by entry second."""
    bid, ask, a, t = x["bid"], x["ask"], x["alpha"], x["t"]
    out, i = [], int(np.searchsorted(t, plan.WARM))
    fees = 2 * FEE + SALE * bid / 100 + 0.0195
    while i < len(t) - HOLD:
        if abs(a[i]) > ask[i] - bid[i] + fees[i]:
            r = bid[i + HOLD] - ask[i] if a[i] > 0 else bid[i] - ask[i + HOLD]
            out.append((t[i], r - fees[i]))
            i += HOLD
        else:
            i += 1
    return out


def timed(x, buy, limit=60, least=0.1):
    """Plan an order every minute and send it when the forecast says the price is about to move against it, or when time is up.

    Returns (second, cents a share saved against sending at once, seconds waited). Both orders reach the market a second later.
    """
    side = 1 if buy else -1
    s0 = np.arange(np.searchsorted(x["t"], plan.WARM), len(x["t"]) - limit - 2, 60)
    go = s0 + limit
    for k in range(limit - 1, -1, -1):
        go = np.where(side * x["alpha"][s0 + k] >= least, s0 + k, go)
    px = x["ask" if buy else "bid"]
    return x["t"][s0], side * (px[s0 + 1] - px[go + 1]), go - s0


def bound(rows, n=5000, seed=1):
    """Mean of the values and its 90% range, resampling half-hour blocks that all funds share.

    `rows` is a list of (day, second, value, weight): the statistic is sum(value) / sum(weight).
    """
    if not rows:
        return dict(mean=None, low=None, high=None)
    r = np.array([(int(d), t // 1800, v, w) for d, t, v, w in rows], float)
    keys, at = np.unique(r[:, 0] * 100 + r[:, 1], return_inverse=True)
    v, w = np.bincount(at, r[:, 2], len(keys)), np.bincount(at, r[:, 3], len(keys))
    pick = np.random.default_rng(seed).integers(0, len(keys), (n, len(keys)))
    s = v[pick].sum(1) / w[pick].sum(1)
    return dict(mean=v.sum() / w.sum(), low=float(np.quantile(s, .05)), high=float(np.quantile(s, .95)), blocks=len(keys))


def lead_slopes(days):
    """Each fund's five-second response to SPY's last second, in its own return units."""
    out = {}
    for f in plan.FUNDS:
        xy = xx = 0.0
        for d in days:
            a, s = day(f, d), day("SPY", d)
            if a and s:
                x, y = _lead(a, s)
                xy, xx = xy + (x * y).sum(), xx + (x * x).sum()
        out[f] = xy / xx
    return out


def _lead(a, s):
    ma, ms = np.log((a["bid"] + a["ask"]) / 2), np.log((s["bid"] + s["ask"]) / 2)
    n = min(len(ma), len(ms))
    x, y = np.r_[0, np.diff(ms[:n])], ahead(ma[:n], 5)
    k = (a["t"][:n] > plan.WARM) & np.isfinite(y)
    return x[k], y[k]


def score(days, tuned=None):
    slopes = lead_slopes(plan.EXPLORE)
    R = {k: [] for k in ("skill", "pays", "timing", "maker", "maker_gross", "stress", "lead", "tuned", "tuned_pays")}
    table, flow = {}, {}
    for d in days:
        flow[d] = [], []
        for f in plan.FUNDS:
            x = day(f, d)
            if x is None:
                continue
            m = (x["bid"] + x["ask"]) / 2
            k = x["t"] > plan.WARM
            y = ahead(m, HOLD)
            ok = k & np.isfinite(y)
            a, yy, sec = x["alpha"][ok], y[ok], x["t"][ok]
            tot = (yy ** 2).sum()
            # Each second's share of the fund-day's R-squared, so that blocks add up to it.
            b = (sec // 1800).astype(int)
            gain = np.bincount(b, (yy ** 2 - (yy - a) ** 2) / tot)
            size = np.bincount(b, yy ** 2 / tot)
            R["skill"] += [(d, 1800 * i, gain[i], size[i]) for i in np.unique(b)]
            tr = trade(x)
            R["pays"] += [(d, t, v, 1.0) for t, v in tr]
            waits = []
            for buy in (True, False):
                s, saved, w = timed(x, buy)
                R["timing"] += [(d, a, v, 1.0) for a, v in zip(s, saved)]
                waits.append(w.mean())
            net, fees, free = x["gate_net"], x["gate_fees"], x["free_net"]
            alt = day(f, d, REPLAY.parent / "replay_tuned") if tuned else None
            ends = [i for i in range(len(net)) if (i + 1) % 1800 == 0 or i == len(net) - 1]
            last = -1
            for i in ends:
                p = lambda v: v[i] - (v[last] if last >= 0 else 0.0)
                w = (i - last) / len(net)
                R["maker"].append((d, i, p(net), w))
                R["maker_gross"].append((d, i, p(net + fees), w))
                R["stress"].append((d, i, p(net) - p(free), w))
                if alt:
                    n = alt["free_net"]
                    own = n[i] - (n[last] if last >= 0 else 0.0)
                    R["tuned"].append((d, i, own - p(net), w))
                    R["tuned_pays"].append((d, i, own, w))
                last = i
            lx, ly = _lead(x, day("SPY", d))
            e = ly ** 2 - (ly - slopes[f] * lx) ** 2
            bl = np.arange(len(e)) // 1800
            tl = (ly ** 2).sum()
            R["lead"] += [(d, 1800 * i + plan.WARM, v, s) for i, (v, s) in enumerate(zip(np.bincount(bl, e / tl), np.bincount(bl, ly ** 2 / tl)))]
            flow[d][0].append(float(np.median(x["ofi_r2"][k])))
            flow[d][1].append(float(np.median(x["ofi_next_r2"][k])))
            table.setdefault(f, []).append(dict(day=d, r2=float(1 - ((yy - a) ** 2).sum() / tot), trades=len(tr), waits=float(np.mean(waits)), net=float(net[-1]), fees=float(fees[-1]), fills=int(x["gate_fills"][-1]),
                                                flow=flow[d][0][-1], flow_next=flow[d][1][-1], spread=float(np.median((x["ask"] - x["bid"])[k]))))
    res = {k: bound(v) for k, v in R.items() if v or k == "pays"}
    res["pays"]["trades"] = len(R["pays"])
    res["timing"].update(orders=len(R["timing"]), waits=float(np.mean([q["waits"] for v in table.values() for q in v])))
    res["flow_now"] = {d: [float(np.median(v[0])), int(sum(q > 0.5 for q in v[0])), len(v[0])] for d, v in flow.items() if v[0]}
    res["flow_next"] = {d: [float(np.median(v[1])), int(sum(q < 0.02 for q in v[1])), len(v[1])] for d, v in flow.items() if v[1]}
    for k in ("skill", "timing", "maker", "maker_gross", "stress", "lead", "tuned", "tuned_pays"):
        if k in res:
            res[k]["passes"] = bool(res[k]["low"] > 0)
    res["pays"]["passes"] = bool(res["pays"]["trades"] >= 30 and res["pays"]["low"] > 0)
    for k in ("flow_now", "flow_next"):
        res[k] = dict(days=res[k], passes=all(2 * n > of for _, n, of in res[k].values()))
    return res, table


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--explore", action="store_true")
    a = a.parse_args()
    days = plan.EXPLORE if a.explore else plan.HELD
    res, table = score(days, tuned=plan.TICKS["tuned_pick"])
    for k, v in res.items():
        print(f"{k:12}", json.dumps({x: round(y, 4) if isinstance(y, float) else y for x, y in v.items()}))
    if not a.explore:
        OUT.mkdir(parents=True, exist_ok=True)
        (OUT / "ticks.json").write_text(json.dumps(dict(plan=plan.digest(), days=[d for d in days if day("SPY", d)], results=res, funds=table), indent=1))


if __name__ == "__main__":
    main()
