"""Real US quotes and trades: IEX's free historical files (HIST), filtered while they download.

  python -m northbook.collect.iex                 every day on offer that is not here yet
  python -m northbook.collect.iex --day 20261218

IEX publishes every quote change and trade on its own exchange the next day, about 10 GB a day, and keeps the
last five trading days online. A day streams through in a few minutes: the quotes and trades of SYMBOLS are kept
in data/iex, with one summary row for each of the exchange's other symbols. IEX sees only a few percent of US
trading, so its volume and best prices are its own, not the whole market's.

Terms: https://www.iex.io/legal/hist-data-terms. Copies must carry CREDIT, with the link.
"""
import argparse
import json
import pathlib
import re
import time
import zlib
from concurrent.futures import ThreadPoolExecutor
import numba
import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.parquet as pq
import requests
from ..lab.prices import UNIVERSE

CREDIT = "Data provided for free by IEX. By accessing or using IEX Historical Data, you agree to the IEX Historical Data Terms of Use."
LIST = "https://marketdata.iex.io/equities/pcaps/index.html"
OUT = pathlib.Path(__file__).resolve().parents[2] / "data" / "iex"
STOCKS = ["AAPL", "MSFT", "NVDA", "AMZN", "TSLA", "META", "AMD", "JPM", "XOM", "SHOP"]
SYMBOLS = [*UNIVERSE, *STOCKS]
AGENT = {"User-Agent": "research-client/1.0"}
PART, AHEAD = 16 << 20, 6                   # bytes per request, requests in flight
SLOTS = 1 << 16                             # hash table for the exchange's symbols
STATS = ("open", "high", "low", "last", "volume", "trades", "notional", "quotes", "spread_seconds", "seconds", "t_first", "t_last")
QUOTE = np.dtype([("t", "i8"), ("s", "i2"), ("bid", "i4"), ("ask", "i4"), ("bq", "i4"), ("aq", "i4")])
TRADE = np.dtype([("t", "i8"), ("s", "i2"), ("px", "i4"), ("q", "i4"), ("flags", "u1")])


def key(sym):
    return int.from_bytes(sym.ljust(8).encode(), "little")


@numba.njit(cache=True, nogil=True, inline="always")
def _int(b, p, n):
    v = np.uint64(0)
    for i in range(n):
        v |= np.uint64(b[p + i]) << np.uint64(8 * i)
    return v


@numba.njit(cache=True, nogil=True)
def _slot(keys, k):
    h = (k ^ (k >> np.uint64(29))) * np.uint64(0x9E3779B97F4A7C15)
    i = np.int64(h >> np.uint64(48))
    while keys[i] != 0 and keys[i] != k:
        i = (i + 1) & (SLOTS - 1)
    keys[i] = k
    return i


