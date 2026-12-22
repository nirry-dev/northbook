"""Paper trade the two crypto forecasts on live prices, and score them. Nothing here can place an order.

  python -m northbook.real.live --hours 7         trade on paper; every order is written down before it fills
  python -m northbook.real.live --score           score the first session
  --session 2 records the second one, which northbook.real.again scores together with the first
"""
import argparse
import asyncio
import collections
import json
import time
import numpy as np
from ..collect.kraken import listen
from . import crypto, plan
from .ticks import OUT, ahead, bound

RULES = plan.CRYPTO
JOURNAL = crypto.ROOT / "data" / "paper" / "crypto.jsonl"
SECOND = JOURNAL.with_name("crypto2.jsonl")
FAMILY = {p: f for f in ("pressure", "catch_up") for p in RULES[f]["slopes"]}


class Trader:
    """Forecasts and paper trades from a stream of messages, the same live and replayed."""

    def __init__(self, write):
        self.market, self.write = crypto.Market(self.second), write
        self.gaps = {p: collections.deque(maxlen=600) for p in RULES["catch_up"]["slopes"]}
        self.sums, self.open, self.seen = dict.fromkeys(self.gaps, 0.0), {}, []

    def forecast(self, p, rows):
        """Expected move in hundredths of a percent, or None."""
        if FAMILY[p] == "pressure":
            return RULES["pressure"]["slopes"][p] * rows[p][5]
        usd, cad = rows[p[:3] + "/USD"], rows["USDC/CAD"]
        if not usd or not cad:
            return None
        mid = lambda r: np.log((r[1] + r[2]) / 2)
        g, q = 1e4 * (mid(usd) + mid(cad) - mid(rows[p])), self.gaps[p]
        if len(q) == q.maxlen:
            self.sums[p] -= q[0]
        q.append(g)
        self.sums[p] += g
        return RULES["catch_up"]["slopes"][p] * (g - self.sums[p] / len(q)) if len(q) == q.maxlen else None

    def second(self, t, rows):
        cad = rows["USDC/CAD"]
        out = {}
        for p, fam in FAMILY.items():
            r, o, book = rows[p], self.open.get(p), self.market.books[p]
            if not r:
                if o:
                    self.write(dict(o, t=t, does="lost", why="no prices"))
                    del self.open[p]
                continue
            f = self.forecast(p, rows)
            out[p] = (r[1], r[2], f if f is not None else np.nan)
            rate = 1.0 if p.endswith("USD") else (cad[1] + cad[2]) / 2 if cad else None
            if o and "px" not in o and t > o["t"]:                      # one second after the decision
                px = book.fill(o["buy"], RULES["size"], rate) if rate else None
                if px:
                    o.update(px=px, at=t)
                    self.write(dict(o, does="fill"))
                else:
                    self.write(dict(o, t=t, does="missed"))
                    del self.open[p]
            elif o and t >= o["at"] + RULES[fam]["seconds"]:
                px = book.fill(not o["buy"], RULES["size"], rate) if rate else None
                px = px or (r[1] if o["buy"] else r[2])
                move = 1e4 * (px / o["px"] - 1) * (1 if o["buy"] else -1)
                self.write(dict(o, does="close", out=px, closed=t, result=round(move, 3)))
                del self.open[p]
            if p not in self.open and f is not None and abs(f) > 2e4 * (r[2] - r[1]) / (r[1] + r[2]):
                self.open[p] = dict(t=t, pair=p, buy=bool(f > 0), forecast=round(float(f), 3))
                self.write(dict(self.open[p], does="order"))
        self.seen.append((t, out))


def live(hours, journal=JOURNAL, name=plan.digest()):
    journal.parent.mkdir(parents=True, exist_ok=True)
    n = collections.Counter()
    with open(journal, "a", encoding="utf8") as f:
        def write(x):
            n[x["does"]] += 1
            f.write(json.dumps(x) + "\n")
            f.flush()
        write(dict(does="start", t=int(time.time()), plan=name))
        tr = Trader(write)

        def take(raw):
            tr.market.feed(time.time_ns(), json.loads(raw))
            tr.seen.clear()
        asyncio.run(listen(time.time() + 3600 * hours, take))
        write(dict(does="stop", t=int(time.time())))
    print(dict(n))


