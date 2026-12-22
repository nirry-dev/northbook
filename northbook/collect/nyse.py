"""The national best price and every US trade for two sample days, cut down to our funds while the files download.

  python -m northbook.collect.nyse 20260701 20260702

NYSE keeps samples of Daily TAQ, its record of all US exchanges, on a public server: about 14 to 17 GB a day. What is
kept has the same form as IEX's days in data/iex. The samples are for review, so nothing from them is published here,
only statistics. Format: https://www.nyse.com/publicdocs/nyse/data/Daily_TAQ_Client_Spec_v4.0.pdf
"""
import json
import pathlib
import sys
import time
from concurrent.futures import ThreadPoolExecutor
import numba
import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.parquet as pq
from .iex import _download, _unzip
from ..real.plan import FUNDS

LIST = "https://ftp.nyse.com/Historical%20Data%20Samples/DAILY%20TAQ/EQY_US_ALL_"
OUT = pathlib.Path(__file__).resolve().parents[2] / "data" / "nyse"
SYMBOLS = ["SPY", *FUNDS]
OFF = 0x01                                  # traded off the exchanges, reported by a dealer or a dark pool
FIELDS = dict(quotes=("Best_Bid_Price", "Best_Offer_Price", "Best_Bid_Size", "Best_Offer_Size"), trades=("Trade Price", "Trade Volume", "Sale Condition", "Trade Correction Indicator"))
KINDS = dict(quotes="NBBO", trades="TRADE")
COLUMNS = dict(quotes=dict(t="i8", s="i1", bid="i4", ask="i4", bq="i4", aq="i4"), trades=dict(t="i8", s="i1", px="i4", q="i4", flags="u1"))


@numba.njit(cache=True, nogil=True)
def _number(b, p, z, places):
    """A decimal number in b[p:z] times 10 ** places, further digits dropped."""
    v, seen = np.int64(0), -1
    for i in range(p, z):
        if b[i] == 46:
            seen = 0
        elif seen != places:
            v = v * 10 + np.int64(b[i]) - 48
            if seen >= 0:
                seen += 1
    for _ in range(places - max(seen, 0)):
        v *= 10
    return v


@numba.njit(cache=True, nogil=True)
def scan(b, end, names, at, quotes, out, count, midnight, lo, hi):
    """Read whole lines from b[:end]. `at` holds the places of FIELDS in a line. Returns the bytes used and rows written.

    count: lines, lines that did not look right, trades left out for their condition or a correction."""
    p = n = 0
    last, who = np.uint64(0), -1
    edge = np.zeros(64, np.int64)
    while n < len(out):
        z = p
        while z < end and b[z] != 10:
            z += 1
        if z >= end:
            break
        count[0] += 1
        if z - p < 24 or b[p + 15] != 124 or b[p + 17] != 124:
            count[1] += 1
            p = z + 1
            continue
        k, i = np.uint64(0), p + 18
        while b[i] != 124:
            k = (k << np.uint64(8)) | np.uint64(b[i])
            i += 1
        if k != last or i - p > 26:
            last, who = k, -1
            if i - p <= 26:
                for j in range(len(names)):
                    if names[j] == k:
                        who = j
        if who >= 0:
            t = midnight + 1_000_000_000 * (3600 * _number(b, p, p + 2, 0) + 60 * _number(b, p + 2, p + 4, 0) + _number(b, p + 4, p + 6, 0)) + _number(b, p + 6, p + 15, 0)
            if lo <= t < hi:
                f = 1
                edge[0] = p
                for i in range(p, z):
                    if b[i] == 124:
                        edge[f] = i + 1
                        f += 1
                edge[f] = z + 1
                r = out[n]
                r[0], r[1] = t, who
                if quotes:
                    r[2], r[3] = _number(b, edge[at[0]], edge[at[0] + 1] - 1, 4), _number(b, edge[at[1]], edge[at[1] + 1] - 1, 4)
                    r[4], r[5] = _number(b, edge[at[2]], edge[at[2] + 1] - 1, 0), _number(b, edge[at[3]], edge[at[3] + 1] - 1, 0)
                    n += 1
                else:
                    ok = b[edge[at[3]]] == 48 and b[edge[at[3]] + 1] == 48
                    for i in range(edge[at[2]], edge[at[2] + 1] - 1):           # ordinary trades only: no auctions, averages, late or contingent ones
                        c = b[i]
                        ok &= c == 32 or c == 64 or c == 69 or c == 70 or c == 73
                    if ok:
                        r[2], r[3], r[4] = _number(b, edge[at[0]], edge[at[0] + 1] - 1, 4), _number(b, edge[at[1]], edge[at[1] + 1] - 1, 0), OFF * (b[p + 16] == 68)
                        n += 1
                    else:
                        count[2] += 1
        p = z + 1
    return p, n


def collect(day, kind, chunks, folder=OUT, symbols=SYMBOLS, say=print):
    folder.mkdir(parents=True, exist_ok=True)
    d = f"{day[:4]}-{day[4:6]}-{day[6:]}"
    midnight, lo, hi = (pd.Timestamp(f"{d} {h}", tz="America/New_York").value for h in ("00:00", "09:30", "16:00"))
    names = np.array([int.from_bytes(s.encode(), "big") for s in symbols], "u8")
    out, count = np.zeros((1 << 20, 6), "i8"), np.zeros(3, "i8")
    buf, held, seen, kept, at, sink, t0 = np.zeros(80 << 20, "u1"), 0, 0, 0, None, None, time.time()
    for raw in _unzip(chunks):
        buf[held:held + len(raw)] = np.frombuffer(raw, "u1")
        held += len(raw)
        seen += len(raw)
        if at is None:
            line = bytes(buf[:held]).split(b"\n", 1)[0]
            head = line.decode().split("|")
            at = np.array([head.index(c) for c in FIELDS[kind]])
            buf[:held - len(line) - 1] = buf[len(line) + 1:held].copy()
            held -= len(line) + 1
        while True:
            used, n = scan(buf, held, names, at, kind == "quotes", out, count, midnight, lo, hi)
            if n:
                cols = {c: pa.array(out[:n, i].astype(k)) for i, (c, k) in enumerate(COLUMNS[kind].items())}
                cols["s"] = pa.DictionaryArray.from_arrays(cols["s"], pa.array(symbols))
                tab = pa.table(cols)
                sink = sink or pq.ParquetWriter(folder / f"{day}_{kind}.part", tab.schema, compression="zstd", use_dictionary=["s"], column_encoding={"t": "DELTA_BINARY_PACKED"})
                sink.write_table(tab)
                kept += n
            buf[:held - used] = buf[used:held].copy()
            held -= used
            if n < len(out):
                break
    sink.close()
    (folder / f"{day}_{kind}.part").replace(folder / f"{day}_{kind}.parquet")
    facts = dict(day=d, kind=kind, bytes=seen, left_over=held, lines=int(count[0]), odd_lines=int(count[1]), left_out=int(count[2]), kept=kept, seconds=round(time.time() - t0))
    say(json.dumps(facts), flush=True)
    return facts


def fetch(day):
    with ThreadPoolExecutor(2) as ex:
        jobs = {k: ex.submit(collect, day, k, _download(f"{LIST}{v}_{day}.gz")) for k, v in KINDS.items()}
        facts = {k: j.result() for k, j in jobs.items()}
    (OUT / f"{day}.json").write_text(json.dumps(facts))


if __name__ == "__main__":
    for x in sys.argv[1:]:
        if not (OUT / f"{x}.json").exists():
            fetch(x)
