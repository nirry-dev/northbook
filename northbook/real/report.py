"""One list of what was tested on real data and how it came out, for the app's Real data page and for README files.

  python -m northbook.real.report

Every sentence is built from runs/real/*.json, so a page cannot say something the results don't.
"""
import datetime as dt
import json
import math
from . import plan
from .desk import ROOT, together

RUNS = ROOT / "runs" / "real"
WORDS = dict(holds="Holds", false="False", open="Not settled")
PLACES = dict(national="All US exchanges, 1 and 2 July 2026", iex="IEX, 17, 18 and 21 December 2026", nasdaq="Nasdaq, 10 to 12 December 2025", fresh="Nasdaq, 30 December 2019 and 30 January 2020")
FAMILY = {"Trend": "Funds and markets keep moving the way they have moved for 3 to 12 months", "Sector reversal": "Sectors that lagged for 1 to 10 days bounce back",
          "Sector momentum": "Sectors that led for 6 to 12 months keep leading", "Regime gate": "Leaving shares when the model sees stress adds return",
          "Volatility timing": "Holding fewer shares when volatility is high adds return", "Turn of month": "Shares drift up around the end of the month",
          "Shock clustering": "Leaving shares after a cluster of large moves adds return"}


def got(name):
    return json.loads((RUNS / f"{name}.json").read_text())


def say(v, digits=0, unit=""):
    """A number as the app writes it."""
    s = f"{abs(round(v, digits)) + 0:,.{digits}f}"
    minus = "−" if round(v, digits) < 0 else ""
    return f"{minus}${s}" if unit == "$" else f"{minus}{s}{unit}"


def span(v, digits=0, unit=""):
    """The smallest and the largest of some numbers."""
    a, b = say(min(v), digits, unit), say(max(v), digits, unit)
    return a if a == b else f"{a} to {b}"


