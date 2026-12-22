"""Every order on Nasdaq for a few sample days, boiled down to best prices and trades while the files download.

  python -m northbook.collect.nasdaq 20251208 20251209

Nasdaq keeps some complete days of its TotalView-ITCH feed online for developers, 5 to 18 GB each. The book of each
symbol is rebuilt order by order, and what is kept has the same form as IEX's days in data/iex, so the tape packer and
the desk can use it. Nasdaq's quotes are at the national best price far more often than IEX's.

I found no conditions for these files, so nothing from them is published here, only statistics.
Format: https://www.nasdaqtrader.com/content/technicalsupport/specifications/dataproducts/NQTVITCHspecification.pdf
"""
import json
import pathlib
import sys
import time
import numba
import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.parquet as pq
from .iex import QUOTE, TRADE, _download, _unzip
from ..real.plan import FUNDS

LIST = "https://emi.nasdaq.com/ITCH/Nasdaq%20ITCH/"
OUT = pathlib.Path(__file__).resolve().parents[2] / "data" / "nasdaq"
SYMBOLS = ["SPY", *FUNDS]
LEVELS = 200_000                            # whole cents, so prices up to $2,000
BITS = 21                                   # hash table for the live orders of SYMBOLS
CROSS = 0x08                                # the flag IEX uses for an auction
ORDER = np.dtype([("ref", "u8"), ("level", "i4"), ("q", "i4"), ("s", "i2"), ("side", "i2")])
COUNTS = ("messages", "unknown_orders", "odd_prices", "breaks", "halts", "crossed")


@numba.njit(cache=True, nogil=True, inline="always")
def _be(b, p, n):
    v = np.uint64(0)
    for i in range(n):
        v = (v << np.uint64(8)) | np.uint64(b[p + i])
    return v


@numba.njit(cache=True, nogil=True, inline="always")
def _home(ref):
    return np.int64((ref * np.uint64(0x9E3779B97F4A7C15)) >> np.uint64(64 - BITS))


@numba.njit(cache=True, nogil=True)
def _find(O, ref):
    i = _home(ref)
    while O[i].ref != 0:
        if O[i].ref == ref:
            return i
        i = (i + 1) & ((1 << BITS) - 1)
    return -1


@numba.njit(cache=True, nogil=True)
def _drop(O, i):
    """Remove an order and close the gap, so that later searches still find its neighbours."""
    mask = (1 << BITS) - 1
    j = i
    while True:
        j = (j + 1) & mask
        if O[j].ref == 0:
            break
        if ((j - _home(O[j].ref)) & mask) >= ((j - i) & mask):
            O[i] = O[j]
            i = j
    O[i].ref = 0


@numba.njit(cache=True, nogil=True)
def _add(O, depth, best, ref, side, s, level, q):
    i = _home(ref)
    while O[i].ref != 0:
        i = (i + 1) & ((1 << BITS) - 1)
    o = O[i]
    o.ref, o.level, o.q, o.s, o.side = ref, level, q, s, side
    if level < LEVELS:
        depth[side, s, level] += q
        if side == 0:
            best[0, s] = max(best[0, s], level)
        else:
            best[1, s] = min(best[1, s], level)


@numba.njit(cache=True, nogil=True)
def _take(O, depth, best, i, q):
    o = O[i]
    side, s, level = np.int64(o.side), np.int64(o.s), np.int64(o.level)
    if level < LEVELS:
        depth[side, s, level] -= q
        if depth[side, s, level] == 0 and level == best[side, s]:
            if side == 0:
                while level >= 0 and depth[0, s, level] == 0:
                    level -= 1
            else:
                while level < LEVELS and depth[1, s, level] == 0:
                    level += 1
            best[side, s] = level
    o.q -= q
    if o.q <= 0:
        _drop(O, i)


