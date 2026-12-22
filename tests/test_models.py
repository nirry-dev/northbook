"""Each model against an answer known before the code runs."""
import itertools
import math
import numpy as np
import pytest
from scipy import optimize, stats
from northbook.models import montecarlo, garch, hmm, hawkes, bayes, kalman, kyle, ofi, avellaneda, almgren

rng = lambda s=0: np.random.default_rng(s)


# 1 Monte Carlo ------------------------------------------------------------
def test_es_matches_closed_forms():
    x = rng(1).standard_normal(2_000_000)
    es, var, se = montecarlo.es_var(x)
    assert abs(es - montecarlo.normal_es(1)) < 4 * se and abs(var - stats.norm.ppf(.975)) < .01
    t = rng(2).standard_t(5, 2_000_000)
    es, _, se = montecarlo.es_var(t)
    assert abs(es - montecarlo.student_es(1, 5)) < 4 * se


def test_es_is_the_mean_of_the_worst_m():
    assert montecarlo.es_var(np.arange(1, 201))[0] == pytest.approx(np.mean([200, 199, 198, 197, 196]))


def test_es_standard_error_is_honest():
    es = [montecarlo.es_var(rng(s).standard_normal(4000)) for s in range(400)]
    assert np.std([e[0] for e in es]) == pytest.approx(np.mean([e[2] for e in es]), rel=.15)


def test_fhs_variance_matches_garch_forecast():
    g = garch.Garch(.05, .08, .90, 0, 1, 0)
    p = montecarlo.fhs_paths(.05, .08, .90, 4.0, rng(3).standard_normal(50_000), 20, 200_000, rng(4))
    assert p[:, -1].var() == pytest.approx(g.forecast(4.0, 20).sum(), rel=.02)


def test_kupiec_size():
    pv = [montecarlo.kupiec(rng(s).binomial(1000, .025), 1000, .025) for s in range(2000)]
    assert .03 < np.mean(np.array(pv) < .05) < .08


# 2 GARCH ------------------------------------------------------------------
def test_garch_recovers_planted_parameters():
    fits = [garch.fit(garch.simulate(.02, .08, .90, 6000, rng(s))) for s in range(12)]
    assert np.mean([f.alpha for f in fits]) == pytest.approx(.08, abs=.01)
    assert np.mean([f.beta for f in fits]) == pytest.approx(.90, abs=.015)


def test_garch_agrees_with_arch_package():
    arch = pytest.importorskip("arch")
    r = garch.simulate(.02, .08, .90, 5000, rng(5))
    ref = arch.arch_model(r, mean="Constant", rescale=False).fit(disp="off")
    m = garch.fit(r)
    assert m.alpha == pytest.approx(ref.params["alpha[1]"], abs=.006)
    assert m.beta == pytest.approx(ref.params["beta[1]"], abs=.01)
    assert abs(m.loglik - ref.loglikelihood) < 2.5


def test_garch_variance_is_causal():
    r = garch.simulate(.02, .08, .90, 500, rng(6))
    m = garch.fit(r)
    r2 = r.copy(); r2[300:] *= 9
    assert np.array_equal(m.variances(r)[:301], m.variances(r2)[:301])


# 3 HMM --------------------------------------------------------------------
def test_hmm_forward_equals_brute_force():
    x = rng(7).normal(size=7)
    m = hmm.HMM(np.array([-1., 0, 1]), np.array([.5, 1, 2]), np.array([[.8, .1, .1], [.2, .7, .1], [.1, .3, .6]]),
                np.array([.5, .3, .2]), 0)
    b = stats.norm.pdf(x[:, None], m.mu, np.sqrt(m.var))
    tot, last = 0, np.zeros(3)
    for z in itertools.product(range(3), repeat=7):
        p = m.pi[z[0]] * b[0, z[0]] * np.prod([m.A[z[t - 1], z[t]] * b[t, z[t]] for t in range(1, 7)])
        tot += p; last[z[-1]] += p
    assert m.score(x) == pytest.approx(math.log(tot), abs=1e-10)
    assert np.allclose(m.filter(x)[-1], last / tot)
    p = m.filter(x[:-1])[-1]
    assert np.allclose(m.step(p, x[-1]), last / tot)


