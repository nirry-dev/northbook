"""The IBKR adapter over a real socket, against a gateway that enforces IBKR's own limits."""
import asyncio
import datetime as dt
import pytest
from ib_async import Stock
from northbook.ibkr.client import Desk
from northbook.ibkr.fakegateway import FakeGateway
from northbook.ibkr.pacing import Pacer, backfill_hours
from northbook.ibkr.rules import Fees, Guard, OrderRefused, convert_currency
from northbook.ibkr import client, rules


@pytest.fixture(autouse=True)
def any_port_is_paper(monkeypatch):
    ports = type("Any", (), {"__contains__": lambda s, p: p not in (4001, 7496), "__iter__": lambda s: iter((4002, 7497))})()
    monkeypatch.setattr(rules, "PAPER_PORTS", ports)
    monkeypatch.setattr(client, "PAPER_PORTS", ports)


def run(f, scale=.001, **kw):
    async def go():
        async with FakeGateway(scale=scale, **kw) as g:
            async with Desk(port=g.port, orders=True, pacer=Pacer(scale=scale * 1.2)) as d:
                return await f(g, d)
    return asyncio.run(asyncio.wait_for(go(), 40))


def test_daily_history_over_the_wire():
    async def f(g, d):
        x = await d.daily("SPY", 3)
        assert len(x) == 756 and x.index.is_monotonic_increasing and (x.high >= x.low).all()
    run(f)


def test_tick_paging_loses_and_repeats_nothing():
    async def f(g, d):
        s = dt.datetime(2026, 12, 18, 15, 0, tzinfo=dt.timezone.utc)
        for what in ("TRADES", "BID_ASK"):
            x = await d.ticks("SPY", s, s + dt.timedelta(minutes=40), what)
            assert len(x) == 3 * 2400 and x.time.is_monotonic_increasing and x.time.nunique() == 2400
        assert not g.violations
    run(f)


def test_pacer_keeps_a_long_download_inside_the_limits():
    async def f(g, d):
        s = dt.datetime(2026, 12, 18, 15, 0, tzinfo=dt.timezone.utc)
        for k in range(75):
            await d.ticks("SPY", s + dt.timedelta(seconds=k), s + dt.timedelta(seconds=k + 5))
        assert not g.violations and d.pacer.waited > 0
        d.pacer.wait = lambda *a: asyncio.sleep(0)          # without it the gateway objects
        for k in range(80):
            d.ib.reqHistoricalTicksAsync(await d.contract("SPY"), s + dt.timedelta(seconds=900 + k), "", 5, "TRADES", True)
        await asyncio.sleep(.2)
        assert g.violations
    run(f, scale=.005)


def test_live_ticks_arrive_in_order_and_signed_correctly():
    async def f(g, d):
        q, t = [], []
        await d.stream("SPY", lambda *a: q.append(a), lambda *a: t.append(a))
        for _ in range(200):                 # wait for the data, not for a guessed time
            await asyncio.sleep(.1)
            if len(q) > 300 and len(t) > 20:
                break
        assert len(q) > 300 and len(t) > 20 and not g.violations
        assert all(x[3] > x[1] for x in q) and [x[0] for x in q] == sorted(x[0] for x in q)
    run(f, speed=60)


def test_us_paper_order_is_sent():
    async def f(g, d):
        t = await d.paper_limit(await d.contract("SHOP"), "BUY", 10, 150.0)
        await asyncio.sleep(.1)
        assert len(g.orders) == 1 and g.orders[0].order.action == "BUY" and t.orderStatus.status == "Submitted"
    run(f)


@pytest.mark.parametrize("sym,cur", [("XIU", "CAD"), ("SHOP", "CAD"), ("DLR.U", "USD")])
def test_canadian_listings_never_reach_the_wire(sym, cur):
    """DLR.U is the trap: it trades in US dollars, on the TSX."""
    async def f(g, d):
        c = await d.contract(sym, currency=cur)
        with pytest.raises(OrderRefused, match="listed in Canada"):
            await d.paper_limit(c, "BUY", 10, 20.0)
        await asyncio.sleep(.05)
        assert g.orders == [] and 3 not in g.requests
    run(f)


def test_live_account_and_live_port_refused():
    async def f(g, d):
        with pytest.raises(OrderRefused, match="paper account"):
            await d.paper_limit(await d.contract("SPY"), "BUY", 1, 600.0)
        assert g.orders == []
    run(f, account="U7654321")
    with pytest.raises(OrderRefused):
        asyncio.run(Desk(port=4001, orders=True).__aenter__())


def test_read_only_by_default():
    async def f(g, d):
        async with Desk(port=g.port, client_id=2) as r:
            with pytest.raises(OrderRefused, match="read-only"):
                await r.paper_limit(await r.contract("SPY"), "BUY", 1, 600.0)
        assert g.orders == []
    run(f)


@pytest.mark.parametrize("change,why", [
    (dict(conId=0), "confirmed"), (dict(primaryExchange=""), "allow-list"), (dict(primaryExchange="LSE"), "allow-list"),
    (dict(secType="OPT"), "only US-dollar"), (dict(currency="EUR"), "only US-dollar"), (dict(exchange="TSE"), "Canada"),
    (dict(exchange="IBIS"), "routing")])
def test_guard_refuses_anything_unproven(change, why):
    c = Stock("SPY", "SMART", "USD", conId=1, primaryExchange="ARCA")
    g = Guard(4002, "DU1")
    g.check(c, "BUY", 10, 600.0)
    for k, v in change.items():
        setattr(c, k, v)
    with pytest.raises(OrderRefused, match=why):
        g.check(c, "BUY", 10, 600.0)


def test_guard_sizes_and_registered_accounts():
    c = Stock("SPY", "SMART", "USD", conId=1, primaryExchange="ARCA")
    for a, why in ((("BUY", 100, 600.0), "cap"), (("BUY", 1.5, 600.0), "whole"), (("BUY", 1, float("nan")), "limit"), (("BUY", 0, 6.), "whole")):
        with pytest.raises(OrderRefused, match=why):
            Guard(4002, "DU1").check(c, *a)
    Guard(4002, "DU1", "tfsa").check(c, "SELL", 5, 600.0, position=5)
    with pytest.raises(OrderRefused, match="short"):
        Guard(4002, "DU1", "tfsa").check(c, "SELL", 6, 600.0, position=5)


def test_fees_match_the_published_examples():
    f = Fees("fixed")                                             # IBKR's own worked examples, fees aside
    base = lambda n, p: float(f.order(n, p, False)) - 0.000003 * n
    assert base(100, 25) == pytest.approx(1.00) and base(1000, 25) == pytest.approx(5.00) and base(1000, .25) == pytest.approx(2.50)
    t = Fees("tiered", remove=0)
    assert float(t.order(100, 100, False)) == pytest.approx(.35 * 1.000735 + .0203, abs=1e-6)
    sell = float(t.order(100, 100, True)) - float(t.order(100, 100, False))
    assert sell == pytest.approx(.0000206 * 10_000 + .000195 * 100)
    assert convert_currency(10_000) == 2.0 and convert_currency(1e6) == 20.0 and convert_currency(10_000, "auto") == pytest.approx(3.0)


def test_backfilling_quotes_is_slow():
    assert backfill_hours(1_000_000, "BID_ASK") == pytest.approx(5.56, abs=.01)
