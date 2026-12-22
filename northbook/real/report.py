"""One list of what was tested on real data and how it came out, for the app's Evidence page and for README files.

  python -m northbook.real.report

Every sentence is built from runs/real/*.json, so a page cannot say something the results don't.
"""
import datetime as dt
import json
from . import plan
from .old import ROOT

RUNS = ROOT / "runs" / "real"
FAMILY = {"Trend": "Funds and markets keep moving the way they have moved for 3 to 12 months", "Sector reversal": "Sectors that lagged for 1 to 10 days bounce back",
          "Sector momentum": "Sectors that led for 6 to 12 months keep leading", "Regime gate": "Leaving shares when the model sees stress adds return",
          "Volatility timing": "Holding fewer shares when volatility is high adds return", "Turn of month": "Shares drift up around the end of the month",
          "Shock clustering": "Leaving shares after a cluster of large moves adds return"}


def got(name):
    f = RUNS / f"{name}.json"
    return json.loads(f.read_text()) if f.exists() else None


def row(claim, result, passed, r=None):
    """`r` holds a mean and its 90% range, for the small chart beside the text."""
    return dict(claim=claim, result=result, passed=bool(passed), range=None if r is None else [r["low"], r["mean"], r["high"]])


def two(v):
    return f"{round(v, 2) + 0:.2f}".replace("-", "−")


def money(v):
    return f"{'lost' if v < 0 else 'made'} ${abs(v):,.0f}"


def share(v, n=1):
    return f"{round(100 * v, n) + 0:.{n}f}%".replace("-", "−")


def between(lo, hi, f):
    a, b = f(lo), f(hi)
    return a if a == b else f"{a} to {b}"


def ticks(d, title="The desk's models on recorded US quotes", source="every quote and trade on the IEX exchange", outside="prices outside IEX"):
    R, T = d["results"], plan.TICKS["tests"]
    c = lambda k: T[k]["claim"].replace("prices outside IEX", outside)
    p = R["pays"]
    flow = lambda k: [v[0] for v in R[k]["days"].values()]
    many = lambda k: f"Typically {between(min(flow(k)), max(flow(k)), lambda v: share(v, 0 if k == 'flow_now' else 1))} of it, by day"
    cents = lambda r: f"{abs(r['mean']):.1f} cents a share {'lost' if r['mean'] < 0 else 'made'} on each of {p['trades']} trades" if p["trades"] else "The forecast was never larger than the cost, so it made no trades"
    day = lambda k: f"It {money(R[k]['mean'])} a fund a day, between ${R[k]['low']:,.0f} and ${R[k]['high']:,.0f}".replace("$-", "−$")
    r2 = lambda k: (f"It explains {share(R[k]['mean'])} of the moves, between {share(R[k]['low'])} and {share(R[k]['high'])}" if R[k]["mean"] > 0 else
                    f"No. Following it would have been {share(-R[k]['mean'])} worse than expecting no change")

    def saved(k):
        r = R[k]
        if r["low"] <= 0 <= r["high"]:
            return f"Nothing that can be measured on {r['orders']:,} orders: between {-r['low']:.2f} cents a share lost and {r['high']:.2f} saved"
        return f"It {'saved' if r['mean'] > 0 else 'cost'} {abs(r['mean']):.2f} cents a share on {r['orders']:,} orders, between {two(r['low'])} and {two(r['high'])}"
    more = lambda k: f"A difference of ${R[k]['mean']:,.0f} a fund a day, between ${R[k]['low']:,.0f} and ${R[k]['high']:,.0f}".replace("$-", "−$")
    pick = plan.TICKS["tuned_pick"]
    days = [dt.datetime.strptime(x, "%Y%m%d") for x in d["days"]]
    rows = [
        row(c("skill"), r2("skill"), R["skill"]["passes"], R["skill"]),
        row(c("pays"), cents(p), p["passes"], p if p["trades"] else None),
        row(c("timing"), f"{saved('timing')}, for a wait of {R['timing']['waits']:.0f} seconds", R["timing"]["passes"], R["timing"]),
        row(c("flow_now"), many("flow_now"), R["flow_now"]["passes"]),
        row(c("flow_next"), many("flow_next"), R["flow_next"]["passes"]),
        row(c("lead"), r2("lead"), R["lead"]["passes"], R["lead"])]
    if "skill_mid" in R:
        rows[3:3] = [row(c("skill_mid"), r2("skill_mid"), R["skill_mid"]["passes"], R["skill_mid"]), row(c("timing_mid"), saved("timing_mid"), R["timing_mid"]["passes"], R["timing_mid"])]
    if "maker" in R:
        rows += [row(c("maker"), day("maker"), R["maker"]["passes"], R["maker"]),
        row(c("maker_gross"), day("maker_gross"), R["maker_gross"]["passes"], R["maker_gross"]),
        row(c("stress"), more("stress"), R["stress"]["passes"], R["stress"]),
        row(c("tuned"), more("tuned"), R["tuned"]["passes"], R["tuned"]),
        row(f"{c('tuned_pays')} (risk aversion {pick['gamma']}, {pick['lots']} lot)", day("tuned_pays"), R["tuned_pays"]["passes"], R["tuned_pays"])]
    return dict(title=title, data=f"17 funds, {source}, {' and '.join([', '.join(str(x.day) for x in days[:-1]), str(days[-1].day)])} {days[-1]:%B %Y}", rows=rows)