def test_hmm_finds_planted_regimes():
    A = np.array([[.98, .015, .005], [.02, .96, .02], [.01, .04, .95]])
    x, z = hmm.simulate([0, 0, 0], [.25, 1., 9.], A, 8000, rng(8))
    m = hmm.fit(x)
    assert np.allclose(np.sqrt(m.var), [.5, 1, 3], rtol=.12)
    assert (m.filter(x).argmax(1) == z).mean() > .80
    assert np.diag(m.A).min() > .9


# 4 Hawkes -----------------------------------------------------------------
def test_hawkes_recovers_and_passes_time_rescaling():
    t, _ = hawkes.simulate(.8, [[1.2]], 2.0, 8000, 9)
    h = hawkes.fit(t, T=8000)
    assert h.mu[0] == pytest.approx(.8, rel=.08) and h.beta == pytest.approx(2, rel=.1)
    assert h.branching == pytest.approx(.6, abs=.03)
    assert t.size == pytest.approx(.8 * 8000 / (1 - .6), rel=.06)
    assert stats.kstest(h.residuals(t), "expon").pvalue > .01
    poisson = hawkes.Hawkes(np.array([t.size / 8000]), np.zeros((1, 1)), 1., 0, 0)
    assert stats.kstest(poisson.residuals(t), "expon").pvalue < 1e-6     # and the test has teeth


def test_hawkes_survives_batched_arrivals():
    """A gateway delivers trades in packets, so many share a timestamp. The decay must stay finite and near the truth."""
    t, m = hawkes.simulate([.5, .5], [[.9, .3], [.3, .9]], 2.0, 6000, 12)
    h = hawkes.fit(np.floor(t / .02) * .02, m, 6000, 2)
    assert 1.6 < h.beta < 2.5 and .5 < h.branching < .7


def test_hawkes_gradient():
    t, m = hawkes.simulate([.5, .4], [[.6, .2], [.1, .7]], 1.5, 400, 10)
    mu, al, b = np.array([.4, .5]), np.array([[.5, .3], [.2, .4]]), 1.2
    f = lambda v: hawkes._nll_grad(t, m, 400., 2, v[:2], v[2:6].reshape(2, 2), v[6])
    v = np.concatenate([mu, al.ravel(), [b]])
    _, gm, ga, gb = f(v)
    num = optimize.approx_fprime(v, lambda q: f(q)[0], 1e-6)
    assert np.allclose(num, np.concatenate([gm, ga.ravel(), [gb]]), rtol=1e-3, atol=1e-2)


def test_hawkes_two_sided():
    t, m = hawkes.simulate([.5, .5], [[.9, .3], [.1, .9]], 2.0, 12000, 11)
    h = hawkes.fit(t, m, 12000, 2)
    assert np.allclose(h.alpha, [[.9, .3], [.1, .9]], atol=.12)


# 5 Bayes ------------------------------------------------------------------
def test_bayes_sequential_equals_batch_and_grid():
    x = rng(12).normal(.3, 1.2, 60)
    p = bayes.prior_for(1.0)
    one = p
    for v in x:
        one = one.update(v)
    allin = p.update(x)
    assert (one.m, one.k, one.a, one.b) == pytest.approx((allin.m, allin.k, allin.a, allin.b))
    mu, s2 = np.linspace(-2, 2, 1201), np.exp(np.linspace(-3, 3, 901))
    M, V = np.meshgrid(mu, s2)
    lp = (stats.invgamma.logpdf(V, p.a, scale=p.b) + stats.norm.logpdf(M, p.m, np.sqrt(V / p.k))
          - .5 * x.size * np.log(V) - .5 * (((x - x.mean()) ** 2).sum() + x.size * (x.mean() - M) ** 2) / V + np.log(V))
    w = np.exp(lp - lp.max())
    assert allin.p_positive == pytest.approx(w[:, mu > 0].sum() / w.sum(), abs=2e-3)
    assert allin.kelly == pytest.approx((w * M / V).sum() / w.sum(), rel=1e-2)


