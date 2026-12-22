"""Independent audit of the daily backtest.

Written from the prose definitions only. Nothing from northbook/northbook or
northbook/tests was opened or imported. Reads runs/audit_input.npz,
runs/audit_claims.npz, runs/daily.json; writes runs/audit.json; exits 1 if any
check fails (1e-9 for daily series, 1e-6 for summary statistics).
"""
import json
import sys
from itertools import combinations
from math import erf, sqrt
from pathlib import Path

import numpy as np

RUNS = Path(__file__).resolve().parent.parent / "runs"
E = 100_000.0
YEAR = 252
OVERNIGHT = {"N1", "N3"}
FIRST = 756
VAULT_AFTER = np.datetime64("2021-12-31")
TOL_DAILY, TOL_STAT = 1e-9, 1e-6


# ------------------------------------------------------------------ costs
def order_cost(shares, price, half, is_sell):
    """Dollar cost of orders of `shares` (>= 0) at `price`; elementwise."""
    n = np.asarray(shares, float)
    value = n * price
    commission = np.minimum(np.maximum(0.35, 0.0035 * n), 0.01 * value)
    fees = commission * (0.000175 + 0.00056)
    per_share = n * (0.0002 + 0.0030 + 0.000003)
    sell = np.where(is_sell, 0.0000206 * value + 0.000195 * n, 0.0)
    total = commission + fees + per_share + sell + value * half
    return np.where(n > 0, total, 0.0)


# ---------------------------------------------------------------- returns
def normal_book(h, o, rf, half):
    T = len(o)
    h = h.astype(float)
    v = h * o / E
    move = np.zeros_like(o)
    move[:-1] = o[1:] - o[:-1]
    gross = (h * move).sum(1) / E - v.sum(1) * rf - 0.01 / 252 * np.maximum(-v, 0).sum(1)
    gross[T - 1] = 0.0  # "day T-1 earns nothing"
    trade = np.diff(h, axis=0, prepend=np.zeros((1, h.shape[1])))
    cost = order_cost(np.abs(trade), o, half, trade < 0).sum(1) / E
    return gross, cost


def overnight_book(h, o, c, half):
    h = h.astype(float)
    gross, cost = np.zeros(len(o)), np.zeros(len(o))
    gross[:-1] = (h[:-1] * (o[1:] - c[:-1])).sum(1) / E
    n = np.abs(h[:-1])
    entry = order_cost(n, c[:-1], half, h[:-1] < 0)
    leave = order_cost(n, o[1:], half, h[:-1] > 0)
    cost[:-1] = (entry + leave).sum(1) / E
    return gross, cost


def beta_adjust(r, m):
    """net[t] = r[t] - beta_t m[t], beta from days t-253 .. t-2 (252 days), t >= 254."""
    net = r.copy()
    beta = np.zeros(len(r))
    for t in range(254, len(r)):
        a, b = r[t - 253 : t - 1], m[t - 253 : t - 1]
        db = b - b.mean()
        beta[t] = (db @ (a - a.mean())) / (db @ db)
        net[t] = r[t] - beta[t] * m[t]
    return net, beta


# ------------------------------------------------------------- statistics
def sharpe(x):
    return x.mean() / x.std(ddof=1) * sqrt(YEAR)


def psr0(x):
    n, d = len(x), x - x.mean()
    s2 = (d**2).mean()
    skew, kurt = (d**3).mean() / s2**1.5, (d**4).mean() / s2**2
    sr = x.mean() / x.std(ddof=1)
    z = sr * sqrt(n - 1) / sqrt(1 - skew * sr + (kurt - 1) / 4 * sr**2)
    return 0.5 * (1 + erf(z / sqrt(2)))


def pbo(R):
    """R: days x strategies (research net returns)."""
    size = len(R) // 12
    blocks = R[-size * 12 :].reshape(12, size, R.shape[1])
    lam = []
    for inside in combinations(range(12), 6):
        outside = [b for b in range(12) if b not in inside]
        A = blocks[list(inside)].reshape(-1, R.shape[1])
        B = blocks[outside].reshape(-1, R.shape[1])
        best = np.argmax(A.mean(0) / A.std(0, ddof=1))
        oos = B.mean(0) / B.std(0, ddof=1)
        rank = (oos < oos[best]).sum() + ((oos == oos[best]).sum() + 1) / 2
        lam.append(rank / (R.shape[1] + 1))
    lam = np.array(lam)
    return float((lam <= 0.5).mean()), lam


