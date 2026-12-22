"""Run the registered hypotheses, judge them, and measure how often the lab fools itself.

  python -m northbook.lab.campaign

The same code judges three kinds of market: 400 with no edge (half set the bar for
luck, half test how often a worthless idea still gets through), 240 with a planted
edge of known strength (is a real one found?), and the real one.
"""
import os
for _v in ("OPENBLAS_NUM_THREADS", "MKL_NUM_THREADS", "OMP_NUM_THREADS"):
    os.environ.setdefault(_v, "1")
import datetime as dt
import json
import math
import sys
import time
from concurrent.futures import ProcessPoolExecutor
import numpy as np
from . import daily, registry, stats
from .prices import ROOT, UNIVERSE

RUNS = ROOT / "runs"
YEAR = math.sqrt(252)
G = registry.GATES
_w = None


def measure(out, split):
    """Per-trial statistics over the research period. No gate is applied here."""
    R, D = out["net"][daily.START:split], out["dear"][daily.START:split]
    reg = np.nan_to_num(out["regime"][daily.START - 1:split - 1]).argmax(1)
    sr, dear = stats.sharpe(R), stats.sharpe(D)
    rows = []
    for k, i in enumerate(out["ids"]):
        by = [float(stats.sharpe(R[reg == s, k])) * YEAR if (reg == s).sum() > 60 else None for s in range(3)]
        rows.append(dict(id=i, sharpe=float(sr[k]) * YEAR, t=float(sr[k]) * math.sqrt(len(R)), psr=stats.psr(R[:, k]), by_regime=by,
                         double_cost=float(dear[k]) * YEAR, regimes=sum(b is not None and b > 0 for b in by)))
    return dict(rows=rows, pbo=stats.pbo(R)[0], naive=int(sr.argmax()), days=len(R))


def gate(m, null_best):
    """Apply the registered research gates, given the best Sharpe found in each no-edge market."""
    null_best = np.asarray(null_best)
    for r in m["rows"]:
        r["beats_luck"] = float((null_best < r["sharpe"]).mean())
        r["ok"] = dict(luck=r["beats_luck"] >= G["luck"], pbo=m["pbo"] <= G["pbo"], double_cost=r["double_cost"] > G["double_cost"], regimes=r["regimes"] >= G["regimes"])
        r["passed"] = all(r["ok"].values())
    return m


def world_task(a):
    global _w
    seed, edge, split = a
    if _w is None:
        _w = daily.real_world()[0]
    out = daily.run(daily.fake_world(_w, seed, edge))
    m, v = measure(out, split), out["net"][split:]
    return dict(edge=edge, seed=seed, m=m, vault_psr=[stats.psr(x) for x in v.T], vault_sharpe=[float(x) * YEAR for x in stats.sharpe(v)])


def controls(split, nulls=200, each=40, edges=(0.024, 0.029, 0.034, 0.039, 0.049, 0.059), workers=22):
    """Seeds 0..nulls-1 set the luck bar; the next `nulls` markets, never used for the bar, test it."""
    jobs = [(s, 0.0, split) for s in range(2 * nulls)] + [(10000 + s, e, split) for e in edges for s in range(each)]
    with ProcessPoolExecutor(workers) as ex:
        res = list(ex.map(world_task, jobs, chunksize=2))
    best = lambda r: r["m"]["rows"][r["m"]["naive"]]
    bar = [best(r)["sharpe"] for r in res[:nulls]]
    for r in res:
        gate(r["m"], bar)
        r["reach"] = [q["id"] for q in r["m"]["rows"] if q["passed"]]
        r["accepted"] = [q["id"] for q, p in zip(r["m"]["rows"], r["vault_psr"]) if q["passed"] and p >= G["vault_psr"]]
    share = lambda f, rs: float(np.mean([bool(f(r)) for r in rs]))
    test, power = res[nulls:2 * nulls], []
    for e in edges:
        rs = [r for r in res if r["edge"] == e]
        power.append(dict(sharpe=float(np.mean([next(q["sharpe"] for q in r["m"]["rows"] if q["id"] == "R5") for r in rs])),
                          reach=share(lambda r: r["reach"], rs), found=share(lambda r: r["accepted"], rs), n=len(rs)))
    return dict(worlds=nulls, bar=bar, bar95=float(np.quantile(bar, G["luck"])), naive_rate=share(lambda r: best(r)["t"] > 1.96, test),
                research_rate=share(lambda r: r["reach"], test), accept_rate=share(lambda r: r["accepted"], test), power=power,
                fade=[float(np.mean([best(r)["sharpe"] for r in test])), float(np.mean([r["vault_sharpe"][r["m"]["naive"]] for r in test]))])


