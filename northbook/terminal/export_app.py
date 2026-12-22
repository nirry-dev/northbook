"""Write the research results the desktop app embeds, app/assets/lab.json, and each day's returns, data/returns.bin.

  python -m northbook.terminal.export_app

Prices may not be passed on, so the returns stay on this computer: git ignores data/, and app/install.ps1 puts them
beside the app's settings. Held-back years are exported only for ideas that passed research, so the app cannot show the others.
"""
import json
import numpy as np
from concurrent.futures import ProcessPoolExecutor
from ..lab import daily
from ..lab.prices import ROOT
from ..market import sim
from ..models import kyle


SHORT = {"R": "{}-day sector reversal", "S": "{}-day sector momentum", "G": "Leave the S&P at {}% stress", "H": "Leave the S&P at {}% shock level"}
NAMES = dict(VG="Less S&P when GARCH is high", VS="Less S&P when volatility is high", N1="S&P, overnight only", N3="US index funds, overnight only", M1="S&P around month end",
             F1C="Follow 1-day volume pressure", F1R="Fade 1-day volume pressure", F5C="Follow 5-day volume pressure", F5R="Fade 5-day volume pressure",
             X1="All signals, light ridge", X2="All signals, heavy ridge", B1="Size by posterior edge")


def short(i):
    """A name that fits a table column."""
    if i in NAMES:
        return NAMES[i]
    if i[0] == "T":
        return f"{i[1:-1]}-day trend, {'GARCH' if i[-1] == 'G' else 'simple'} sizing"
    if i[0] == "K":
        return f"Pairs trade at {int(i[1:]) / 10} s.d."
    return SHORT[i[0]].format(i[1:])


def minute_var(seed):
    """Variance of one-minute mid moves in the window the execution study sells in."""
    x = sim.session(1500, seed)
    m = x.mid[np.searchsorted(x.t, np.arange(300, 1500, 60)) - 1]
    return float(np.mean(np.diff(m) ** 2))


def main():
    d = json.loads((ROOT / "runs" / "daily.json").read_text())
    b = json.loads((ROOT / "runs" / "book.json").read_text())
    z, c = np.load(ROOT / "runs" / "audit_input.npz"), np.load(ROOT / "runs" / "audit_claims.npz")
    w, dates = daily.real_world()
    n = len(z["dates"])                    # the price file may have gained days since the campaign ran
    if len(dates) < n or not np.allclose(w.C[:n] / w.C[0], z["close"] / z["close"][0], rtol=1e-9):
        raise SystemExit("The prices have changed since the study ran. Run python -m northbook.lab.campaign first.")
    w, dates = daily.World(w.O[:n], w.C[:n], w.V[:n], w.rf[:n], w.month[:n]), dates[:n]
    split = int(np.searchsorted(dates, np.datetime64(d["research"][1]), "right"))
    reg = np.nan_to_num(daily.run(w)["regime"][daily.START - 1:split - 1]).argmax(1).astype(np.uint8)
    with ProcessPoolExecutor(8) as ex:
        sigma = float(np.sqrt(np.mean(list(ex.map(minute_var, range(5000, 5400), chunksize=10))) / 60))
    ids = [str(i) for i in z["ids"]]
    raw, ideas = [w.mkt.astype("<f8")], []
    for r in d["trials"]:
        k = ids.index(r["id"])
        n = len(dates) if r["passed"] else split
        raw += [c["gross"][k][:n].astype("<f8"), c["cost"][k][:n].astype("<f8")]
        ideas.append(dict(id=r["id"], family=r["family"], name=short(r["id"]), claim=r["claim"].replace("over 1 days", "over 1 day").replace("garch", "GARCH"), model=r["model"], days=n,
                          official=dict(**{q: r[q] for q in ("sharpe", "beats_luck", "double_cost", "regimes", "cost_year", "verdict")}, vault=r.get("vault") if r["passed"] else None)))
    out = ROOT / "app" / "assets"
    out.mkdir(parents=True, exist_ok=True)
    returns = ROOT / "data" / "returns.bin"
    returns.write_bytes(b"".join(a.tobytes() for a in raw) + reg.tobytes())
    q = d["controls"]
    e = b["execution"]
    (out / "lab.json").write_text(json.dumps(dict(
        ideas=ideas, dates=[str(t.date()) for t in dates], start=daily.START, split=split, bar=q["bar"], worlds=q["worlds"], accept_rate=q["accept_rate"], naive_rate=q["naive_rate"],
        power=q["power"], pbo=d["pbo"], source=d["prices"]["source"], kyle_left=float(kyle.sequential(1, 1, 10).sigma[10]),
        exec=dict(sigma=sigma, eta=30 * b["informed"]["kyle"], normal=e["normal"], shock=e["shock"]))))
    print(f"{len(ideas)} ideas, sigma {sigma:.4f}, returns.bin {returns.stat().st_size / 1e6:.1f} MB")


if __name__ == "__main__":
    main()