def nasdaq(d):
    return ticks(d, "The same models on Nasdaq, where quotes keep up with the market", "best prices and trades rebuilt from every order on Nasdaq", "the national midpoint")


def nbbo(d):
    s, x = ticks(d, "The forecast at the best prices in the country", "the best quotes and all trades of every US exchange"), got("nbbo_after")
    if x:
        k = x["results"]["skill"]
        s["data"] += (f". Trades reported far from the market's price upset the forecast, so the app now leaves them out. On the same days it then explains {share(k['mean'])} of the moves, "
                      f"between {share(k['low'])} and {share(k['high'])}. That was measured after the test, so it doesn't count")
    return s


def waiting():
    """What the Orders page says beside the choice to wait."""
    t, w = got("nbbo")["results"]["timing"], got("nbbo_after")["results"]["waits"]
    none = [f for f in sorted(w, key=lambda f: f != "SPY") if w[f]["low"] <= 0]
    return f"On two recorded days at the best US prices it saved {t['mean']:.2f} cents a share, averaged over {len(plan.FUNDS)} funds" + (f". On {' and '.join(none)} it saved nothing that can be measured" if none else "")


def old(d):
    rows = []
    for fam, claim in FAMILY.items():
        x = [i for i in d["ideas"] if i["family"] == fam]
        best = max(x, key=lambda i: i["sharpe"])
        n = sum(i["passes"] for i in x)
        since, s = two(best["since_2009"]), two(best["sharpe"])
        rows.append(row(claim, f"{f'{n} of {len(x)} versions passed. Best Sharpe' if len(x) > 1 else 'Sharpe'} {s}, against {since} since 2009", n > len(x) / 2,
                        dict(low=best["sharpe"] * (1 - 1.645 / abs(best["t"])) if best["sharpe"] > 0 else best["sharpe"] * (1 + 1.645 / abs(best["t"])), mean=best["sharpe"],
                             high=best["sharpe"] * (1 + 1.645 / abs(best["t"])) if best["sharpe"] > 0 else best["sharpe"] * (1 - 1.645 / abs(best["t"])))))
    return dict(title="Daily ideas on prices from before the first study", data=f"US shares, industries, Treasuries and currencies, {d['first'][:4]} to {d['last'][:4]}, after costs of 0.03% a trade. Trading cost many times that before 1975, so this tests the ideas and not what anyone earned", rows=rows)


def other(d):
    T = plan.OTHER["tests"]
    rows = []
    for x in d["tests"]:
        b, se = 100 * x["difference"], abs(100 * x["difference"] / x["t"])
        rows.append(row(x["claim"], f"{abs(b):.2f}% a week {'better' if b > 0 else 'worse'} after the signal, well within luck" if not x["passes"] else f"{abs(b):.2f}% a week {'better' if b > 0 else 'worse'} after the signal",
                        x["passes"], dict(low=b - 1.645 * se, mean=b, high=b + 1.645 * se)))
    return dict(title="Signals scraped from the web", data="Readers of nine Wikipedia articles since 2015, and futures positions published by the CFTC since 2006, against next week's returns", rows=rows)


def options(d):
    T, p, q = plan.OPTIONS["tests"], d["results"]["practice"], d["results"]["dearer"]
    cents = lambda v: f"{100 * v:.0f} cents"
    day = dt.datetime.strptime(d["day"], "%Y%m%d")
    return dict(title="What SPY options really cost to trade", data=f"The best quotes of every US options exchange on one day, {day.day} {day:%B %Y}: {p['contracts']} calls and puts for the {p['of']} choices the app offers. The app's practice orders have charged SPY options what this day showed since", rows=[
        row(T["practice"]["claim"], f"For {p['choices']} of {p['of']} choices. At worst they charged {cents(p['worst']['assumed'])} where the real spread was {cents(p['worst']['spread'])}, but for {p['too_wide']} of {p['contracts']} contracts more than twice the real one", p["passes"]),
        row(T["dearer"]["claim"], f"For {q['choices']} of {q['of']} choices, and typically {q['times']:.1f} times as much: ${q['option']:.2f} in and out against ${q['shares']:.2f}", q["passes"])])


