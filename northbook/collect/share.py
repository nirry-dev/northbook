"""Cut IEX's recorded days down to files small enough to share, with IEX's credit line attached.

  python -m northbook.collect.share 20261214 20261215

For each day: every symbol's summary, the best quote and trading of 32 symbols for every second of the session,
and each of their trades. Full tapes of a few funds can be replayed on the app's desk.
"""
import shutil
import sys
import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.compute as pc
import pyarrow.parquet as pq
from .iex import CREDIT, OUT as IEX, SYMBOLS
from .public import OPEN, ROOT, note
from .tape import OUT as TAPES

LINK = "https://www.iex.io/legal/hist-data-terms"
TERMS = f"{CREDIT} {LINK}"
SOURCE = "https://www.iex.io/products/equities/market-data-connectivity/pcaps"
REPLAY = ("TLT", "XLF")                                # and SPY, five times their size, for the last day asked for
OPENS, SECONDS = 34200, 23400


def write(d, f, what):
    f.parent.mkdir(parents=True, exist_ok=True)
    t = pa.Table.from_pandas(d, preserve_index=False).replace_schema_metadata({"credit": CREDIT, "terms": LINK})
    pq.write_table(t, f, compression="zstd", compression_level=15)
    note(f, what=what, source=SOURCE, terms=TERMS)
    print(f"{f.relative_to(ROOT)}: {len(d):,} rows, {f.stat().st_size / 1e6:.1f} MB")


def clock(ns, day):
    """Seconds after 9:30 in New York."""
    start = pd.Timestamp(f"{day[:4]}-{day[4:6]}-{day[6:]} 09:30", tz="America/New_York").value
    return (ns - start) / 1e9


def codes(col):
    """A column of symbols as numbers into SYMBOLS."""
    d = pc.dictionary_encode(col).unify_dictionaries().combine_chunks()
    d = d.chunk(0) if isinstance(d, pa.ChunkedArray) else d
    return np.array([SYMBOLS.index(x) for x in d.dictionary.to_pylist()], "i1")[d.indices.to_numpy()]


def seconds(day):
    q = pq.read_table(IEX / f"{day}_quotes.parquet")
    qs, qt = codes(q["s"]), clock(q["t"].to_numpy(), day)
    q = {k: q[k].to_numpy() for k in ("bid", "ask", "bq", "aq")}
    t = pq.read_table(IEX / f"{day}_trades.parquet")
    t = t.drop(["s"]).to_pandas().assign(s=codes(t["s"]))
    t["at"] = clock(t.t.to_numpy(), day)
    out, ends = [], np.arange(1, SECONDS + 1)
    for i, sym in enumerate(SYMBOLS):
        k = np.flatnonzero(qs == i)
        if not len(k):
            continue
        at = np.searchsorted(qt[k], ends, side="left") - 1               # the quote standing when the second ends
        j = k[np.maximum(at, 0)]
        x = t[(t.s == i) & (t["at"] >= 0) & (t["at"] < SECONDS)]
        b = x["at"].to_numpy().astype(int)
        v = np.bincount(b, x.q, SECONDS)
        d = pd.DataFrame(dict(symbol=sym, second=ends, bid=q["bid"][j] / 1e4, ask=q["ask"][j] / 1e4, bid_size=q["bq"][j], ask_size=q["aq"][j],
                              volume=v.astype("i4"), trades=np.bincount(b, minlength=SECONDS).astype("i4"), vwap=np.divide(np.bincount(b, x.q * x.px / 1e4, SECONDS), v, out=np.full(SECONDS, np.nan), where=v > 0)))
        d.loc[at < 0, ["bid", "ask", "bid_size", "ask_size"]] = 0
        out.append(d.astype({c: "f4" for c in ("bid", "ask", "vwap")} | {c: "i4" for c in ("second", "bid_size", "ask_size")}))
    return pd.concat(out).assign(symbol=lambda d: d.symbol.astype("category")), t


def main():
    for day in sys.argv[1:]:
        folder = OPEN / "iex" / day
        write(pd.read_parquet(IEX / f"{day}_all.parquet"), folder / "every_symbol.parquet", "One row for each symbol traded on IEX that day")
        s, t = seconds(day)
        write(s, folder / "seconds.parquet", "IEX's best quote and its trading for 32 symbols, each second from 9:30 to 16:00 New York time")
        t = pd.DataFrame(dict(symbol=pd.Categorical.from_codes(t.s, SYMBOLS), time=pd.to_datetime(t.t, utc=True), price=(t.px / 1e4).astype("f4"), shares=t.q, flags=t["flags"]))
        write(t, folder / "trades.parquet", "Every IEX trade in 32 symbols, with the exchange's sale-condition flags")
        for sym in (*REPLAY, *["SPY"] * (day == sys.argv[-1])):
            f = folder / f"{sym}_{day}.nbt"
            shutil.copyfile(TAPES / f.name, f)
            note(f, what=f"Every IEX quote and trade in {sym}, to replay on the app's desk", source=SOURCE, terms=TERMS)


if __name__ == "__main__":
    main()