def compute():
    """Everything from inputs alone; claims are not touched here."""
    z = np.load(RUNS / "audit_input.npz", allow_pickle=False)
    ids = [str(s) for s in z["ids"]]
    o, c, rf, half, dates = z["open"], z["close"], z["rf"], z["half"], z["dates"]
    held = z["held"]
    K, T = len(ids), len(dates)
    spy = [str(s) for s in z["symbols"]].index("SPY")
    m = np.zeros(T)
    m[:-1] = o[1:, spy] / o[:-1, spy] - 1
    m = m - rf
    gross, cost, net, net2, beta = (np.zeros((K, T)) for _ in range(5))
    for k, name in enumerate(ids):
        if name in OVERNIGHT:
            gross[k], cost[k] = overnight_book(held[k], o, c, half)
        else:
            gross[k], cost[k] = normal_book(held[k], o, rf, half)
        net[k], beta[k] = beta_adjust(gross[k] - cost[k], m)
        net2[k], _ = beta_adjust(gross[k] - 2 * cost[k], m)
    last = int(np.flatnonzero(dates <= VAULT_AFTER)[-1])
    return dict(ids=ids, dates=dates, o=o, c=c, rf=rf, half=half, held=held, m=m,
                symbols=[str(s) for s in z["symbols"]], gross=gross, cost=cost, net=net,
                net2=net2, beta=beta, res=slice(FIRST, last + 1), vault=slice(last + 1, T))


# ------------------------------------------------------------- G50 check
def g50_robustness(d):
    k = d["ids"].index("G50")
    res = d["res"]
    x, m, dates = d["net"][k][res], d["m"][res], d["dates"][res]
    raw = (d["gross"][k] - d["cost"][k])[res]
    beta = d["beta"][k][res]
    year = dates.astype("datetime64[Y]").astype(int) + 1970
    order = np.argsort(-x)
    out = {"sharpe": sharpe(x), "days": len(x)}
    for n in (1, 5, 10, 20):
        out[f"sharpe_without_best_{n}"] = sharpe(np.delete(x, order[:n]))
        out[f"sharpe_without_best_and_worst_{n}"] = sharpe(np.delete(x, np.r_[order[:n], order[-n:]]))
    out["best_days"] = [[str(dates[i]), float(x[i])] for i in order[:10]]
    out["worst_days"] = [[str(dates[i]), float(x[i])] for i in order[::-1][:5]]
    out["by_year"] = {int(y): {"sum": float(x[year == y].sum()), "sharpe": float(sharpe(x[year == y])),
                               "sharpe_without_year": float(sharpe(x[year != y]))} for y in np.unique(year)}
    episodes = {"2020-02-20..2020-06-30": ("2020-02-20", "2020-06-30"),
                "2020 whole year": ("2020-01-01", "2020-12-31"),
                "2011-07-01..2011-12-31": ("2011-07-01", "2011-12-31"),
                "2018-10-01..2019-03-31": ("2018-10-01", "2019-03-31")}
    out["without_episode"] = {}
    for name, (a, b) in episodes.items():
        cut = (dates >= np.datetime64(a)) & (dates <= np.datetime64(b))
        out["without_episode"][name] = {"sharpe": float(sharpe(x[~cut])), "t": float(sharpe(x[~cut]) * sqrt((~cut).sum() / YEAR)),
                                        "episode_sum": float(x[cut].sum()), "share_of_total": float(x[cut].sum() / x.sum())}
    # Is the "beta-adjusted" return really free of the market?
    X = np.column_stack([np.ones(len(x)), m])
    def ols(y):
        b, *_ = np.linalg.lstsq(X, y, rcond=None)
        e = y - X @ b
        lag, S = 10, (X * e[:, None]).T @ (X * e[:, None])
        for L in range(1, lag + 1):
            G = (X[L:] * e[L:, None]).T @ (X[:-L] * e[:-L, None])
            S += (1 - L / (lag + 1)) * (G + G.T)
        inv = np.linalg.inv(X.T @ X)
        V = inv @ S @ inv
        return {"alpha_year": float(b[0] * YEAR), "alpha_t_nw10": float(b[0] / sqrt(V[0, 0])), "beta": float(b[1]),
                "beta_t_nw10": float(b[1] / sqrt(V[1, 1])), "alpha_sharpe": float(b[0] / e.std(ddof=2) * sqrt(YEAR))}
    out["net_on_market"] = ols(x)
    out["unhedged_on_market"] = ols(raw)
    out["mean_exposure"] = float((d["held"][k][res][:, 0] * d["o"][res][:, 0] / E).mean())
    out["mean_rolling_beta"] = float(beta.mean())
    out["unhedged_sharpe"], out["spy_sharpe"] = float(sharpe(raw)), float(sharpe(m))
    # Where does the net return come from: leaving SPY, or holding it with a stale (too small) hedge?
    w = d["held"][k][res][:, 0] * d["o"][res][:, 0] / E
    flat = w == 0
    timing = (w - w.mean()) * m
    both = np.isin(year, (2009, 2020))
    out["decomposition"] = {
        "net_sum": float(x.sum()), "net_sum_days_out_of_spy": float(x[flat].sum()), "net_sum_days_in_spy": float(x[~flat].sum()),
        "days_out": int(flat.sum()), "days_in": int((~flat).sum()),
        "spy_excess_sum_on_days_out": float(m[flat].sum()), "spy_excess_sum": float(m.sum()), "unhedged_sum": float(raw.sum()),
        "net_sum_days_in_with_beta_below_0.8": float(x[~flat & (beta < 0.8)].sum()), "days_in_with_beta_below_0.8": int((~flat & (beta < 0.8)).sum()),
        "timing_vs_constant_exposure_sharpe": float(sharpe(timing)), "timing_vs_constant_exposure_sum": float(timing.sum()),
        "static_hedge_sharpe": float(sharpe(x - out["net_on_market"]["beta"] * m)),
        "sharpe_without_2009_and_2020": float(sharpe(x[~both])), "t_without_2009_and_2020": float(sharpe(x[~both]) * sqrt((~both).sum() / YEAR)),
        "share_of_net_from_2009_and_2020": float(x[both].sum() / x.sum())}
    out["spy_sharpe_without_best_10"], out["spy_sharpe_without_best_20"] = (float(sharpe(np.sort(m)[:-n])) for n in (10, 20))
    return out


