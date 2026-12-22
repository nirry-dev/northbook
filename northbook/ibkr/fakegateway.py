"""A stand-in IB Gateway that speaks IBKR's real wire protocol (server version 228).

It exists so the adapters are tested over a socket, byte for byte, with IBKR's own
protobuf messages, and so that the pacing, venue and order rules have something on the
other end that rejects what the real gateway would reject. It serves simulated
prices only. Run it on its own with: python -m northbook.ibkr.fakegateway

The order behaviour (which messages come, in what order, with which codes) follows what the
ibapi crate's authors recorded from real paper gateways: docs/wire-facts/orders.md, version 6.2.0.
"""
import argparse
import asyncio
from dataclasses import dataclass
import datetime as dt
import functools
import importlib
import json
import math
import os
import struct
import time
from zoneinfo import ZoneInfo
os.environ.setdefault("OPENBLAS_NUM_THREADS", "1")       # its maths needs no threads, and they would claim 1.4 GB
import numpy as np
from ..market import sim
from .rules import Fees

pb = lambda name: getattr(importlib.import_module(f"ib_async._pb.{name}_pb2"), name)

MASTER = {   # symbol, currency -> conId, primary exchange, valid exchanges, name
    ("SPY", "USD"): (756733, "ARCA", "SMART,ARCA,NYSE,NASDAQ", "SPDR S&P 500 ETF"),
    ("QQQ", "USD"): (320227571, "NASDAQ", "SMART,NASDAQ,ARCA", "Invesco QQQ Trust"),
    ("SHOP", "USD"): (195014116, "NASDAQ", "SMART,NASDAQ,ARCA", "Shopify"),
    ("SHOP", "CAD"): (195014117, "TSE", "SMART,TSE,OMEGA", "Shopify"),
    ("XIU", "CAD"): (73128548, "TSE", "SMART,TSE,OMEGA", "iShares S&P/TSX 60"),
    ("DLR.U", "USD"): (88385277, "TSE", "SMART,TSE", "Global X US Dollar Currency"),
}
for _k, (_s, _x) in enumerate([("IWM", "ARCA"), ("EFA", "ARCA"), ("EEM", "ARCA"), ("EWC", "ARCA"), ("EWA", "ARCA"), ("TLT", "NASDAQ"), ("IEF", "NASDAQ"),
                               ("LQD", "ARCA"), ("GLD", "ARCA"), ("SLV", "ARCA"), ("DBC", "ARCA"), ("XLB", "ARCA"), ("XLE", "ARCA"), ("XLF", "ARCA"),
                               ("XLI", "ARCA"), ("XLK", "ARCA"), ("XLP", "ARCA"), ("XLU", "ARCA"), ("XLV", "ARCA"), ("XLY", "ARCA")]):
    MASTER[_s, "USD"] = (900_001 + _k, _x, f"SMART,{_x}", _s)              # made-up ids for the lab's other funds
LOT = 100
NY = ZoneInfo("America/New_York")
WORKING = ("PreSubmitted", "Submitted")
VOL = 0.20                      # the volatility its options are priced with
TOO_LARGE = 1_000_000.0         # US dollars; the real limit depends on the account


@dataclass
class Rec:
    """One order as the gateway knows it."""
    client: int
    contract: object
    order: object
    perm: int
    state: str = "Held"
    filled: float = 0.0
    cash: float = 0.0
    fees: float = 0.0


@dataclass(frozen=True)
class Opt:
    symbol: str
    expiry: str                 # YYYYMMDD
    strike: float
    call: bool

    def worth(self, spot, today):
        """Black-Scholes price and delta with no interest."""
        cdf = lambda x: 0.5 * math.erfc(-x / math.sqrt(2))
        w, sd = 1 if self.call else -1, VOL * math.sqrt(max((dt.datetime.strptime(self.expiry, "%Y%m%d").date() - today).days, 0.2) / 365)
        d = math.log(spot / self.strike) / sd + sd / 2
        return w * (spot * cdf(w * d) - self.strike * cdf(w * (d - sd))), w * cdf(w * d)


STAND_IN = "DUSTANDIN"          # the terminal looks for this account so invented prices are never labelled as IBKR's


