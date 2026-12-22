"""The simulator has the statistical shape it claims, and nothing leaks in when the link is cut."""
import numpy as np
from northbook.market import sim
from northbook.models import hawkes, kyle, ofi


def test_book_is_always_valid():
    x = sim.session(23400, 1)
    assert (x.pa > x.pb).all() and (x.qb > 0).all() and (x.qa > 0).all() and (np.diff(x.t) >= 0).all()
    assert 80_000 < x.t.size < 600_000


def test_flow_is_hawkes_when_regime_is_fixed():
    x = sim.session(23400, 2, sim.Params(hazard=(0, 0, 0, 0), coupling=0), regime=1)
    k = x.kind <= 1
    h = hawkes.fit(x.t[k], x.kind[k].astype(int), 23400, 2)
    assert np.allclose(h.mu, .22, atol=.03) and abs(h.beta - 2) < .25 and abs(h.branching - .57) < .05


def test_impact_emerges():
    x = sim.session(23400, 3)
    e = ofi.events(x.pb, x.qb, x.pa, x.qa)
    b = (x.t // 10).astype(int)
    o = np.bincount(b, e)
    last = np.r_[np.flatnonzero(np.diff(b)), b.size - 1]
    dp = np.diff(np.r_[x.mid[0], x.mid[last]])
    s = ofi.study(o[b[last]], dp)
    assert s["r2"] > .4 and s["beta"] > 10 * s["se"]      # explains the same interval
    assert s["r2_next"] < .1                              # and barely the next one
    v = np.bincount(b, np.where(x.kind == 0, x.size, 0) - np.where(x.kind == 1, x.size, 0))
    assert kyle.estimate(v[b[last]], dp)[0] > 0


def test_injected_orders_pay_impact():
    cost = lambda lots: np.mean([sim.session(400, s, orders=[(300, lots)]).fills[0, 1]
                                 - sim.session(300, s).pa[-1] for s in range(200)])
    assert cost(5) < cost(60) and cost(60) > 1
