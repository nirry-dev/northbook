"""Real SPY option quotes: the best bid and ask of all US options exchanges, for one sample day.

  python -m northbook.collect.options

Nasdaq keeps samples of its Smart Options feed on the server that also holds its stock samples. Six files hold SPY's
options on 5 February 2024: every call, and the puts of 14 of the 37 expiries. They are read while they download, and
what is kept is the quote of each contract at the start of every minute from 9:30 to 16:00. I found no conditions for
these files, so nothing from them is published here, only statistics.

I found no public description of the format either. The layouts below were worked out from the bytes. northbook/real/options.py
checks the result: calls and puts must agree on one price for SPY, and that price must be the day's.
"""
import json
import pathlib
import re
import time
import numba
import numpy as np
import pandas as pd
from .iex import _download, _unzip

LIST = "https://emi.nasdaq.com/Options/Nasdaq%20Smart%20Options/Nasdaq%20Smart%20Options%20Samples/02052024.smart_options.ch"
FILES = (73, 74, 75, 76, 77, 78)            # calls in the first four, puts in the last two
OUT = pathlib.Path(__file__).resolve().parents[2] / "data" / "options"
DAY = "20240205"
MARKS = 391                                 # 9:30, 9:31 ... 16:00
OPEN = 34200
NAME = re.compile(rb"([A-Z]{1,6})(\d{6})([CP])(\d{8})")


@numba.njit(cache=True, nogil=True, inline="always")
def _be(b, p, n):
    v = np.int64(0)
    for i in range(n):
        v = (v << 8) | np.int64(b[p + i])
    return v


@numba.njit(cache=True, nogil=True)
def scan(b, end, now, book, marks, seen, clock):
    """Read whole messages from b[:end], stopping at a contract's description. Returns the bytes used and where that is, or -1.

    `now`: bid, ask in 1/10000 dollars and their sizes by contract number. `book`: those at each mark."""
    pos = 0
    while pos + 2 <= end:
        n = _be(b, pos, 2)
        m = pos + 2
        if m + n > end:
            break
        c = b[m]
        if c == 0x33:                                                   # a contract, a stock or something else with a number
            return m + n, m, n
        if c == 0x22:                                                   # the time, in seconds
            s = _be(b, m + 3, 4)
            for k in range(max(0, (clock[0] - OPEN) // 60 + 1), min(MARKS, (s - OPEN) // 60 + 1)):
                book[k] = now
                marks[k] = 1
            clock[0] = max(clock[0], s)
        elif c == 0x60 or c == 0x61 or c == 0x63 or c == 0x64:          # a quote: both sides or one, prices in cents or in 1/10000 dollars
            i = _be(b, m + 12, 4)
            if i < len(now):
                seen[0] += 1
                x = now[i]
                if c == 0x60:
                    x[0], x[2], x[1], x[3] = 100 * _be(b, m + 18, 2), _be(b, m + 20, 2), 100 * _be(b, m + 24, 2), _be(b, m + 26, 2)
                elif c == 0x61:
                    x[0], x[2], x[1], x[3] = _be(b, m + 18, 4), _be(b, m + 22, 2), _be(b, m + 26, 4), _be(b, m + 30, 2)
                else:
                    wide = c == 0x64
                    px, q = (_be(b, m + 18, 4), _be(b, m + 22, 2)) if wide else (100 * _be(b, m + 18, 2), _be(b, m + 20, 2))
                    side = b[m + (24 if wide else 22)]
                    if side == 66:
                        x[0], x[2] = px, q
                    elif side == 83:
                        x[1], x[3] = px, q
                    else:
                        seen[1] += 1
        pos = m + n
    return pos, -1, 0


def read(chunks, slots=1 << 15):
    """{contract number: (root, expiry, C or P, strike)} and the quotes at each minute, for one file."""
    now, marks, seen, clock = np.zeros((slots, 4), "i4"), np.zeros(MARKS, "u1"), np.zeros(2, "i8"), np.zeros(1, "i8")
    book = np.zeros((MARKS, slots, 4), "i4")
    names, buf, held = {}, np.zeros(80 << 20, "u1"), 0
    for raw in _unzip(chunks):
        buf[held:held + len(raw)] = np.frombuffer(raw, "u1")
        held += len(raw)
        at = 0
        while True:
            used, m, n = scan(buf[at:], held - at, now, book, marks, seen, clock)
            if m >= 0:
                d = buf[at + m:at + m + n].tobytes()
                x = NAME.search(d, 14)
                if x:
                    names[int.from_bytes(d[1:5], "big")] = (x[1].decode(), "20" + x[2].decode(), x[3].decode(), int(x[4]) / 1000)
            at += used
            if m < 0:
                break
        buf[:held - at] = buf[at:held].copy()
        held -= at
    return names, book, marks, dict(quotes=int(seen[0]), odd_sides=int(seen[1]), left_over=held)


def table(names, book, marks):
    """One row for each contract and minute with a two-sided quote."""
    ids = np.array(sorted(names))
    k, j = np.nonzero((book[:, ids, 0] > 0) & (book[:, ids, 1] > 0) & (marks[:, None] > 0))
    x, who = book[k, ids[j]], [names[i] for i in ids]
    col = lambda f, t: np.array([w[f] for w in who], t)[j]
    return pd.DataFrame(dict(minute=k.astype("i2"), root=pd.Categorical(col(0, object)), expiry=pd.Categorical(col(1, object)), call=col(2, object) == "C", strike=col(3, "f4"),
                             bid=x[:, 0] / 1e4, ask=x[:, 1] / 1e4, bid_size=x[:, 2], ask_size=x[:, 3]))


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    for c in FILES:
        path, t0 = OUT / f"{DAY}_{c}.parquet", time.time()
        if path.exists():
            continue
        names, book, marks, facts = read(_download(f"{LIST}{c}.gz"))
        d = table(names, book, marks)
        d.to_parquet(path, index=False, compression="zstd")
        print(json.dumps(dict(file=c, contracts=len(names), marks=int(marks.sum()), rows=len(d), seconds=round(time.time() - t0), **facts)), flush=True)


def load():
    return pd.concat([pd.read_parquet(OUT / f"{DAY}_{c}.parquet").astype(dict(root=str, expiry=str)) for c in FILES], ignore_index=True)


if __name__ == "__main__":
    main()
