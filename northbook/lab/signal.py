"""What each daily idea wants to hold after the next open, for the desktop app's Orders page.

  python -m northbook.lab.signal              from the prices on disk
  python -m northbook.lab.signal --update     fetch the newest prices first

Every idea here failed the lab's tests. The file exists so that paper orders can be sent, and scored later.
"""
import argparse
import asyncio
import json
import os
import pathlib
import socket
import numpy as np
import pandas as pd
from pandas.tseries import holiday as h
from . import prices, registry
from .daily import World, targets
from .prices import ROOT, UNIVERSE

FILE = ROOT / "data" / "signal.json"


class Exchange(h.AbstractHolidayCalendar):
    """Days the New York exchanges are closed. A Saturday New Year's Day is not made up."""
    rules = [h.Holiday("New Year", month=1, day=1, observance=h.sunday_to_monday), h.USMartinLutherKingJr, h.USPresidentsDay, h.GoodFriday, h.USMemorialDay,
             h.Holiday("Juneteenth", month=6, day=19, observance=h.nearest_workday), h.Holiday("Independence", month=7, day=4, observance=h.nearest_workday),
             h.USLaborDay, h.USThanksgivingDay, h.Holiday("Christmas", month=12, day=25, observance=h.nearest_workday)]


def next_session(day):
    day = pd.Timestamp(day)
    shut = Exchange().holidays(day, day + pd.Timedelta(days=14))
    return next(d for d in pd.bdate_range(day + pd.Timedelta(days=1), periods=8) if d not in shut)


def signed(v):
    """Two digits, with a real minus sign, and none before a zero."""
    return f"{round(float(v), 2) + 0:.2f}".replace("-", "−")


def verdict(t):
    s = f"Research-year Sharpe {signed(t['sharpe'])}"
    if t["beats_luck"] >= registry.GATES["luck"]:
        return f"Failed. It beat luck in the research years, then failed in the years held back. {s}."
    return f"Failed. {s}, which luck alone matches or beats in {1 - t['beats_luck']:.0%} of simulated markets." if t["beats_luck"] > 0.005 else f"Failed. {s}, worse than luck."


def build(d=None):
    d = pd.read_parquet(prices.FILE) if d is None else d
    u = list(UNIVERSE)
    c = d["close"]
    w = World(d["open"][u].to_numpy(), c[u].to_numpy(), d["volume"][u].to_numpy(), c["^IRX"].to_numpy() / 100 / 252, c.index.month.to_numpy())
    W, _ = targets(w)
    known = {t["id"]: t for t in json.loads((ROOT / "runs" / "daily.json").read_text())["trials"]}
    f = ROOT / "runs" / "real" / "old.json"
    old = {t["id"]: t for t in json.loads(f.read_text())["ideas"]} if f.exists() else {}
    ideas = []
    for i, fam, claim, *_ in registry.DAILY:
        if W.get(i) is None or fam == "Overnight":              # the blend has no holdings of its own; overnight needs closing orders
            continue
        x = W[i][-1]
        v = verdict(known[i])
        if i in old:
            s = f"with a Sharpe of {signed(old[i]['sharpe'])}"
            v += f" On prices from 1929 to 2005 it passed, {s}, but only if a trade cost 0.03%, far less than it did for most of those years." if old[i]["passes"] else f" On prices from 1929 to 2005 it failed too, {s}."
        ideas.append(dict(id=i, family=registry.plain(fam), claim=registry.plain(claim), verdict=v, weights={s: round(float(v), 6) for s, v in zip(u, x) if abs(v) > 1e-9}))
    last = c.index[-1]
    return dict(asof=f"{last:%Y-%m-%d}", trade_on=f"{next_session(last):%Y-%m-%d}", close={s: round(float(v), 4) for s, v in c[u].iloc[-1].items()}, ideas=ideas)


def update(port=None):
    """The newest prices from the best source this computer can use now."""
    def up(p):
        try:
            socket.create_connection(("127.0.0.1", p), 0.5).close()
            return True
        except OSError:
            return False
    port = port or next((p for p in (4002, 7497) if up(p)), None)
    if port:
        print("Getting daily prices from IBKR", flush=True)
        return prices.save("ibkr", asyncio.run(prices.from_ibkr(port)))
    if os.environ.get("TIINGO_API_KEY"):
        print("Getting daily prices from Tiingo", flush=True)
        return prices.save("tiingo", prices.from_tiingo())
    from ..collect import iex
    iex.fetch(say=lambda *_, **__: None, before=lambda day: print(f"Reading IEX's free file for {day}, about 10 GB", flush=True))
    prices.add_iex()


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--update", action="store_true", help="fetch the newest prices first")
    a.add_argument("--out", type=pathlib.Path, default=FILE)
    a = a.parse_args()
    if a.update:
        update()
    s = build()
    a.out.parent.mkdir(exist_ok=True)
    tmp = a.out.with_suffix(".tmp")
    tmp.write_text(json.dumps(s))
    tmp.replace(a.out)
    print(f"Prices to {s['asof']}, orders for the open on {s['trade_on']}")


if __name__ == "__main__":
    main()
