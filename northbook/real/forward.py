"""Paper test of the daily ideas from now on: write down what each wants before the open, score it later.

  python -m northbook.lab.signal --update           newest prices, after IEX publishes them (about 2:30 New York time)
  python -m northbook.real.forward                  write runs/forward/<day>.json before that day's open
  python -m northbook.real.forward --score          score every day whose prices have come out

Orders fill at IEX's first trade of the day, which can differ from the official opening price. IEX's prices leave out
dividends, so a fund that pays one that day looks worse to an owner than it was.
"""
import argparse
import datetime as dt
import json
from zoneinfo import ZoneInfo
import pandas as pd
from ..collect.iex import OUT as IEX
from ..lab import signal
from ..lab.daily import HALF
from ..lab.prices import ROOT, UNIVERSE

BOOK = ROOT / "runs" / "forward"
NY = ZoneInfo("America/New_York")


def write():
    s = json.loads(signal.FILE.read_text())
    now = dt.datetime.now(NY)
    opens = dt.datetime.fromisoformat(s["trade_on"]).replace(hour=9, minute=30, tzinfo=NY)
    if now >= opens:
        raise SystemExit(f"The orders are for the open on {s['trade_on']}, which has passed. Update the prices first.")
    f = BOOK / f"{s['trade_on']}.json"
    BOOK.mkdir(parents=True, exist_ok=True)
    f.write_text(json.dumps(dict(trade_on=s["trade_on"], prices_to=s["asof"], written=now.isoformat(timespec="seconds"), weights={i["id"]: i["weights"] for i in s["ideas"]}), indent=1), newline="\n")
    print(f"{f.name}: {len(s['ideas'])} ideas, written {(opens - now).total_seconds() / 3600:.1f} hours before the open")


def score():
    days = sorted(BOOK.glob("20*.json"))
    first = {}
    for f in days:
        a = IEX / f"{f.stem.replace('-', '')}_all.parquet"
        if a.exists():
            first[f.stem] = pd.read_parquet(a).set_index("symbol")
    half = dict(zip(UNIVERSE, HALF))
    rows, held = [], {}
    for f in days:
        d = json.loads(f.read_text())
        if f.stem not in first:
            continue
        p = first[f.stem]
        for i, w in d["weights"].items():
            r = sum(v * (p["last"][s] / p["open"][s] - 1) for s, v in w.items() if s in p.index)
            old = held.get(i, {})
            cost = sum(abs(w.get(s, 0) - old.get(s, 0)) * (half[s] + 1e-4) for s in {*w, *old})
            rows.append(dict(day=f.stem, idea=i, open_to_close=r, cost=cost, exposure=sum(w.values())))
            held[i] = w
    if not rows:
        print("No day has prices yet.")
        return
    t = pd.DataFrame(rows)
    t.to_csv(BOOK / "scores.csv", index=False, float_format="%.6f", lineterminator="\n")
    print(t.groupby("idea")[["open_to_close", "cost"]].sum().mul(1e4).round(1).to_string())


if __name__ == "__main__":
    a = argparse.ArgumentParser()
    a.add_argument("--score", action="store_true")
    score() if a.parse_args().score else write()