def last_day_diagnosis(d, claims, report):
    """Not a check. If the closing-out trade at the last open is simply not booked, does everything agree?"""
    names = [n for n in d["ids"] if n not in OVERNIGHT]
    left = 0
    worst = 0.0
    for k, name in enumerate(d["ids"]):
        cost = d["cost"][k].copy()
        cost[-1] = 0.0 if name in names else cost[-1]
        net, _ = beta_adjust(d["gross"][k] - cost, d["m"])
        gap = max(np.abs(net - claims["net"][:, k]).max(), np.abs(cost - claims["cost"][k]).max())
        worst, left = max(worst, float(gap)), left + int(gap > TOL_DAILY)
        if name == "G50":
            vs, vp = sharpe(net[d["vault"]]), psr0(net[d["vault"]])
    v = next(t for t in report["trials"] if t["id"] == "G50")["vault"]
    return {"explanation": "claims omit the cost of the closing trade held[T-1]-held[T-2] at the open of the last day; the definitions book it",
            "strategies_still_disagreeing": left, "max_daily_diff": worst, "g50_vault_sharpe": float(vs), "g50_vault_psr": float(vp),
            "g50_vault_sharpe_diff": abs(vs - v["sharpe"]), "g50_vault_psr_diff": abs(vp - v["psr"])}


def pbo_sensitivity(d):
    R = d["net"][:, d["res"]].T
    s = np.array([sharpe(R[:, j]) for j in range(R.shape[1])])
    keep = np.flatnonzero(s > 0)
    return {"all": pbo(R)[0], "only_positive_research_sharpe": pbo(R[:, keep])[0], "n_positive": int(len(keep))}


def largest_moves(d, n=5):
    c = d["c"]
    r = c[1:] / c[:-1] - 1
    idx = np.dstack(np.unravel_index(np.argsort(-np.abs(r), axis=None), r.shape))[0][:n]
    out = []
    for t, i in idx:
        nxt = c[t + 2, i] / c[t + 1, i] - 1 if t + 2 < len(c) else None
        out.append({"date": str(d["dates"][t + 1]), "symbol": d["symbols"][i], "move": float(r[t, i]),
                    "next_day": None if nxt is None else float(nxt), "spy_same_day": float(r[t, d["symbols"].index("SPY")])})
    return out


