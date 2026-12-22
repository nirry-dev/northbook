"""Reference numbers from the Python lab for the desktop app's tests (app/tests/parity.json).

  python tests/export_parity.py
"""
import json
import math
import sys
from concurrent.futures import ProcessPoolExecutor
from pathlib import Path

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT))
from northbook.ibkr import rules                       # noqa: E402
from northbook.lab import book                         # noqa: E402
from northbook.market import sim                       # noqa: E402
from northbook.models import almgren                   # noqa: E402
from northbook.terminal import engine                  # noqa: E402

F = lambda a: [float(v) for v in np.asarray(a, float).ravel()]


def tape(seed, T, coupling=1.0, shock=None, orders=None):
    p = sim.Params(coupling=coupling, **({"shock": shock} if shock else {}))
    x = sim.session(T, seed, p, orders=orders)
    i = np.r_[np.arange(0, x.t.size, 499), x.t.size - 1]
    cols = [x.t, x.kind, x.pb, x.qb, x.pa, x.qa, x.size, x.fair, x.regime]
    return dict(seed=seed, T=T, coupling=coupling, shock=list(shock) if shock else None, orders=[list(o) for o in orders or []], n=int(x.t.size),
                at=[int(v) for v in i], rows=[[float(c[j]) for c in cols] for j in i], fills=[F(f) for f in x.fills] if orders else [])


def snap(e):
    sh, g, h, m, l = e.shadow, e.garch, e.hawkes, e.hmm, e.level
    return dict(t=e.now, x=e.x, p=e.p, var=e.var, state=F(e.state), w=F(e.w), r2=e.fit.get("r2", 0.0), k=e.k, cap=float(e.cap), es=float(e.mc["es"]), es_se=float(e.mc["se"]),
                level=[l.q, l.r], garch=[g.omega, g.alpha, g.beta, g.mean], hmm=[F(m.mu), F(m.var), F(m.A)], hawkes=[F(h.mu), F(h.alpha), h.beta, h.branching, e.fit["hawkes_mean"]],
                ofi=[e.ofi["beta"], e.ofi["se"], e.ofi["r2"], e.ofi["r2_next"]], kyle=[e.kyle["lam"], e.kyle["se"], e.kyle["r2"]],
                quotes=[e.quotes["r"], e.quotes["bid"], e.quotes["ask"], e.quotes["half"], e.quotes["alpha"]], maker=[sh.q, sh.cash, sh.fees, len(sh.fills)],
                edge=[e.edge.m, e.edge.scale, e.edge.a, float(e.edge.p_positive), float(e.edge.size())], sale=[e.ac["X"], e.ac["sold"], e.ac["cash"], e.ac["s"].cost, e.ac["s"].sd])


def live(a):
    seed, T, ats = a
    e, out = engine.Engine(), []
    left = list(ats)
    for t in engine.play(sim.session(T, seed), e, T):
        if left and e.now >= left[0] and e.ready():
            out.append(snap(e))
            left.pop(0)
    return dict(seed=seed, T=T, snaps=out)


def main():
    with ProcessPoolExecutor(6) as ex:
        runs = list(ex.map(live, [(s, 5400.0, [1861, 1950, 2400, 3601, 5000, 5390]) for s in (2082, 7, 11, 23, 42, 100)]))
    f = rules.Fees
    fees = []
    for tiered in (True, False):
        for n, px in ((1, 50.0), (100, 20.0), (100, 680.0), (5000, 3.0), (400, 0.05)):
            for sell in (False, True):
                fees.append([tiered, n, px, sell, float(f(plan="tiered" if tiered else "fixed").order(n, px, sell))])
    s = almgren.schedule(600, 1200, 40, 3.3466, 2.4979, book.almgren_urgency(600, 1200, 3.3466, 2.4979))
    out = dict(tapes=[tape(2082, 3600.0), tape(3, 1200.0, 0.0), tape(5003, 2100.0, 1.0, (600., 900., .2, .2, -25., 4.), [(300.0 + 30 * k, -15.0) for k in range(40)])],
               live=runs, fees=fees, schedule=dict(hold=F(s.hold), cost=float(s.cost), sd=float(s.sd)))
    (ROOT / "app" / "tests" / "parity.json").write_text(json.dumps(out))
    print([len(r["snaps"]) for r in runs], [t["n"] for t in out["tapes"]])


if __name__ == "__main__":
    main()
