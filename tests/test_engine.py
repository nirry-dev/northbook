"""The online engine agrees with the batch research code it stands in for."""
import math
import numpy as np
from northbook.lab import book
from northbook.market import sim
from northbook.models import ofi
from northbook.terminal.engine import Engine, Shadow, play


def test_shadow_market_maker_equals_the_research_kernel():
    x = sim.session(4000, 41)
    grid = np.arange(1.0, 4000.0)
    z = np.zeros(grid.size)
    var = np.full(grid.size, .7)
    pnl, pos, mk = book._maker(x.t, x.kind, x.pb, x.qb, x.pa, x.qa, x.size, grid, z, var, z, .01, 1.5, 0, 0, .15, 3., 15., book.FEE_ADD, book.FEE_TAKE, book.FEE_SELL, 60.)
    sh, s = Shadow(3), 0
    old = (x.pb[0], x.qb[0], x.pa[0], x.qa[0])
    base = math.log1p(.01 / 1.5) / .01 + .5 * .01 * .7 * 60
    for i in range(1, x.t.size):
        while s < grid.size and grid[s] <= x.t[i]:
            m = .5 * (old[0] + old[2])
            if s >= grid.size - 60:
                sh.ask_for(grid[s], None, None)
                if s == grid.size - 30:
                    sh.flatten(old)
            else:
                r = m - sh.q / 3 * .01 * .7 * 60 * 10
                sh.ask_for(grid[s], None if sh.q >= 15 else min(math.floor(r - base + .5), old[2] - 1), None if sh.q <= -15 else max(math.ceil(r + base - .5), old[0] + 1))
            s += 1
        new = (x.pb[i], x.qb[i], x.pa[i], x.qa[i])
        if x.kind[i] <= 1:
            sh.trade(x.t[i], old, 1 - x.kind[i], x.size[i])
        sh.quote(x.t[i], old, new)
        old = new
    assert len(mk) > 200 and len(sh.fills) == len(mk)
    assert np.allclose([f[:4] for f in sh.fills], mk) and abs(sh.cash - sh.fees - pnl[-1]) < 1e-6


def test_engine_reads_the_feed_correctly():
    x = sim.session(2400, 42)
    e = Engine()
    for _ in play(x, e):
        pass
    k = x.kind <= 1
    assert e.n["signed"] == e.n["trades"] == k.sum()                           # quote rule signs every simulated trade
    want = []                                                                   # same-side prints within 1 ms are one order
    for t, m in zip(x.t[k], x.kind[k]):
        if not (want and want[-1][1] == m and t - want[-1][0] < 1e-3):
            want.append((t, m))
    assert [m for _, m in e.trades] == [m for _, m in want] and len(want) > .99 * k.sum()
    total = ofi.events(x.pb, x.qb, x.pa, x.qa)[x.t < e.now].sum()
    assert abs(sum(e.S["ofi"]) - total) < 1e-6
    assert e.level and e.hawkes and .3 < e.hawkes.branching < .85


def test_engine_produces_complete_frames():
    x = sim.session(6000, 43)
    e = Engine()
    for _ in play(x, e):
        pass
    assert e.ready()
    f = e.frame(heavy=True)
    assert abs(sum(f["P"]) - 1) < .01 and f["H"]["mc"]["es"] > f["H"]["mc"]["var"] > 0 and f["nf"] > 20 and f["ed"][5] > 20
    import json
    assert "NaN" not in json.dumps(f) and "Infinity" not in json.dumps(f)


def test_prints_that_arrive_together_count_as_one_order():
    e = Engine()
    e.quote(0.5, 100.00, 500, 100.01, 500)
    for _ in range(4):
        e.trade(1.0, 100.01, 100)
    e.trade(1.0, 100.00, 100)
    e.trade(1.2, 100.01, 100)
    assert [side for _, side in e.trades] == [0, 1, 0]
    assert e.sec["buy"] == 5                       # volume still counts every print


def test_a_trade_far_from_the_quote_is_left_out():
    """Block trades agreed elsewhere are reported at prices the market never saw. They must change nothing."""
    x = sim.session(4000, 44)
    clean, e = Engine(), Engine()
    for _ in play(x, clean):
        pass
    old, n = None, 0
    for i in range(x.t.size):
        b = (x.pb[i] * .01, x.qb[i] * 100, x.pa[i] * .01, x.qa[i] * 100)
        if old and x.t[i] > 60 + 7 * n:
            far = old[0] * (.0011, .005, .02, .11)[n % 4]
            e.trade(x.t[i], old[0] - far if n % 3 == 0 else old[2] + far, 500_000)
            n += 1
        if old and x.kind[i] <= 1:
            e.trade(x.t[i], old[2] if x.kind[i] == 0 else old[0], x.size[i] * 100)
        e.quote(x.t[i], *b)
        old = b
    assert n > 500 and len(e.S["alpha"]) > 3000
    for k in ("alpha", "level", "ofi"):
        assert np.array_equal(np.array(e.S[k]), np.array(clean.S[k]), equal_nan=True), k


def test_only_its_own_page_may_listen_in():
    """A page of another site that is open in the same browser gets no prices."""
    import argparse
    import asyncio
    import aiohttp
    from aiohttp.test_utils import TestServer
    from northbook.terminal import server

    async def go():
        async def quiet(self):
            await asyncio.sleep(60)
        server.Hub.simulated, kept = quiet, server.Hub.simulated
        try:
            async with TestServer(server.app(argparse.Namespace(feed="sim", symbol="SIM", speed=1.0))) as s, aiohttp.ClientSession() as c:
                url, own = f"http://127.0.0.1:{s.port}/ws", f"http://127.0.0.1:{s.port}"
                async with c.ws_connect(url, origin=own) as w:
                    assert not w.closed
                for more in (dict(origin="http://example.com"), dict(origin="null"), dict(headers={"Host": f"example.com:{s.port}"}, origin=f"http://example.com:{s.port}")):
                    try:
                        async with c.ws_connect(url, **more):
                            raise AssertionError(more)
                    except aiohttp.WSServerHandshakeError as e:
                        assert e.status == 403
        finally:
            server.Hub.simulated = kept
    asyncio.run(go())
