"""The research engine cannot see the future, and its statistics behave on known inputs."""
import numpy as np
import pytest
from northbook.ibkr.rules import Fees
from northbook.lab import daily, registry, stats

rng = np.random.default_rng


def small(seed=0, T=1300):
    g = rng(seed)
    N = daily.N
    base = daily.World(np.ones((T, N)), np.ones((T, N)), g.lognormal(15, .3, (T, N)), np.full(T, 1e-4), (np.arange(T) // 21) % 12)
    on, day = g.normal(0, .004, (T, N)), g.normal(0, .009, (T, N))
    C = 100 * np.cumprod((1 + on) * (1 + day), 0)
    return daily.World(C / (1 + day), C, base.V, base.rf, base.month)


def test_changing_the_future_changes_no_past_decision():
    w = small()
    cut = 1100
    g = rng(9)
    O, C, V = w.O.copy(), w.C.copy(), w.V.copy()
    O[cut + 1:] *= g.lognormal(0, .3, O[cut + 1:].shape); C[cut + 1:] *= g.lognormal(0, .3, C[cut + 1:].shape); V[cut + 1:] *= 5
    a, Wa, ba = daily.run(w, keep=True)
    b, Wb, bb = daily.run(daily.World(O, C, V, w.rf, w.month), keep=True)
    for i in a["ids"]:
        assert np.allclose(Wa[i][:cut + 1], Wb[i][:cut + 1], atol=1e-9), i
        assert np.array_equal(ba[i]["held"][:cut + 1], bb[i]["held"][:cut + 1]), i
        assert not np.allclose(Wa[i][cut + 1:], Wb[i][cut + 1:]) or i in ("N1", "N3", "M1", "G30", "G50", "G70", "H80", "H90"), i


def test_a_strategy_that_peeks_is_caught_by_the_timing():
    """Knowing tomorrow's open-to-open return must be worth a fortune; knowing yesterday's, nothing."""
    w = small(3)
    peek = np.zeros(w.C.shape); peek[:-2, daily.SPY] = np.sign(w.oo[1:-1, daily.SPY])
    late = np.zeros(w.C.shape); late[1:, daily.SPY] = np.sign(w.oo[:-1, daily.SPY])
    f = lambda W: stats.sharpe(daily.execute(W, w.O, w.rf, daily.HALF, 1e5, 0., 0.)[0]) * 15.87
    assert f(peek) > 10 and abs(f(late)) < 1.5


def test_fee_kernel_equals_the_published_schedule():
    f = Fees("tiered")
    for n in (1, 40, 100, 101, 5000):
        for px in (3., 25., 600.):
            for sell in (False, True):
                assert daily._fee(float(n), px, sell) == pytest.approx(float(f.order(n, px, sell)), rel=1e-9)


def test_buy_and_hold_has_no_alpha():
    w = small(4)
    W = np.zeros(w.C.shape); W[:, daily.SPY] = 1
    g, c, _ = daily.execute(W, w.O, w.rf, daily.HALF, 1e5, .01, 0.)
    a = daily.beta_adjust(g - c, w.mkt)[300:]
    assert abs(a.mean()) * 252 < .01 and a.std() < .1 * w.mkt.std()


def test_fake_worlds_keep_risk_and_lose_drift():
    w = small(5)
    f = daily.fake_world(w, 1)
    assert np.allclose(f.r[1:].std(0), w.r[1:].std(0), rtol=.06)
    t = [daily.fake_world(w, s).r[1:, 0].mean() / w.r[1:, 0].std() * np.sqrt(len(w.r)) for s in range(200)]
    assert abs(np.mean(t)) < .25


def test_psr_dsr_pbo():
    x = rng(6).normal(0, 1, (400, 2000))
    p = [stats.psr(c) for c in x.T]
    assert np.mean(np.array(p) > .95) == pytest.approx(.05, abs=.015)
    best = []
    for s in range(150):
        R = rng(100 + s).normal(0, .01, (1500, 30))
        sr = stats.sharpe(R)
        best.append(stats.dsr(R[:, sr.argmax()], sr))
    assert np.mean(np.array(best) > .95) < .06                      # best of 30 worthless trials rarely fools it
    R = rng(7).normal(0, .01, (1500, 30))
    assert .3 < np.mean([stats.pbo(rng(s).normal(0, .01, (600, 20)))[0] for s in range(40)]) < .7
    R[:, 3] += .003
    assert stats.pbo(R)[0] < .02 and stats.dsr(R[:, 3], stats.sharpe(R)) > .99


def test_sharpe_interval_covers():
    hit = 0
    for s in range(120):
        x = rng(s).normal(.05, 1, 1000)
        lo, hi = stats.sharpe_interval(x, n=400, seed=s)
        hit += lo < .05 * 252 ** .5 < hi
    assert hit / 120 > .88


def test_registry_is_fixed():
    ids = [i for i, *_ in registry.DAILY]
    assert len(ids) == len(set(ids)) and len(registry.digest()) == 12


def test_the_last_position_is_closed_and_charged():
    O = np.full((6, 1), 100.0)
    W = np.ones((6, 1))
    g, c, held = daily.execute(W, O, np.zeros(6), np.zeros(1), 100_000.0, 0.0, 0.0)
    assert held[-1, 0] == 0 and held[-2, 0] == 1000
    assert c[1] > 0 and c[-1] > c[1] and np.count_nonzero(c) == 2      # selling also pays the regulatory fees