def main():
    d = compute()
    ids, res, vault = d["ids"], d["res"], d["vault"]
    R = d["net"][:, res].T
    mine = {}
    for k, name in enumerate(ids):
        x = d["net"][k][res]
        mine[name] = {"sharpe": sharpe(x), "t": x.mean() / x.std(ddof=1) * sqrt(len(x)), "psr": psr0(x),
                      "double_cost": sharpe(d["net2"][k][res]), "cost_year": d["cost"][k][res].mean() * YEAR,
                      "gross_year": d["gross"][k][res].mean() * YEAR,
                      "vault.sharpe": sharpe(d["net"][k][vault]), "vault.psr": psr0(d["net"][k][vault])}
    my_pbo, _ = pbo(R)

    # ---- only now open the claims
    claims = np.load(RUNS / "audit_claims.npz", allow_pickle=False)
    report = json.loads((RUNS / "daily.json").read_text(encoding="utf-8"))
    bar = np.array(report["controls"]["bar"])
    checks = []

    def add(name, claimed, got, tol):
        diff = abs(float(claimed) - float(got))
        checks.append({"name": name, "claimed": float(claimed), "recomputed": float(got), "diff": diff, "ok": bool(diff <= tol)})

    series = {"gross": claims["gross"], "cost": claims["cost"], "net": claims["net"].T}
    max_diff = {}
    for what, theirs in series.items():
        assert theirs.shape == d[what].shape, (what, theirs.shape)
        gap = np.abs(theirs - d[what])
        max_diff[what] = float(gap.max())
        for k, name in enumerate(ids):
            t = int(gap[k].argmax())
            checks.append({"name": f"{name}.{what}.daily_max_abs_diff", "claimed": float(theirs[k, t]), "recomputed": float(d[what][k, t]),
                           "diff": float(gap[k, t]), "ok": bool(gap[k, t] <= TOL_DAILY), "date": str(d["dates"][t]),
                           "days_off": int((gap[k] > TOL_DAILY).sum())})
    trials = {t["id"]: t for t in report["trials"]}
    add("trial count", len(trials), len(ids), 0)
    add("research days", report["days"], res.stop - res.start, 0)
    for name in ids:
        t = trials[name]
        for f in ("sharpe", "t", "psr", "double_cost", "cost_year", "gross_year"):
            add(f"{name}.{f}", t[f], mine[name][f], TOL_STAT)
        add(f"{name}.beats_luck", t["beats_luck"], float((bar < mine[name]["sharpe"]).mean()), TOL_STAT)
        if "vault" in t:
            for f in ("sharpe", "psr"):
                add(f"{name}.vault.{f}", t["vault"][f], mine[name][f"vault.{f}"], TOL_STAT)
    add("pbo", report["pbo"], my_pbo, TOL_STAT)
    add("bar95", report["controls"]["bar95"], float(np.quantile(bar, 0.95)), TOL_STAT)

    bad = [c for c in checks if not c["ok"]]
    out = {"checks": checks, "max_net_diff": max_diff["net"], "max_gross_diff": max_diff["gross"], "max_cost_diff": max_diff["cost"],
           "disagreements": len(bad), "last_day_diagnosis": last_day_diagnosis(d, claims, report), "pbo_sensitivity": pbo_sensitivity(d),
           "g50": g50_robustness(d), "largest_moves": largest_moves(d)}
    (RUNS / "audit.json").write_text(json.dumps(out, indent=1), encoding="utf-8")
    print(f"{len(checks)} checks, {len(bad)} disagreements; max diff gross {max_diff['gross']:.2e} cost {max_diff['cost']:.2e} net {max_diff['net']:.2e}")
    for c in bad:
        print(f"  BAD {c['name']} {c.get('date', '')} claimed {c['claimed']:.9g} recomputed {c['recomputed']:.9g} diff {c['diff']:.3g}")
    print("diagnosis", out["last_day_diagnosis"])
    return 1 if bad else 0


if __name__ == "__main__":
    sys.exit(main())
