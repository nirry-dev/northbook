"""IBKR's published request limits, enforced before a request is sent.

Bars of 30 seconds or less and historical ticks: no identical request within 15 s,
fewer than 6 in 2 s for one contract and data type, at most 60 in 10 min, with
BID_ASK counted twice. Tick streams: 5% of market-data lines (5 on a default
account of 100) and 15 s between two on the same instrument.
"""
import asyncio
import time
from collections import deque


class Pacer:
    def __init__(self, clock=time.monotonic, sleep=asyncio.sleep, scale=1.0):
        self.clock, self.sleep, self.scale = clock, sleep, scale     # scale < 1 only for the fake gateway
        self.sent = deque()          # (time, weight)
        self.same = {}               # full request -> last time
        self.burst = {}              # (contract, data type) -> recent times
        self.waited = 0.0
        self._lock = asyncio.Lock()

    def delay(self, key, what, now):
        s = self.scale
        w = 2 if what.upper() == "BID_ASK" else 1
        while self.sent and now - self.sent[0][0] >= 600 * s:
            self.sent.popleft()
        d = self.same.get(key, -1e18) + 15 * s - now
        q = self.burst.setdefault((key[0], what), deque())
        while q and now - q[0] >= 2 * s:
            q.popleft()
        if len(q) >= 5:
            d = max(d, q[-5] + 2 * s - now)
        over = sum(x for _, x in self.sent) + w - 60
        for t, x in self.sent:
            if over <= 0:
                break
            over -= x
            d = max(d, t + 600 * s - now)
        return max(0.0, d), w

    async def wait(self, contract_id, what, *rest):
        """Call right before a small-bar or tick request."""
        key = (contract_id, what, *rest)
        async with self._lock:
            while (d := self.delay(key, what, self.clock())[0]) > 0:
                self.waited += d
                await self.sleep(d + 1e-3)
            now = self.clock()
            self.sent.append((now, 2 if what.upper() == "BID_ASK" else 1))
            self.same[key] = now
            self.burst[(contract_id, what)].append(now)


def backfill_hours(n_ticks, what="TRADES"):
    """How long IBKR's limits make a historical tick download take (1,000 ticks a request)."""
    return n_ticks / 1000 * (2 if what == "BID_ASK" else 1) / 60 * 10 / 60
