"""The IBKR adapter over a real socket, against a gateway that enforces IBKR's own limits."""
import asyncio
import dataclasses
import datetime as dt
import pytest
from ib_async import LimitOrder, Stock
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
        t = await d.paper_limit(await d.contract("SHOP"), "BUY", 10, 20.0)
        await until(lambda: t.orderStatus.status == "Submitted")
        assert len(g.orders) == 1 and g.orders[0].order.action == "BUY"
    run(f)


async def until(f, secs=5):
    for _ in range(secs * 50):
        if f():
            return
        await asyncio.sleep(.02)
    raise AssertionError("it never happened")


def test_stand_in_fills_what_the_quote_offers():
    """700 shares against 300 on offer: three parts, one minimum commission, and a position to match."""
    async def f(g, d):
        d.guard = dataclasses.replace(d.guard, max_notional=1e6)
        c = await d.contract("SHOP")
        ask = g.quote(c.conId)[2]
        t = await d.paper_limit(c, "BUY", 700, round(ask + .5, 2))
        await until(lambda: t.orderStatus.status == "Filled" and all(x.commissionReport.execId for x in t.fills))
        assert [x.execution.shares for x in t.fills] == [300, 300, 100] and all(float(x.execution.price) == pytest.approx(ask) for x in t.fills)
        assert float(sum(x.commissionReport.commission for x in t.fills)) == pytest.approx(float(Fees().order(700, ask, False)))
        await until(lambda: [(p.contract.symbol, p.position) for p in d.ib.positions()] == [("SHOP", 700)])
        s = await d.paper_limit(c, "SELL", 100, round(ask - .5, 2))
        await until(lambda: s.orderStatus.status == "Filled" and d.ib.positions()[0].position == 600)
    run(f)


def test_stand_in_cancels_holds_and_rejects_like_ibkr():
    async def f(g, d):
        c, codes = await d.contract("SPY"), lambda: [e[0] for e in d.errors]
        t = await d.paper_limit(c, "BUY", 10, 500.0)
        await until(lambda: t.orderStatus.status == "Submitted")
        d.ib.cancelOrder(t.order)
        await until(lambda: t.orderStatus.status == "Cancelled" and 202 in codes())
        d.ib.client.cancelOrder(t.order.orderId, t.order.orderId and "")
        await until(lambda: 10148 in codes())
        d.ib.client.cancelOrder(999, "")
        await until(lambda: 10147 in codes())
        big = d.ib.placeOrder(c, LimitOrder("BUY", 10_000, 700.0))
        await until(lambda: 201 in codes() and big.orderStatus.status == "Inactive")
        d.ib.placeOrder(c, LimitOrder("BUY", 1, 600.001))
        await until(lambda: 110 in codes())
        h = d.ib.placeOrder(c, LimitOrder("BUY", 1, 700.0, transmit=False))
        await asyncio.sleep(.3)
        assert h.orderStatus.status == "PendingSubmit" and not h.fills      # TWS says nothing about a held order
        g.release(d.client_id, h.order.orderId)
        await until(lambda: h.orderStatus.status == "Filled")
    run(f)


def test_stand_in_does_what_a_test_asks():
    async def f(g, d):
        spy, held = await d.contract("SPY"), lambda: {(p.account, p.contract.symbol, p.contract.currency): p.position for p in d.ib.positions()}
        g.steer("fills off")
        t = await d.paper_limit(spy, "BUY", 5, 700.0)
        await until(lambda: t.orderStatus.status == "Submitted")
        await asyncio.sleep(.2)
        assert not t.fills
        g.steer("drop SPY")
        await until(lambda: t.orderStatus.status == "Cancelled")
        g.steer("hold SHOP CAD 100 90")
        g.steer("hold SPY USD 7 600 DU2")
        await until(lambda: held() == {(g.account, "SHOP", "CAD"): 100, ("DU2", "SPY", "USD"): 7})
        h = d.ib.placeOrder(spy, LimitOrder("BUY", 1, 700.0, transmit=False))
        await asyncio.sleep(.1)
        g.steer("fills on")
        g.steer("transmit")
        await until(lambda: h.orderStatus.status == "Filled")
        g.steer("mute XLF")
        with pytest.raises(asyncio.TimeoutError):
            await asyncio.wait_for(d.contract("XLF"), .5)
    run(f)


def test_stand_in_waits_for_the_open():
    async def f(g, d):
        c = await d.contract("XLE")
        t = await d.paper_limit(c, "BUY", 10, 500.0)
        await until(lambda: 399 in [e[0] for e in d.errors])
        await asyncio.sleep(.2)
        assert t.orderStatus.status == "PreSubmitted" and not t.fills
        g.session = "open"
        t.order.transmit = True
        g.release(d.client_id, t.order.orderId)
        await until(lambda: t.orderStatus.status == "Filled")
    run(f, session="before")


def test_orders_outlive_the_connection():
    async def f(g, d):
        a = await d.paper_limit(await d.contract("SPY"), "BUY", 10, 500.0)
        b = await d.paper_limit(await d.contract("XLE"), "BUY", 10, 500.0)
        await until(lambda: a.orderStatus.status == "Submitted" and b.orderStatus.status == "Filled")
        d.ib.disconnect()
        await until(lambda: not g.clients)
        async with Desk(port=g.port, orders=True, client_id=d.client_id) as e:
            await e.ib.reqOpenOrdersAsync()
            assert [t.contract.symbol for t in e.ib.openTrades()] == ["SPY"]
            assert [x.contract.symbol for x in await e.ib.reqExecutionsAsync()] == ["XLE"]
            assert [p.contract.symbol for p in e.ib.positions()] == ["XLE"]
            assert e.ib.client.getReqId() > b.order.orderId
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
    Guard(4002, "DU1").check(c, "SELL", 100, 600.0, position=100)          # getting out is never too large
    Guard(4002, "DU1").check(c, "BUY", 100, 600.0, position=-100)
    with pytest.raises(OrderRefused, match="cap"):
        Guard(4002, "DU1").check(c, "SELL", 101, 600.0, position=100)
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