def test_bayes_interval_covers_when_prior_is_right():
    g, hit = rng(13), 0
    for _ in range(1500):
        v = 1 / g.gamma(3, 1 / 2.)
        mu = g.normal(0, math.sqrt(v / 5))
        lo, hi = bayes.Edge(0, 5, 3, 2).update(g.normal(mu, math.sqrt(v), 30)).interval()
        hit += lo < mu < hi
    assert hit / 1500 == pytest.approx(.95, abs=.017)


def test_bayes_no_edge_no_size():
    assert bayes.prior_for(1).update(rng(14).normal(-.2, 1, 400)).size() == 0


# 6 Kalman -----------------------------------------------------------------
def test_kalman_equals_exact_gaussian_conditioning():
    q, r, n = .3, 1.1, 40
    y = np.cumsum(rng(15).normal(0, q ** .5, n)) + rng(16).normal(0, r ** .5, n)
    x = kalman._level(y, q, r, 0., 2.)[0]
    C = 2. + q * (np.minimum.outer(np.arange(n), np.arange(n)) + 1)
    assert x[-1] == pytest.approx(C[-1] @ np.linalg.solve(C + r * np.eye(n), y), abs=1e-9)


def test_kalman_with_gaps_equals_exact_conditioning():
    q, r, n = .3, 1.1, 40
    y = np.cumsum(rng(35).normal(0, q ** .5, n)) + rng(36).normal(0, r ** .5, n)
    ok = rng(37).random(n) < .6
    y[~ok] = np.nan
    C = 2. + q * (np.minimum.outer(np.arange(n), np.arange(n)) + 1)
    x = C[-1, ok] @ np.linalg.solve(C[np.ix_(ok, ok)] + r * np.eye(ok.sum()), y[ok])
    assert kalman._level(y, q, r, 0., 2.)[0][-1] == pytest.approx(x, abs=1e-9)


def test_kalman_fit_gain_and_white_errors():
    y = np.cumsum(rng(17).normal(0, .5, 20000)) + rng(18).normal(0, 1, 20000)
    m = kalman.fit_level(y)
    assert m.q == pytest.approx(.25, rel=.1) and m.r == pytest.approx(1, rel=.06)
    _, k, e, s = m.run(y)
    assert k[-1] == pytest.approx(m.steady_gain, abs=1e-6)
    z = (e / np.sqrt(s))[50:]
    assert z.std() == pytest.approx(1, abs=.02) and abs(np.corrcoef(z[1:], z[:-1])[0, 1]) < .02


def test_kalman_tracks_moving_hedge_ratio():
    g, n = rng(19), 4000
    b = 1 + .5 * np.sin(np.arange(n) / 600)
    x = 5 + np.cumsum(g.normal(0, .03, n))
    y = b * x + g.normal(0, .02, n)
    q, r = kalman.fit_pair(y, x)
    B = kalman.run_pair(y, x, q, r)[1]
    assert np.abs(B - b)[500:].mean() < .04


# 7 Kyle -------------------------------------------------------------------
def test_kyle_one_auction_and_estimate():
    s = kyle.sequential(2., 3., 1)
    l, b = kyle.one_auction(2., 3.)
    assert s.lam[0] == pytest.approx(l) and s.beta[0] == pytest.approx(b) and s.sigma[1] == pytest.approx(2.)
    f, dp, v = kyle.simulate_auctions(2., 3., 200_000, rng(20))
    lh, se, _ = kyle.estimate(f, v)               # value on flow: the market maker's own regression
    assert abs(lh - l) < 4 * se


def test_kyle_many_auctions_reach_continuous_limit():
    s = kyle.sequential(2., 3., 2000)
    assert s.lam[1000] == pytest.approx(2 / 3, rel=.01)           # l = sv/su, constant
    assert s.sigma[1000] == pytest.approx(2., rel=.01)            # information leaks linearly


def test_kyle_insider_cannot_do_better():
    l, b = kyle.one_auction(2., 3.)
    f = lambda k: -np.mean([(v - l * k * v) * k * v for v in (1., -2., .5)])
    assert optimize.minimize_scalar(f, bounds=(0, 5), method="bounded").x == pytest.approx(b, abs=1e-4)