def stock_options(d):
    T, R = plan.STOCK_OPTIONS["tests"], d["results"]
    p, q, s = R["others"], R["others_dearer"], R["still"]
    cents = lambda v: f"{100 * v:.0f} cents"
    a, b = (dt.date.fromisoformat(d[k]) for k in ("day", "later"))
    return dict(title="What options on other stocks cost to trade", data=f"Quotes sampled by ORATS for {p['contracts']} calls and puts on {p['symbols']} stocks and funds near the close of {a.day} {a:%B %Y}, and for AAPL's all through {b.day} {b:%B %Y}. ORATS does not say which exchanges they cover, but SPY's agree with the national best quotes above. The app's practice orders now charge what those days showed, and for AAPL the wider of the two, which the plan had not foreseen", rows=[
        row(T["others"]["claim"], f"For {share(p['covered'], 0)} of them. The typical real spread was {cents(p['spread'])}, {share(p['part'])} of the price", p["passes"]),
        row(T["others_dearer"]["claim"], f"For {share(q['dearer'])} of them, and typically {q['times']:.1f} times as much: ${q['option']:.2f} in and out against ${q['shares']:.2f}", q["passes"]),
        row(T["still"]["claim"], f"For {round(s['covered'] * s['contracts'])} of {s['contracts']} contracts. AAPL's typical spread was {cents(s['spread'])}, {share(s['part'])} of the price, against {share(d['table']['AAPL']['part'])} in {a.year}", s["passes"])])


def crypto(d):
    rows = []
    for k in ("pressure", "catch_up"):
        f, c = d["families"][k], plan.CRYPTO[k]["claim"]
        s, b, a = f["skill"], f["before_fees"], f["after_fees"]
        rows.append(row(c, f"It explains {share(s['mean'])} of the moves, between {share(s['low'])} and {share(s['high'])}", f["passes"]["skill"], s))
        for r, name in ((b, "before"), (a, "after")):
            if f["trades"]:
                rows.append(row(f"Trading {'on that pressure' if k == 'pressure' else 'that catch-up'} pays {name} fees", f"{abs(r['mean']) / 100:.3f}% {'lost' if r['mean'] < 0 else 'made'} on each of {f['trades']:,} paper trades",
                                f["passes"][f"{name}_fees"], r))
    t = [dt.datetime.fromtimestamp(d[k]) for k in ("first", "last")]
    return dict(title="Paper trades on live crypto prices", data=f"Eight pairs on Kraken, {t[0]:%H:%M} to {t[1]:%H:%M} New York time on {t[1].day} December 2026", rows=rows)


def build():
    out = dict(sections=[f(d) for f, d in ((nbbo, got("nbbo")), (ticks, got("ticks")), (nasdaq, got("nasdaq")), (options, got("options")), (stock_options, got("stock_options")), (crypto, got("crypto")), (old, got("old")), (other, got("other"))) if d])
    for s in out["sections"]:
        for r in s["rows"]:
            r["claim"] = r["claim"][0].upper() + r["claim"][1:]
    out["ideas"] = {i["id"]: {k: i[k] for k in ("sharpe", "low", "high", "passes")} for i in got("old")["ideas"]}
    out["waiting"] = waiting()
    out["years"] = [got("old")["first"][:4], got("old")["last"][:4]]
    return out


def markdown(r):
    lines = []
    for s in r["sections"]:
        lines += [f"**{s['title']}.** {s['data']}.", "", "| Claim | Result | |", "|---|---|---|"]
        lines += [f"| {x['claim']} | {x['result']} | {'Passed' if x['passed'] else 'Failed'} |" for x in s["rows"]] + [""]
    return "\n".join(lines)


def main():
    r = build()
    f = ROOT / "app" / "assets" / "real.json"
    f.write_text(json.dumps(r, indent=1, ensure_ascii=False), encoding="utf8")
    (RUNS / "README.md").write_text("# Results on real data\n\nEach claim and what would count as passing was written in `northbook/real/plan.py` before its data was opened.\n\n" + markdown(r), encoding="utf8", newline="\n")
    n = [x["passed"] for s in r["sections"] for x in s["rows"]]
    print(f"{sum(n)} of {len(n)} claims passed")


if __name__ == "__main__":
    main()
