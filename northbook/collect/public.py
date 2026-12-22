"""Free data that may be passed on: official statistics and page views, tidied into data/open.

  python -m northbook.collect.public              everything, or name the files you want

Each file is listed in data/open/SOURCES.json with where it came from, on what terms, when, and its SHA-256.
"""
import datetime as dt
import hashlib
import io
import json
import pathlib
import re
import sys
import time
import urllib.parse
import zipfile
import pandas as pd
import requests

ROOT = pathlib.Path(__file__).resolve().parents[2]
RAW, OPEN = ROOT / "data" / "raw", ROOT / "data" / "open"
AGENT = {"User-Agent": "research-client/1.0"}
FED = "https://www.federalreserve.gov/datadownload/Output.aspx?"
FED_TERMS = "Public domain, credit the Board of Governors of the Federal Reserve System. https://www.federalreserve.gov/disclaimer.htm"
FX = dict(CAD="RXI_N.B.CA", GBP="RXI$US_N.B.UK", JPY="RXI_N.B.JA", CHF="RXI_N.B.SZ", EUR="RXI$US_N.B.EU", AUD="RXI$US_N.B.AL", MXN="RXI_N.B.MX", CNY="RXI_N.B.CH")
FUTURES = {"13874A": "S&P 500 e-mini", "209742": "Nasdaq 100 e-mini", "239742": "Russell 2000 e-mini", "1170E1": "VIX", "043602": "10-year Treasury note", "042601": "2-year Treasury note",
           "020601": "Treasury bond", "090741": "Canadian dollar", "099741": "Euro", "097741": "Yen", "133741": "Bitcoin"}
PAGES = ["Recession", "Stock_market_crash", "Bear_market", "Financial_crisis", "Unemployment", "Inflation", "Stock_market", "S&P_500", "Dow_Jones_Industrial_Average", "Investment", "Gold_as_an_investment", "Bitcoin"]


def get(name, url, keep=True, **how):
    """A download, kept in data/raw on this computer unless `keep` is off."""
    f = RAW / name
    if keep and f.exists():
        return f.read_bytes()
    for _ in range(3):
        r = requests.get(url, headers=AGENT, timeout=120, **how)
        if r.status_code != 429:
            break
        time.sleep(min(300, int(r.headers.get("retry-after", 0) or 0) or 60))       # asked to slow down
    r.raise_for_status()
    if keep:
        RAW.mkdir(parents=True, exist_ok=True)
        f.write_bytes(r.content)
    return r.content


def fed_rates():
    url = FED + "rel=H15&series=bf17364827e38702b42a58cf8eaa3f78&lastobs=&from=&to=&filetype=csv&label=include&layout=seriescolumn&type=package"
    t = get("h15.csv", url).decode()
    d = pd.read_csv(io.StringIO(t[t.index('"Time Period"'):]), index_col=0, na_values="ND")
    names = {c: re.sub(r"RIFLGFC([MY])0?(\d+)_N.B", lambda m: m[2] + ("-month" if m[1] == "M" else "-year"), c) for c in d.columns}
    return d.rename(columns=names).rename_axis("date"), url, FED_TERMS, "US Treasury yields by maturity, percent, daily since 1962"


def fed_fx():
    url = FED + "rel=H10&filetype=zip"
    x = zipfile.ZipFile(io.BytesIO(get("h10.zip", url))).read("H10_data.xml").decode()
    out = {}
    for k, name in FX.items():
        s = x[x.index(f'SERIES_NAME="{name}"'):]
        s = s[:s.index("</kf:Series>")]
        d = pd.Series({t: float(v) for v, t in re.findall(r'OBS_VALUE="([-\d.]+)" TIME_PERIOD="([\d-]+)"', s) if float(v) > 0})
        out[k] = d if "$US" in name else 1 / d
    return pd.DataFrame(out).sort_index().rename_axis("date"), url, FED_TERMS, "US dollars for one unit of eight currencies, noon rates in New York, daily since 1971"


def bank_of_canada():
    url = "https://www.bankofcanada.ca/valet/observations/group/FX_RATES_DAILY/csv?start_date=2017-01-01"
    t = get("boc.csv", url, keep=False).decode("utf-8-sig")
    d = pd.read_csv(io.StringIO(t[t.index('"date"'):]), index_col=0)
    return d.apply(pd.to_numeric, errors="coerce").dropna(how="all", axis=1), url, "Free to use with credit to the Bank of Canada. https://www.bankofcanada.ca/terms/", "Canadian dollars for one unit of each currency, daily averages since 2017"


