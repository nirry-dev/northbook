"""Daily prices for the lab. Every source writes the same file, so everything downstream is identical.

  python -m northbook.lab.prices --source ibkr      your own IBKR account, through IB Gateway or TWS
  python -m northbook.lab.prices --source tiingo    free key from tiingo.com, in the TIINGO_API_KEY variable
  python -m northbook.lab.prices --source iex       add the days IEX has published since the file's last day
  python -m northbook.lab.prices --source yahoo     what the first study used

Yahoo's terms for Canada forbid automated downloads without its permission, and passing its data on.
"""
import argparse
import asyncio
import io
import json
import os
import pathlib
import numpy as np
import pandas as pd
import requests

ROOT = pathlib.Path(__file__).resolve().parents[2]
FILE = ROOT / "data" / "daily.parquet"
AGENT = {"User-Agent": "research-client/1.0"}
TIINGO = os.environ.get("TIINGO_URL", "https://api.tiingo.com")
H15 = "https://www.federalreserve.gov/datadownload/Output.aspx?rel=H15&series=bf17364827e38702b42a58cf8eaa3f78&lastobs=&from=&to=&filetype=csv&label=include&layout=seriescolumn"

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


def from_tiingo():
    """Adjusted daily bars. 22 of the free plan's 50 requests an hour. The key goes in a header, never in the address."""
    k = os.environ.get("TIINGO_API_KEY")
    if not k:
        raise SystemExit("Get a free key at tiingo.com, then set it yourself: setx TIINGO_API_KEY your-key")
    out = {}
    for s in UNIVERSE:
        r = requests.get(f"{TIINGO}/tiingo/daily/{s}/prices", params=dict(startDate="2005-06-01"), headers=AGENT | {"Authorization": f"Token {k}"}, timeout=60)
        if r.status_code != 200:
            raise SystemExit(f"Tiingo refused {s}: {r.status_code} {r.text[:200]}")
        d = pd.DataFrame(r.json())
        out[s] = pd.DataFrame({c: d["adj" + c.title()].to_numpy(float) for c in ("open", "high", "low", "close", "volume")}, index=pd.to_datetime(d.date.str[:10]))
    return out


def bill_rate():
    """Three-month Treasury yield in percent, by day, from the Federal Reserve. Public domain."""
    t = requests.get(H15, headers=AGENT, timeout=60).text
    d = pd.read_csv(io.StringIO(t[t.index('"Time Period"'):]), index_col=0, na_values="ND")
    return d["RIFLGFCM03_N.B"].set_axis(pd.to_datetime(d.index)).astype(float).dropna()


def load():
    d = pd.read_parquet(FILE)
    return d.xs("open", axis=1, level=0), d.xs("close", axis=1, level=0), d.xs("volume", axis=1, level=0)


def save(source, raw):
    d = pd.concat({k: pd.DataFrame({s: v[k] for s, v in raw.items()}) for k in ("open", "close", "volume")}, axis=1)
    if "^IRX" not in raw:                       # neither IBKR's basic plan nor Tiingo has a Treasury bill index
        r = bill_rate().reindex(d.index, method="ffill")
        for k in ("open", "close"):
            d[(k, "^IRX")] = r
        d[("volume", "^IRX")] = 0.0
    d[("close", "^IRX")] = d[("close", "^IRX")].ffill()
    keep = d["close"][list(UNIVERSE)].notna().all(axis=1) & d["open"][list(UNIVERSE)].notna().all(axis=1)
    d = d[keep].sort_index()
    return write(source, d[d.index < pd.Timestamp.now("America/New_York").tz_localize(None).normalize()])


def write(source, d):
    FILE.parent.mkdir(exist_ok=True)
    d.to_parquet(FILE)
    meta = dict(source=source, first=str(d.index[0].date()), last=str(d.index[-1].date()), days=len(d), symbols=len(UNIVERSE))
    (FILE.parent / "daily.json").write_text(json.dumps(meta))
    return d


def add_iex(d=None, folder=None):
    """Add the days IEX has published since the file ends: first and last trade there between 9:30 and 16:00.

    IEX sees a few percent of all trading, so its volume is scaled up by what the two had in common. Its prices
    are not adjusted for a dividend paid on the day.
    """
    folder = folder or ROOT / "data" / "iex"
    old = pd.read_parquet(FILE) if d is None else d
    u = list(UNIVERSE)
    x = {pd.Timestamp(p.name[:8]): pd.read_parquet(p).set_index("symbol").loc[u] for p in sorted(folder.glob("*_all.parquet"))}
    both = [t for t in x if t in old.index]
    if not both:
        raise SystemExit("IEX's days start after the price file ends, so they can't be joined. Use another source first")
    scale = pd.DataFrame({t: old["volume"].loc[t, u] / x[t].volume for t in both}).median(axis=1)
    rows = {}
    for t in sorted(t for t in x if t > old.index[-1]):
        r = pd.concat({"open": x[t].open, "close": x[t]["last"], "volume": x[t].volume * scale})
        r["open", "^IRX"] = r["close", "^IRX"] = old["close", "^IRX"].iloc[-1]
        r["volume", "^IRX"] = 0.0
        rows[t] = r
    if not rows:
        return old
    new = pd.concat([old, pd.DataFrame(rows).T.reindex(columns=old.columns).rename_axis(old.index.name)])
    gap = np.log(new["close"][u]).diff().loc[list(rows)].abs().to_numpy().max()
    if gap > 0.25:
        raise SystemExit(f"A price jumped {gap:.0%} where IEX's days begin. Check for a split before using them")
    return write(json.loads((FILE.parent / "daily.json").read_text())["source"].split("+")[0] + "+iex", new) if d is None else new


def main():
    a = argparse.ArgumentParser()
    a.add_argument("--source", choices=("ibkr", "tiingo", "iex", "yahoo"), required=True)
    a.add_argument("--port", type=int, default=4002)
    a = a.parse_args()
    if a.source == "iex":
        d = add_iex()
    else:
        d = save(a.source, asyncio.run(from_ibkr(a.port)) if a.source == "ibkr" else from_tiingo() if a.source == "tiingo" else from_yahoo())
    print((FILE.parent / "daily.json").read_text())
    r = np.log(d["close"][list(UNIVERSE)]).diff()
    print("largest daily moves:", r.abs().max().sort_values(ascending=False).head(4).round(3).to_dict())


if __name__ == "__main__":
    main()
