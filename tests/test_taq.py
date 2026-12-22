"""The reader of NYSE's Daily TAQ samples against plain string handling, on made-up lines."""
import gzip
import numpy as np
import pandas as pd
from northbook.collect import nyse

DAY = "20260701"
NBBO = ("Time|Exchange|Symbol|Bid_Price|Bid_Size|Offer_Price|Offer_Size|Quote_Condition|Sequence_Number|National_BBO_Ind|FINRA_BBO_Indicator|FINRA_ADF_MPID_Indicator|Quote_Cancel_Correction|"
        "Source_Of_Quote|Best Bid Quote Condition|Best_Bid_Exchange|Best_Bid_Price|Best_Bid_Size|Best_Bid_FINRA_Market_Maker_ID|Best_Offer_Quote_Condition|Best_Offer_Exchange|Best_Offer_Price|"
        "Best_Offer_Size|Best_Offer_FINRA_Market_Maker_ID|LULD_Indicator|LULD_NBBO_Indicator|SIP_Generated_Message_Identifier|Participant_Timestamp|FINRA_ADF_Timestamp|Security_Status_Indicator")
TRADE = ("Time|Exchange|Symbol|Sale Condition|Trade Volume|Trade Price|Trade Stop Stock Indicator|Trade Correction Indicator|Sequence Number|Trade Id|Source of Trade|Trade Reporting Facility|"
         "Participant Timestamp|Trade Reporting Facility TRF Timestamp|Trade Through Exempt Indicator")
SYMBOLS = ["A", "AA", "SPY", "SPYX", "TLT", "TLT PR", "VERYLONGNAMED"]


def clock(ns):
    s, ns = divmod(ns, 10**9)
    return f"{s // 3600:02}{s // 60 % 60:02}{s % 60:02}{ns:09}"


def money(v):
    """1/10000 dollars the way the files write it: 615, 615.5, 0.0123."""
    return f"{v / 1e4:.4f}".rstrip("0").rstrip(".")


def read(tmp_path, kind, head, lines):
    z = gzip.compress("\n".join([head, *lines, ""]).encode())
    facts = nyse.collect(DAY, kind, [z[i:i + 1001] for i in range(0, len(z), 1001)], tmp_path, ["TLT", "SPY"], say=lambda *a, **k: None)
    assert facts["odd_lines"] == facts["left_over"] == 0 and facts["lines"] == len(lines)
    d = pd.read_parquet(tmp_path / f"{DAY}_{kind}.parquet")
    d["t"] -= pd.Timestamp("2026-07-01", tz="America/New_York").value
    return d, facts


def test_quotes(tmp_path):
    g, lines, want = np.random.default_rng(1), [], []
    for s in SYMBOLS:
        for t in np.sort(g.integers(34000 * 10**9, 58000 * 10**9, 3000)):
            bid = int(g.integers(1, 9_000_000))
            ask, bq, aq = bid + int(g.integers(0, 5)) * 100, int(g.integers(0, 10**6)), int(g.integers(0, 99))
            lines.append(f"{clock(int(t))}|T|{s}|1.11|1|2.22|2|R|77|G||||C|R|T|{money(bid)}|{bq}||R|P|{money(ask)}|{aq}|||||{clock(int(t))}|| ")
            if s in ("SPY", "TLT") and 34200 * 10**9 <= t < 57600 * 10**9:
                want.append((int(t), s, bid, ask, bq, aq))
    d, _ = read(tmp_path, "quotes", NBBO, lines)
    assert len(want) > 4000 and list(zip(d.t, d.s.astype(str), d.bid, d.ask, d.bq, d.aq)) == want


def test_trades(tmp_path):
    g, lines, want, out = np.random.default_rng(2), [], [], 0
    for s in SYMBOLS:
        for t in np.sort(g.integers(34000 * 10**9, 58000 * 10**9, 3000)):
            px, q, ex = int(g.integers(1, 9_000_000)), int(g.integers(1, 10**6)), "DTPQ"[g.integers(4)]
            cond = ["    ", " F I", "@   ", "@F I", " E  ", " O  ", "@ T ", "   7", "@4 W"][g.integers(9)]
            fix = "00" if g.random() < .95 else "08"
            lines.append(f"{clock(int(t))}|{ex}|{s}|{cond}|{q}|{money(px)}{'37' if px % 10 else ''}|N|{fix}|5|123|C|N|{clock(int(t))}||0")
            if s in ("SPY", "TLT") and 34200 * 10**9 <= t < 57600 * 10**9:
                if fix == "00" and not set(cond) - set(" @EFI"):
                    want.append((int(t), s, px, q, int(ex == "D")))
                else:
                    out += 1
    d, facts = read(tmp_path, "trades", TRADE, lines)
    assert len(want) > 2000 and list(zip(d.t, d.s.astype(str), d.px, d.q, d["flags"])) == want
    assert facts["left_out"] == out