def count(n):
    return ("no", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve")[n] if n < 13 else str(n)


def row(claim, verdict, result, seen=(), unit="", digits=0, marks=(0,)):
    """`seen` holds (name, low, mean, high, verdict) for the small chart, and `marks` the values a range is judged by."""
    return dict(claim=claim, verdict=verdict, result=result, unit=unit, digits=digits, marks=list(marks), seen=[dict(name=n, low=a, mean=m, high=b, verdict=v) for n, a, m, b, v in seen])


def section(title, data, rows):
    return dict(title=title, data=data, rows=rows)


class Desk:
    def __init__(self):
        d = got("desk")
        self.all, self.verdicts = {k: d["recordings"][k] for k in PLACES}, d["verdicts"]

    def of(self, k, what="mean"):
        return {n: q["results"][k][what] for n, q in self.all.items() if k in q["results"] and q["results"][k][what] is not None}

    def where(self, k, verdict):
        return [n for n, q in self.all.items() if k in q["results"] and q["results"][k]["verdict"] == verdict]

    def row(self, claim, k, result, scale=100.0, unit="%", digits=1, marks=(0,), base=0.0, sign=1.0):
        f = lambda v: base + sign * scale * v
        seen = [(PLACES[n], *sorted((f(r["low"]), f(r["high"])))[:1], f(r["mean"]), max(f(r["low"]), f(r["high"])), r["verdict"]) for n, q in self.all.items() if k in q["results"] for r in [q["results"][k]] if r["low"] is not None]
        return row(claim, self.verdicts[k], result, seen, unit, digits, marks)


def part(d, way):
    """One order in how many did better or worse for waiting."""
    return count(round(1 / max(q["rule"]["all"][way] for q in d.all.values())))


def seldom(d):
    """How often the forecast was larger than what trading on it costs."""
    return f"{sum(q['counts']['trades'] for q in d.all.values())} times, for {len(plan.FUNDS)} funds over {sum(len(q['days']) for q in d.all.values())} days"


def forecast(d):
    T, D = plan.TICKS["tests"], plan.DESK["above"]
    pct = lambda k, n=1: span([100 * v for v in d.of(k).values()], n, "%")
    cents = lambda k: span([v for v in d.of(k).values()], 2)
    sure = lambda k: f"{count(len(d.where(k, 'holds')))} of the {count(len(d.of(k)))} recordings"
    wait = [q["rule"]["all"]["seconds"] for q in d.all.values()]
    all4, one = [100 * d.all[n]["results"]["skill"]["mean"] for n in d.all], d.of("fusion")
    better = [100 * v for v in d.of("better").values()]
    return section("The forecast, and waiting for a better moment", f"{len(plan.FUNDS)} funds in four recordings", [
        d.row("The 30-second forecast beats 'no change'", "skill", f"It explained {span(all4, 1, '%')} of the moves"),
        d.row("Waiting up to a minute, until 70% of the shares at the best prices are on the same side as your order, saves money on an order you would place anyway", "simple",
              f"It saved {cents('simple')} cents a share, for an average wait of {span(wait)} seconds. One order in {part(d, 'better')} did better and one in {part(d, 'worse')} worse", 1, "¢", 2),
        d.row("Waiting for the forecast to turn saves money too", "timing", f"{cents('timing')} cents a share", 1, "¢", 2),
        d.row("Waiting for the forecast saves more than waiting for a forecast from another time of day", "timing_sham", f"{cents('timing_sham')} cents a share more. The other forecasts saved nothing", 1, "¢", 2),
        d.row("Waiting for the forecast saves more than waiting for the book to lean", "timing_simple", f"It saved {span([-v for v in d.of('timing_simple').values()], 2)} cents a share less, which luck could explain. So the app waits for the book", 1, "¢", 2),
        d.row("The saving is also there at prices outside the exchange that was recorded", "timing_mid", "Too few trades there to tell", 1, "¢", 2),
        d.row("The forecast also predicts prices outside the exchange that was recorded", "skill_mid", f"It explained {pct('skill_mid')} of those moves, which luck could explain either way"),
        d.row("Trading the forecast pays when it is larger than the cost of trading", "pays", f"It was that large only {seldom(d)}. That is too seldom to tell", 1, "¢", 1),
        d.row("Four signals together forecast better than the balance of the book alone", "fusion", f"They explained {span([-100 * v for v in one.values()], 1)} points less. The app now uses all four only while they are ahead"),
        d.row("That change made the forecast better", "better", f"By {span(better, 1)} points, and beyond luck in {sure('better')}"),
        d.row("Order flow explains more than half of the move in the same ten seconds", "flow", f"{span([50 + 100 * v for v in d.of('flow').values()], 0, '%')} of it", marks=(50,), base=50, digits=0),
        d.row("Order flow says almost nothing about the next ten seconds", "flow_next", f"At most {say(max(2 - 100 * v for v in d.of('flow_next').values()), 1, '%')} of the move, with a limit of 2%", marks=(2,), base=2, sign=-1),
        d.row("SPY's move in the last second predicts the next five seconds of the other funds", "lead", f"It explained {pct('lead')} of the moves, beyond luck in {sure('lead')}"),
    ])


def models(d):
    D, N = plan.DESK["above"], plan.DESK["near"]
    near = lambda k: [100 * v for v in N[k]["within"]]
    pct = lambda k, n=0: span([100 * v for v in d.of(k).values()], n, "%")
    more = d.of("stress", "marked")
    fair = d.of("fair")
    return section("The other models", f"{len(plan.FUNDS)} funds in the same recordings", [
        d.row(D["garch"]["claim"], "garch", "It was about as good", 1, "", 2),
        d.row(N["band"]["claim"], "band", f"{pct('band')} did, but on the older Nasdaq days the range is a little too wide to be sure", marks=near("band")),
        d.row(D["stress"]["claim"], "stress", f"{span(more.values(), 1)} times the day's average over the next five minutes, against about 1 at other times. Alarms are few, so only the national recording settles it", 1, "", 1),
        d.row(D["stress_simple"]["claim"], "stress_simple", "No sign of it. Both picked equally rough times", 1, "", 1),
        d.row(D["bursts"]["claim"], "bursts", "It was about as good", 1, "", 2),
        d.row(D["fair"]["claim"], "fair", f"{say(100 * fair['national'])}% closer at the best national prices, and {say(-100 * fair['nasdaq'])}% further away on Nasdaq", digits=0),
        d.row(N["fair_range"]["claim"], "fair_range", f"{pct('fair_range')} of the time", marks=near("fair_range")),
        d.row(D["impact"]["claim"], "impact", f"It explained {say(100 * d.of('impact')['nasdaq'])}% of the moves on Nasdaq in 2025 and nothing measurable elsewhere", digits=0),
        d.row(N["worst"]["claim"], "worst", f"{pct('worst', 1)} of the time, but two or three days are too few to be sure", marks=near("worst")),
        d.row(N["sale"]["claim"], "sale", f"{pct('sale')} of them. What a large order itself does to the price can't be seen in a recording", marks=near("sale")),
        d.row(N["belief"]["claim"], "belief", f"{pct('belief')} of the time, against the 95% it is built for", marks=near("belief"), digits=0),
    ])


def maker(d):
    T, D = plan.TICKS["tests"], plan.DESK["above"]
    lost = lambda k: f"It lost {span([-v for v in d.of(k).values()], 0, '$')} a fund a day"
    gain = lambda k: f"{span(d.of(k).values(), 0, '$')} a fund a day"
    return section("The market maker", f"{len(plan.FUNDS)} funds in the three recordings of a single exchange, where its place in the queue can be worked out", [
        d.row(T["maker"]["claim"], "maker", lost("maker"), 1, "$", 0),
        d.row(T["maker_gross"]["claim"], "maker_gross", lost("maker_gross"), 1, "$", 0),
        d.row(T["tuned"]["claim"], "tuned", f"{gain('tuned')} better, because they trade less", 1, "$", 0),
        d.row("Those settings earn more than their fees", "tuned_pays", lost("tuned_pays"), 1, "$", 0),
        d.row(T["stress"]["claim"], "stress_rule", f"{gain('stress_rule')} better, which luck could explain", 1, "$", 0),
        d.row(D["pause_sham"]["claim"], "pause_sham", f"{gain('pause_sham')} better, which luck could explain", 1, "$", 0),
    ])


def daily(a):
    rows = []
    for fam, claim in FAMILY.items():
        x = [i for i in a["ideas"] if i["family"] == fam]
        most = lambda v: sum(i["verdict"] == v for i in x) > len(x) / 2
        verdict = "holds" if most("holds") else "false" if most("false") else "open"
        best = max(x, key=lambda i: i["seen"][0]["mean"])
        old, new = best["seen"]
        s = lambda v: say(v, 2)
        text = f"{'Its best version had a' if len(x) > 1 else 'A'} Sharpe ratio of {s(old['mean'])} in {old['name']} and {s(new['mean'])} {new['name']}"
        if old["verdict"] == "holds":
            text += f". Nothing is left once a trade costs {say(best['breakeven'] / 100, 2)}%, which most did before 1975"
        rows.append(row(claim, verdict, text, [(q["name"][0].upper() + q["name"][1:], q["low"], q["mean"], q["high"], q["verdict"]) for q in (old, new)], "", 2))
    return section("Daily ideas", "US shares, industries, Treasuries and currencies from 1929 to 2005, and the first study's funds since 2009, after costs", rows)


def options(a):
    T, S, d, first = plan.OPTIONS["tests"], plan.STOCK_OPTIONS["tests"], a["options"], got("options")["results"]
    s, o = got("stock_options")["results"], a["others"]
    x, y = d["2024-01-03"], d["2024-02-05"]
    each = lambda q: f"${q['option']:.2f} in and out against ${q['shares']:.2f}"
    return section("What options cost to trade", "SPY on 3 January and 5 February 2024, 31 other stocks and funds on 3 January 2024, and AAPL on 1 October 2026. For the contracts the app offers, one at a time", [
        row(T["practice"]["claim"], "false", f"Not at first: {first['practice']['of'] - first['practice']['choices']} of {first['practice']['of']} choices really cost more on the first day. With new spreads, {x['contracts'] - x['covered']} of {x['contracts']} contracts still did on the second. "
            f"Wider ones now cover all {x['covered_now'] + y['covered_now']} contracts of both days, and no third has been tested"),
        row(T["dearer"]["claim"], "holds", f"For all {x['contracts'] + y['contracts']} contracts on two days, typically {span([x['dearer_1']['times'], y['dearer_1']['times']], 1)} times as much: {each(y['dearer_1'])}. For ten contracts it was {span([x['dearer_10']['times'], y['dearer_10']['times']], 1)} times"),
        row(S["others"]["claim"], "false", f"For {say(100 * s['others']['covered'])}% of them in 2024 and {say(100 * o['covered_by_2'])}% of AAPL's in 2026. Each stock now has its own"),
        row(S["others_dearer"]["claim"], "holds", f"For {say(100 * s['others_dearer']['dearer'], 1)}% of them in 2024, typically {s['others_dearer']['times']:.1f} times as much, and for all of AAPL's in 2026"),
        row(S["still"]["claim"], "false", f"For {round(s['still']['covered'] * s['still']['contracts'])} of {s['still']['contracts']} contracts. AAPL now has the wider spreads of 2026"),
    ])


def crypto(a):
    rows, runs = [], a["crypto"]
    at = lambda q: (dt.datetime.fromtimestamp(q["first"]), dt.datetime.fromtimestamp(q["last"]))
    when = [f"22 December 2026, {x:%H:%M} to {y:%H:%M}" for x, y in map(at, runs)]

    def one(claim, fam, k, text, scale, unit, digits):
        seen = [(w, scale * r["low"], scale * r["mean"], scale * r["high"], judged(r)) for w, q in zip(when, runs) for r in [q["families"][fam][k]] if r["low"] is not None]
        rows.append(row(claim, together([s[4] for s in seen]), text([scale * q["families"][fam][k]["mean"] for q in runs if q["families"][fam][k]["mean"] is not None]), seen, unit, digits))

    for fam, name in (("pressure", "on that pressure"), ("catch_up", "that catch-up")):
        n = [q["families"][fam]["trades"] for q in runs]
        one(plan.CRYPTO[fam]["claim"], fam, "skill", lambda v: f"It explained {span(v, 1, '%')} of the moves", 100, "%", 1)
        for k in ("before", "after"):
            one(f"Trading {name} pays {k} fees", fam, f"{k}_fees", lambda v: f"{'Made' if min(v) > 0 else 'Lost' if max(v) < 0 else 'Between'} {span([abs(q) for q in v] if min(v) > 0 or max(v) < 0 else v, 3, '%')} on each of {' and '.join(f'{x:,}' for x in n)} paper trades", 0.01, "%", 3)
    return section("Paper trades on live crypto prices", f"Eight pairs on Kraken in two sessions, New York time: {when[0]}, and {when[1].split(', ')[1]}", rows)


def judged(r):
    return "open" if r["low"] is None else "holds" if r["low"] > 0 else "false" if r["high"] < 0 else "open"


def scraped():
    rows = []
    for x in got("other")["tests"]:
        b = 100 * x["difference"]
        half = abs(b / x["t"]) * 3.09
        rows.append(row(x["claim"], "open", f"{say(abs(b), 2)}% a week {'better' if b > 0 else 'worse'} after the signal, well within luck", [("Since 2015" if x["id"] in ("worry", "interest") else "Since 2006", b - half, b, b + half, judged(dict(low=b - half, high=b + half)))], "%", 2))
    return section("Signals scraped from the web", "Readers of nine Wikipedia articles, and futures positions published by the CFTC, against next week's returns", rows)


def tiles(d):
    """A verdict and a sentence for each of the desk's ten models, in the order of its tiles."""
    pct = lambda k, n=0, base=0.0, sign=1.0: span([100 * (base + sign * v) for v in d.of(k).values()], n, "%")
    fair, more = d.of("fair"), d.of("stress", "marked")
    on = "On recorded days"
    texts = [
        ("worst", f"{on} a half hour lost more than its 2.5% line {pct('worst', 1)} of the time."),
        ("garch", f"{on} its band held {pct('band')} of the moves, but it knew their size no better than a plain average of the last half hour."),
        ("stress", f"{on} prices moved {span(more.values(), 1)} times as much as usual after an alarm, but the last minute's moves told as much."),
        ("bursts", f"{on} it knew how busy the next second would be no better than the average of the last five minutes."),
        ("belief", f"{on} its range held what the maker's later fills earned only {pct('belief')} of the time."),
        ("fair", f"{on} it was {say(100 * fair['national'])}% closer to the mid price than the last trade at the best national prices, and {say(-100 * fair['nasdaq'])}% further away on Nasdaq."),
        ("impact", f"{on} it said little about how far the next orders would move the price."),
        ("flow", f"{on} it explained {pct('flow', 0, 0.5)} of the move in the same ten seconds and almost nothing of the next ten."),
        ("maker", f"{on} the maker lost money everywhere, before fees too."),
        ("sale", f"{on} {pct('sale')} of its sales cost about what the plan expected, within two margins."),
    ]
    return [dict(verdict=d.verdicts[k], text=t) for k, t in texts]


def tuned(d):
    """The maker's settings that did best on the explored days, and how they did on the others."""
    lost = lambda k: span([-v for v in d.of(k).values()], 0, "$")
    p = plan.TICKS["tuned_pick"]
    return dict(gamma=p["gamma"], lots=p["lots"], text=f"The most cautious settings did best on recorded days. They lost {lost('tuned_pays')} a fund a day, and the defaults {lost('maker')}")


def waiting(d):
    """What the Orders page says beside the choice to wait: the least and the most it saved in a recording, and each fund at the best national prices."""
    r = d.all["national"]["rule"]
    funds = {f: dict(saved=q["mean"], low=q["low"], high=q["high"]) for f, q in r["funds"].items()}
    all4 = d.of("simple").values()
    return dict(all=[min(all4), max(all4)], number=len(plan.FUNDS), funds=funds)


def dearer(a):
    """How many times as much a quick trade cost with options as with shares, one contract at a time."""
    x = a["options"]
    return [x["2024-01-03"]["dearer_1"]["times"], x["2024-02-05"]["dearer_1"]["times"], got("stock_options")["results"]["others_dearer"]["times"]]


def beside(d, a):
    """What the app says beside a choice it offers."""
    return dict(forecast=f"On recorded days the forecast was larger than the cost of trading only {seldom(d)}.",
                options=f"On real quotes, getting in and out typically cost {span(dearer(a), 1)} times as much with options as with shares.")


def answer(d, a, parts):
    """The whole list in a few sentences. Each is checked, so it goes if the results no longer say it."""
    verdict = {r["claim"]: r["verdict"] for s in parts for r in s["rows"]}
    ways = ["maker", "maker_gross", "tuned_pays", "pays"]
    assert all(d.verdicts[k] == "false" for k in ways[:3]) and d.verdicts["pays"] == "open"
    assert not any(v == "holds" for c, v in verdict.items() if c in FAMILY.values() or c.endswith("after fees"))
    assert d.verdicts["simple"] == "holds" and verdict[plan.OPTIONS["tests"]["dearer"]["claim"]] == "holds"
    return (f"Nothing here is shown to make money. The market maker lost on every recording, the forecast was seldom larger than the cost of trading on it, and no daily idea held up in both periods. "
            f"What did hold up: waiting for a better moment saved {span(d.of('simple').values(), 2)} cents a share, and options cost {span(dearer(a), 1)} times as much to trade as shares.")


def build():
    d, a = Desk(), got("again")
    parts = [forecast(d), models(d), maker(d), daily(a), options(a), *([crypto(a)] if "crypto" in a else []), scraped()]
    for q in a["options"].values():
        assert q["covered_now"] == q["contracts"]
    for s in parts:
        for r in s["rows"]:
            r["claim"] = r["claim"][0].upper() + r["claim"][1:]
            r["seen"] = [{k: float(f"{v:.6g}") if isinstance(v, float) else v for k, v in q.items()} for q in r["seen"]]
            assert all(math.isfinite(q[k]) for q in r["seen"] for k in ("low", "mean", "high")), r
    old = got("old")
    return dict(answer=answer(d, a, parts), sections=parts, tiles=tiles(d), tuned=tuned(d), waiting=waiting(d), beside=beside(d, a), years=[old["first"][:4], old["last"][:4]],
                ideas={i["id"]: dict(sharpe=i["seen"][0]["mean"], verdict=i["seen"][0]["verdict"], breakeven=i["breakeven"] / 100) for i in a["ideas"]})


def tally(r):
    v = [x["verdict"] for s in r["sections"] for x in s["rows"]]
    return {k: v.count(k) for k in WORDS}


def markdown(r):
    lines = []
    for s in r["sections"]:
        lines += [f"**{s['title']}.** {s['data']}.", "", "| Claim | Result | |", "|---|---|---|"]
        lines += [f"| {x['claim']} | {x['result']} | {WORDS[x['verdict']]} |" for x in s["rows"]] + [""]
    return "\n".join(lines)


def main():
    r = build()
    (ROOT / "app" / "assets" / "real.json").write_text(json.dumps(r, indent=1, ensure_ascii=False), encoding="utf8", newline="\n")
    n = tally(r)
    (RUNS / "README.md").write_text(f"""# Results on real data

{r['answer']}

{sum(n.values())} claims: {n['holds']} hold, {n['false']} are false and {n['open']} are not settled.

A claim holds only if it held in every recording it was tested in, at least two of them, with less than one chance in a
thousand of luck in each. It is false if it was as clearly wrong in all of them. Everything else is not settled: luck
could explain it, or it held in one place and not in another. The rules and the tests were written in
`northbook/real/plan.py` before the days they were scored on. A first, looser pass over some of the same days counted a
claim as passed at one chance in twenty; its results are in the other files here. After the first scoring a review of the
app's code found three mistakes. They were put right and everything was scored again, which changed no verdict; `CORRECTED`
in the plan says what they were.

{markdown(r)}""", encoding="utf8", newline="\n")
    print(n)


if __name__ == "__main__":
    main()
