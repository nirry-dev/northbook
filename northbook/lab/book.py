"""Order-book research on the synthetic market: can the microstructure models earn
anything after what an IBKR Canada retail client pays, at retail latency?

  python -m northbook.lab.book

Prices in ticks ($0.01), sizes in round lots. Every estimate used in session s
comes from earlier sessions only.
"""
import os
for _v in ("OPENBLAS_NUM_THREADS", "MKL_NUM_THREADS", "OMP_NUM_THREADS"):
    os.environ.setdefault(_v, "1")
import json
import math
import time
from concurrent.futures import ProcessPoolExecutor
import numpy as np
from numba import njit
from ..market import sim
from ..models import almgren, garch, hawkes, hmm, kalman, kyle, ofi
from . import stats
from .prices import ROOT

T, LAT, H = 23400, 0.15, 30          # session seconds, order latency, forecast horizon
LOTS = 3                             # order size: 300 shares
FEE_ADD = 100 * (0.0035 * 1.000735 + 0.0002 + 0.000003)      # ticks a share, commission and clearing
FEE_TAKE = FEE_ADD + 100 * 0.0030                             # plus the venue's fee for taking liquidity
FEE_SELL = 100 * (0.0000206 * 100 + 0.000195)                # on sells only, at a $100 price

TRIALS = [
    ("K1", "taker", "Fused signal, trade when it exceeds 1.0x cost", dict(use=(0, 1, 2, 3), mult=1.0)),
    ("K2", "taker", "Fused signal, trade when it exceeds 1.5x cost", dict(use=(0, 1, 2, 3), mult=1.5)),
    ("K3", "taker", "Kalman fair-value gap alone", dict(use=(0,), mult=1.0)),
    ("K4", "taker", "Order-flow imbalance alone", dict(use=(1,), mult=1.0)),
    ("K5", "taker", "Hawkes buy/sell intensity alone", dict(use=(2,), mult=1.0)),
    ("Q1", "maker", "Symmetric quotes, no inventory control", dict(gamma=0.0, alpha=0, gate=0)),
    ("Q2", "maker", "Avellaneda-Stoikov, light risk aversion", dict(gamma=0.002, alpha=0, gate=0)),
    ("Q3", "maker", "Avellaneda-Stoikov, firm risk aversion", dict(gamma=0.01, alpha=0, gate=0)),
    ("Q4", "maker", "A-S leaning on the fused signal", dict(gamma=0.01, alpha=1, gate=0)),
    ("Q5", "maker", "A-S, fused signal, no quotes in stress", dict(gamma=0.01, alpha=1, gate=1)),
]


@njit(cache=True)
def _hawkes_grid(t, m, mu, al, be, grid):
    out = np.empty((grid.size, 2))
    R = np.zeros(2)
    last, i = 0.0, 0
    for g in range(grid.size):
        while i < t.size and t[i] <= grid[g]:
            R *= math.exp(-be * (t[i] - last))
            R[m[i]] += 1
            last = t[i]
            i += 1
        k = math.exp(-be * (grid[g] - last))
        for d in range(2):
            out[g, d] = mu[d] + k * (al[d, 0] * R[0] + al[d, 1] * R[1])
    return out


def ewma(x, tau):
    a = 1 - math.exp(-1 / tau)
    out, v = np.empty(x.size), 0.0
    for i in range(x.size):
        v += a * (x[i] - v)
        out[i] = v
    return out


