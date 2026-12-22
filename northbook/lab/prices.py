"""Daily prices, from IBKR when a gateway is up, else from Yahoo as a stand-in.

Both write the same file, so everything downstream is identical:
  python -m northbook.lab.prices --source ibkr
"""
import argparse
import asyncio
import json
import pathlib
import numpy as np
import pandas as pd

ROOT = pathlib.Path(__file__).resolve().parents[2]
FILE = ROOT / "data" / "daily.parquet"

SECTORS = ("XLB", "XLE", "XLF", "XLI", "XLK", "XLP", "XLU", "XLV", "XLY")
UNIVERSE = ("SPY", "QQQ", "IWM", "EFA", "EEM", "EWC", "EWA", "TLT", "IEF", "LQD", "GLD", "SLV", "DBC", *SECTORS)
# US-listed funds only: an IBKR Canada account may not send API orders for TSX listings.


async def from_ibkr(port):
    from ..ibkr.client import Desk
    async with Desk(port=port) as d:
        return {s: await d.daily(s, 21) for s in UNIVERSE}


def from_yahoo():
    import yfinance as yf
    x = yf.download(list(UNIVERSE) + ["^IRX"], start="2005-06-01", auto_adjust=True, progress=False, threads=8)
    return {s: pd.DataFrame({k.lower(): x[k][s] for k in ("Open", "High", "Low", "Close", "Volume")}).dropna()
            for s in list(UNIVERSE) + ["^IRX"]}


def load():
    d = pd.read_parquet(FILE)
    return d.xs("open", axis=1, level=0), d.xs("close", axis=1, level=0), d.xs("volume", axis=1, level=0)


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--source", choices=("yahoo", "ibkr"), default="yahoo")
    a.add_argument("--port", type=int, default=4002)
    a = a.parse_args()
    raw = asyncio.run(from_ibkr(a.port)) if a.source == "ibkr" else from_yahoo()
    d = pd.concat({k: pd.DataFrame({s: v[k] for s, v in raw.items()}) for k in ("open", "close", "volume")}, axis=1)
    if "^IRX" not in raw:                       # IBKR has no T-bill index feed on a basic plan: treat cash as 0%
        d[("open", "^IRX")] = d[("close", "^IRX")] = d[("volume", "^IRX")] = 0.0
    d[("close", "^IRX")] = d[("close", "^IRX")].ffill()
    keep = d["close"][list(UNIVERSE)].notna().all(axis=1) & d["open"][list(UNIVERSE)].notna().all(axis=1)
    d = d[keep].sort_index()
    d = d[d.index < pd.Timestamp.now().normalize()]
    FILE.parent.mkdir(exist_ok=True)
    d.to_parquet(FILE)
    meta = dict(source=a.source, first=str(d.index[0].date()), last=str(d.index[-1].date()), days=len(d), symbols=len(UNIVERSE))
    (FILE.parent / "daily.json").write_text(json.dumps(meta))
    print(meta)
    r = np.log(d["close"][list(UNIVERSE)]).diff()
    print("largest daily moves:", r.abs().max().sort_values(ascending=False).head(4).round(3).to_dict())


if __name__ == "__main__":
    main()