@numba.njit(cache=True, nogil=True)
def scan(b, end, keys, want, stat, last, Q, T, count, lo, hi):
    """Read whole packets from b[:end]. Returns the bytes used and how many quotes and trades were written.

    count: messages, sequence gaps, next sequence number, session, trade breaks."""
    pos = nq = nt = 0
    while pos + 32 <= end:
        kind, size = _int(b, pos, 4), np.int64(_int(b, pos + 4, 4))
        if size < 12 or pos + size > end or nq + 2000 > len(Q) or nt + 2000 > len(T):
            break
        if kind == 6 and b[pos + 40] == 8 and b[pos + 41] == 0:
            u = pos + 42 + (b[pos + 42] & 15) * 4 + 8                 # past Ethernet, IP and UDP
            n, seq, session = np.int64(_int(b, u + 14, 2)), np.int64(_int(b, u + 24, 8)), np.int64(_int(b, u + 8, 4))
            if n:
                if session == count[3] and seq != count[2]:
                    count[1] += 1
                count[3], count[2] = session, seq + n
            m = u + 40
            for _ in range(n):
                k = np.int64(_int(b, m, 2))
                m += 2
                c = b[m]
                count[0] += 1
                if c == 0x51 or c == 0x54:
                    t, i = np.int64(_int(b, m + 2, 8)), _slot(keys, _int(b, m + 10, 8))
                    s, day = stat[i], lo <= t < hi
                    if c == 0x51:
                        bq, bid = np.int64(_int(b, m + 18, 4)), np.int64(_int(b, m + 22, 8))
                        ask, aq = np.int64(_int(b, m + 30, 8)), np.int64(_int(b, m + 38, 4))
                        if day:
                            s[7] += 1
                            if last[i, 0] > 0 and last[i, 1] > last[i, 0]:
                                a = max(last[i, 2], lo)
                                s[8] += (last[i, 1] - last[i, 0]) * 1e-4 * (t - a) * 1e-9
                                s[9] += (t - a) * 1e-9
                        last[i, 0], last[i, 1], last[i, 2] = (bid if bq else 0), (ask if aq else 0), t
                        if want[i] >= 0:
                            r = Q[nq]
                            r.t, r.s, r.bid, r.ask, r.bq, r.aq = t, want[i], bid, ask, bq, aq
                            nq += 1
                    else:
                        q, px = np.int64(_int(b, m + 18, 4)), np.int64(_int(b, m + 22, 8))
                        if day:
                            if s[5] == 0:
                                s[0], s[1], s[2], s[10] = px, px, px, t
                            s[1], s[2], s[3], s[11] = max(s[1], px), min(s[2], px), px, t
                            s[4] += q
                            s[5] += 1
                            s[6] += px * 1e-4 * q
                        if want[i] >= 0:
                            r = T[nt]
                            r.t, r.s, r.px, r.q, r.flags = t, want[i], px, q, b[m + 1]
                            nt += 1
                elif c == 0x42:
                    count[4] += 1
                m += k
        pos += size
    return pos, nq, nt


def available():
    """Day -> link, for the days IEX offers now."""
    page = requests.get(LIST, headers=AGENT, timeout=30).text
    return {m[1]: m[0] for m in re.finditer(r"https://marketdata\.iex\.io/equities/pcaps/\d{4}/\d\d/(\d{8})_IEXTP1_TOPS1\.6\.pcap\.gz", page)}


def _download(url):
    """The file's bytes in order, fetched a few parts at a time."""
    s = requests.Session()
    s.headers.update(AGENT)
    size = int(s.head(url, timeout=30).headers["Content-Length"])

    def part(a):
        z = min(a + PART, size) - 1
        for wait in (1, 3, 10, 30, 60, None):
            try:
                with s.get(url, headers={"Range": f"bytes={a}-{z}", "Accept-Encoding": "identity"}, timeout=60, stream=True) as r:
                    if r.status_code == 206 or r.status_code == 200 and a == 0:         # it answers a range from byte 0 with the whole file
                        b = r.raw.read(z - a + 1)
                        if len(b) == z - a + 1:
                            return b
            except (requests.RequestException, OSError):
                pass
            if wait is None:
                raise ConnectionError(f"IEX stopped answering at byte {a:,}")
            time.sleep(wait)
    with ThreadPoolExecutor(AHEAD) as ex:
        jobs, at = [], 0
        while at < size or jobs:
            while at < size and len(jobs) < AHEAD:
                jobs.append(ex.submit(part, at))
                at += PART
            yield jobs.pop(0).result()


def _read(path):
    with open(path, "rb") as f:
        while c := f.read(PART):
            yield c


def _unzip(chunks):
    d = zlib.decompressobj(31)
    for c in chunks:
        while c:
            yield d.decompress(c, 64 << 20)
            c = d.unconsumed_tail
            if d.eof:
                c, d = d.unused_data, zlib.decompressobj(31)