def raw(seed, coupling, shock=None):
    """Simulate one session and reduce it to one-second features, labels and own-session fits."""
    x = sim.session(T, seed, sim.Params(coupling=coupling, **({"shock": shock} if shock else {})))
    g, i = x.grid(1.0, T)
    mid = x.mid
    m = mid[i]
    e = ofi.events(x.pb, x.qb, x.pa, x.qa)
    c = np.cumsum(e)[i]
    o = np.diff(np.r_[0, c])
    k = x.kind <= 1
    tt, tm = x.t[k], x.kind[k].astype(np.int64)
    at = np.searchsorted(x.t, g + LAT, "right") - 1
    later = np.searchsorted(x.t, g + LAT + H, "right") - 1
    y = mid[later] - mid[at]
    y[-H - 2:] = np.nan
    r30 = np.diff(m[::30])
    rv = np.log(np.add.reduceat(np.diff(np.r_[m[0], m]) ** 2, np.arange(0, T - 59, 60)) + 1.0)
    # how far trades reach from the mid, for A-S k: share of seconds in which price trades d ticks away
    hi = np.maximum.reduceat(np.r_[mid, mid[-1]], np.minimum(np.r_[0, i[:-1] + 1], mid.size - 1))
    reach = np.abs(hi - np.r_[m[0], m[:-1]])
    d = np.arange(1, 6) * 0.5 + 0.5
    p = np.array([(reach >= v).mean() for v in d]) + 1e-6
    # last trade in each second (blank if none): bounces between bid and ask, which is the noise Kalman removes
    ks = np.flatnonzero(k)
    px = np.where(x.kind[ks] == 0, x.pa[np.maximum(ks - 1, 0)], x.pb[np.maximum(ks - 1, 0)])
    tp = np.full(T, np.nan)
    tp[np.minimum(np.ceil(tt).astype(int) - 1, T - 1)] = px
    fit = dict(level=kalman.fit_level(tp[:6000]), hawkes=hawkes.fit(tt[tt < 7200], tm[tt < 7200], 7200, 2), garch=garch.fit(r30),
               k=max(0.3, -np.polyfit(d, np.log(p), 1)[0]), depth=float((x.qb[i] + x.qa[i]).mean() / 2), rv=rv)
    v30 = np.add.reduceat(np.diff(np.r_[0, np.cumsum(np.where(x.kind == 0, x.size, 0) - np.where(x.kind == 1, x.size, 0))[i]]), np.arange(0, T, 30))
    dp30 = np.add.reduceat(np.diff(np.r_[m[0], m]), np.arange(0, T, 30))
    o30 = np.add.reduceat(o, np.arange(0, T, 30))
    fit["kyle"], fit["ofi"] = kyle.estimate(v30, dp30), ofi.study(o30, dp30)
    return dict(tape=x, grid=g, m=m, tp=tp, ofi=o, qi=((x.qb - x.qa) / (x.qb + x.qa))[i], tt=tt, tm=tm, y=y, r30=r30, fit=fit, fair_gap=(x.fair[i] - m))


def features(d, prev, hm):
    """Causal signals for a session, scaled with parameters fitted on the previous one."""
    level, _, _, _ = prev["level"].run(d["tp"])
    h = prev["hawkes"]
    lam = _hawkes_grid(d["tt"], d["tm"], h.mu, h.alpha, h.beta, d["grid"])
    F = np.column_stack([level - d["m"], ewma(d["ofi"], 5) / prev["depth"], (lam[:, 0] - lam[:, 1]) / lam.sum(1), d["qi"]])
    v = prev["garch"].variances(d["r30"])
    var = np.repeat(v, 30)[:T] / 30                      # ticks^2 per second, known at the start of each 30 s bar
    p = np.vstack([[0, 1, 0], hm.filter(d["fit"]["rv"])])
    stress = np.repeat(p[:, 2], 60)[:T]                  # state after the last finished minute
    return F, var, stress


@njit(cache=True)
def _taker(t, pb, pa, grid, alpha, bar, lat, lots, fee, fee_sell):
    """Hold +-lots while the forecast beats the bar; cross the spread to change position."""
    q, cash, n = 0, 0.0, 0
    j = 0
    pos = np.zeros(grid.size)
    pnl = np.zeros(grid.size)
    for s in range(grid.size):
        last = s >= grid.size - 40
        w = 0 if last else (1 if alpha[s] > bar else -1 if alpha[s] < -bar else (q if q * alpha[s] > 0 else 0))
        if w != q:
            while j + 1 < t.size and t[j + 1] <= grid[s] + lat:
                j += 1
            d = w - q
            px = pa[j] if d > 0 else pb[j]
            cash -= d * lots * px + abs(d) * lots * fee + (abs(d) * lots * fee_sell if d < 0 else 0)
            n += abs(d)
            q = w
        while j + 1 < t.size and t[j + 1] <= grid[s]:
            j += 1
        pos[s] = q * lots
        pnl[s] = cash + q * lots * 0.5 * (pb[j] + pa[j])
    return pnl, pos, n


