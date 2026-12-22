"""The option quote reader and the arithmetic of its check, on made-up messages."""
import struct
import zlib
import numpy as np
import pandas as pd
from northbook.collect import options as raw
from northbook.real import options as check


def gz(*messages):
    c = zlib.compressobj(wbits=31)
    return c.compress(b"".join(struct.pack(">H", len(m)) + m for m in messages)) + c.flush()


def named(i, name):
    return b"\x33" + struct.pack(">I", i) + b" " * 9 + b"\x02\x12" + name + b"\x03\x0f\x01SPY"


def clock(s):
    return b"\x22\x34\x49" + struct.pack(">I", s)


def head(kind, i):
    return bytes([kind]) + b"\x34\x49" + b"\0" * 9 + struct.pack(">I", i) + b"\0\x10"


def both(i, bid, bs, ask, as_):                    # cents
    return head(0x60, i) + struct.pack(">HHHHHH", bid, bs, 0, ask, as_, 0)


def wide(i, bid, bs, ask, as_):                    # 1/10000 dollars
    return head(0x61, i) + struct.pack(">IHHIHH", bid, bs, 0, ask, as_, 0)


def one(i, px, size, side):
    return head(0x63, i) + struct.pack(">HH", px, size) + side + b"\0\0"


def one_wide(i, px, size, side):
    return head(0x64, i) + struct.pack(">IH", px, size) + side + b"\0\0"


def test_reads_every_kind_of_quote():
    C, P = named(7, b"SPY240308C00493000"), named(9, b"SPY240308P00493000")
    names, book, marks, facts = raw.read([gz(
        clock(34000), C, P, both(7, 850, 10, 853, 20), wide(9, 61000, 5, 61200, 6),
        clock(34200), one(7, 851, 11, b"B"), one(7, 852, 21, b"S"), one_wide(9, 61100, 7, b"B"),
        clock(34259), clock(34320), both(9, 0, 0, 614, 1), clock(34380))])
    assert names == {7: ("SPY", "20240308", "C", 493.0), 9: ("SPY", "20240308", "P", 493.0)}
    assert facts == dict(quotes=6, odd_sides=0, left_over=0)
    assert marks[:5].tolist() == [1, 1, 1, 1, 0]
    assert book[0, 7].tolist() == [85000, 85300, 10, 20]        # as the open began, before that second's messages
    assert book[1, 7].tolist() == [85100, 85200, 11, 21]        # no message at 9:31, so still what stood before
    assert book[2, 9].tolist() == [61100, 61200, 7, 6]
    d = raw.table(names, book, marks)
    assert len(d) == 7 and not ((d.minute == 3) & ~d.call).any()  # the put had no bid at 9:33
    x = d[(d.minute == 1) & d.call].iloc[0]
    assert (x.bid, x.ask, x.strike, x.expiry) == (8.51, 8.52, 493.0, "20240308")


def test_split_downloads_change_nothing():
    z = gz(clock(34100), named(3, b"SPY240308C00500000"), *[both(3, 100 + k % 7, 1, 109, 2) for k in range(3000)], clock(34200))
    whole, parts = raw.read([z]), raw.read([z[i:i + 37] for i in range(0, len(z), 37)])
    assert whole[0] == parts[0] and whole[3] == parts[3]
    assert np.array_equal(whole[1], parts[1])


def test_parity_and_implied_volatility():
    s, k, t, r, v = 493.0, np.array([485.0, 490.0, 495.0, 500.0]), 0.09, check.BILLS, 0.13
    call, put = check.black(s, k, t, r, v, True)[0], check.black(s, k, t, r, v, False)[0]
    d = pd.concat([pd.DataFrame(dict(minute=0, expiry="x", call=c, strike=k, mid=m)) for c, m in ((True, call), (False, put))])
    assert np.allclose(check.pairs(d, "x", t).spot, s)
    assert np.allclose(check.implied(np.full(4, s), k, t, r, call, True), v)
    assert np.allclose(check.implied(np.full(4, s), k, t, r, put, False), v)


def test_fees():
    assert np.isclose(check.option_fee(1), 1.10) and np.isclose(check.option_fee(10), 7.5)
    n, px = 50, 500.0
    assert np.isclose(check.share_fees(n, px), 2 * (0.35 * 1.000735 + 0.0032 * n) + n * (px * 0.0000206 + 0.000195))
