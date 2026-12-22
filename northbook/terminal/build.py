"""Write what the terminal page reads: site/lab.json (results) and site/tape.json (a recorded session).

  python -m northbook.terminal.build
"""
import json
import time
import numpy as np
from ib_async import Stock
from ..ibkr import rules
from ..ibkr.pacing import backfill_hours
from ..lab.prices import ROOT
from ..market import sim
from ..models import kyle
from ..real import report
from .engine import Engine, play

SITE = ROOT / "site"

FEEDS = [   # model, IBKR request, what it supplies
    ("Monte Carlo", "reqHistoricalData", "30-second bars, and fills for position"),
    ("GARCH", "reqHistoricalData", "30-second and daily bars"),
    ("Hidden Markov", "reqHistoricalData", "one-minute volatility"),
    ("Hawkes", "reqTickByTickData Last", "time and size of every trade"),
    ("Bayes", "reqExecutions", "the account's own fills"),
    ("Kalman", "reqTickByTickData Last", "trade prices"),
    ("Kyle", "reqTickByTickData Last", "signed volume"),
    ("Order-flow imbalance", "reqTickByTickData BidAsk", "best bid and ask with sizes"),
    ("Avellaneda-Stoikov", "reqTickByTickData BidAsk", "quotes, then placeOrder (paper)"),
    ("Almgren-Chriss", "placeOrder", "limit slices (paper)"),
]


def guard_cases():
    """Sample orders put through the real guard, so the page shows its actual answers."""
    c = lambda s, cur, prim, exch="SMART", cid=1, sec="STK": Stock(s, exch, cur, primaryExchange=prim, conId=cid) if sec == "STK" else None
    paper, live = rules.Guard(4002, "DU1234567"), rules.Guard(4001, "U1234567")
    tfsa = rules.Guard(4002, "DU1234567", "tfsa")
    cases = [("Buy 20 SPY", "US-listed ETF, paper account", paper, c("SPY", "USD", "ARCA"), "BUY", 20, 600.0),
             ("Buy 50 SHOP in US dollars", "Nasdaq listing of a Canadian company", paper, c("SHOP", "USD", "NASDAQ"), "BUY", 50, 150.0),
             ("Buy 50 SHOP in Canadian dollars", "Toronto listing", paper, c("SHOP", "CAD", "TSE"), "BUY", 50, 200.0),
             ("Buy 100 DLR.U", "US dollars, but listed in Toronto", paper, c("DLR.U", "USD", "TSE"), "BUY", 100, 10.0),
             ("Sell 20 SPY short", "in a TFSA", tfsa, c("SPY", "USD", "ARCA"), "SELL", 20, 600.0),
             ("Buy 20 SPY", "live account", live, c("SPY", "USD", "ARCA"), "BUY", 20, 600.0)]
    out = []
    for name, note, g, k, side, q, px in cases:
        try:
            g.check(k, side, q, px)
            out.append(dict(order=name, note=note, sent=True, why="Passes every check"))
        except rules.OrderRefused as e:
            out.append(dict(order=name, note=note, sent=False, why=str(e)))
    return out


def costs():
    """Round-trip cost in basis points on US$10,000 of a US$100 ETF, by plan and currency route."""
    n, px = 100, 100.0
    out = []
    for plan in ("tiered", "fixed"):
        f = rules.Fees(plan)
        trade = float(f.order(n, px, False)) + float(f.order(n, px, True))
        for how, label in (("none", "US dollars already held"), ("idealpro", "convert at spot"), ("auto", "automatic conversion")):
            fx = 0.0 if how == "none" else 2 * rules.convert_currency(n * px, how)
            out.append(dict(plan=plan, route=label, trade=round(trade, 2), fx=round(fx, 2), bp=round((trade + fx) / (n * px) * 1e4, 2)))
    return out


def audit(a):
    """The parts of the independent audit the page quotes."""
    d = a["g50"]["decomposition"]
    return dict(checks=len(a["checks"]), failed=a["disagreements"], pbo=a["pbo_sensitivity"]["only_positive_research_sharpe"], positive=a["pbo_sensitivity"]["n_positive"],
                timing=d["timing_vs_constant_exposure_sharpe"], out=d["net_sum_days_out_of_spy"] / d["net_sum"], days_out=d["days_out"], raw=a["g50"]["unhedged_sharpe"], spy=a["g50"]["spy_sharpe"])


def real():
    """What came of the same models and ideas on real prices."""
    r = report.build()
    first = r["sections"][0]["rows"][0]
    assert "forecast" in first["claim"] and first["verdict"] == "holds" and first["result"].startswith("It explained")
    return dict(answer=r["answer"], forecast=f"On recorded quotes of real funds it{first['result'][2:]}.")


def lab():
    d = json.loads((ROOT / "runs" / "daily.json").read_text())
    b = json.loads((ROOT / "runs" / "book.json").read_text())
    s = kyle.sequential(1, 1, 10)
    a = ROOT / "runs" / "audit.json"
    return dict(daily=d, book=b, feeds=FEEDS, guard=guard_cases(), costs=costs(), backfill=round(backfill_hours(1_000_000, "BID_ASK"), 1),
                kyle=dict(lam=[round(float(v), 4) for v in s.lam], left=[round(float(v), 4) for v in s.sigma]),
                audit=audit(json.loads(a.read_text())) if a.exists() else None, real=real(), built=time.strftime("%Y-%m-%d"))


def tape(seed=2082, warm=7200, seconds=1800, heavy=15):
    x = sim.session(warm + seconds + 5, seed)
    e, out, last = Engine(), [], warm
    head = None
    for _ in play(x, e, warm + seconds + 1):
        if e.now > last:
            last = e.now
            if head is None:                                  # a few minutes of history so the charts open full
                S = e.S
                g = lambda k, d, n=240: [round(float(S[k][i]), d) if S[k][i] == S[k][i] else None for i in range(-n, 0)]
                head = dict(mid=g("mid", 1), px=g("px", 0), lv=g("level", 2), lb=g("lb", 2), ls=g("ls", 2), of=g("ofi", 0), al=g("alpha", 3),
                            bars=[round(float(v), 1) for v in e.bars[-120:]], sig=[round(float(v) ** .5, 2) for v in e.garch.variances(np.array(e.bars))[-121:-1]],
                            reg=[[round(float(v), 2) for v in p] for p in e.hmm.filter(np.array(e.rv))[-60:]], pnl0=[round(e.shadow.cash + e.shadow.q * S["mid"][-1], 1), round(e.shadow.fees, 1)])
            out.append(e.frame(heavy=(len(out) % heavy == 0)))
    return dict(kind="simulated", seed=seed, head=head, frames=out)


def main():
    SITE.mkdir(exist_ok=True)
    t = time.time()
    (SITE / "lab.json").write_text(json.dumps(lab(), separators=(",", ":")))
    T = tape()
    (SITE / "tape.json").write_text(json.dumps(T, separators=(",", ":")))
    f = T["frames"][-1]
    print(f"lab {(SITE / 'lab.json').stat().st_size / 1e3:.0f} kB, tape {(SITE / 'tape.json').stat().st_size / 1e6:.2f} MB, {len(T['frames'])} frames, {time.time() - t:.0f}s")
    print({k: f[k] for k in ("t", "mid", "pg", "pn", "nf", "ed", "P", "cap", "sg", "ac")})


if __name__ == "__main__":
    main()