class FakeGateway:
    def __init__(self, port=0, account="DU1234567", scale=1.0, speed=1.0, seed=5, symbol_price=600.0, session="open", fills=True, delayed=False):
        """`session` is open, before (opens in an hour) or closed (opens in three days). `delayed` quotes options late, as without a data subscription."""
        self.port, self.account, self.scale, self.speed, self.seed = port, account, scale, speed, seed
        self.price, self.session, self.fills, self.delayed = symbol_price, session, fills, delayed
        self.options, self.kind = {}, {}                 # contract id -> Opt, and the kind of data each client asked for
        self.tapes = {}                                  # contract id -> its simulated session, made once
        self.orders, self.requests, self.violations, self.clients = [], [], [], {}
        self.server, self.tasks = None, set()
        self.book, self.done, self.held, self.quotes = {}, [], {}, {}        # orders, executions, shares by contract, live quotes
        self.cash, self.watch, self.pnl, self.streams = 0.0, set(), {}, set()
        # How it is being difficult, and orders it has not acknowledged: see steer()
        self.mute, self.early, self.others, self.queue, self.kept, self.broken = set(), False, {}, [], [], False
        self.deaf = self.block = self.silent = self.frozen = False
        self.late = self.cut = self.shy = self.slow = self.snap = self.refuse = self.ahead = 0
        self.money = "CAD"                               # the account's own currency
        self.blind = {}                                  # until when a client's own open orders are missing from its list

    async def __aenter__(self):
        self.server = await asyncio.start_server(self._client, "127.0.0.1", self.port)
        self.port = self.server.sockets[0].getsockname()[1]
        self.tasks.add(asyncio.ensure_future(self._market()))
        return self

    async def __aexit__(self, *_):
        for t in list(self.tasks):
            t.cancel()
        self.server.close()

    # --- framing: 4-byte length, 4-byte message id (+200 marks protobuf), payload
    @staticmethod
    def _send(w, mid, name, **kw):
        body = struct.pack(">I", mid + 200) + pb(name)(**kw).SerializeToString()
        w.write(struct.pack(">I", len(body)) + body)

    def _error(self, w, req, code, msg):
        self.violations.append((code, msg))
        self._send(w, 4, "ErrorMessage", id=req, errorTime=int(time.time() * 1000), errorCode=code, errorMsg=msg)

    async def _client(self, r, w):
        streams, hist = {}, []
        try:
            assert await r.readexactly(4) == b"API\0"
            n = struct.unpack(">I", await r.readexactly(4))[0]
            lo, hi = (await r.readexactly(n)).decode().split(" ")[0][1:].split("..")
            assert int(lo) <= 228 <= int(hi)
            hello = b"228\0" + dt.datetime.now().strftime("%Y%m%d %H:%M:%S EST").encode() + b"\0"
            w.write(struct.pack(">I", len(hello)) + hello)
            while True:
                n = struct.unpack(">I", await r.readexactly(4))[0]
                body = await r.readexactly(n)
                self._handle(w, struct.unpack(">I", body[:4])[0] - 200, body[4:], streams, hist)
                await w.drain()
        except (asyncio.IncompleteReadError, ConnectionError, asyncio.CancelledError):
            pass
        finally:
            for t in streams.values():
                t.cancel()
            self.clients.pop(w, None)
            self.watch.discard(w)
            self.pnl.pop(w, None)
            w.close()

    def _handle(self, w, mid, raw, streams, hist):
        def read(name):
            m = pb(name)()
            m.ParseFromString(raw)
            return m
        self.requests.append(mid)
        now = time.monotonic()
        if mid == 71:
            me = read("StartApiRequest").clientId
            if me in self.clients.values():
                self._error(w, -1, 326, "Unable to connect as the client id is already in use. Retry with a unique client id.")
                return w.close()
            self.clients[w] = me
            self._send(w, 9, "NextValidId", orderId=self._top(me) + 1)
            if self.shy:
                self.blind[w] = now + self.shy
                asyncio.get_running_loop().call_later(self.shy, lambda: [self._show(r, w) for r in self.book.values() if r.state in WORKING and r.client == me])
            if self.broken:
                self._error(w, -1, 2110, "Connectivity between Trader Workstation and server is broken. It will be restored automatically.")
            self._send(w, 15, "ManagedAccounts", accountsList=",".join([self.account, *sorted({a for a, _ in self.others})]))
        elif mid == 8:
            self._send(w, 9, "NextValidId", orderId=self._top(self.clients[w]) + 1)
        elif mid in (5, 7, 16, 61) and self.block:
            # TWS answers these once it can, and several requests for the open orders with one list.
            self.kept = [k for k in self.kept if not (k[0] is w and k[1] == mid and mid != 7)] + [(w, mid, raw, streams, hist)]
        elif mid == 61:
            for cid in self.held:
                self._position(w, cid)
            for who, cid in self.others:
                self._position(w, cid, who)
            self._send(w, 62, "PositionEnd")
            self.watch.add(w)
        elif mid == 64:
            self.watch.discard(w)
        elif mid == 92:
            self.pnl[w] = read("PnLRequest").reqId
            self._profit(w)
        elif mid == 93:
            self.pnl.pop(w, None)
        elif mid == 49:
            self._send(w, 49, "CurrentTime", currentTime=int(time.time()) + self.ahead)
        elif mid == 62:
            q = read("AccountSummaryRequest")
            for who, money in [(self.account, self.money), *((a, "USD") for a in sorted({a for a, _ in self.others}))]:
                self._send(w, 63, "AccountSummary", reqId=q.reqId, account=who, tag="NetLiquidation", value="1000000.00", currency=money)
            self._send(w, 64, "AccountSummaryEnd", reqId=q.reqId)
        elif mid in (5, 16):
            for r in reversed(list(self.book.values())):
                if r.state in (*WORKING, "PendingSubmit") and (mid == 16 or r.client == self.clients[w]) and now >= self.blind.get(w, 0):
                    self._show(r, w)
            self._send(w, 53, "OpenOrdersEnd")
        elif mid == 7:
            q = read("ExecutionRequest")
            for r, x, fee in self.done:
                if q.executionFilter.clientId in (0, r.client):
                    self._execution(w, r, x, fee, q.reqId)
            self._send(w, 55, "ExecutionDetailsEnd", reqId=q.reqId)
        elif mid == 9 and read("ContractDataRequest").contract.symbol in self.mute:
            pass
        elif mid == 9 and read("ContractDataRequest").contract.secType == "OPT":
            q = read("ContractDataRequest")
            c = q.contract
            o = Opt(c.symbol, c.lastTradeDateOrContractMonth[:8], c.strike, c.right[:1] == "C")
            if (c.symbol, "USD") not in MASTER or not self._listed(o):
                return self._error(w, q.reqId, 200, "No security definition has been found for the request")
            cid = self._option(o)
            self._send(w, 10, "ContractData", reqId=q.reqId, contract=self._describe(cid), contractDetails=dict(
                marketName=o.symbol, minTick="0.01", validExchanges="SMART,CBOE", longName=o.symbol, timeZoneId="US/Eastern", tradingHours=self._hours(), liquidHours=self._hours()))
            self._send(w, 52, "ContractDataEnd", reqId=q.reqId)
        elif mid == 78:
            q = read("SecDefOptParamsRequest")
            for x in ("CBOE", "SMART"):
                self._send(w, 75, "SecDefOptParameter", reqId=q.reqId, exchange=x, underlyingConId=q.underlyingConId, tradingClass=q.underlyingSymbol, multiplier="100",
                           expirations=self._expiries(), strikes=self._strikes(q.underlyingConId))
            self._send(w, 76, "SecDefOptParameterEnd", reqId=q.reqId)
        elif mid == 59:
            self.kind[w] = read("MarketDataTypeRequest").marketDataType
        elif mid == 1:
            self._snapshot(w, read("MarketDataRequest"))
        elif mid == 9:
            q = read("ContractDataRequest")
            for (sym, cur), (cid, prim, valid, name) in MASTER.items():
                if (q.contract.conId or cid) == cid and q.contract.symbol in ("", sym) and q.contract.currency in ("", cur):
                    self._send(w, 10, "ContractData", reqId=q.reqId, contract=dict(
                        conId=cid, symbol=sym, secType="STK", exchange=q.contract.exchange or "SMART", primaryExch=prim,
                        currency=cur, localSymbol=sym, tradingClass=sym),
                        contractDetails=dict(marketName=sym, minTick="0.01", validExchanges=valid, longName=name,
                                             timeZoneId="US/Eastern", stockType="ETF", tradingHours=self._hours(), liquidHours=self._hours()))
            self._send(w, 52, "ContractDataEnd", reqId=q.reqId)
        elif mid == 20:
            self._bars(w, read("HistoricalDataRequest"))
        elif mid == 96:
            q = read("HistoricalTicksRequest")
            key = (q.contract.conId, q.whatToShow, q.startDateTime)
            weight = 2 if q.whatToShow == "BID_ASK" else 1
            hist[:] = [h for h in hist if now - h[0] < 600 * self.scale]
            if any(h[1] == key and now - h[0] < 15 * self.scale for h in hist):
                return self._error(w, q.reqId, 162, "Historical Market Data Service error message:identical request within 15 seconds")
            if sum(h[1][:2] == key[:2] and now - h[0] < 2 * self.scale for h in hist) >= 5:
                return self._error(w, q.reqId, 162, "Historical Market Data Service error message:six requests within 2 seconds")
            if sum(h[2] for h in hist) + weight > 60:
                return self._error(w, q.reqId, 162, "Historical Market Data Service error message:more than 60 requests in 10 minutes")
            hist.append((now, key, weight))
            self._ticks(w, q)
        elif mid == 97:
            q = read("TickByTickRequest")
            if len(streams) >= 5:
                return self._error(w, q.reqId, 10190, "Max number of tick-by-tick requests has been reached.")
            last = getattr(self, "_last_tbt", {})
            self.refuse -= 1
            if self.refuse >= 0 or now - last.get(q.contract.conId, -1e9) < 15 * self.scale:
                return self._error(w, q.reqId, 322, "One tick-by-tick request per instrument within 15 seconds")
            self._last_tbt = {**last, q.contract.conId: now}
            t = asyncio.ensure_future(self._stream(w, q))
            streams[q.reqId] = t
            self.streams.add(t)
            self.tasks.add(t)
        elif mid == 98:
            t = streams.pop(read("CancelTickByTick").reqId, None)
            if t:
                t.cancel()
        elif mid == 3:
            self._place(w, read("PlaceOrderRequest"))
        elif mid == 4:
            self._cancel(w, read("CancelOrderRequest").orderId)

    # --- orders

    def _top(self, client):
        return max((k[1] for k in self.book if k[0] == client), default=0)

    def _place(self, w, q):
        me, o = self.clients[w], q.order
        self.orders.append(q)
        r = self.book.get((me, q.orderId))
        if r and r.state not in (*WORKING, "Held"):
            return self._error(w, q.orderId, 104, "Cannot modify a filled order.")
        if not r and q.orderId <= self._top(me):
            return self._error(w, q.orderId, 103, f"Duplicate order id: {q.orderId}")
        if abs(o.lmtPrice * 100 - round(o.lmtPrice * 100)) > 1e-6 or o.lmtPrice <= 0:
            return self._error(w, q.orderId, 110, "The price does not conform to the minimum price variation for this contract.")
        o.clientId, o.orderId = me, q.orderId
        if not r:
            r = self.book[me, q.orderId] = Rec(me, q.contract, o, 9000 + 100 * me + q.orderId)
        r.contract, r.order, o.permId = q.contract, o, r.perm
        if not o.transmit:
            return                                       # held in TWS: the real one says nothing either
        if self.silent:
            r.state = "ApiPending"
            self.queue.append(r)
            return self._status(r, w)
        if self.slow:                                    # TWS has it and says nothing yet
            r.state = "PendingSubmit"
            asyncio.get_running_loop().call_later(self.slow / 1000, lambda: r.state == "PendingSubmit" and w in self.clients and self._accept(w, q, r))
            return
        self._accept(w, q, r)

    def _accept(self, w, q, r):
        o = r.order
        opt = self.options.get(q.contract.conId)
        size = 100 if opt else 1
        why = ("Cannot sell an option that is not held" if opt and o.action == "SELL" and float(o.totalQuantity) > self.held.get(q.contract.conId, (0, 0))[0] else
               "API orders for Canadian products are not allowed" if q.contract.currency == "CAD" or q.contract.primaryExch == "TSE" else
               "Your order is too large" if float(o.totalQuantity) * o.lmtPrice * size > TOO_LARGE else None)
        r.state = "Inactive" if why else "PreSubmitted"
        self._show(r)
        if why:                                          # a rejection never arrives before a status
            self._error(w, q.orderId, 201, f"Order rejected - reason:{why}")
            self._show(r)
        elif self.session == "open":
            r.state = "Submitted"
            self._show(r)
        else:
            self._error(w, q.orderId, 399, "Order Message:\nWarning: your order will not be placed at the exchange until 09:30:00 US/Eastern")
            self._show(r)

    def _cancel(self, w, oid):
        r = self.book.get((self.clients[w], oid))
        if self.deaf:
            return
        if r is None or r.state == "Lost":
            return self._error(w, oid, 10147, f"OrderId {oid} that needs to be cancelled is not found.")
        if r.state not in (*WORKING, "Held", "PendingSubmit"):
            return self._error(w, oid, 10148, f"OrderId {oid} that needs to be cancelled cannot be cancelled, state: {r.state}.")
        held, r.state = r.state == "Held", "Cancelled"
        if self.cut:
            n, self.cut = self.cut, 0
            return self._fill(r, n)
        self._status(r, w)
        self._error(w, oid, 202, "Order Canceled - reason:" + ("Order was discarded." if held else ""))
        if held:
            self._error(w, oid, 161, f"Cancel attempted when order is not in a cancellable state.  Order permId ={r.perm}")

    def release(self, client, oid):
        """What pressing Transmit in TWS does to a held order."""
        r = self.book[client, oid]
        r.state = "Submitted"
        self._show(r)

    def steer(self, line):
        """One command from a test: what a person can do in TWS, or a way for a gateway to be difficult.

        fills on|off                          whether orders fill
        early on|off                          report a position before the fill that changed it
        mute [SYMBOL ...]                     never answer lookups of these, as TWS has been seen to do
        transmit                              press Transmit on every held order
        discard                               delete every held order by hand, of which TWS says nothing
        drop SYMBOL                           cancel its working orders by hand
        edit SYMBOL SHARES                    change the size of its open purchases by hand
        hold SYMBOL CURRENCY SHARES COST [ACCOUNT]   change a position by hand, or one in another account
        part SYMBOL SHARES                    fill exactly this many of its working orders, at their limit
        cut SHARES                            fill this many of the next order that is cancelled, as the cancel arrives
        late MS                               report fills and positions this long after the status that counts them
        slow MS                               say nothing about a new order for this long
        snap MS                               end a snapshot this long after it was asked for
        refuse N                              turn down the next N requests for prices, as if they came too early
        ahead SECONDS                         have a clock that is this far ahead of the computer's
        money CURRENCY                        keep the account in this currency
        deaf|block|silent|frozen on|off       ignore cancels, keep lists for later, acknowledge no order, send no quotes
        outage on|off|lost                    lose the connection to IBKR: say so, and the first three of those at once. Lost: it
                                              is back, and serves no prices that were asked for before
        hang SECONDS                          stop altogether for a while, then go on where it was
        restart [SECONDS]                     cut everyone off, forget held orders, and list open ones only after so long
        expect SYMBOL STATE FILLED OF         fail unless its newest order is like this
        have SYMBOL SHARES                    fail unless this many are held
        holdings                              everything that is held, as JSON
        idle                                  fail while any order is open or unsent
        hangup CLIENT                         cut one program off, and keep everything it had
        """
        what, *a = line.split()
        if what in ("fills", "early", "deaf", "block", "silent", "frozen"):
            setattr(self, what, a[0] == "on")
            self._answer()
        elif what in ("late", "cut", "slow", "snap", "refuse", "ahead"):
            setattr(self, what, int(a[0]))
        elif what == "money":
            self.money = a[0]
        elif what == "outage":
            self.broken = self.deaf = self.block = self.silent = a[0] == "on"
            for t in self.streams if a[0] == "lost" else ():
                t.cancel()
            code, what = dict(on=(1100, "lost"), off=(1102, "restored - data maintained"), lost=(1101, "restored - data lost"))[a[0]]
            for w in self.clients:
                self._error(w, -1, code, f"Connectivity between IBKR and Trader Workstation has been {what}.")
            while self.queue and not self.deaf:
                r = self.queue.pop(0)
                r.state = "Submitted"
                self._show(r)
            self._answer()
        elif what == "hang":
            time.sleep(float(a[0]))
        elif what == "restart":
            for r in self.book.values():
                r.state = "Lost" if r.state == "Held" else r.state
            self.shy = float(a[0]) if a else 0
            for w in list(self.clients):
                w.close()
        elif what == "edit":
            for r in self.book.values():
                if r.state in (*WORKING, "Held") and r.contract.symbol == a[0] and r.order.action == "BUY":
                    r.order.totalQuantity = a[1]
                    if r.state in WORKING:
                        self._show(r)
        elif what == "part":
            for r in list(self.book.values()):
                if r.state in WORKING and r.contract.symbol == a[0]:
                    self._fill(r, float(a[1]))
        elif what == "expect":
            r = [r for r in self.book.values() if r.contract.symbol == a[0]][-1]
            if [r.state, f"{r.filled:g}", f"{float(r.order.totalQuantity):g}"] != a[1:]:
                raise ValueError(f"{r.state} {r.filled:g} {r.order.totalQuantity}")
        elif what == "have":
            n = self.held.get(MASTER[a[0], "USD"][0], (0, 0))[0]
            if n != float(a[1]):
                raise ValueError(f"{n:g}")
        elif what == "holdings":
            of = {cid: (o.symbol, o.expiry, o.strike, o.call) for cid, o in self.options.items()}
            return json.dumps([[*of.get(c, (self._describe(c)["symbol"], "", 0.0, False)), n] for c, (n, _) in self.held.items() if n])
        elif what == "idle":
            left = [r.state for r in self.book.values() if r.state in (*WORKING, "Held", "ApiPending", "PendingSubmit")]
            if left:
                raise ValueError(left)
        elif what == "hangup":
            for w in [w for w, c in self.clients.items() if c == int(a[0])]:
                w.close()
        elif what == "mute":
            self.mute = set(a)
        elif what == "transmit":
            for (client, oid), r in list(self.book.items()):
                if r.state == "Held":
                    self.release(client, oid)
        elif what == "discard":
            for r in self.book.values():
                r.state = "Cancelled" if r.state == "Held" else r.state
        elif what == "drop":
            for r in self.book.values():
                if r.state in WORKING and r.contract.symbol == a[0]:
                    r.state = "Cancelled"
                    w = self._to(r)
                    if w:
                        self._status(r, w)
                        self._error(w, r.order.orderId, 202, "Order Canceled - reason:")
        elif what == "hold":
            cid, who = MASTER[a[0], a[1]][0], a[4] if len(a) > 4 else None
            (self.others if who else self.held)[(who, cid) if who else cid] = float(a[2]), float(a[3])
            for w in self.watch:
                self._position(w, cid, who)
        else:
            raise ValueError(line)

    def _answer(self):
        while self.kept and not self.block:
            w, *q = self.kept.pop(0)
            if w in self.clients:
                self._handle(w, *q)

    def _to(self, r):
        return next((w for w, c in self.clients.items() if c == r.client), None)

    def _show(self, r, w=None):
        w = w or self._to(r)
        if w:
            self._send(w, 5, "OpenOrder", orderId=r.order.orderId, contract=r.contract, order=r.order, orderState=dict(status=r.state))
            self._status(r, w)

    def _status(self, r, w):
        self._send(w, 3, "OrderStatus", orderId=r.order.orderId, status=r.state, filled=f"{r.filled:g}", remaining=f"{float(r.order.totalQuantity) - r.filled:g}",
                   avgFillPrice=r.cash / r.filled if r.filled else 0.0, permId=r.perm, clientId=r.client)

    def _execution(self, w, r, x, fee, req=-1):
        self._send(w, 11, "ExecutionDetails", reqId=req, contract=r.contract, execution=x)
        self._send(w, 59, "CommissionAndFeesReport", execId=x["execId"], commissionAndFees=fee, currency="USD")

    def _position(self, w, cid, who=None):
        n, cost = self.others[who, cid] if who else self.held[cid]
        self._send(w, 61, "Position", account=who or self.account, contract=self._describe(cid), position=f"{n:g}", avgCost=cost * self._size(cid))

    def _size(self, cid):
        return 100 if cid in self.options else 1

    def _describe(self, cid):
        if cid in self.options:
            o = self.options[cid]
            return dict(conId=cid, symbol=o.symbol, secType="OPT", lastTradeDateOrContractMonth=o.expiry, strike=o.strike, right="C" if o.call else "P", multiplier=100.0,
                        exchange="SMART", currency="USD", localSymbol=f"{o.symbol:<6}{o.expiry[2:]}{'C' if o.call else 'P'}{round(o.strike * 1000):08d}", tradingClass=o.symbol)
        (sym, cur), (_, prim, *_) = next((k, v) for k, v in MASTER.items() if v[0] == cid)
        return dict(conId=cid, symbol=sym, secType="STK", exchange=prim, currency=cur)

    # --- options

    def _expiries(self):
        """The next eight Fridays after today."""
        d = dt.datetime.now(NY).date()
        d += dt.timedelta(days=(4 - d.weekday()) % 7 or 7)
        return [f"{d + dt.timedelta(days=7 * k):%Y%m%d}" for k in range(8)]

    def _strikes(self, under):
        s = self.last(under)
        return [float(k) for k in range(math.floor(s * .8), math.ceil(s * 1.2) + 1)]

    def _listed(self, o):
        """The chain lists every strike, but far expiries only trade every fifth one, as on a real exchange."""
        return o.expiry in self._expiries() and o.strike in self._strikes(MASTER[o.symbol, "USD"][0]) and (o.expiry in self._expiries()[:2] or o.strike % 5 == 0)

    def _option(self, o):
        for cid, x in self.options.items():
            if x == o:
                return cid
        cid = 1_000_001 + len(self.options)              # made up
        self.options[cid] = o
        return cid

    def _snapshot(self, w, q):
        """One bid, ask and set of Greeks. The real gateway spreads these over up to eleven seconds."""
        cid = q.contract.conId
        late = self.delayed and self.kind.get(w, 1) in (3, 4)
        if self.delayed and not late:
            return self._error(w, q.reqId, 354, "Requested market data is not subscribed. Delayed market data is available.")
        self._send(w, 58, "MarketDataType", reqId=q.reqId, marketDataType=3 if late else 1)
        bid, nb, ask, na = self.quote(cid)
        self._send(w, 1, "TickPrice", reqId=q.reqId, tickType=66 if late else 1, price=bid, size=str(nb), attrMask=0)
        self._send(w, 1, "TickPrice", reqId=q.reqId, tickType=67 if late else 2, price=ask, size=str(na), attrMask=0)
        if cid in self.options:
            o, spot = self.options[cid], self._spot(self.options[cid].symbol)
            v, delta = o.worth(spot, dt.datetime.now(NY).date())
            self._send(w, 21, "TickOptionComputation", reqId=q.reqId, tickType=83 if late else 13, tickAttrib=0, impliedVol=VOL, delta=delta, optPrice=v, undPrice=spot)
        if q.snapshot:
            asyncio.get_running_loop().call_later(self.snap / 1000, lambda: w in self.clients and self._send(w, 57, "TickSnapshotEnd", reqId=q.reqId))

    def _spot(self, symbol):
        b, _, a, _ = self.quote(MASTER[symbol, "USD"][0])
        return (b + a) / 2

    def _profit(self, w):
        p = self.cash + sum(n * self._size(c) * sum(self.quote(c)[::2]) / 2 for c, (n, _) in self.held.items())
        self._send(w, 94, "PnL", reqId=self.pnl[w], dailyPnL=p, unrealizedPnL=p, realizedPnL=0.0)

    def quote(self, cid):
        """Bid, its size, ask, its size: from the tape if this symbol is streaming, else a little off the last close."""
        if cid in self.quotes:
            return self.quotes[cid]
        if cid in self.options:
            v, _ = self.options[cid].worth(self._spot(self.options[cid].symbol), dt.datetime.now(NY).date())
            half = max(.01, .005 * v)
            return max(round(v - half, 2), 0.0), 20, round(v + half, 2) + .01, 20
        m = round(self.last(cid) * (1 + (cid % 7 - 3) / 1000), 2)
        return round(m - .01, 2), 300, round(m + .01, 2), 300

    def last(self, cid):
        return self.price if cid == 756733 else 40.0 + cid % 97

    async def _market(self):
        """Fill what the quote allows, no more than its size at a time."""
        beat = 0
        while True:
            await asyncio.sleep(.05)
            beat += 1
            for r in list(self.book.values()):
                if self.fills and self.session == "open" and r.state == "Submitted":
                    self._fill(r)
            if beat % 20 == 0:
                for w in list(self.pnl):
                    self._profit(w)

    def _fill(self, r, n=None):
        """Fill what the quote allows, or exactly `n` at the limit."""
        cid, buy = r.contract.conId, r.order.action == "BUY"
        bid, nb, ask, na = self.quote(cid)
        px, size = (r.order.lmtPrice, n) if n else (ask, na) if buy else (bid, nb)
        if size <= 0 or (r.order.lmtPrice < px if buy else r.order.lmtPrice > px):
            return
        n = min(size, float(r.order.totalQuantity) - r.filled)
        whole = Fees()
        first = r.filled == 0
        r.filled, r.cash = r.filled + n, r.cash + n * px
        opt = cid in self.options
        fee = (max(1.0, 0.65 * r.filled) + 0.10 * r.filled if opt else float(whole.order(r.filled, px, not buy))) - r.fees             # the minimum falls on the first part, as at IBKR
        r.fees += fee
        s = n if buy else -n
        old, cost = self.held.get(cid, (0.0, 0.0))
        new = old + s
        self.held[cid] = (new, cost if abs(new) < abs(old) else px if old * new <= 0 else (abs(old) * cost + n * px) / abs(new))
        self.cash -= s * px * self._size(cid) + fee
        x = dict(orderId=r.order.orderId, execId=f"0000e0d5.{len(self.done):08x}.01.01", time=dt.datetime.now(NY).strftime("%Y%m%d %H:%M:%S US/Eastern"),
                 acctNumber=self.account, exchange="CBOE" if opt else "ARCA", side="BOT" if buy else "SLD", shares=f"{n:g}", price=px, permId=r.perm, clientId=r.client,
                 cumQty=f"{r.filled:g}", avgPrice=r.cash / r.filled, orderRef=r.order.orderRef, lastLiquidity=2)
        self.done.append((r, x, fee))
        if r.filled >= float(r.order.totalQuantity):
            r.state = "Filled"
        w = self._to(r)

        def report():
            if self.early:
                for v in self.watch:
                    self._position(v, cid)
            if w in self.clients:
                self._send(w, 11, "ExecutionDetails", reqId=-1, contract=r.contract, execution=x)
                if not self.late:
                    self._show(r)
                self._send(w, 59, "CommissionAndFeesReport", execId=x["execId"], commissionAndFees=fee, currency="USD")
            for v in () if self.early else self.watch:
                self._position(v, cid)
        if self.late:
            self._show(r)
            asyncio.get_running_loop().call_later(self.late / 1000, report)
        else:
            report()
        for v in list(self.pnl) if first or r.state == "Filled" else ():
            self._profit(v)

    # --- prices

    def _hours(self):
        now = dt.datetime.now(NY).replace(second=0, microsecond=0)
        h = lambda k: dt.timedelta(hours=k)
        a, b = {"open": (now - h(1), now + h(2)), "before": (now + h(1), now + h(7)), "closed": (now + h(72), now + h(79))}[self.session]
        f = "%Y%m%d:%H%M"
        shut = [f"{now + h(24 * k):%Y%m%d}:CLOSED" for k in range(3)] if self.session == "closed" else []
        return ";".join([*shut, f"{a:{f}}-{b:{f}}"])

    @staticmethod
    @functools.lru_cache(64)
    def _path(cid, last):
        """Thirty years of daily closes that end at `last`, the same however many are asked for."""
        r = np.random.default_rng(cid).normal(.0003, .01, 252 * 30)
        c = np.cumsum(r)
        return last * np.exp(c - c[-1])

    def _bars(self, w, q):
        n = 252 * int(q.duration.split()[0])
        c = self._path(q.contract.conId, self.last(q.contract.conId))[-n:]
        days = np.busday_offset(np.datetime64("today"), np.arange(-n, 0), roll="backward")
        bars = [dict(date=str(d).replace("-", ""), open=float(x), high=float(x * 1.01), low=float(x * .99), close=float(x),
                     volume="1000000", WAP=f"{x:.4f}", barCount=1000) for d, x in zip(days, c)]
        self._send(w, 17, "HistoricalData", reqId=q.reqId, historicalDataBars=bars)
        self._send(w, 108, "HistoricalDataEnd", reqId=q.reqId, startDateStr=bars[0]["date"], endDateStr=bars[-1]["date"])

    def _ticks(self, w, q):
        """Three ticks every second for an hour; a page never stops in the middle of a second."""
        s = dt.datetime.strptime(q.startDateTime[:17], "%Y%m%d-%H:%M:%S" if "-" in q.startDateTime else "%Y%m%d %H:%M:%S")
        s = int(s.replace(tzinfo=dt.timezone.utc).timestamp())
        end = s - s % 3600 + 3600
        t = [x for x in range(s, end) for _ in range(3)][:3 * ((q.numberOfTicks + 2) // 3)]
        if q.whatToShow == "BID_ASK":
            self._send(w, 97, "HistoricalTicksBidAsk", reqId=q.reqId, isDone=True, historicalTicksBidAsk=[
                dict(time=x, priceBid=600.0, priceAsk=600.01, sizeBid="300", sizeAsk="200") for x in t])
        else:
            self._send(w, 98, "HistoricalTicksLast", reqId=q.reqId, isDone=True, historicalTicksLast=[
                dict(time=x, price=600.0, size="100", exchange="ARCA") for x in t])

    async def _stream(self, w, q):
        """Replay a simulated session, as quotes or as trades, at `speed` times real time."""
        cid = q.contract.conId
        if cid not in self.tapes:
            self.tapes[cid] = asyncio.ensure_future(asyncio.to_thread(sim.session, 23400, self.seed, None, self.last(cid) * 100))
        # Shared, so it goes on for the others when this program leaves.
        tape = await asyncio.shield(self.tapes[cid])
        start = getattr(self, "_t0", None) or time.time()
        self._t0 = start
        trades = q.tickType in ("AllLast", "Last")
        pb0, pa0 = np.r_[tape.pb[0], tape.pb[:-1]], np.r_[tape.pa[0], tape.pa[:-1]]
        idx = np.flatnonzero(tape.kind <= 1) if trades else np.arange(tape.t.size)
        i = int(np.searchsorted(tape.t[idx], (time.time() - start) * self.speed))
        while i < idx.size:
            upto = int(np.searchsorted(tape.t[idx], (time.time() - start) * self.speed))
            for j in idx[i:upto]:
                now = int(time.time())
                if self.frozen:
                    pass
                elif trades:
                    px = (pa0[j] if tape.kind[j] == 0 else pb0[j]) / 100
                    self._send(w, 99, "TickByTickData", reqId=q.reqId, tickType=2 if q.tickType == "AllLast" else 1, historicalTickLast=dict(
                        time=now, price=px, size=str(int(tape.size[j] * LOT)), exchange="ARCA"))
                else:
                    self._send(w, 99, "TickByTickData", reqId=q.reqId, tickType=3, historicalTickBidAsk=dict(
                        time=now, priceBid=tape.pb[j] / 100, priceAsk=tape.pa[j] / 100,
                        sizeBid=str(int(tape.qb[j] * LOT)), sizeAsk=str(int(tape.qa[j] * LOT))))
                    self.quotes[cid] = (tape.pb[j] / 100, int(tape.qb[j] * LOT), tape.pa[j] / 100, int(tape.qa[j] * LOT))
            i = max(i, upto)
            await w.drain()
            await asyncio.sleep(0.02)


async def _main(port, speed, session, delayed, steer):
    async with FakeGateway(port=port, speed=speed, account=STAND_IN, session=session, delayed=delayed) as g:
        async def listen(r, w):
            while line := await r.readline():
                try:
                    w.write((g.steer(line.decode()) or "ok").encode() + b"\n")
                except (ValueError, KeyError, IndexError) as e:
                    w.write(f"{e!r}\n".encode())
            w.close()
        if steer:
            await asyncio.start_server(listen, "127.0.0.1", port + 1000)
        print(f"fake IB Gateway on 127.0.0.1:{g.port}, account {g.account}, simulated prices", flush=True)
        await asyncio.Event().wait()

if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--port", type=int, default=4002)
    p.add_argument("--speed", type=float, default=1.0)
    p.add_argument("--session", choices=("open", "before", "closed"), default="open", help="whether its market is open")
    p.add_argument("--delayed", action="store_true", help="quote options 15 minutes late, as without a data subscription")
    p.add_argument("--steer", action="store_true", help="take a test's commands on the port 1,000 above (see FakeGateway.steer)")
    a = p.parse_args()
    asyncio.run(_main(a.port, a.speed, a.session, a.delayed, a.steer))
