"""Serve the terminal and stream the engine to it.

  python -m northbook.terminal.server                          simulated market, sped up
  python -m northbook.terminal.server --feed ibkr --symbol SPY  live quotes from IB Gateway (paper port by default)

The IBKR connection is opened read-only: this server has no way to place an order.
"""
import argparse
import asyncio
import json
import time
from aiohttp import WSMsgType, web
from ..market import sim
from .build import SITE
from .engine import Engine, play


class Hub:
    def __init__(self, a):
        self.a, self.clients, self.eng, self.invented = a, set(), None, a.feed == "sim"

    async def send(self, msg):
        s = json.dumps(msg, separators=(",", ":"))
        for w in list(self.clients):
            try:
                await w.send_str(s)
            except (ConnectionError, RuntimeError):
                self.clients.discard(w)

    async def tick(self, last):
        """Send a frame if a new second has closed."""
        e = self.eng
        if e.now <= last:
            return last
        if e.ready():
            await self.send(dict(kind=self.a.feed, symbol=self.a.symbol, invented=self.invented, frame=e.frame(heavy=e.now % 15 == 0 or e.now == last + 1 and self.fresh)))
            self.fresh = False
        elif e.now // 30 != last // 30:
            await self.send(dict(kind=self.a.feed, status=f"Warming up: {e.now // 60} of about 31 minutes of data collected"))
        return e.now

    async def simulated(self):
        seed = 100
        while True:
            x = await asyncio.to_thread(sim.session, 23400, seed)
            self.eng, self.fresh, last = Engine(), True, 0
            t0 = None
            for t in play(x, self.eng):
                if t < 7200:                       # warm up as fast as possible
                    if self.eng.now % 60 == 0 and self.eng.now != last:
                        last = self.eng.now
                        await asyncio.sleep(0)
                    continue
                t0 = t0 or time.time()
                if (d := (t - 7200) / self.a.speed - (time.time() - t0)) > 0.01:
                    await asyncio.sleep(d)
                last = await self.tick(last)
            seed += 1

    async def ibkr(self):
        from ..ibkr.client import Desk
        from ..ibkr.fakegateway import STAND_IN
        k = self.a.clock
        while True:
            try:
                async with Desk(port=self.a.port, client_id=self.a.client_id) as d:
                    self.eng, self.fresh, t0, last = Engine(), True, time.time(), 0
                    said = 0.0
                    self.invented = STAND_IN in d.ib.managedAccounts()
                    await d.stream(self.a.symbol, lambda t, *q: self.eng.quote((t - t0) * k, *q), lambda t, *q: self.eng.trade((t - t0) * k, *q))
                    while d.ib.isConnected():
                        await asyncio.sleep(0.2)
                        self.eng.advance((time.time() - t0) * k)
                        if self.eng.book:
                            last = await self.tick(last)
                        elif time.time() - said > 5:
                            said = time.time()
                            await self.send(dict(kind="ibkr", status=f"Connected, but no {self.a.symbol} quotes yet. US markets trade 9:30 to 16:00 Eastern."))
                print("gateway closed the connection", flush=True)
            except asyncio.CancelledError:
                raise
            except Exception as e:                  # a feed that dies silently looks like a quiet market
                print(f"feed error: {e!r}", flush=True)
                refused = isinstance(e, (OSError, asyncio.TimeoutError))
                await self.send(dict(kind="ibkr", status=f"IB Gateway on port {self.a.port} is not answering. Retrying." if refused else f"Feed stopped: {type(e).__name__}. Retrying."))
                await asyncio.sleep(5)


def app(a):
    hub, w = Hub(a), web.Application()

    async def ws(req):
        # Any page open in the browser can reach this address, but only this server's own page may listen in.
        if req.host.split(":")[0] not in ("127.0.0.1", "localhost") or req.headers.get("Origin", f"http://{req.host}") != f"http://{req.host}":
            raise web.HTTPForbidden()
        s = web.WebSocketResponse(heartbeat=20)
        await s.prepare(req)
        hub.clients.add(s)
        hub.fresh = True
        async for m in s:
            if m.type == WSMsgType.ERROR:
                break
        hub.clients.discard(s)
        return s

    async def start(_):
        w["feed"] = asyncio.create_task(hub.ibkr() if a.feed == "ibkr" else hub.simulated())

    async def stop(_):
        w["feed"].cancel()

    async def index(_):
        return web.FileResponse(SITE / "index.html", headers={"Cache-Control": "no-store"})
    w.router.add_get("/ws", ws)
    w.router.add_get("/", index)
    w.router.add_static("/", SITE)
    w.on_startup.append(start)
    w.on_cleanup.append(stop)
    return w


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--feed", choices=("sim", "ibkr"), default="sim")
    p.add_argument("--symbol", default="SPY")
    p.add_argument("--port", type=int, default=4002, help="IB Gateway port")
    p.add_argument("--client-id", type=int, default=18)
    p.add_argument("--speed", type=float, default=10.0, help="simulated seconds per real second")
    p.add_argument("--clock", type=float, default=1.0, help="for the stand-in gateway only: its speed, so warm-up is quicker to test")
    p.add_argument("--web", type=int, default=8460)
    a = p.parse_args()
    if a.feed == "sim":
        a.symbol = "SIM"
    web.run_app(app(a), host="127.0.0.1", port=a.web, print=lambda *_: print(f"terminal on http://127.0.0.1:{a.web}, feed {a.feed}", flush=True))
