"""The IBKR connection: history, live ticks and (paper only) limit orders.

TWS API through IB Gateway, via ib_async 3.x, because the Web API has no
tick-by-tick stream. IBKR requires Gateway/TWS 10.51 or later from December 2026.
"""
import asyncio
import datetime as dt
import math
import time
import numpy as np
import pandas as pd
from ib_async import IB, LimitOrder, StartupFetch, StartupFetchNONE, Stock
from .pacing import Pacer
from .rules import Guard, OrderRefused, PAPER_PORTS

UTC = dt.timezone.utc


class Desk:
    def __init__(self, host="127.0.0.1", port=4002, client_id=17, profile="margin", orders=False, pacer=None):
        self.host, self.port, self.client_id, self.profile = host, port, client_id, profile
        self.orders = orders                 # False: the connection is opened read-only
        self.ib = IB()
        self.pacer = pacer or Pacer()
        self.guard = None
        self.errors = []
        self._streams = []

    async def __aenter__(self):
        if self.orders and self.port not in PAPER_PORTS:
            raise OrderRefused(f"orders are only available on paper ports {sorted(PAPER_PORTS)}")
        self.ib.errorEvent += lambda req, code, msg, *_: self.errors.append((code, msg))
        await self.ib.connectAsync(self.host, self.port, self.client_id, timeout=10, readonly=not self.orders,
                                   fetchFields=StartupFetch.POSITIONS if self.orders else StartupFetchNONE)
        self.guard = Guard(self.port, self.ib.managedAccounts()[0], self.profile)
        return self

    async def __aexit__(self, *_):
        for c, kind in self._streams:
            self.ib.cancelTickByTickData(c, kind)
        self.ib.disconnect()

    async def contract(self, symbol, exchange="SMART", currency="USD"):
        c = Stock(symbol, exchange, currency)
        if (await self.ib.qualifyContractsAsync(c))[0] is None:
            raise LookupError(f"IBKR has no single match for {symbol} in {currency}")
        return c

    async def daily(self, symbol, years=20):
        """Split- and dividend-adjusted daily bars."""
        c = await self.contract(symbol)
        bars = await self.ib.reqHistoricalDataAsync(c, "", f"{years} Y", "1 day", "ADJUSTED_LAST", True, timeout=120)
        if not bars:
            raise LookupError(f"no daily bars for {symbol}: {self.errors[-1:] or 'empty reply'}")
        d = pd.DataFrame([(b.date, b.open, b.high, b.low, b.close, float(b.volume)) for b in bars],
                         columns=["date", "open", "high", "low", "close", "volume"])
        return d.set_index(pd.to_datetime(d.pop("date")))

    async def ticks(self, symbol, start, end, what="TRADES"):
        """Every historical tick in [start, end). IBKR returns at most 1,000 a call and finishes the
        second it is in, so each page starts on the second after the last tick received."""
        c = await self.contract(symbol)
        out, at = [], start
        while at < end:
            await self.pacer.wait(c.conId, what, at)
            page = await self.ib.reqHistoricalTicksAsync(c, at, "", 1000, what, True)
            page = [k for k in page if k.time < end]
            if not page:
                break
            out += page
            at = page[-1].time + dt.timedelta(seconds=1)
            if len(page) < 1000:
                break
        if what == "BID_ASK":
            return pd.DataFrame([(k.time, k.priceBid, float(k.sizeBid), k.priceAsk, float(k.sizeAsk)) for k in out],
                                columns=["time", "bid", "bid_size", "ask", "ask_size"])
        return pd.DataFrame([(k.time, k.price, float(k.size)) for k in out], columns=["time", "price", "size"])

    async def stream(self, symbol, on_quote, on_trade):
        """Live quotes and trades. IBKR stamps ticks to the second, which would destroy the event
        spacing Hawkes and OFI need, so arrival time on this machine is used instead. AllLast would
        add derivatives, combinations and average prices, which are not trades at this price."""
        c = await self.contract(symbol)
        heard = asyncio.Event()

        def pump(ticker):
            heard.set()
            now = time.time()
            for k in ticker.tickByTicks:
                if hasattr(k, "bidPrice"):
                    if k.bidPrice > 0 and k.askPrice > k.bidPrice:
                        on_quote(now, k.bidPrice, float(k.bidSize), k.askPrice, float(k.askSize))
                elif k.price > 0 and k.size > 0:
                    on_trade(now, k.price, float(k.size))

        for i, kind in enumerate(("BidAsk", "Last")):
            if i:
                # IBKR allows one new tick stream per instrument per 15 s, counted from when the first request reached it.
                # The first quote proves that it has. A closed market sends none.
                try:
                    await asyncio.wait_for(heard.wait(), 5)
                except asyncio.TimeoutError:
                    pass
                await asyncio.sleep(15.1 * self.pacer.scale)
            ticker = self.ib.reqTickByTickData(c, kind)
            if not i:
                ticker.updateEvent += pump
            self._streams.append((c, kind))
        return c

    async def paper_limit(self, contract, side, qty, limit):
        """Send one limit order to a paper account, after the guard has passed it."""
        if not self.orders:
            raise OrderRefused("this connection was opened read-only")
        held = sum(float(p.position) for p in self.ib.positions() if p.contract.conId == contract.conId)
        self.guard.check(contract, side, qty, limit, held)
        return self.ib.placeOrder(contract, LimitOrder(side, int(qty), round(limit, 2), tif="DAY", outsideRth=False))


async def probe(port=4002, host="127.0.0.1"):
    """Is a gateway listening? Never raises."""
    try:
        _, w = await asyncio.wait_for(asyncio.open_connection(host, port), 1)
        w.close()
        return True
    except (OSError, asyncio.TimeoutError):
        return False