# 8 OFI --------------------------------------------------------------------
def test_ofi_event_definition():
    pb, qb, pa, qa = map(lambda v: np.array(v, float), ([10, 10, 11, 10], [5, 8, 3, 4], [12, 12, 12, 11], [6, 6, 2, 7]))
    # +3 bid added; bid up by a tick (+3) and ask cut 6->2 (+4); bid down (-3) and ask down (-7)
    assert ofi.events(pb, qb, pa, qa).tolist() == [0, 3, 7, -10]


def test_newey_west_standard_errors_cover():
    g, hit = rng(21), 0
    for _ in range(400):
        e = np.zeros(600); u = g.normal(size=600); x = np.zeros(600); w = g.normal(size=600)
        for t in range(1, 600):
            e[t] = .5 * e[t - 1] + u[t]; x[t] = .5 * x[t - 1] + w[t]
        b, se, *_ = kyle.newey_west(x, .7 * x + e)
        hit += abs(b - .7) < 1.96 * se
    assert hit / 400 > .90


# 9 Avellaneda-Stoikov -----------------------------------------------------
def test_as_skews_against_inventory():
    r, b, a = avellaneda.quotes(100, 5, .1, 4, .5, 1.5)
    assert r == pytest.approx(99.0) and a - b == pytest.approx(.1 * 4 * .5 + 20 * math.log(1 + .1 / 1.5))
    assert avellaneda.quotes(100, 0, .1, 4, .5, 1.5)[0] == 100


def test_as_reproduces_the_2008_experiment():
    p, q = avellaneda.paper_experiment(20000, inventory=True)
    p0, q0 = avellaneda.paper_experiment(20000, inventory=False)
    assert p.mean() == pytest.approx(65, abs=2.5) and p.std() == pytest.approx(6.5, abs=1.)
    assert p0.mean() == pytest.approx(68, abs=2.5) and p0.std() > 1.7 * p.std() and q0.std() > 2 * q.std()


def test_as_k_estimate():
    assert avellaneda.estimate_k(rng(22).exponential(1 / 1.5, 100_000)) == pytest.approx(1.5, rel=.02)


# 10 Almgren-Chriss --------------------------------------------------------
def test_ac_beats_every_other_schedule_numerically():
    a = dict(sigma=.9, eta=2.5e-6, gamma=2.5e-7)
    s = almgren.schedule(1e6, 5., 10, urgency=2e-6, eps=.06, **a)
    def f(n):
        c, v = almgren.cost_var(n * 1e6, .5, a["sigma"], a["eta"], a["gamma"], .06)
        return (c + 2e-6 * v) / 1e6
    r = optimize.minimize(f, np.full(10, .1), constraints=dict(type="eq", fun=lambda n: n.sum() - 1),
                          method="SLSQP", options=dict(ftol=1e-14, maxiter=500))
    assert np.allclose(r.x * 1e6, s.slices, atol=2e3)
    assert f(s.slices / 1e6) <= r.fun + 1e-9


def test_ac_limits():
    a = dict(sigma=.9, eta=2.5e-6)
    twap = almgren.schedule(1000, 1., 8, urgency=0, **a)
    assert np.allclose(twap.slices, 125)
    rush = almgren.schedule(1000, 1., 8, urgency=1e3, **a)
    assert rush.slices[0] > 990 and np.isfinite(rush.hold).all()
    fine = almgren.schedule(1000, 1., 4000, urgency=1e-5, **a)
    k = math.sqrt(1e-5 * .81 / 2.5e-6)
    assert np.allclose(fine.hold, 1000 * np.sinh(k * (1 - fine.t)) / math.sinh(k), atol=.5)


def test_garch_survives_awkward_series():
    """Near-constant variance, one giant outlier, integrated variance: no overflow, always stationary."""
    for x in (rng(30).choice([-1., 1.], 800), np.r_[rng(31).normal(size=799), 60.], garch.simulate(.01, .19, .80, 800, rng(32)), rng(33).standard_cauchy(800)):
        m = garch.fit(x)
        assert np.isfinite(m.loglik) and m.omega > 0 and 0 <= m.persistence < 1 and np.isfinite(m.variances(x)).all()
