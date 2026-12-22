"""The Nasdaq reader against a plain Python book, on made-up messages."""
import struct
import numpy as np
import pandas as pd
import pytest
from northbook.collect import nasdaq

DAY = "20251208"
OPEN = 34200 * 10**9


def u48(v):
    return struct.pack(">Q", v)[2:]


def crowd(n):
    """Order numbers that all want the same few places in the hash table, at both of its ends."""
    out, at, size = [], 1, 10**7
    while sum(map(len, out)) < n:
        r = np.arange(at, at + size, dtype="u8")
        h = (r * np.uint64(0x9E3779B97F4A7C15)) >> np.uint64(64 - nasdaq.BITS)
        out.append(r[(h < 40) | (h >= (1 << nasdaq.BITS) - 40)])
        at += size
    return np.concatenate(out).tolist()


class Feed:
    """Writes messages the way Nasdaq does and keeps its own books, in dictionaries."""

    def __init__(self, symbols, seed, refs):
        self.g, self.b, self.t = np.random.default_rng(seed), bytearray(), OPEN - 10**9
        self.where = {s: i + 7 for i, s in enumerate(symbols)}
        self.orders, self.refs, self.top, self.quotes, self.trades = {}, iter(refs), {}, [], []
        for s, at in self.where.items():
            self.put(b"R", at, s.ljust(8).encode() + b" " * 20)

    def put(self, kind, at, body):
        m = kind + struct.pack(">HH", at, 0) + u48(self.t) + body
        self.b += struct.pack(">H", len(m)) + m

    def note(self, s):
        """Record the best prices if they changed."""
        level = {}
        for x in self.orders.values():
            if x[0] == s:
                level[x[1], x[2]] = level.get((x[1], x[2]), 0) + x[3]
        bid, ask = max((p for d, p in level if d == "B"), default=0), min((p for d, p in level if d == "S"), default=0)
        now = (bid, ask, level.get(("B", bid), 0), level.get(("S", ask), 0))
        if now != self.top.get(s, (0, 0, 0, 0)) and self.t >= OPEN:
            self.quotes.append((self.t, s, *now))
        self.top[s] = now

    def step(self):
        g = self.g
        self.t += int(g.integers(0, 3)) * int(g.integers(1, 10**6))
        s = list(self.where)[g.integers(len(self.where))]
        at, mine = self.where[s], [r for r, x in self.orders.items() if x[0] == s]
        what = g.choice(list("AFECXDUPQ"), p=[.2, .1, .15, .05, .1, .15, .15, .05, .05])
        q = int(g.integers(1, 500))
        if what in "AF" or not mine and what in "ECXDU":
            what = "A" if what not in "AF" else what
            side = "BS"[g.integers(2)]
            px = int(10000 + (-1 if side == "B" else 1) * g.integers(1, 12)) * 100
            ref = next(self.refs)
            self.orders[ref] = [s, side, px, q]
            self.put(what.encode(), at, struct.pack(">Q", ref) + side.encode() + struct.pack(">I", q) + s.ljust(8).encode() + struct.pack(">I", px) + b"MPID" * (what == "F"))
        elif what in "PQ":
            px = 1000050 if what == "P" else 1000000
            self.put(what.encode(), at, struct.pack(">Q", 0) + b"B" + struct.pack(">I", q) + s.ljust(8).encode() + struct.pack(">IQ", px, 1) if what == "P"
                     else struct.pack(">Q", q) + s.ljust(8).encode() + struct.pack(">IQ", px, 1) + b"O")
            if self.t >= OPEN:
                self.trades.append((self.t, s, px, q, 0 if what == "P" else 8))
            return
        else:
            ref = mine[g.integers(len(mine))]
            x = self.orders[ref]
            if what == "D":
                self.put(b"D", at, struct.pack(">Q", ref))
                del self.orders[ref]
            elif what == "U":
                new = next(self.refs)
                px = x[2] + int(g.integers(-2, 3)) * 100
                px = min(px, 999900) if x[1] == "B" else max(px, 1000100)
                self.put(b"U", at, struct.pack(">QQII", ref, new, q, px))
                del self.orders[ref]
                self.orders[new] = [s, x[1], px, q]
            else:
                q = min(q, x[3])
                show, px = g.random() < .5, x[2] if what == "E" else x[2] + 50
                self.put(what.encode(), at, struct.pack(">QI", ref, q) + (b"" if what == "X" else struct.pack(">Q", 1)) + (b"YN"[0 if show else 1:][:1] + struct.pack(">I", px) if what == "C" else b""))
                if self.t >= OPEN and (what == "E" or what == "C" and show):
                    self.trades.append((self.t, s, px, q, 0))
                x[3] -= q
                if not x[3]:
                    del self.orders[ref]
        self.note(s)


@pytest.mark.parametrize("seed, crowded", [(0, False), (1, False), (2, True), (3, True)])
def test_book_matches_a_plain_one(tmp_path, seed, crowded):
    f = Feed(["AAA", "BB", "SKIP"], seed, crowd(6000) if crowded else range(1, 10**5))
    for _ in range(6000):
        f.step()
    import gzip
    z = gzip.compress(bytes(f.b))
    facts = nasdaq.collect(DAY, [z[i:i + 997] for i in range(0, len(z), 997)], tmp_path, ["BB", "AAA"], say=lambda *a, **k: None)
    start = pd.Timestamp("2025-12-08", tz="America/New_York").value
    for kind, want in (("quotes", f.quotes), ("trades", f.trades)):
        d = pd.read_parquet(tmp_path / f"{DAY}_{kind}.parquet")
        cols = ["bid", "ask", "bq", "aq"] if kind == "quotes" else ["px", "q", "flags"]
        got = list(zip(d.t - start, d.s.astype(str), *(d[c] for c in cols)))
        want = [w for w in want if w[1] != "SKIP"]
        assert len(want) > 500 and got == want
    assert facts["unknown_orders"] == facts["left_over"] == facts["crossed"] == 0
    assert facts["live_orders"] == sum(x[0] != "SKIP" for x in f.orders.values())
