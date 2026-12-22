"""A stand-in IB Gateway that speaks IBKR's real wire protocol (server version 228).

It exists so the adapter is tested over a socket, byte for byte, with IBKR's own
protobuf messages, and so that the pacing and venue rules have something on the
other end that rejects what the real gateway would reject. It serves simulated
prices only. Run it on its own with: python -m northbook.ibkr.fakegateway
"""
import argparse
import asyncio
import datetime as dt
import importlib
import struct
import time
import numpy as np
from ..market import sim

pb = lambda name: getattr(importlib.import_module(f"ib_async._pb.{name}_pb2"), name)

MASTER = {   # symbol, currency -> conId, primary exchange, valid exchanges, name
    ("SPY", "USD"): (756733, "ARCA", "SMART,ARCA,NYSE,NASDAQ", "SPDR S&P 500 ETF"),
    ("QQQ", "USD"): (320227571, "NASDAQ", "SMART,NASDAQ,ARCA", "Invesco QQQ Trust"),
    ("SHOP", "USD"): (195014116, "NASDAQ", "SMART,NASDAQ,ARCA", "Shopify"),
    ("SHOP", "CAD"): (195014117, "TSE", "SMART,TSE,OMEGA", "Shopify"),
    ("XIU", "CAD"): (73128548, "TSE", "SMART,TSE,OMEGA", "iShares S&P/TSX 60"),
    ("DLR.U", "USD"): (88385277, "TSE", "SMART,TSE", "Global X US Dollar Currency"),
}
LOT = 100


STAND_IN = "DUSTANDIN"          # the terminal looks for this account so invented prices are never labelled as IBKR's


class FakeGateway:
    def __init__(self, port=0, account="DU1234567", scale=1.0, speed=1.0, seed=5, symbol_price=600.0):
        self.port, self.account, self.scale, self.speed, self.seed = port, account, scale, speed, seed
        self.price = symbol_price
        self.orders, self.requests, self.violations, self.clients = [], [], [], {}
        self.server, self.tasks = None, set()

    async def __aenter__(self):
        self.server = await asyncio.start_server(self._client, "127.0.0.1", self.port)
        self.port = self.server.sockets[0].getsockname()[1]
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
            w.close()

    def _handle(self, w, mid, raw, streams, hist):
        def read(name):
            m = pb(name)()
            m.ParseFromString(raw)
            return m
        self.requests.append(mid)
        now = time.monotonic()
        if mid == 71:
            self.clients[w] = read("StartApiRequest").clientId
            self._send(w, 9, "NextValidId", orderId=1)
            self._send(w, 15, "ManagedAccounts", accountsList=self.account)
        elif mid == 61:
            self._send(w, 62, "PositionEnd")
        elif mid == 9:
            q = read("ContractDataRequest")
            for (sym, cur), (cid, prim, valid, name) in MASTER.items():
                if (q.contract.conId or cid) == cid and q.contract.symbol in ("", sym) and q.contract.currency in ("", cur):
                    self._send(w, 10, "ContractData", reqId=q.reqId, contract=dict(
                        conId=cid, symbol=sym, secType="STK", exchange=q.contract.exchange or "SMART", primaryExch=prim,
                        currency=cur, localSymbol=sym, tradingClass=sym),
                        contractDetails=dict(marketName=sym, minTick="0.01", validExchanges=valid, longName=name,
                                             timeZoneId="US/Eastern", stockType="ETF"))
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
            if now - last.get(q.contract.conId, -1e9) < 15 * self.scale:
                return self._error(w, q.reqId, 322, "One tick-by-tick request per instrument within 15 seconds")
            self._last_tbt = {**last, q.contract.conId: now}
            t = asyncio.ensure_future(self._stream(w, q))
            streams[q.reqId] = t
            self.tasks.add(t)
        elif mid == 98:
            t = streams.pop(read("CancelTickByTick").reqId, None)
            if t:
                t.cancel()
        elif mid == 3:
            q = read("PlaceOrderRequest")
            self.orders.append(q)
            if q.contract.currency == "CAD" or q.contract.primaryExch == "TSE":
                return self._error(w, q.orderId, 201, "Order rejected - reason: API orders for Canadian products are not allowed")
            self._send(w, 5, "OpenOrder", orderId=q.orderId, contract=q.contract, order=self._own(q.order, w), orderState=dict(status="Submitted"))
            self._send(w, 3, "OrderStatus", orderId=q.orderId, status="Submitted", filled="0", remaining=q.order.totalQuantity,
                       avgFillPrice=0.0, permId=9000 + q.orderId, clientId=self.clients[w])

    def _own(self, order, w):
        order.clientId = self.clients[w]
        return order

    def _bars(self, w, q):
        n = 252 * int(q.duration.split()[0])
        g = np.random.default_rng(q.contract.conId)
        c = 100 * np.exp(np.cumsum(g.normal(.0003, .01, n)))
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
        tape = await asyncio.to_thread(sim.session, 23400, self.seed, None, self.price * 100)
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
                if trades:
                    px = (pa0[j] if tape.kind[j] == 0 else pb0[j]) / 100
                    self._send(w, 99, "TickByTickData", reqId=q.reqId, tickType=2, historicalTickLast=dict(
                        time=now, price=px, size=str(int(tape.size[j] * LOT)), exchange="ARCA"))
                else:
                    self._send(w, 99, "TickByTickData", reqId=q.reqId, tickType=3, historicalTickBidAsk=dict(
                        time=now, priceBid=tape.pb[j] / 100, priceAsk=tape.pa[j] / 100,
                        sizeBid=str(int(tape.qb[j] * LOT)), sizeAsk=str(int(tape.qa[j] * LOT))))
            i = max(i, upto)
            await w.drain()
            await asyncio.sleep(0.02)


async def _main(port, speed):
    async with FakeGateway(port=port, speed=speed, account=STAND_IN) as g:
        print(f"fake IB Gateway on 127.0.0.1:{g.port}, account {g.account}, simulated prices", flush=True)
        await asyncio.Event().wait()

if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--port", type=int, default=4002)
    p.add_argument("--speed", type=float, default=1.0)
    a = p.parse_args()
    asyncio.run(_main(a.port, a.speed))
