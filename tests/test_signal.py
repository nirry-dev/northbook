"""Price sources and the daily signal file, without touching any outside service."""
import http.server
import json
import threading
import numpy as np
import pandas as pd
import pytest
from northbook.lab import prices, signal
from northbook.lab.prices import UNIVERSE


def table(days, start="2024-01-02", seed=0):
    r = np.random.default_rng(seed)
    i = pd.bdate_range(start, periods=days)
    c = 100 * np.exp(np.cumsum(r.normal(0, .01, (days, 23)), 0))
    cols = [*UNIVERSE, "^IRX"]
    d = pd.concat({"open": pd.DataFrame(c * 1.001, i, cols), "close": pd.DataFrame(c, i, cols), "volume": pd.DataFrame(1e6, i, cols)}, axis=1)
    d["close", "^IRX"] = d["open", "^IRX"] = 4.0
    return d


def test_exchange_holidays():
    s = lambda d: f"{signal.next_session(d):%Y-%m-%d}"
    for day, nxt in [("2026-12-21", "2026-12-22"), ("2026-12-24", "2026-12-28"), ("2026-12-31", "2027-01-04"), ("2026-04-02", "2026-04-06"), ("2026-07-02", "2026-07-06"),
                     ("2026-11-25", "2026-11-27"), ("2027-06-17", "2027-06-21"), ("2027-12-31", "2028-01-03"), ("2026-10-09", "2026-10-12")]:
        assert s(day) == nxt, day


def test_iex_days_join_the_file(tmp_path):
    d = table(30)
    old, last = d.iloc[:-2], d.index[-3:]
    for t in last:
        pd.DataFrame(dict(symbol=UNIVERSE, open=d["open"].loc[t, list(UNIVERSE)].to_numpy(), last=d["close"].loc[t, list(UNIVERSE)].to_numpy(), volume=2e4)).to_parquet(tmp_path / f"{t:%Y%m%d}_all.parquet")
    new = prices.add_iex(old, tmp_path)
    assert list(new.index) == list(d.index)
    pd.testing.assert_frame_equal(new["close"], d["close"], check_freq=False, check_names=False)
    assert np.allclose(new["volume"][list(UNIVERSE)].iloc[-2:], 1e6)          # scaled by the day both had
    x = pd.read_parquet(tmp_path / f"{last[-1]:%Y%m%d}_all.parquet")
    x.loc[0, "last"] /= 2                                                    # a split
    x.to_parquet(tmp_path / f"{last[-1]:%Y%m%d}_all.parquet")
    with pytest.raises(SystemExit, match="split"):
        prices.add_iex(old, tmp_path)
    with pytest.raises(SystemExit, match="joined"):
        prices.add_iex(d.iloc[:5], tmp_path)


def test_tiingo_bars(monkeypatch):
    seen = []

    class H(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            seen.append((self.path, self.headers["Authorization"]))
            ok = "XLY" not in self.path or len(seen) < 23
            b = json.dumps([{"date": "2026-12-18T00:00:00.000Z", **{f"adj{k}": 10.0 + n for n, k in enumerate(("Open", "High", "Low", "Close", "Volume"))}}] if ok else {"detail": "limit"}).encode()
            self.send_response(200 if ok else 429)
            self.end_headers()
            self.wfile.write(b)

        def log_message(self, *_):
            pass
    srv = http.server.ThreadingHTTPServer(("127.0.0.1", 0), H)
    threading.Thread(target=srv.serve_forever, daemon=True).start()
    monkeypatch.setattr(prices, "TIINGO", f"http://127.0.0.1:{srv.server_port}")
    monkeypatch.delenv("TIINGO_API_KEY", raising=False)
    with pytest.raises(SystemExit, match="free key"):
        prices.from_tiingo()
    monkeypatch.setenv("TIINGO_API_KEY", "test-key")
    d = prices.from_tiingo()
    assert set(d) == set(UNIVERSE) and d["SPY"].loc["2026-12-18", "close"] == 13.0
    assert all(k == "Token test-key" and "test-key" not in p for p, k in seen)
    with pytest.raises(SystemExit, match="429"):
        prices.from_tiingo()
    srv.shutdown()


def test_signal_file():
    s = signal.build(table(900, "2023-01-02", 3))
    assert s["trade_on"] > s["asof"] and set(s["close"]) == set(UNIVERSE)
    ids = [i["id"] for i in s["ideas"]]
    assert "R5" in ids and not {"N1", "N3", "B1"} & set(ids)
    r5 = next(i for i in s["ideas"] if i["id"] == "R5")
    w = np.array(list(r5["weights"].values()))
    assert abs(w.sum()) < 1e-4 and abs(np.abs(w).sum() - 1) < 1e-3            # as much sold short as bought
    assert all(i["verdict"].startswith("Failed.") for i in s["ideas"])


def test_forward_scores_hold_overnight(tmp_path, monkeypatch):
    from northbook.real import forward
    monkeypatch.setattr(forward, "BOOK", tmp_path)
    monkeypatch.setattr(forward, "IEX", tmp_path)
    monkeypatch.setattr(forward, "SUMS", tmp_path / "SHA256SUMS")
    for day, o, c in (("20261222", 100.0, 101.0), ("20261223", 103.0, 104.0), ("20261224", 90.0, 110.0)):
        pd.DataFrame(dict(symbol=["SPY", "TLT"], open=[o, 50.0], last=[c, 50.0])).to_parquet(tmp_path / f"{day}_all.parquet")
    for day, w in (("2026-12-22", {"SPY": 1.0}), ("2026-12-23", {"SPY": -0.5, "TLT": 0.5}), ("2026-12-28", {"SPY": 1.0})):
        (tmp_path / f"{day}.json").write_text(json.dumps(dict(weights={"X": w})))
    with pytest.raises(SystemExit):                                                 # nothing was recorded before the open
        forward.score()
    forward.SUMS.write_text("".join(f"{forward.fingerprint(f)}  {f.name}\n" for f in tmp_path.glob("20*.json")))
    forward.score()
    t = pd.read_csv(tmp_path / "scores.csv")
    assert list(t.day) == ["2026-12-22", "2026-12-23"] and list(t.until) == ["2026-12-23", "2026-12-24"]   # the 28th has no prices yet
    assert t.earned.tolist() == pytest.approx([0.03, -0.5 * (110 / 103 - 1)], abs=1e-5)
    half = dict(zip(forward.UNIVERSE, forward.HALF))
    assert t.cost.tolist() == pytest.approx([half["SPY"] + 1e-4, 1.5 * (half["SPY"] + 1e-4) + 0.5 * (half["TLT"] + 1e-4)], abs=1e-5)
    (tmp_path / "2026-12-22.json").write_text(json.dumps(dict(weights={"X": {"SPY": -1.0}})))
    with pytest.raises(SystemExit):                                                 # changed afterwards
        forward.score()
