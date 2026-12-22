"""Option quotes of US stocks for one day, and of AAPL for every minute of another, from two free samples.

  python -m northbook.collect.orats

ORATS links to both in its documentation: https://orats.com/university/historical-data. That page states no conditions
for the samples, so nothing from them is published here, only statistics. Nor does it say which exchanges the quotes
cover, but SPY's agree with the national best quotes in Nasdaq's sample.
"""
import io
import urllib.request
import zipfile
import pandas as pd
import pyarrow.parquet as pq
from .iex import AGENT, SYMBOLS
from .options import OUT

FILES = dict(day="https://s3.amazonaws.com/assets.orats.com/ORATS_SMV_Strikes_20240103.zip", aapl="https://orats.com/university/one-minute-sample-data.zip")
DAY, LATER = "2024-01-03", "2026-10-01"
ZIPS = dict(day=OUT / "orats" / "strikes_20240103.zip", aapl=OUT / "orats" / "aapl_20261001.zip")
COLUMNS = ["symbol", "expiry", "strike", "spot", "rate", "delta", "minute", "call", "bid", "ask"]


def fetch():
    for k, url in FILES.items():
        if not ZIPS[k].exists():
            ZIPS[k].parent.mkdir(parents=True, exist_ok=True)
            with urllib.request.urlopen(urllib.request.Request(url, headers=AGENT), timeout=60) as r:
                ZIPS[k].write_bytes(r.read())


def _sides(d, call, put):
    """One row for each call and each put. A put's delta is its call's less one."""
    c = d.assign(call=True, bid=d[call[0]], ask=d[call[1]])
    p = d.assign(call=False, bid=d[put[0]], ask=d[put[1]], delta=d.delta - 1)
    return pd.concat([c, p], ignore_index=True)[COLUMNS]


def day():
    """Every option of our symbols 14 minutes before the close on 3 January 2024."""
    z = zipfile.ZipFile(ZIPS["day"])
    use = ["ticker", "stkPx", "expirDate", "strike", "cBidPx", "cAskPx", "pBidPx", "pAskPx", "iRate", "delta"]
    parts = [x[x.ticker.isin(SYMBOLS)] for x in pd.read_csv(z.open(z.namelist()[0]), usecols=use, chunksize=200_000)]
    d = pd.concat(parts, ignore_index=True).rename(columns=dict(ticker="symbol", stkPx="spot", iRate="rate"))
    d = d.assign(expiry=pd.to_datetime(d.expirDate, format="mixed"), minute=375)
    return _sides(d, ("cBidPx", "cAskPx"), ("pBidPx", "pAskPx"))


def aapl():
    """AAPL's options for every minute of 1 October 2026. `minute` counts from 9:30."""
    z = zipfile.ZipFile(ZIPS["aapl"])
    f = next(n for n in z.namelist() if n.endswith(".parquet"))
    d = pq.read_table(io.BytesIO(z.read(f)), columns=["ticker", "tradeDate", "expirDate", "strike", "stockPrice", "delta", "residualRate", "callBidPrice", "callAskPrice", "putBidPrice", "putAskPrice", "snapShotEstTime"]).to_pandas()
    d = d[d.tradeDate.astype(str) == LATER].rename(columns=dict(ticker="symbol", stockPrice="spot", residualRate="rate"))
    d = d.assign(expiry=pd.to_datetime(d.expirDate), minute=d.snapShotEstTime // 100 * 60 + d.snapShotEstTime % 100 - 570)
    return _sides(d, ("callBidPrice", "callAskPrice"), ("putBidPrice", "putAskPrice"))


if __name__ == "__main__":
    fetch()
    for name, f in (("day", day), ("aapl", aapl)):
        d = f()
        d.to_parquet(OUT / f"orats_{name}.parquet", index=False)
        print(f"{name}: {len(d):,} quotes of {d.symbol.nunique()} symbols, {d.expiry.nunique()} expiries, minutes {d.minute.min()} to {d.minute.max()}")
