"""The second plan on recorded days: all ten of the desk's models, and the first plan's claims again by a stricter rule.

  python -m northbook.collect.tape --nasdaq        pack the days
  python -m northbook.real.desk --replay           run them through the app's models, into data/desk and data/desk_tuned
  python -m northbook.real.desk --explore          the explored days, to write and check this code
  python -m northbook.real.desk                    the days of STRICT, once the plan is committed; writes runs/real/desk.json
"""
import argparse
import functools
import json
import os
import pathlib
import subprocess
from concurrent.futures import ProcessPoolExecutor
import numpy as np
from scipy import stats
from . import plan, ticks

ROOT = ticks.ROOT
DESK, TUNED, OUT = ROOT / "data" / "desk", ROOT / "data" / "desk_tuned", ROOT / "runs" / "real"
WARM, FUNDS = plan.WARM, plan.FUNDS
NOON = 11700                                            # 12:45, in seconds after 9:30
ALARM = 0.6


BLOCKS = 13                                             # half hours in a trading day


class Sums:
    """Sums of value and weight by claim, day and half hour, all funds together."""

    def __init__(self):
        self.of = {}

    def add(self, k, d, t, *columns):
        at = np.minimum(np.asarray(t, int) // 1800, BLOCKS - 1)
        s = self.of.setdefault(k, {}).setdefault(d, np.zeros((len(columns) + 1, BLOCKS)))
        for row, c in zip(s, (1.0, *columns)):
            row += np.bincount(at, np.broadcast_to(np.asarray(c, float), at.shape), BLOCKS)

    def join(self, other):
        for k, days in other.of.items():
            for d, s in days.items():
                mine = self.of.setdefault(k, {})
                mine[d] = mine[d] + s if d in mine else s
        return self

    def blocks(self, k):
        """The columns of every half hour that had a case."""
        s = np.concatenate([v for _, v in sorted(self.of[k].items())], 1)
        return s[1:, s[0] > 0]


def interval(mean, e):
    """99.8% range from what each half hour adds to the error of the mean."""
    n = len(e)
    if n < 2:
        return dict(mean=float(mean), low=None, high=None, blocks=n)
    half = stats.t.ppf(.999, n - 1) * np.sqrt(n / (n - 1) * (e ** 2).sum())
    return dict(mean=float(mean), low=float(mean - half), high=float(mean + half), blocks=n)


def strict(sums, k):
    """The sum of the values over the sum of the weights."""
    v, w = sums.blocks(k)
    if not len(v):
        return dict(mean=None, low=None, high=None, blocks=0)
    r = v.sum() / w.sum()
    return interval(r, (v - r * w) / w.sum())


def gap(sums, k):
    """The mean of the marked cases less the mean of the others. Columns: value and number of the marked, value and number of the others."""
    v, n, u, m = sums.blocks(k)
    a, b = v.sum() / n.sum(), u.sum() / m.sum()
    return interval(a - b, (v - a * n) / n.sum() - (u - b * m) / m.sum()) | dict(marked=float(a), others=float(b))


def share(hits, of):
    """A share of independent cases with its exact 99.8% range."""
    lo = stats.beta.ppf(.001, hits, of - hits + 1) if hits else 0.0
    hi = stats.beta.ppf(.999, hits + 1, of - hits) if hits < of else 1.0
    return dict(mean=hits / of, low=float(lo), high=float(hi), cases=int(of))


def side(name, sym, d, columns):
    f = DESK / f"{sym}_{d}.{name}"
    return np.fromfile(f, "<f4").reshape(-1, columns).astype(float)


def garch(x):
    """30-second moves, the model's variance for them and the average of the sixty moves before."""
    i = np.flatnonzero((x["t"] % 30 == 0) & (np.arange(len(x["t"])) >= 1830) & (np.arange(len(x["t"])) < len(x["t"]) - 30))
    m = (x["bid"] + x["ask"]) / 2
    r = m[i + 30] - m[i]
    past = np.array([np.mean((m[j - 1770:j + 1:30] - m[j - 1800:j - 29:30]) ** 2) for j in i])
    k = x["t"][i] > WARM
    return x["t"][i][k], r[k], x["sigma"][i][k] ** 2, past[k]


def minutes(x):
    """Each minute: when, the chance of stress, movement in the minute before and over the five minutes after."""
    t, m = x["t"], (x["bid"] + x["ask"]) / 2
    c = np.r_[0.0, np.cumsum(np.r_[0.0, np.diff(m)] ** 2)]
    i = np.flatnonzero((t % 60 == 0) & (t > WARM) & (np.arange(len(t)) < len(t) - 300))
    after = c[i + 301] - c[i + 1]
    return t[i], x["stress"][i], c[i + 1] - c[i - 59], after / max(after.mean(), 1e-9)


SIGNALS = ("f0", "f1", "f2", "f3")


def refit(x, use):
    """The desk's ridge forecast with only some of its signals, refitted when the desk refits it."""
    f = np.stack([x[s] for s in use], 1)
    m, t, n = (x["bid"] + x["ask"]) / 2, x["t"].astype(int), len(x["t"])
    y = np.r_[m[30:] - m[:-30], np.zeros(30)]
    ff = np.concatenate([np.zeros((1, len(use), len(use))), np.cumsum(f[:, :, None] * f[:, None, :], 0)])
    fy = np.concatenate([np.zeros((1, len(use))), np.cumsum(f * y[:, None], 0)])
    out, w = np.full(n, np.nan), np.zeros(len(use))
    at = [i for i in range(1799, n) if i == 1799 or t[i] % 120 == 80]
    for i, j in zip(at, (*at[1:], n)):
        size = min(i + 1, 3600)
        a, b = i + 1 - size, i + 1 - 30
        w = np.linalg.solve(ff[b] - ff[a] + 50 * np.eye(len(use)), fy[b] - fy[a])
        out[i:j] = f[i:j] @ w
    return out


def r2(y, a):
    """Columns whose ratio is the R-squared against no change, every fund-day counting the same."""
    tot = max((y ** 2).sum(), 1e-9)
    return (y ** 2 - (y - a) ** 2) / tot, y ** 2 / tot


def lean(x, buy, limit, wait=60):
    """`ticks.timed`, sending once the share of the best quotes against the order passes `limit`."""
    s0 = np.arange(np.searchsorted(x["t"], WARM), len(x["t"]) - wait - 2, 60)
    p = x["qb" if buy else "qa"] / np.maximum(x["qb"] + x["qa"], 1e-9)
    go = s0 + wait
    for k in range(wait - 1, -1, -1):
        go = np.where(p[s0 + k] >= limit, s0 + k, go)
    px = x["ask" if buy else "bid"]
    return x["t"][s0], (1 if buy else -1) * (px[s0 + 1] - px[go + 1]), go - s0


def moved(x, by):
    """The day with its forecasts moved round by `by` seconds from the first scored second on."""
    i = int(np.searchsorted(x["t"], WARM))
    return dict(x, alpha=np.r_[x["alpha"][:i], np.roll(x["alpha"][i:], by)])


def measure(d, best, limit, slopes, national=False, maker=True):
    """Every claim of DESK and TICKS on one day."""
    R, own = Sums(), {}
    count = dict(alarms=0, minutes=0, trades=0, orders=0, seconds=0, balance_alone=0, belief_in=0, belief_of=0)
    mids = None if national else ticks.midpoints(d)
    spy = ticks.day("SPY", d)
    for f in FUNDS:
        x = ticks.day(f, d)
        mine = own.setdefault(f, Sums())
        t, m = x["t"], (x["bid"] + x["ask"]) / 2
        n, k = np.arange(len(t)), t > WARM
        add = lambda name, sec, *c: R.add(name, d, sec, *c)

        s, r, h, past = garch(x)
        loss = lambda v: np.log(np.maximum(v, .01)) + r ** 2 / np.maximum(v, .01)
        add("garch", s, loss(past) - loss(h), 1.0)
        add("band", s, np.abs(r) <= 2 * np.sqrt(h), 1.0)

        s, stress, before, after = minutes(x)
        on = stress > ALARM
        count["alarms"] += int(on.sum())
        count["minutes"] += len(on)
        add("stress", s, on * after, on, ~on * after, ~on)
        pick = np.zeros(len(on), bool)
        pick[np.argsort(-before, kind="stable")[:on.sum()]] = True
        add("stress_simple", s, on * after, on, pick * after, pick)

        c = np.flatnonzero(k & np.isfinite(x["next_b"]) & (n < len(t) - 1))
        for a, b in (("buys", "next_b"), ("sells", "next_s")):
            sums = np.r_[0.0, np.cumsum(x[a])]
            usual = np.maximum((sums[c + 1] - sums[c - 299]) / 300, 1e-3)
            came, want = x[a][c + 1], np.maximum(x[b][c], 1e-3)
            add("bursts", t[c], came * np.log(want / usual) - (want - usual), came)

        seen = np.maximum.accumulate(np.where(np.isfinite(x["px"]), n, 0))
        last = x["px"][seen]
        j = k & np.isfinite(last)
        add("fair", t[j], (last[j] - m[j]) ** 2 - (x["level"][j] - m[j]) ** 2, (last[j] - m[j]) ** 2)
        add("fair_range", t[j], np.abs(x["level"][j] - m[j]) <= x["band"][j], 1.0)

        i = np.flatnonzero((t % 10 == 0) & k & (n < len(t) - 10))
        y = m[i + 10] - m[i]
        for name, by, b, less in (("impact", "flow", "kyle", 0.0), ("flow", "ofi", "ofi_b", 0.5)):
            c = np.r_[0.0, np.cumsum(x[by])]
            v, w = r2(y, x[b][i] * (c[i + 11] - c[i + 1]))
            add(name, t[i], v - less * w, w)

        # The same for the next ten seconds, which should follow almost nothing.
        o, p = np.diff(np.r_[0.0, np.cumsum(x["ofi"])][i + 1]), y[:-1]
        c = lambda v: np.r_[0.0, np.cumsum(v)]
        xy, xx = c(o[:-1] * p[1:]), c(o[:-1] ** 2)
        j = np.arange(180, len(o) - 1)
        a = np.maximum(j - 360, 0)
        v, w = r2(p[j + 1], (xy[j] - xy[a]) / np.maximum(xx[j] - xx[a], 1e-9) * o[j])
        add("flow_next", t[i][j + 1], 0.02 * w - v, w)

        ok = k & (n < len(t) - 30)
        y, sec = np.r_[m[30:] - m[:-30], np.zeros(30)][ok], t[ok]
        v, w = r2(y, x["alpha"][ok])
        add("skill", sec, v, w)
        mine.add("skill", d, sec, v, w)
        old = r2(y, refit(x, SIGNALS)[ok])[0]
        add("fusion", sec, old - r2(y, refit(x, (best,))[ok])[0], w)
        add("better", sec, v - old, w)
        count["seconds"] += len(sec)
        count["balance_alone"] += int(x["fit"][ok].sum())
        if mids:
            p, z = ticks.soon(mids[f], sec), ticks.soon(mids[f], sec + 30)
            both = (p >= 0) & (z > p)
            if both.sum() >= 100:
                add("skill_mid", sec[both], *r2((mids[f][1][z] - mids[f][1][p])[both], x["alpha"][ok][both]))

        deals = np.array(ticks.trade(x)).reshape(-1, 2)
        count["trades"] += len(deals)
        add("pays", deals[:, 0], deals[:, 1], 1.0)

        for buy in (True, False):
            s, v, w = ticks.timed(x, buy)
            count["orders"] += len(s)
            add("timing", s, v, 1.0)
            mine.add("timing", d, s, v, 1.0)
            mine.add("wait", d, s, w, 1.0)
            sham = np.mean([ticks.timed(moved(x, 1800 * j), buy)[1] for j in range(1, 10)], 0)
            add("timing_sham", s, v - sham, 1.0)
            add("sham", s, sham, 1.0)
            e = lean(x, buy, limit)[1]
            add("timing_simple", s, v - e, 1.0)
            add("simple", s, e, 1.0)
            if mids:
                p, z = ticks.soon(mids[f], s + 1), ticks.soon(mids[f], s + w + 1)
                both = (p >= 0) & (z >= 0) & (w > 0)
                add("timing_mid", s[both], ((1 if buy else -1) * (mids[f][1][p] - mids[f][1][z]))[both], 1.0)

        if f != "SPY":
            a, b = ticks._lead(x, spy)
            add("lead", np.arange(len(b)) + WARM + 1, *r2(b, slopes[f] * a))

        i = np.flatnonzero((t % 60 == 0) & k & (n < len(t) - 1800))
        add("worst", t[i], m[i] - m[i + 1800] > x["line"][i], 1.0)
        q = side("sales", f, d, 6)
        q = q[q[:, 0] > WARM]
        add("sale", q[:, 0], np.abs(q[:, 1] * q[:, 5] - q[:, 4] - q[:, 2]) <= 2 * q[:, 3], 1.0)

        if maker:
            ends = np.r_[np.arange(1799, len(t) - 1, 1800), len(t) - 1]
            part, w = lambda v: np.diff(np.r_[0.0, v[ends]]), np.diff(np.r_[-1, ends]) / len(t)
            net, shams = x["gate_net"], np.mean([x[f"pause{j}"] for j in range(1, 6)], 0)
            tuned = ticks.day(f, d, TUNED)["free_net"]
            for name, v in (("maker", net), ("maker_gross", net + x["gate_fees"]), ("tuned_pays", tuned), ("tuned", tuned - net),
                            ("pause_sham", net - np.where(np.isfinite(shams), shams, 0.0)), ("stress_rule", net - x["free_net"])):
                add(name, ends, part(v), w)
            g = side("fills", f, d, 5)
            g = g[g[:, 0] + 10 <= t[-1]]
            worth = g[:, 1] * (m[g[:, 0].astype(int) + 10 - int(t[0])] - g[:, 2])
            add("fill", g[:, 0], worth, 1.0)
            i = int(np.searchsorted(t, NOON))
            had, later = x["edge_n"][i], worth[g[:, 0] > NOON]
            if len(later) >= 10 and had >= 10:
                a = 2 + had / 2
                half = stats.t.ppf(.975, 2 * a) * np.sqrt(x["edge_b"][i] / a * (1 / (50 + had) + 1 / len(later)))
                count["belief_in"] += bool(abs(later.mean() - x["edge"][i]) <= half)
                count["belief_of"] += 1
    return R, own, count


def judge(name, r):
    """holds, false or open for one recording."""
    if r["low"] is None:
        return "open"
    if name in plan.DESK["near"]:
        lo, hi = plan.DESK["near"][name]["within"]
        return "holds" if lo <= r["low"] and r["high"] <= hi else "false" if r["high"] < lo or r["low"] > hi else "open"
    return "holds" if r["low"] > 0 else "false" if r["high"] < 0 else "open"


def together(v):
    """One verdict from those of all recordings: any doubt anywhere leaves a claim open."""
    return v[0] if len(v) > 1 and len(set(v)) == 1 else "open"


def _job(a):
    ticks.REPLAY = DESK
    return measure(*a[:-1], **a[-1])


def score(days, best, limit, explore, pool, **kw):
    slopes = ticks.lead_slopes(explore)
    R, own, count = Sums(), {}, {}
    for r, o, c in pool.map(_job, [(d, best, limit, slopes, kw) for d in days]):
        R.join(r)
        for f, q in o.items():
            own.setdefault(f, Sums()).join(q)
        count = {k: count.get(k, 0) + v for k, v in c.items()}
    res = {k: (gap if k.startswith("stress") and k != "stress_rule" else strict)(R, k) for k in R.of}
    if count["belief_of"]:
        res["belief"] = share(count["belief_in"], count["belief_of"])
    for k, r in res.items():
        r["verdict"] = judge(k, r)
    return res, {f: {k: strict(q, k) for k in q.of} for f, q in own.items()}, count


def replay():
    """The app's models over every day of the plan, and again with the market maker's best settings."""
    exe = ROOT / "app" / "target" / "release" / "replay.exe"
    s = plan.STRICT["recordings"]
    groups = {"tapes": (*plan.EXPLORE, *s["iex"]), "tapes_nasdaq": (*plan.NASDAQ["explore"], *s["nasdaq"], *s["fresh"]), "tapes_nyse": s["national"]}
    files = [str(ROOT / "data" / g / f"{f}_{d}.nbt") for g, days in groups.items() for d in days for f in (*FUNDS, "SPY")]
    pick = plan.TICKS["tuned_pick"]
    for folder, env in ((DESK, {}), (TUNED, dict(GAMMA=str(pick["gamma"]), LOTS=str(pick["lots"])))):
        subprocess.run([os.environ.get("REPLAY", exe), folder, *files], env=os.environ | env, check=True, stdout=subprocess.DEVNULL)


def alone(a):
    """How well one signal, or one limit of the simple rule, did on one explored day."""
    d, name = a
    ticks.REPLAY = DESK
    R = Sums()
    for f in FUNDS:
        x = ticks.day(f, d)
        m = (x["bid"] + x["ask"]) / 2
        if isinstance(name, str):
            ok = (x["t"] > WARM) & (np.arange(len(m)) < len(m) - 30)
            R.add(name, d, x["t"][ok], *r2(np.r_[m[30:] - m[:-30], np.zeros(30)][ok], refit(x, (name,))[ok]))
        else:
            for buy in (True, False):
                R.add(name, d, *lean(x, buy, name)[:2], 1.0)
    return R


def rule(a):
    """The simple rule on one day, fund by fund and with SPY: what it saved, how long it took and how much that varied."""
    d, limit = a
    ticks.REPLAY = DESK
    R, count = Sums(), {}
    for f in (*FUNDS, "SPY"):
        x = ticks.day(f, d)
        for buy in (True, False):
            s, v, w = lean(x, buy, limit)
            R.add(f, d, s, v, 1.0)
            c = count.setdefault(f, np.zeros(7))
            c += (len(v), w.sum(), (w < 60).sum(), (v > 0).sum(), (v < 0).sum(), (v ** 2).sum(), np.median(x["ask"] - x["bid"]) * len(v))
    return R, count


def rules(days, limit, pool):
    R, count = Sums(), {}
    for r, c in pool.map(rule, [(d, limit) for d in days]):
        R.join(r)
        count = {f: count.get(f, 0) + v for f, v in c.items()}
    row = lambda c: dict(orders=int(c[0]), seconds=c[1] / c[0], early=c[2] / c[0], better=c[3] / c[0], worse=c[4] / c[0], size=float(np.sqrt(c[5] / c[0])), spread=c[6] / c[0])
    return dict(funds={f: strict(R, f) | row(c) for f, c in count.items()}, all=row(sum(count[f] for f in FUNDS)))


def choose(days, pool):
    """The best single signal and the best limit for the simple rule, on the explored days only."""
    of = lambda names: {k: strict(functools.reduce(Sums.join, pool.map(alone, [(d, k) for d in days])), k)["mean"] for k in names}
    one, limits = of(SIGNALS), of((0.6, 0.7, 0.8, 0.9))
    return max(one, key=one.get), max(limits, key=limits.get), one, limits


def show(res, count):
    for k, r in res.items():
        span = "" if r["low"] is None else f"{r['low']:9.4f} to {r['high']:9.4f}"
        print(f"{k:14} {r['verdict']:6} {'' if r['mean'] is None else format(r['mean'], '9.4f')}  {span}  {r.get('blocks', r.get('cases'))}")
    print(count)


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--replay", action="store_true")
    a.add_argument("--explore", action="store_true")
    a = a.parse_args()
    if a.replay:
        return replay()
    ticks.REPLAY = DESK
    with ProcessPoolExecutor(5) as pool:
        for name, days in (("iex", plan.EXPLORE), ("nasdaq", plan.NASDAQ["explore"])):
            best, limit, one, limits = choose(days, pool)
            print(f"== {name}: best signal {best} {({k: round(v, 4) for k, v in one.items()})}, best limit {limit} {({k: round(v, 4) for k, v in limits.items()})}")
            if a.explore:
                res, _, count = score(days, best, limit, days, pool)
                show(res, count)
        if a.explore:
            return
        out = dict(plan=plan.digest2(), recordings={})
        pick = plan.FORECAST["chosen"]
        for name, days in plan.STRICT["recordings"].items():
            res, funds, count = score(days, pick["best"], pick["limit"], plan.EXPLORE if name == "iex" else plan.NASDAQ["explore"], pool, **(dict(national=True, maker=False) if name == "national" else {}))
            print("==", name)
            show(res, count)
            out["recordings"][name] = dict(days=days, results=res, funds=funds, counts=count, rule=rules(days, pick["limit"], pool))
    seen = [r["results"] for r in out["recordings"].values()]
    out["verdicts"] = {k: together([r[k]["verdict"] for r in seen if k in r]) for k in seen[0]}
    print(out["verdicts"])
    (OUT / "desk.json").write_text(json.dumps(out, indent=1))


if __name__ == "__main__":
    main()