def session(n):
    """The journal of one of the two sessions, when it began and ended, and the recordings of those hours."""
    log = [json.loads(l) for l in (JOURNAL, SECOND)[n - 1].read_text().splitlines()]
    start, stop = next(x["t"] for x in log if x["does"] == "start"), log[-1]["t"]
    assert log[-1]["does"] == "stop", "still running"
    hour = lambda t: time.strftime("%Y%m%d_%H", time.gmtime(t))
    return log, start, stop, [f for f in sorted(crypto.TAPES.glob("*.gz")) if hour(start - 7200) <= f.name[:11] <= hour(stop)]


def score(n=1, bound=bound):
    """One session. `bound` turns (day, second, value, weight) rows into a mean and its range."""
    log, start, stop, files = session(n)
    again = []
    tr = Trader(again.append)
    for f in files:
        for t, m in crypto.lines(f):                                    # from the first book Kraken sent, which later messages only change
            tr.market.feed(t, m)
    seen = [(t, x) for t, x in tr.seen if start <= t <= stop]
    T = np.array([t for t, _ in seen])
    res = dict(first=int(T[0]), last=int(T[-1]), hours=round(len(T) / 3600, 2), families={})
    for fam in ("pressure", "catch_up"):
        rows, per, h = [], {}, RULES[fam]["seconds"]
        for p in RULES[fam]["slopes"]:
            a = np.array([x.get(p, (np.nan,) * 3) for _, x in seen], float)
            y = ahead(1e4 * np.log((a[:, 0] + a[:, 1]) / 2), h)
            ok = np.isfinite(y) & np.isfinite(a[:, 2]) & (np.r_[T[h:], np.full(h, 0)] == T + h)
            e, tot = y[ok] ** 2 - (y[ok] - a[ok, 2]) ** 2, (y[ok] ** 2).sum()
            b = (T[ok] - T[0]) // 1800
            rows += [(0, 1800 * i, v, w) for i, (v, w) in enumerate(zip(np.bincount(b, e / tot), np.bincount(b, y[ok] ** 2 / tot))) if w]
            per[p] = dict(r2=float(e.sum() / tot), spread=float(np.nanmedian(2e4 * (a[:, 1] - a[:, 0]) / (a[:, 1] + a[:, 0]))))
        done = [x for x in log if x["does"] == "close" and FAMILY[x["pair"]] == fam]
        for p in per:
            v = [x["result"] for x in done if x["pair"] == p]
            per[p].update(trades=len(v), mean=float(np.mean(v)) if v else None)
        t = lambda fee: bound([(0, x["t"] - T[0], x["result"] - 2 * fee, 1.0) for x in done])
        res["families"][fam] = dict(skill=bound(rows), before_fees=t(0.0), after_fees=t(RULES["fee"]), trades=len(done), pairs=per)
    # Does replaying the recording give the orders the live run wrote down? The two connections see messages at slightly different moments.
    key = lambda x: (x["pair"], x["buy"], x["t"])
    mine = {key(x) for x in log if x["does"] == "order" and x["t"] <= T[-1]}
    his = {key(x) for x in again if x["does"] == "order" and x["t"] >= start}
    near = sum(any((p, b, t + d) in his for d in (-1, 0, 1)) for p, b, t in mine)
    res["replay_agrees"] = near / max(1, len(mine))
    print(f"{len(mine)} live orders, {near} also made when the recording is replayed")
    return res


def first():
    """The first session by the first plan's pass marks."""
    res = dict(plan=plan.digest()) | score()
    for fam, r in res["families"].items():
        r["passes"] = dict(skill=r["skill"]["low"] > 0, **{k: bool(r["trades"] >= 30 and r[k]["low"] > 0) for k in ("before_fees", "after_fees")})
        print(fam, json.dumps(r, indent=1))
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / "crypto.json").write_text(json.dumps(res, indent=1))


if __name__ == "__main__":
    a = argparse.ArgumentParser()
    a.add_argument("--hours", type=float, default=1.0)
    a.add_argument("--score", action="store_true")
    a.add_argument("--session", type=int, default=1)
    a = a.parse_args()
    if a.score:
        first()
    else:
        live(a.hours, *((SECOND, plan.digest2()) if a.session == 2 else ()))
