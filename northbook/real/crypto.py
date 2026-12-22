"""Kraken's live order books: the recorder's files, or the public feed itself, turned into one row a second.

The same code reads a recording and a live connection, so a rule sees exactly the same numbers in both.
"""
import json
import pathlib
import zlib
import numpy as np

ROOT = pathlib.Path(__file__).resolve().parents[2]
TAPES = ROOT / "data" / "kraken"
PAIRS = ("BTC/USD", "BTC/CAD", "ETH/USD", "ETH/CAD", "SOL/USD", "SOL/CAD", "XRP/USD", "XRP/CAD", "USDC/CAD")
COLS = ("t", "bid", "ask", "qb", "qa", "deep", "flow", "hi", "lo", "n")
STEP = 1_000_000_000


class Book:
    def __init__(self):
        self.b, self.a, self.flow, self.hi, self.lo, self.n, self.old = {}, {}, 0.0, np.nan, np.nan, 0, 0

    def update(self, d, fresh):
        if fresh:
            self.b, self.a = {}, {}
        for side, rows, best in ((self.b, d["bids"], -1), (self.a, d["asks"], 1)):
            for r in rows:
                if r["qty"]:
                    side[r["price"]] = r["qty"]
                else:
                    side.pop(r["price"], None)
            if len(side) > 10:                                   # Kraken expects the reader to drop levels past the tenth
                for p in sorted(side, key=lambda p: best * p)[10:]:
                    del side[p]

    def trade(self, r):
        v = r["price"] * r["qty"]
        self.flow += v if r["side"] == "buy" else -v
        self.hi = r["price"] if self.hi != self.hi else max(self.hi, r["price"])
        self.lo = r["price"] if self.lo != self.lo else min(self.lo, r["price"])
        self.n += 1

    def fill(self, buy, usd, rate):
        """Average price for `usd` worth taken from the book at once, or None if ten levels don't hold that much."""
        left = cost = usd * rate
        got = 0.0
        for p in sorted(self.a if buy else self.b, reverse=not buy):
            q = min(left / p, (self.a if buy else self.b)[p])
            got, left = got + q, left - q * p
            if left <= 1e-9 * cost:
                return cost / got
        return None

    def row(self, t):
        """The second that just ended, then a clean slate for its trades. None while the book is empty or crossed."""
        out = None
        if self.b and self.a:
            pb, pa = max(self.b), min(self.a)
            if pb < pa:
                sb, sa = sum(p * q for p, q in self.b.items()), sum(p * q for p, q in self.a.items())
                out = (t, pb, pa, self.b[pb], self.a[pa], (sb - sa) / (sb + sa), self.flow, self.hi, self.lo, self.n)
        self.flow, self.hi, self.lo, self.n = 0.0, np.nan, np.nan, 0
        return out


class Market:
    """Feed it (arrival time in ns, message). It calls `each(second, rows)` once for every second that ends."""

    def __init__(self, each):
        self.books, self.now, self.each, self.live = {p: Book() for p in PAIRS}, None, each, False

    def feed(self, t, m):
        s = t // STEP
        if self.now is None:
            self.now = s
        while self.now < s:
            if self.live and s - self.now < 30:
                self.each(self.now, {p: b.row(self.now) for p, b in self.books.items()})
                self.now += 1
            else:
                self.now = s
        c = m.get("channel")
        if c == "book":
            for d in m["data"]:
                if d["symbol"] in self.books:
                    self.books[d["symbol"]].update(d, m["type"] == "snapshot")
            self.live = True
        elif c == "trade" and m["type"] == "update":
            for d in m["data"]:
                if d["symbol"] in self.books:
                    self.books[d["symbol"]].trade(d)
        elif c == "gap" or (c == "status" and self.live):         # the connection dropped: forget the books until new ones arrive
            self.books = {p: Book() for p in PAIRS}
            self.live = False


def lines(f):
    """Messages in a recording, including one still being written."""
    d, buf = zlib.decompressobj(31), b""
    with open(f, "rb") as h:
        while c := h.read(1 << 20):
            while c:
                buf += d.decompress(c)
                c = b""
                if d.eof:
                    c, d = d.unused_data, zlib.decompressobj(31)
            *whole, buf = buf.split(b"\n")
            for l in whole:
                t, m = l.split(b" ", 1)
                yield int(t), json.loads(m)


def table(files, after=0):
    """{pair: array of rows} for whole recordings."""
    out = {p: [] for p in PAIRS}

    def each(_, rows):
        for p, r in rows.items():
            out[p].append(r if r else (np.nan,) * len(COLS))
        for p in PAIRS:
            if out[p][-1][0] != out[p][-1][0]:
                out[p][-1] = (_, *out[p][-1][1:])
    m = Market(each)
    for f in files:
        for t, x in lines(f):
            if t > after:
                m.feed(t, x)
    return {p: np.array(r, float) for p, r in out.items()}
