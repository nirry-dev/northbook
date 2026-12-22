"""Hypotheses and pass rules, written down before any result exists.

The registry is hashed into every run. Changing a claim, a parameter or a gate
changes the hash, and the vault ledger records which hash opened the vault.
"""
import hashlib
import json

# id, family, claim, the model it leans on, parameter
DAILY = [
    *[("T%d%s" % (n, v[0].upper()), "Trend", f"Funds keep moving the way they moved over {n} days ({v} volatility scaling)", "GARCH", dict(n=n, vol=v))
      for n in (63, 126, 252) for v in ("garch", "simple")],
    *[("R%d" % n, "Sector reversal", f"Sectors that lagged over {n} days bounce back", "Mean reversion", dict(n=n)) for n in (1, 5, 10)],
    *[("S%d" % n, "Sector momentum", f"Sectors that led over {n} days keep leading", "Momentum", dict(n=n)) for n in (126, 252)],
    *[("G%d" % (100 * p), "Regime gate", f"Leaving the S&P when P(stress) passes {p:.0%} adds return", "HMM", dict(p=p)) for p in (0.3, 0.5, 0.7)],
    *[("V%s" % v[0].upper(), "Volatility timing", f"Holding less of the S&P when {v} volatility is high adds return", "GARCH", dict(vol=v)) for v in ("garch", "simple")],
    *[("K%d" % (10 * z), "Kalman pairs", f"A pair {z} s.d. off its filtered hedge ratio snaps back", "Kalman", dict(z=z)) for z in (1.0, 1.5, 2.0)],
    ("N1", "Overnight", "The S&P earns its return while the market is closed", "Session split", dict(set="spy")),
    ("N3", "Overnight", "US index funds earn their return while the market is closed", "Session split", dict(set="index")),
    ("M1", "Turn of month", "The S&P drifts up around month end", "Calendar", dict()),
    *[("F%d%s" % (n, "C" if s > 0 else "R"), "Order flow", f"{n}-day signed volume pressure {'continues' if s > 0 else 'reverses'}", "OFI / Kyle", dict(n=n, sign=s))
      for n in (1, 5) for s in (1, -1)],
    *[("H%d" % (100 * q), "Shock clustering", f"Leaving the S&P when shock intensity is above its {q:.0%} quantile adds return", "Hawkes", dict(q=q)) for q in (0.8, 0.9)],
    *[("X%d" % i, "Ridge blend", f"A purged ridge on all signals ranks funds (penalty {l:g})", "Fusion", dict(ridge=l)) for i, l in ((1, 1e2), (2, 1e4))],
    ("B1", "Bayes blend", "Sizing every strategy by its posterior edge beats picking one", "Bayes", dict()),
]

GATES = dict(
    luck=0.95,           # beats the best of all trials in 95% of simulated markets that have no edge
    pbo=0.20,            # the search as a whole is not overfitted
    double_cost=0.0,     # still positive with every cost doubled
    regimes=2,           # positive in at least 2 of 3 market regimes
    vault_psr=0.90,      # positive in the untouched years with 90% probability
)
AMENDMENTS = [dict(
    replaced="372f5b43e542", when="2026-12-21", after_seeing_results=True,
    change="The luck gate was a deflated Sharpe of 0.95. It is now a direct comparison with the best trial in no-edge markets.",
    why="Planted edges with a true Sharpe of 1.6 were found only 8% of the time. The deflated Sharpe sets its bar from the spread "
        "of trial results, and trials ruined by trading costs had inflated that spread to three times sampling error.",
    effect="One trial (G50) now reaches the vault. The first run had already opened the vault for it as the naive winner.")]
RESEARCH_END = "2021-12-31"
RULES = ("Returns are net of IBKR Canada costs, over cash, after removing market beta. "
         "The vault opens once, for trials that pass every research gate and for the naive winner "
         "(best research Sharpe), which is shown as a control and cannot be accepted from it.")


def plain(s):
    """A claim, or the name of a family or a model, in everyday words. The registered text stays as it is."""
    for a, b in (("over 1 days", "over 1 day"), ("garch", "GARCH"), ("P(stress) passes", "the chance of stress passes"), ("HMM", "Hidden Markov"), ("OFI / Kyle", "Kyle"), ("Regime gate", "Market state")):
        s = s.replace(a, b)
    return s


def document():
    return dict(daily=[dict(id=a, family=b, claim=c, model=d, params=p) for a, b, c, d, p in DAILY],
                gates=GATES, amendments=AMENDMENTS, research_end=RESEARCH_END, rules=RULES)


def digest():
    return hashlib.sha256(json.dumps(document(), sort_keys=True).encode()).hexdigest()[:12]
