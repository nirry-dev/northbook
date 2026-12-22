"""Record Kraken's public order books and trades as they happen. No account and no key.

  python -m northbook.collect.kraken --hours 12

Kraken's Canadian terms allow its content only "for your own benefit", so recordings stay in data/kraken on
this computer and are never published. Each line is the time it arrived here (ns) and the message as sent.
"""
import argparse
import asyncio
import datetime as dt
import gzip
import json
import pathlib
import time
import zlib
from websockets.asyncio.client import connect
from websockets.exceptions import WebSocketException

URL = "wss://ws.kraken.com/v2"
OUT = pathlib.Path(__file__).resolve().parents[2] / "data" / "kraken"
PAIRS = ["BTC/CAD", "BTC/USD", "ETH/CAD", "ETH/USD", "SOL/USD", "XRP/USD", "SOL/CAD", "XRP/CAD", "USDC/CAD"]


class Tape:
    """One gzip file an hour, flushed every few seconds so that a crash loses little."""

    def __init__(self, folder):
        self.folder, self.hour, self.f, self.flushed, self.lines = folder, None, None, 0.0, 0
        folder.mkdir(parents=True, exist_ok=True)

    def write(self, raw):
        now = time.time_ns()
        hour = dt.datetime.fromtimestamp(now / 1e9, dt.timezone.utc).strftime("%Y%m%d_%H")
        if hour != self.hour:
            self.close()
            self.hour, self.f = hour, gzip.open(self.folder / f"{hour}.jsonl.gz", "ab", compresslevel=6)
        self.f.write(b"%d %s\n" % (now, raw.encode()))
        self.lines += 1
        if now / 1e9 - self.flushed > 5:
            self.f.flush(zlib.Z_SYNC_FLUSH)
            self.flushed = now / 1e9

    def close(self):
        if self.f:
            self.f.close()
            self.f = None


async def listen(until, write, pairs=PAIRS, url=URL, say=print):
    """Hand every message to `write`, and reconnect when the line drops."""
    wait = 1
    while time.time() < until:
        try:
            async with connect(url, max_size=None, open_timeout=15, ping_interval=20) as ws:
                for p in (dict(channel="instrument"), dict(channel="book", symbol=pairs, depth=10), dict(channel="ticker", symbol=pairs, event_trigger="bbo"),
                          dict(channel="trade", symbol=pairs, snapshot=False)):
                    await ws.send(json.dumps(dict(method="subscribe", params=p)))
                say(f"{dt.datetime.now():%H:%M:%S} connected", flush=True)
                while time.time() < until:
                    write(await asyncio.wait_for(ws.recv(), 15))                   # Kraken sends a heartbeat every second
                    wait = 1
        except (OSError, asyncio.TimeoutError, WebSocketException) as e:
            write(json.dumps(dict(channel="gap", why=type(e).__name__)))
            say(f"{dt.datetime.now():%H:%M:%S} {type(e).__name__}: {e}; again in {wait} s", flush=True)
            await asyncio.sleep(wait)
            wait = min(2 * wait, 60)


async def record(until, folder=OUT, **how):
    tape = Tape(folder)
    try:
        await listen(until, tape.write, **how)
    finally:
        tape.close()
    return tape.lines


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("--hours", type=float, default=1.0)
    a = p.parse_args()
    print(asyncio.run(record(time.time() + 3600 * a.hours)), "messages")