@numba.njit(cache=True, nogil=True)
def scan(b, end, names, locate, O, depth, best, top, Q, T, count, midnight, lo, hi):
    """Read whole messages from b[:end]. Returns the bytes used and how many quotes and trades were written."""
    pos = nq = nt = 0
    while pos + 2 <= end:
        n = (np.int64(b[pos]) << 8) | np.int64(b[pos + 1])
        if pos + 2 + n > end or nq == len(Q) or nt == len(T):
            break
        m = pos + 2
        pos = m + n
        count[0] += 1
        c, at = b[m], np.int64(_be(b, m + 1, 2))
        if c == 0x52:                                                           # R: today's number for a symbol
            k = np.uint64(0)
            for i in range(8):
                k |= np.uint64(b[m + 11 + i]) << np.uint64(8 * i)
            for i in range(len(names)):
                if names[i] == k:
                    locate[at] = i
            continue
        s = np.int64(locate[at])
        if s < 0:
            continue
        t = midnight + np.int64(_be(b, m + 5, 6))
        day = lo <= t < hi
        if c == 0x41 or c == 0x46:                                              # A, F: a new order
            px = np.int64(_be(b, m + 32, 4))
            count[2] += px % 100 != 0
            _add(O, depth, best, _be(b, m + 11, 8), 0 if b[m + 19] == 0x42 else 1, s, px // 100, np.int64(_be(b, m + 20, 4)))
        elif c == 0x45 or c == 0x43 or c == 0x58 or c == 0x44 or c == 0x55:     # E, C: traded. X, D: cancelled. U: replaced
            i = _find(O, _be(b, m + 11, 8))
            if i < 0:
                count[1] += 1
                continue
            side, q = np.int64(O[i].side), np.int64(O[i].q)
            if c != 0x44 and c != 0x55:
                q = np.int64(_be(b, m + 19, 4))
            if day and (c == 0x45 or c == 0x43 and b[m + 31] == 0x59):
                r = T[nt]
                r.t, r.s, r.px, r.q, r.flags = t, s, (O[i].level * 100 if c == 0x45 else np.int64(_be(b, m + 32, 4))), q, 0
                nt += 1
            _take(O, depth, best, i, q)
            if c == 0x55:
                px = np.int64(_be(b, m + 31, 4))
                count[2] += px % 100 != 0
                _add(O, depth, best, _be(b, m + 19, 8), side, s, px // 100, np.int64(_be(b, m + 27, 4)))
        elif c == 0x50 or c == 0x51:                                            # P: a hidden order traded. Q: an auction
            q = np.int64(_be(b, m + 20, 4) if c == 0x50 else _be(b, m + 11, 8))
            if day and q:
                r = T[nt]
                r.t, r.s, r.px, r.q, r.flags = t, s, np.int64(_be(b, m + (32 if c == 0x50 else 27), 4)), q, (0 if c == 0x50 else CROSS)
                nt += 1
            continue
        else:
            count[3] += c == 0x42
            count[4] += c == 0x48 and day
            continue
        bid, ask = best[0, s], best[1, s]
        bq = depth[0, s, bid] if bid >= 0 else 0
        aq = depth[1, s, ask] if ask < LEVELS else 0
        x = top[s]
        if bid != x[0] or ask != x[1] or bq != x[2] or aq != x[3]:
            x[0], x[1], x[2], x[3] = bid, ask, bq, aq
            if day:
                count[5] += bid >= ask
                r = Q[nq]
                r.t, r.s, r.bid, r.ask, r.bq, r.aq = t, s, max(bid, 0) * 100, (ask * 100 if ask < LEVELS else 0), bq, aq
                nq += 1
    return pos, nq, nt


def state(symbols):
    """An empty book for each symbol."""
    n = len(symbols)
    names = np.array([int.from_bytes(s.ljust(8).encode(), "little") for s in symbols], "u8")
    best = np.stack([np.full(n, -1, "i8"), np.full(n, LEVELS, "i8")])
    return names, np.full(1 << 16, -1, "i2"), np.recarray(1 << BITS, ORDER, buf=np.zeros(1 << BITS, ORDER)), np.zeros((2, n, LEVELS), "i4"), best, np.tile(np.array([-1, LEVELS, 0, 0]), (n, 1))


def collect(day, chunks, folder=OUT, symbols=SYMBOLS, say=print):
    folder.mkdir(parents=True, exist_ok=True)
    d = f"{day[:4]}-{day[4:6]}-{day[6:]}"
    midnight, lo, hi = (pd.Timestamp(f"{d} {h}", tz="America/New_York").value for h in ("00:00", "09:30", "16:00"))
    book, count = state(symbols), np.zeros(len(COUNTS), "i8")
    Q, T = np.recarray(1 << 20, QUOTE), np.recarray(1 << 18, TRADE)
    buf, held, seen, kept, t0 = np.zeros(80 << 20, "u1"), 0, 0, dict(quotes=0, trades=0), time.time()
    sink, names = {}, pa.array(symbols)

    def put(kind, a):
        if not len(a):
            return
        cols = {c: pa.array(np.asarray(a[c])) for c in a.dtype.names if c != "s"}
        cols["s"] = pa.DictionaryArray.from_arrays(pa.array(np.asarray(a["s"]).astype("i1")), names)
        tab = pa.table(cols)
        if kind not in sink:
            sink[kind] = pq.ParquetWriter(folder / f"{day}_{kind}.part", tab.schema, compression="zstd", use_dictionary=["s"], column_encoding={"t": "DELTA_BINARY_PACKED"})
        sink[kind].write_table(tab)
        kept[kind] += len(a)
    for raw in _unzip(chunks):
        buf[held:held + len(raw)] = np.frombuffer(raw, "u1")
        held += len(raw)
        seen += len(raw)
        while True:
            used, nq, nt = scan(buf, held, *book, Q, T, count, midnight, lo, hi)
            put("quotes", Q[:nq])
            put("trades", T[:nt])
            buf[:held - used] = buf[used:held].copy()
            held -= used
            if nq < len(Q) and nt < len(T):
                break
    for kind, w in sink.items():
        w.close()
        (folder / f"{day}_{kind}.part").replace(folder / f"{day}_{kind}.parquet")
    facts = dict(day=d, bytes=seen, left_over=held, **dict(zip(COUNTS, count.tolist())), **kept, live_orders=int((book[2].ref != 0).sum()), seconds=round(time.time() - t0))
    (folder / f"{day}.json").write_text(json.dumps(facts))
    say(json.dumps(facts), flush=True)
    return facts


if __name__ == "__main__":
    for x in sys.argv[1:]:
        if not (OUT / f"{x}.json").exists():
            collect(x, _download(LIST + (f"S{x[4:]}{x[2:4]}-v50.txt.gz" if x > "2025" else f"{x[4:]}{x[:4]}.NASDAQ_ITCH50.gz")))