@njit(cache=True)
def _maker(t, kind, pb, qb, pa, qa, size, grid, alpha, var, stress, gamma, k, use_alpha, gate, lat, lots, cap, fee, fee_take, fee_sell, tau):
    """Two resting orders, re-priced each second, filled only when the queue ahead of them is gone."""
    n = t.size
    q, cash, fills = 0.0, 0.0, 0
    px = np.array([-1.0, -1.0])         # working bid, ask (-1 = none)
    ahead, left = np.zeros(2), np.zeros(2)
    want, due = np.array([-1.0, -1.0]), 1e18
    pnl, pos = np.zeros(grid.size), np.zeros(grid.size)
    mark = np.zeros((20000, 4))         # fill time, side, price, lots
    nf, s = 0, 0
    B, A, QB, QA = pb[0], pa[0], qb[0], qa[0]
    base = (math.log(1 + gamma / k) / gamma) if gamma > 0 else 1 / k
    for i in range(1, n):
        while s < grid.size and grid[s] <= t[i]:
            m = 0.5 * (B + A)
            pnl[s], pos[s] = cash + q * m, q
            if s >= grid.size - 60:
                want[0] = want[1] = -1.0
                if s == grid.size - 30 and q != 0:
                    cash += q * (B if q > 0 else A) - abs(q) * fee_take - (q * fee_sell if q > 0 else 0)
                    q = 0.0
            else:
                r = m + (alpha[s] if use_alpha else 0.0) - q / lots * gamma * var[s] * tau * 10
                hw = base + 0.5 * gamma * var[s] * tau
                want[0] = min(math.floor(r - hw + 0.5), A - 1)
                want[1] = max(math.ceil(r + hw - 0.5), B + 1)
                if q >= cap:
                    want[0] = -1.0
                if q <= -cap:
                    want[1] = -1.0
                if gate and stress[s] > 0.5:
                    want[0] = -1.0 if q >= 0 else want[0]
                    want[1] = -1.0 if q <= 0 else want[1]
            due = grid[s] + lat
            s += 1
        if t[i] >= due:
            for d in range(2):
                if want[d] != px[d]:
                    px[d] = want[d]
                    left[d] = lots if want[d] >= 0 else 0.0
                    best, qq = (B, QB) if d == 0 else (A, QA)
                    ahead[d] = qq if px[d] == best else (0.0 if (px[d] > best) == (d == 0) else 1e9)
            due = 1e18
        for d in range(2):
            if px[d] < 0 or left[d] <= 0:
                continue
            best0, q0 = (B, QB) if d == 0 else (A, QA)
            best1, q1 = (pb[i], qb[i]) if d == 0 else (pa[i], qa[i])
            f = 0.0
            better = px[d] > best0 if d == 0 else px[d] < best0
            if kind[i] == 1 - d:                       # a market order hits our side
                if better:
                    f = min(left[d], size[i])
                elif px[d] == best0:
                    f = min(left[d], max(0.0, size[i] - ahead[d]))
                    ahead[d] = max(0.0, ahead[d] - size[i])
                if not better and ((best1 < px[d]) if d == 0 else (best1 > px[d])):
                    f = left[d]                        # traded through our price
            elif kind[i] == 4 + d and px[d] == best0 and q0 > 0:
                ahead[d] *= max(0.0, 1 - size[i] / q0)  # cancels come from anywhere in the queue
            if ahead[d] > 1e8 and px[d] == best1:
                ahead[d] = q1                          # the market came to our level: join behind it
            if f > 0:
                sg = 1.0 if d == 0 else -1.0
                q += sg * f
                cash -= sg * f * px[d] + f * fee + (f * fee_sell if d == 1 else 0)
                left[d] -= f
                if nf < 20000:
                    mark[nf, 0], mark[nf, 1], mark[nf, 2], mark[nf, 3] = t[i], sg, px[d], f
                    nf += 1
                if left[d] <= 0:
                    px[d] = -1.0
        B, A, QB, QA = pb[i], pa[i], qb[i], qa[i]
    pnl[s:], pos[s:] = cash + q * 0.5 * (B + A), q
    return pnl, pos, mark[:nf]


def trade(d, F, var, stress, weights, k):
    """P&L in US dollars per session for every trial (1 tick x 1 lot = $1)."""
    x, out = d["tape"], {}
    cost = 0.5 + FEE_TAKE
    for i, style, _, p in TRIALS:
        if style == "taker":
            a = F[:, p["use"]] @ weights[p["use"]]
            pnl, pos, n = _taker(x.t, x.pb, x.pa, d["grid"], a, p["mult"] * cost, LAT, LOTS, FEE_TAKE, FEE_SELL)
            out[i] = dict(pnl=pnl, fills=int(n))
        else:
            a = F @ weights[(0, 1, 2, 3)]
            pnl, pos, mk = _maker(x.t, x.kind, x.pb, x.qb, x.pa, x.qa, x.size, d["grid"], a, var, stress, p["gamma"], k, p["alpha"], p["gate"],
                                  LAT, LOTS, 5 * LOTS, FEE_ADD, FEE_TAKE, FEE_SELL, 60.0)
            j = np.minimum(np.searchsorted(x.t, mk[:, 0] + 10), x.t.size - 1)
            edge = mk[:, 1] * (x.mid[j] - mk[:, 2])          # mid ten seconds later against the fill price
            half = mk[:, 1] * (x.mid[np.searchsorted(x.t, mk[:, 0]) - 1] - mk[:, 2])
            out[i] = dict(pnl=pnl, fills=len(mk), markout=float(edge.mean()) if len(mk) else 0.0, spread=float(half.mean()) if len(mk) else 0.0)
    return out