def open_vault(ids, naive):
    """Append-only record of who opened the held-out years, and with which registry."""
    f = RUNS / "vault.jsonl"
    log = [json.loads(x) for x in f.read_text().splitlines()] if f.exists() else []
    if not any(e["registry"] == registry.digest() for e in log):
        e = dict(when=dt.datetime.now().isoformat(timespec="seconds"), registry=registry.digest(), passed=ids, control=naive)
        with f.open("a") as h:
            h.write(json.dumps(e) + "\n")
        log.append(e)
    return len({e["registry"] for e in log})


def main():
    t0 = time.time()
    RUNS.mkdir(exist_ok=True)
    pre = RUNS / f"registry-{registry.digest()}.json"
    if not pre.exists():
        pre.write_text(json.dumps(registry.document(), indent=1))
    w, dates = daily.real_world()
    split = int(np.searchsorted(dates, np.datetime64(registry.RESEARCH_END), "right"))
    print(f"registry {registry.digest()}: {len(registry.DAILY)} trials, research {dates[daily.START].date()} to {dates[split - 1].date()}, vault to {dates[-1].date()}", flush=True)
    ctl = controls(split) if "--no-controls" not in sys.argv else json.loads((RUNS / "daily.json").read_text())["controls"]
    print(f"controls done in {time.time() - t0:.0f}s: naive {ctl['naive_rate']:.1%}, lab {ctl['accept_rate']:.1%} false accepts; power " + ", ".join(f"{p['sharpe']:.2f}:{p['found']:.0%}" for p in ctl["power"]), flush=True)

    out, W, books = daily.run(w, keep=True)
    j = gate(measure(out, split), ctl["bar"])
    passed = [r["id"] for r in j["rows"] if r["passed"]]
    naive = out["ids"][j["naive"]]
    opens = open_vault(passed, naive)
    meta = {i: (f, c, m) for i, f, c, m, _ in registry.DAILY}
    week = np.arange(daily.START, len(dates), 5)
    for k, r in enumerate(j["rows"]):
        x = out["net"][daily.START:, k]
        b = books[r["id"]]
        r.update(zip(("family", "claim", "model"), meta[r["id"]]))
        r["cost_year"] = float(b["cost"][daily.START:split].mean() * 252)
        r["gross_year"] = float(b["gross"][daily.START:split].mean() * 252)
        seen = r["id"] in passed or r["id"] == naive
        if seen:
            v = out["net"][split:, k]
            r["vault"] = dict(sharpe=float(stats.sharpe(v)) * YEAR, psr=stats.psr(v), interval=stats.sharpe_interval(v))
        r["verdict"] = ("accepted" if r["vault"]["psr"] >= G["vault_psr"] else "failed vault") if r["passed"] else "rejected"
        cut = len(dates) if seen else split                 # an unopened vault is not drawn either
        s = x[:split - daily.START].std() * YEAR / 0.10     # shown at 10% research-period volatility
        r["curve"] = [round(float(v), 4) for v in np.cumsum(x / s)[week[week < cut] - daily.START]]
    res = dict(registry=registry.digest(), prices=json.loads((ROOT / "data" / "daily.json").read_text()), equity=daily.EQUITY, gates=G, rules=registry.RULES,
               research=[str(dates[daily.START].date()), str(dates[split - 1].date())], vault=[str(dates[split].date()), str(dates[-1].date())], opens=opens,
               pbo=j["pbo"], amendments=registry.AMENDMENTS, naive=naive, days=j["days"], trials=j["rows"], controls=ctl,
               weeks=[str(dates[i].date()) for i in week], split_week=int((week < split).sum()))
    (RUNS / "daily.json").write_text(json.dumps(res))
    np.savez_compressed(RUNS / "audit_input.npz", ids=np.array(out["ids"]), dates=dates.to_numpy().astype("datetime64[D]"), symbols=np.array(UNIVERSE),
                        open=w.O, close=w.C, rf=w.rf, held=np.stack([books[i]["held"] for i in out["ids"]]).astype(np.int32), half=daily.HALF)
    np.savez_compressed(RUNS / "audit_claims.npz", net=out["net"], gross=np.stack([books[i]["gross"] for i in out["ids"]]), cost=np.stack([books[i]["cost"] for i in out["ids"]]))
    print(f"PBO {j['pbo']:.2f}, luck bar {ctl['bar95']:.2f}, passed research: {passed or 'none'}, naive winner {naive}")
    for r in sorted(j["rows"], key=lambda r: -r["sharpe"]):
        v = f"  vault {r['vault']['sharpe']:+.2f} (psr {r['vault']['psr']:.2f})" if "vault" in r else ""
        print(f"{r['id']:>5} {r['sharpe']:+.2f} beats luck {r['beats_luck']:.0%} 2x {r['double_cost']:+.2f} reg {r['regimes']} gross {r['gross_year']:+.3f} cost {r['cost_year']:.3f} {r['verdict']}{v}")
    print(f"{time.time() - t0:.0f}s")


if __name__ == "__main__":
    main()
