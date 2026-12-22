"""Pack one symbol's day of IEX quotes and trades into a file the desktop app can replay.

  python -m northbook.collect.tape                 every collected day, every symbol, into data/tapes
  python -m northbook.collect.tape --symbols SPY   one symbol
  python -m northbook.collect.tape --nasdaq        the days in data/nasdaq, into data/tapes_nasdaq
  python -m northbook.collect.tape --nyse          the days in data/nyse, into data/tapes_nyse

A tape is "NBT1", the length of a JSON header, the header, then gzip: for each event a varint holding the
microseconds since the last one and, in its lowest bit, whether it is a trade. Quotes follow with the change in
bid and ask and the two sizes; trades with the change in price and the size. Prices are in 1/100 of a cent.
"""
import argparse
import gzip
import json
import pathlib
import struct
from concurrent.futures import ProcessPoolExecutor
import numba
import numpy as np
import pandas as pd
import pyarrow.parquet as pq
from .iex import CREDIT, OUT as IEX, SYMBOLS

OUT = IEX.parent / "tapes"


@numba.njit(cache=True)
def _pack(t, trade, a, b, qa, qb, out):
    p = 0

    def put(v, p):
        v = np.uint64(v)
        while v >= 128:
            out[p] = np.uint8((v & np.uint64(127)) | np.uint64(128))
            v >>= np.uint64(7)
            p += 1
        out[p] = np.uint8(v)
        return p + 1

    def zig(v):
        return (v << 1) ^ (v >> 63)
    t0 = pa = pb = px = np.int64(0)
    for i in range(len(t)):
        p = put(((t[i] - t0) << 1) | trade[i], p)
        t0 = t[i]
        if trade[i]:
            p = put(zig(a[i] - px), p)
            p = put(qa[i], p)
            px = a[i]
        else:
            p = put(zig(a[i] - pa), p)
            p = put(zig(b[i] - pb), p)
            p = put(qa[i], p)
            p = put(qb[i], p)
            pa, pb = a[i], b[i]
    return p


def read(day, symbol, folder=IEX, hours=("09:30", "16:00")):
    """(quotes, trades) between the bells, times in ns."""
    d = f"{day[:4]}-{day[4:6]}-{day[6:]}"
    lo, hi = (pd.Timestamp(f"{d} {h}", tz="America/New_York").value for h in hours)
    get = lambda k: pq.read_table(folder / f"{day}_{k}.parquet", filters=[("s", "=", symbol), ("t", ">=", lo), ("t", "<", hi)]).drop(["s"]).to_pandas()
    return get("quotes"), get("trades"), lo


def pack(day, symbol, folder=IEX, out=OUT, credit=CREDIT, link="https://www.iex.io/legal/hist-data-terms"):
    q, x, lo = read(day, symbol, folder)
    q = q[(q.bq > 0) & (q.aq > 0) & (q.ask > q.bid)]
    x = x[(x["flags"] & 0x40) == 0]                            # no extended-hours prints
    if folder != IEX:
        x = x[(x["flags"] & 0x08) == 0]                        # nor auctions
    t = np.r_[x.t, q.t]                                       # trades first, so a tie puts the trade before the quote it leaves
    o = np.argsort(t, kind="stable")
    n = len(x)
    col = lambda a, b: np.r_[a.to_numpy("i8"), b.to_numpy("i8")][o]
    zero = pd.Series(np.zeros(n, "i8"))
    trade = (o < n).astype("i8")
    buf = np.empty(40 * len(t) + 64, "u1")
    size = _pack((t[o] - lo) // 1000, trade, col(x.px, q.bid), col(zero, q.ask), col(x.q, q.bq), col(zero, q.aq), buf)
    head = json.dumps(dict(symbol=symbol, day=f"{day[:4]}-{day[4:6]}-{day[6:]}", quotes=len(q), trades=n, start=34200, credit=credit, link=link)).encode()
    out.mkdir(parents=True, exist_ok=True)
    f = out / f"{symbol}_{day}.nbt"
    f.write_bytes(b"NBT1" + struct.pack("<I", len(head)) + head + gzip.compress(buf[:size].tobytes(), 6, mtime=0))
    return f"{f.name} {len(q):,} quotes, {n:,} trades, {f.stat().st_size / 1e6:.1f} MB"


def _job(a):
    return pack(*a)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--symbols", nargs="*")
    p.add_argument("--days", nargs="*")
    p.add_argument("--nasdaq", action="store_true")
    p.add_argument("--nyse", action="store_true")
    a = p.parse_args()
    if a.nyse:
        from . import nyse
        raw, out, every = nyse.OUT, OUT.with_name("tapes_nyse"), nyse.SYMBOLS
        more = (raw, out, "A sample day of NYSE's Daily TAQ, for private tests", nyse.LIST.rsplit("/", 1)[0])
    elif a.nasdaq:
        from . import nasdaq
        raw, out, every = nasdaq.OUT, OUT.with_name("tapes_nasdaq"), nasdaq.SYMBOLS
        more = (raw, out, "A sample day of Nasdaq TotalView-ITCH, for private tests", nasdaq.LIST)
    else:
        raw, out, every, more = IEX, OUT, SYMBOLS, ()
    days = a.days or sorted(f.stem for f in raw.glob("*.json"))
    todo = [(d, s, *more) for d in days for s in a.symbols or every if not (out / f"{s}_{d}.nbt").exists()]
    with ProcessPoolExecutor(6) as ex:
        for line in ex.map(_job, todo):
            print(line, flush=True)