def positions():
    url = "https://publicreporting.cftc.gov/resource/gpe5-46if.json"
    cols = ["dealer_positions", "asset_mgr_positions", "lev_money_positions"]
    pick = ["report_date_as_yyyy_mm_dd", "cftc_contract_market_code", "open_interest_all"] + [f"{c}_{s}{'_all' if c.startswith('dealer') else ''}" for c in cols for s in ("long", "short")]
    q = {"$select": ",".join(pick), "$where": "cftc_contract_market_code in(" + ",".join(f"'{c}'" for c in FUTURES) + ")", "$order": "report_date_as_yyyy_mm_dd", "$limit": 50000}
    d = pd.DataFrame(json.loads(get("cftc.json", url, keep=False, params=q)))
    d["report_date_as_yyyy_mm_dd"] = d["report_date_as_yyyy_mm_dd"].str[:10]
    d["market"] = d.pop("cftc_contract_market_code").map(FUTURES)
    d = d.rename(columns=lambda c: c.replace("_positions", "").replace("report_date_as_yyyy_mm_dd", "date").replace("_all", ""))
    n = [c for c in d.columns if c not in ("date", "market")]
    return d.astype({c: "int64" for c in n}).set_index("date")[["market", *n]], url, "Public domain, credit the CFTC. https://www.cftc.gov/WebPolicy/index.htm", \
        "Futures held by dealers, asset managers and hedge funds each Tuesday since 2006, published the Friday after"


def pageviews():
    url = "https://wikimedia.org/api/rest_v1/metrics/pageviews/per-article/en.wikipedia/all-access/user/{}/daily/20150701/" + f"{dt.date.today():%Y%m%d}"
    out = {}
    for p in PAGES:
        r = json.loads(get(f"views_{p}.json", url.format(urllib.parse.quote(p, safe=""))))["items"]
        out[p] = pd.Series({f"{i['timestamp'][:4]}-{i['timestamp'][4:6]}-{i['timestamp'][6:8]}": i["views"] for i in r})
        time.sleep(3)
    return pd.DataFrame(out).rename_axis("date").astype("Int64"), url, "CC0, no conditions. https://dumps.wikimedia.org/other/analytics/", "Daily readers of twelve English Wikipedia articles since July 2015"


SOURCES = dict(fed_treasury_yields=fed_rates, fed_exchange_rates=fed_fx, bank_of_canada_rates=bank_of_canada, cftc_positions=positions, wikipedia_views=pageviews)


def note(file, **facts):
    """Write a file's origin into the list, replacing what was there."""
    f = OPEN / "SOURCES.json"
    have = json.loads(f.read_text(encoding="utf8")) if f.exists() else {}
    have = {k: v for k, v in have.items() if (OPEN / k).exists()}
    have[file.relative_to(OPEN).as_posix()] = dict(facts, collected=dt.date.today().isoformat(), bytes=file.stat().st_size, sha256=hashlib.sha256(file.read_bytes()).hexdigest())
    have = dict(sorted(have.items()))
    f.write_text(json.dumps(have, indent=1, ensure_ascii=False), encoding="utf8", newline="\n")
    (OPEN / "README.md").write_text(table(have), encoding="utf8", newline="\n")


def table(have):
    """The list for people, with one line for a file that comes once a day."""
    rows = {}
    for k, v in have.items():
        day = re.search(r"/(\d{8})/", k)
        name = re.sub(r"(?<=[/_])\d{8}(?=[/.])", "DAY", k) if day else k
        r = rows.setdefault(name, [v, [], 0])
        r[1].append(day[1] if day else v["collected"])
        r[2] += v["bytes"]
    out = ["# Collected data", "", "What was collected, where it came from and on what terms. `SOURCES.json` adds the date, size and SHA-256 of every file.", "",
           "Files from IEX carry this credit: “Data provided for free by IEX. By accessing or using IEX Historical Data, you agree to the "
           "[IEX Historical Data Terms of Use](https://www.iex.io/legal/hist-data-terms).” IEX sees only the few percent of US trading that happens on its own exchange.", "",
           "| File | What it holds | Dates | Size | Source and terms |", "|---|---|---|---|---|"]
    for name, (v, days, size) in rows.items():
        when = f"{len(days)}: {days[0]} to {days[-1]}" if "DAY" in name and len(days) > 1 else days[0] if "DAY" in name else f"collected {days[0]}"
        out.append(f"| `{name}` | {v['what']} | {when} | {size / 1e6:.1f} MB | [Source]({v['source'].split('?')[0].split('/per-article')[0]}). {v['terms']} |")
    return "\n".join(out) + "\n"


def main():
    OPEN.mkdir(parents=True, exist_ok=True)
    for name in sys.argv[1:] or SOURCES:
        d, url, terms, what = SOURCES[name]()
        f = OPEN / f"{name}.csv"
        d.to_csv(f, lineterminator="\n", float_format="%.6g")
        note(f, what=what, source=url, terms=terms)
        print(f"{f.name}: {len(d):,} rows, {d.index[0]} to {d.index[-1]}, {f.stat().st_size / 1e6:.1f} MB")


if __name__ == "__main__":
    main()