def collect(day, chunks, folder=OUT, say=print):
    """Filter one day's file into quotes, trades and a summary. Returns the summary's facts."""
    folder.mkdir(parents=True, exist_ok=True)
    d = f"{day[:4]}-{day[4:6]}-{day[6:]}"
    lo, hi = (pd.Timestamp(f"{d} {h}", tz="America/New_York").value for h in ("09:30", "16:00"))
    keys, want = np.zeros(SLOTS, "u8"), np.full(SLOTS, -1, "i2")
    for n, s in enumerate(SYMBOLS):
        want[_slot(keys, np.uint64(key(s)))] = n
    stat, last, count = np.zeros((SLOTS, len(STATS))), np.zeros((SLOTS, 3), "i8"), np.zeros(5, "i8")
    Q, T = np.zeros(1 << 21, QUOTE), np.zeros(1 << 18, TRADE)
    buf, held, t0, seen, kept = np.zeros(160 << 20, "u1"), 0, time.time(), 0, [0, 0]
    names = pa.array(SYMBOLS)
    sink = {}

    def put(kind, a):
        if not len(a):
            return
        cols = {c: pa.array(a[c]) for c in a.dtype.names if c != "s"}
        cols["s"] = pa.DictionaryArray.from_arrays(pa.array(a["s"].astype("i1")), names)
        tab = pa.table(cols)
        if kind not in sink:
            sink[kind] = pq.ParquetWriter(folder / f"{day}_{kind}.part", tab.schema, compression="zstd", use_dictionary=["s"], column_encoding={"t": "DELTA_BINARY_PACKED"})
        sink[kind].write_table(tab)
    for raw in _unzip(chunks):
        buf[held:held + len(raw)] = np.frombuffer(raw, "u1")
        held += len(raw)
        seen += len(raw)
        while True:
            used, nq, nt = scan(buf, held, keys, want, stat, last, Q, T, count, lo, hi)
            put("quotes", Q[:nq])
            put("trades", T[:nt])
            kept[0], kept[1] = kept[0] + nq, kept[1] + nt
            buf[:held - used] = buf[used:held].copy()
            held -= used
            if nq + 2000 <= len(Q) and nt + 2000 <= len(T) or not used:
                break
    for w in sink.values():
        w.close()
    i = np.flatnonzero(stat[:, 5])
    a = pd.DataFrame(stat[i], columns=STATS)
    a.insert(0, "symbol", [int(k).to_bytes(8, "little").decode().strip() for k in keys[i]])
    for c in ("open", "high", "low", "last"):
        a[c] = (a[c] / 1e4).round(4)
    a["spread"] = (a.pop("spread_seconds") / a.seconds.where(a.seconds > 0)).round(5)
    a = a.astype(dict(volume="i8", trades="i8", quotes="i8", t_first="i8", t_last="i8")).sort_values("notional", ascending=False)
    a.to_parquet(folder / f"{day}_all.parquet", index=False, compression="zstd")
    for kind in sink:
        (folder / f"{day}_{kind}.part").replace(folder / f"{day}_{kind}.parquet")
    facts = dict(day=d, bytes=seen, messages=int(count[0]), gaps=int(count[1]), breaks=int(count[4]), left_over=held, quotes=kept[0], trades=kept[1], symbols=len(a), seconds=round(time.time() - t0))
    (folder / f"{day}.json").write_text(json.dumps(facts))
    say(json.dumps(facts), flush=True)
    return facts


def fetch(days=None, say=print, before=lambda day: None):
    """Collect the days asked for, or every day on offer, that are not here yet."""
    links = available()
    for x in days or sorted(links):
        if not (OUT / f"{x}.json").exists():
            before(x)
            collect(x, _download(links[x]), say=say)


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--day", help="YYYYMMDD; default is every day not here yet")
    p.add_argument("--file", help="read a file already downloaded")
    a = p.parse_args()
    if a.file:
        collect(a.day, _read(a.file))
    else:
        fetch([a.day] if a.day else None)