def _raw_task(a):
    d = raw(*a)
    return d


def _trade_task(a):
    seed, coupling, prev, hm, weights, k = a
    d = raw(seed, coupling)
    F, var, stress = features(d, prev, hm)
    res = trade(d, F, var, stress, weights, k)
    reg = d["tape"].regime[d["tape"].grid(1.0, T)[1]]
    by = {i: [float(np.diff(np.r_[0, r["pnl"]])[reg == s].sum()) for s in range(3)] for i, r in res.items()}
    acc = float((stress > .5)[reg == 2].mean()) if (reg == 2).any() else None
    return {i: dict(pnl=float(r["pnl"][-1]), **{q: r[q] for q in ("fills", "markout", "spread") if q in r}, by=by[i]) for i, r in res.items()}, acc


def learn(sessions):
    """Ridge weights for each feature set plus the regime model, from past sessions only."""
    hm = hmm.fit(np.concatenate([s["fit"]["rv"] for s in sessions]), order="mean", iters=80)
    X, Y = [], []
    for a, b in zip(sessions[:-1], sessions[1:]):
        F = features(b, a["fit"], hm)[0]
        ok = np.isfinite(b["y"])
        ok[:300] = False
        X.append(F[ok][::5]); Y.append(b["y"][ok][::5])
    X, Y = np.concatenate(X), np.concatenate(Y)
    cut = len(X) * 2 // 3
    W, fit = {}, {}
    for use in {p["use"] for _, s, _, p in TRIALS if s == "taker"}:
        A = X[:, use]
        w = np.linalg.solve(A.T @ A + 10 * np.eye(len(use)), A.T @ Y)
        W[use] = w
        w0 = np.linalg.solve(A[:cut].T @ A[:cut] + 10 * np.eye(len(use)), A[:cut].T @ Y[:cut])
        e = Y[cut:] - A[cut:] @ w0
        fit[use] = 1 - float(e @ e) / float(Y[cut:] @ Y[cut:])
    return W, hm, fit


# --- execution: does the Almgren-Chriss schedule help, and what does a liquidity shock cost? ---

def _exec_task(a):
    seed, shock, scheds = a
    p = sim.Params(shock=(600., 900., .2, .2, -25., 4.)) if shock else sim.Params()
    out = []
    for orders in scheds:
        x = sim.session(2100, seed, p, orders=orders)
        i = np.searchsorted(x.t, [q[0] for q in orders]) - 1
        lots, px = x.fills[:, 0], x.fills[:, 1]
        raw = float((lots * (x.mid[i[0]] - px)).sum())            # arrival mid minus proceeds, dollars
        # Fair value is a martingale apart from the shock itself, so its drift adds noise but no
        # cost on average. Removing it leaves the same mean with far less error.
        fair = x.fair[i] - (p.shock[4] * (np.array([q[0] for q in orders]) >= p.shock[0]) if shock else 0.0)
        out.append((raw, raw - float((lots * (fair[0] - fair)).sum())))
    return out


def execution(ex, sigma, eta, X=600, minutes=20, seeds=400):
    N, Ts = 40, minutes * 60
    names, scheds = ["All at once", "Even slices (TWAP)", "Almgren-Chriss"], [[(300.0, -X)]]
    ac = almgren.schedule(X, Ts, N, sigma, eta, urgency=almgren_urgency(X, Ts, sigma, eta))
    for n in (np.full(N, X / N), ac.slices):
        s = np.diff(np.round(np.r_[0, np.cumsum(n)]))
        scheds.append([(300.0 + k * Ts / N, -float(v)) for k, v in enumerate(s) if v > 0])
    res = {}
    for shock in (0, 1):
        z = np.array(list(ex.map(_exec_task, [(5000 + s, shock, scheds) for s in range(seeds)], chunksize=5)))
        c, adj = z[:, :, 0], z[:, :, 1]
        t = np.sort(c, 0)[::-1]
        res["shock" if shock else "normal"] = [dict(name=n, mean=float(adj[:, i].mean()), se=float(adj[:, i].std() / seeds ** .5), sd=float(c[:, i].std()),
                                                    es=float(t[:max(1, math.ceil(.025 * seeds)), i].mean())) for i, n in enumerate(names)]
    return dict(lots=X, minutes=minutes, kappa=ac.kappa, hold=[round(float(v), 1) for v in ac.hold], **res)


