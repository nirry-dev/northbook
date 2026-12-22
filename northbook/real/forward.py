"""Paper test of the daily ideas from now on: write down what each wants before the open, score it later.

  python -m northbook.lab.signal --update           newest prices. IEX publishes a day between about 2:00 and 10:30 the next morning,
                                                    so on some mornings its prices come too late for the open
  python -m northbook.real.forward                  write runs/forward/<day>.json before that day's open
  python -m northbook.real.forward --score          score every day whose prices have come out

Orders fill at IEX's first trade of the day, which can differ from the official opening price, and are held until the
next recorded day's. IEX's prices leave out dividends, so a fund that pays one looks worse to an owner than it was.

The orders are worked out from a price history that may not be passed on. So git keeps only the fingerprint of each day's
file, in runs/forward/SHA256SUMS, which fixes the orders without showing them. Scoring checks the file against it.
"""
import argparse
import datetime as dt
import hashlib
import json
from zoneinfo import ZoneInfo
import pandas as pd
from ..collect.iex import OUT as IEX
from ..lab import signal
from ..lab.daily import HALF
from ..lab.prices import ROOT, UNIVERSE

BOOK = ROOT / "runs" / "forward"
SUMS = BOOK / "SHA256SUMS"
NY = ZoneInfo("America/New_York")


def fingerprint(f):
    return hashlib.sha256(f.read_bytes()).hexdigest()


def recorded():
    return dict(reversed(line.split()) for line in SUMS.read_text().splitlines()) if SUMS.exists() else {}


def write():
    s = json.loads(signal.FILE.read_text())
    now = dt.datetime.now(NY)
    opens = dt.datetime.fromisoformat(s["trade_on"]).replace(hour=9, minute=30, tzinfo=NY)
    if now >= opens:
        raise SystemExit(f"The orders are for the open on {s['trade_on']}, which has passed. Update the prices first.")
    f = BOOK / f"{s['trade_on']}.json"
    BOOK.mkdir(parents=True, exist_ok=True)
    f.write_text(json.dumps(dict(trade_on=s["trade_on"], prices_to=s["asof"], written=now.isoformat(timespec="seconds"), weights={i["id"]: i["weights"] for i in s["ideas"]}), indent=1), newline="\n")
    SUMS.write_text("".join(f"{h}  {n}\n" for n, h in sorted({**recorded(), f.name: fingerprint(f)}.items())), newline="\n")
    print(f"{f.name}: {len(s['ideas'])} ideas, written {(opens - now).total_seconds() / 3600:.1f} hours before the open")


def score():
    """What each recorded day earned, from its open to the next recorded day's open, or so far for the last one."""
    got = {dt.datetime.strptime(a.name[:8], "%Y%m%d").strftime("%Y-%m-%d"): a for a in sorted(IEX.glob("20*_all.parquet"))}
    price = lambda day: pd.read_parquet(got[day]).set_index("symbol")
    days = [f for f in sorted(BOOK.glob("20*.json")) if f.stem in got]
    if not days:
        print("No day has prices yet.")
        return
    for f in days:
        if recorded().get(f.name) != fingerprint(f):
            raise SystemExit(f"{f.name} is not the file that was recorded before the open")
    half = dict(zip(UNIVERSE, HALF))
    rows, held = [], {}
    for n, f in enumerate(days):
        start = price(f.stem)["open"]
        until = days[n + 1].stem if n + 1 < len(days) else max(got)
        end = price(until)["open" if n + 1 < len(days) else "last"]
        for i, w in json.loads(f.read_text())["weights"].items():
            old = held.get(i, {})
            cost = sum(abs(w.get(s, 0) - old.get(s, 0)) * (half[s] + 1e-4) for s in {*w, *old})
            rows.append(dict(day=f.stem, until=until, idea=i, earned=sum(v * (end[s] / start[s] - 1) for s, v in w.items()), cost=cost, exposure=sum(w.values())))
            held[i] = w
    t = pd.DataFrame(rows)
    t.to_csv(BOOK / "scores.csv", index=False, float_format="%.6f", lineterminator="\n")
    print(f"Hundredths of a percent, {t.day.iloc[0]} to {t.until.iloc[-1]}")
    print(t.groupby("idea")[["earned", "cost"]].sum().mul(1e4).round(1).to_string())


if __name__ == "__main__":
    a = argparse.ArgumentParser()
    a.add_argument("--score", action="store_true")
    score() if a.parse_args().score else write()