def almgren_urgency(X, Ts, sigma, eta):
    """Risk aversion that puts the trade's half-life at about a third of the window."""
    return (2.0 / Ts) ** 2 * eta / sigma ** 2


def main(train=12, test=100, workers=8):
    t0 = time.time()
    res = dict(trials=[dict(id=i, style=s, claim=c) for i, s, c, _ in TRIALS], fees=dict(add=FEE_ADD, take=FEE_TAKE, sell=FEE_SELL), latency_ms=LAT * 1000, lots=LOTS, sessions=test)
    with ProcessPoolExecutor(workers) as ex:
        for name, coupling, base in (("informed", 1.0, 0), ("blank", 0.0, 10000)):
            past = list(ex.map(_raw_task, [(base + s, coupling) for s in range(train)]))
            W, hm, r2 = learn(past)
            prev, k = past[-1]["fit"], float(np.median([s["fit"]["k"] for s in past]))
            out = list(ex.map(_trade_task, [(base + 100 + s, coupling, prev, hm, W, k) for s in range(test)]))
            P = np.array([[o[0][i]["pnl"] for i, *_ in TRIALS] for o in out])
            sr = stats.sharpe(P)
            rows = []
            for c, (i, style, claim, _) in enumerate(TRIALS):
                z = [o[0][i] for o in out]
                f = np.array([q["fills"] for q in z], float)
                rows.append(dict(id=i, mean=float(P[:, c].mean()), sd=float(P[:, c].std()), sharpe_day=float(sr[c]), p=min(1.0, len(TRIALS) * (1 - stats.psr(P[:, c]))),          # one-sided, Bonferroni for the ten trials
                                 
                                 fills=float(f.mean()), by=[float(np.mean([q["by"][s] for q in z])) for s in range(3)],
                                 **({q: float((np.array([v[q] for v in z]) * f).sum() / max(1, f.sum())) for q in ("markout", "spread")} if style == "maker" else {})))
            o = [s["fit"]["ofi"] for s in past]
            res[name] = dict(rows=rows, k=k, r2=r2[(0, 1, 2, 3)], ofi_r2=float(np.mean([q["r2"] for q in o])), ofi_r2_next=float(np.mean([q["r2_next"] for q in o])),
                             kyle=float(np.mean([s["fit"]["kyle"][0] for s in past])), kyle_r2=float(np.mean([s["fit"]["kyle"][2] for s in past])),
                             branching=float(np.mean([s["fit"]["hawkes"].branching for s in past])), stress_hit=float(np.mean([o[1] for o in out if o[1] is not None])),
                             weights=[float(v) for v in W[(0, 1, 2, 3)]])
            print(f"\n{name}: forecast R2 {res[name]['r2']:.3f}, OFI R2 same {res[name]['ofi_r2']:.2f} / next {res[name]['ofi_r2_next']:.3f}, Kyle {res[name]['kyle']:.3f}, k {k:.2f}, n {res[name]['branching']:.2f} ({time.time() - t0:.0f}s)")
            for r in rows:
                print(f"  {r['id']} {r['mean']:+9.1f} $/day  sd {r['sd']:7.1f}  sr {r['sharpe_day']:+.2f} p {r['p']:.3f} fills {r['fills']:.0f}" + (f"  spread {r['spread']:+.2f} markout {r['markout']:+.2f}" if "markout" in r else ""))
            if name == "informed":
                sigma = float(np.sqrt(np.mean([s["fit"]["garch"].long_run / 30 for s in past])))
                res["execution"] = execution(ex, sigma, 30 * res[name]["kyle"] / 1.0)
                for q in ("normal", "shock"):
                    print(f"  {q}: " + "; ".join(f"{r['name']} {r['mean']:.0f} +/- {r['se']:.0f}, sd {r['sd']:.0f}, worst 2.5% {r['es']:.0f}" for r in res["execution"][q]))
    (ROOT / "runs").mkdir(exist_ok=True)
    (ROOT / "runs" / "book.json").write_text(json.dumps(res))
    print(f"{time.time() - t0:.0f}s")


if __name__ == "__main__":
    main()
