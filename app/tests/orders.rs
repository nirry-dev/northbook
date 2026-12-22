//! From a signal to an order: every route, every check, and the stand-in gateway over a real socket.

use northbook::broker::{self, new_york, session};
use northbook::daily::Daily;
use northbook::engine::{Act, Fired, Maker, Metric, Rule};
use northbook::feed::{self, BETTER, Link, Source, WAIT, World};
use northbook::options;
use northbook::orders::{Cmd, Held, Limits, Opt, Orders, Paper, Price, Route, Signal, State, day, now, what};
use northbook::tape::Tape;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn temp(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("northbook-test-{}-{name}", std::process::id()));
    let _ = std::fs::remove_file(&d);
    d
}

/// A connected paper account with nothing in it, and the other end of the line to the broker thread.
fn paper(route: Route, file: Option<PathBuf>) -> (Orders, Receiver<Cmd>) {
    let (tx, rx) = channel();
    let mut o = Orders::new(Route::Tell, Limits::default(), file);
    (o.route, o.paper, o.positions_in, o.pnl, o.send) = (route, Paper::Live { account: "DU1".into(), stand_in: false }, true, Some(0.0), Some(tx));
    (o, rx)
}

fn signal(shares: f64) -> Signal {
    Signal { symbol: "SPY".into(), shares, why: "test".into(), price: Price::Ibkr, bid: 20.00, ask: 20.01, edge: None }
}

fn state(o: &mut Orders, k: &str) -> (State, String) {
    let q = o.find(k).unwrap();
    (q.state, q.note.clone())
}

#[test]
fn each_route_does_only_what_it_says() {
    let (mut o, rx) = paper(Route::Tell, None);
    let k = o.act(&signal(100.0));
    assert_eq!(state(&mut o, &k).0, State::Told);
    o.route = Route::Practice;
    let k = o.act(&signal(100.0));
    assert_eq!(state(&mut o, &k).0, State::Practised);
    o.route = Route::Ask;
    let k = o.act(&signal(100.0));
    assert_eq!(state(&mut o, &k).0, State::Waiting);
    assert!(rx.try_recv().is_err(), "nothing leaves before a yes");
    assert!(o.release(&k, false) && !o.release(&k, false), "a second yes does nothing");
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Cmd::Place { key: k.clone(), hold: false }]);
    assert_eq!(o.find(&k).unwrap().limit, 20.03, "a cent and a bit over the ask");
    o.route = Route::Hold;
    let k = o.act(&signal(-50.0));
    assert_eq!(rx.try_recv(), Ok(Cmd::Place { key: k, hold: true }));
    o.route = Route::Send;
    let k = o.act(&signal(100.0));
    assert_eq!(rx.try_recv(), Ok(Cmd::Place { key: k, hold: false }));
}

#[test]
fn every_check_stops_an_order_and_says_why() {
    let no = |set: &dyn Fn(&mut Orders), s: Signal, why: &str| {
        let (mut o, rx) = paper(Route::Send, None);
        set(&mut o);
        let k = o.act(&s);
        let (st, note) = state(&mut o, &k);
        assert_eq!(st, State::Refused, "{why}: {note}");
        assert!(note.contains(why), "{note} / {why}");
        assert!(rx.try_recv().is_err());
    };
    let own = |n: f64| Held { symbol: "SPY".into(), opt: None, n, cost: 20.0 };
    no(&|o| o.paper = Paper::Off, signal(100.0), "isn't connected");
    no(&|o| o.paper = Paper::Live { account: "U123".into(), stand_in: false }, signal(100.0), "Live accounts are refused");
    no(&|_| (), Signal { price: Price::Simulated, ..signal(100.0) }, "came from the simulator");
    no(&|_| (), Signal { price: Price::Recorded, ..signal(100.0) }, "recorded day");
    no(&|_| (), Signal { price: Price::StandIn, ..signal(100.0) }, "stand-in gateway");
    no(&|o| o.positions_in = false, signal(100.0), "positions yet");
    no(&|o| o.pnl = None, signal(100.0), "loss limit can't be checked");
    no(&|o| o.pnl = Some(-251.0), signal(100.0), "down $251 today");
    no(&|_| (), signal(300.0), "over your $5,000 limit for one order");
    no(&|o| { o.held.insert("SPY".into(), own(400.0)); }, signal(200.0), "over your $10,000 limit");
    no(&|o| o.limits.per_day = 0, signal(100.0), "daily limit");
    no(&|o| o.limits.profile = 2, signal(-10.0), "TFSA account cannot sell short");
    no(&|o| o.limits.order = 25_000.0, signal(2000.0), "over the $25,000 cap");
    no(&|_| (), signal(0.5), "whole number");
    // Getting out is allowed past the loss, size and count limits.
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own(500.0));
    (o.pnl, o.limits.per_day) = (Some(-9_000.0), 0);
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    assert!(matches!(rx.try_recv(), Ok(Cmd::Place { .. })));
    let q = o.list.last().unwrap();
    assert_eq!((q.buy, q.qty, q.limit), (false, 500.0, 19.98));
    // A second close while the first is working has nothing left to sell.
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    assert!(rx.try_recv().is_err());
}

#[test]
fn a_forecast_must_cover_its_costs() {
    let (mut o, rx) = paper(Route::Send, None);
    let k = o.act(&Signal { edge: Some(0.004), ..signal(100.0) });
    let (s, note) = state(&mut o, &k);
    assert!(s == State::Skipped && note.starts_with("The forecast is 0.4¢ a share. Getting in and out costs 2."), "{note}");
    let k = o.act(&Signal { edge: Some(0.05), ..signal(100.0) });
    assert_eq!(rx.try_recv(), Ok(Cmd::Place { key: k, hold: false }));
}

#[test]
fn an_order_is_on_disk_before_it_leaves() {
    let f = temp("journal");
    let (mut o, rx) = paper(Route::Send, Some(f.clone()));
    let k = o.act(&signal(100.0));
    assert!(rx.try_recv().is_ok());
    let last = std::fs::read_to_string(&f).unwrap().lines().last().unwrap().to_string();
    assert!(last.contains(&k) && last.contains("\"Sending\""));
    o.route = Route::Ask;
    let w = o.act(&signal(10.0));
    // Reopened: what was open is unknown, what waited has expired, and sending without asking is off.
    let mut o = Orders::new(Route::Send, Limits::default(), Some(f.clone()));
    assert_eq!((o.route, state(&mut o, &k).0, state(&mut o, &w).0), (Route::Ask, State::Unknown, State::Expired));
    assert_eq!(o.sent_today(), 1, "the daily count survives a restart");
    let _ = std::fs::remove_file(&f);
    // A folder where the file should be: nothing can be written, so nothing is sent.
    let (mut o, rx) = paper(Route::Send, Some(std::env::temp_dir()));
    let k = o.act(&signal(100.0));
    assert!(state(&mut o, &k).1.contains("couldn't write") && rx.try_recv().is_err());
}

#[test]
fn fills_are_counted_once_and_beat_a_cancel() {
    let (mut o, _rx) = paper(Route::Send, None);
    let k = o.act(&signal(100.0));
    o.set(&k, State::Working, "");
    o.fill(&k, "e1", 40.0, 20.0);
    o.fill(&k, "e1", 40.0, 20.0);
    o.fee("e1", 0.5);
    o.fee("e1", 0.5);
    assert_eq!(state(&mut o, &k), (State::Working, "40 of 100 filled".into()));
    assert_eq!(o.exposure("SPY"), 100.0);
    o.cancel(&k, "Cancelling: you asked");
    o.set(&k, State::Cancelled, "");
    o.fill(&k, "e2", 60.0, 20.02);
    let q = o.find(&k).unwrap();
    assert_eq!((q.state, q.filled, q.fees), (State::Filled, 100.0, 0.5));
    assert!((q.paid / q.filled - 20.012).abs() < 1e-9 && o.held["SPY"].n == 100.0);
}

#[test]
fn time_and_the_stop_button() {
    let (mut o, rx) = paper(Route::Ask, None);
    let k = o.act(&signal(100.0));
    o.age(now() + 119);
    assert_eq!(state(&mut o, &k).0, State::Waiting);
    o.age(now() + 122);
    assert_eq!(state(&mut o, &k).0, State::Expired);
    o.route = Route::Send;
    let (a, b) = (o.act(&signal(100.0)), o.act(&signal(50.0)));
    o.set(&a, State::Working, "");
    let _ = rx.try_iter().count();
    o.age(now() + 62);
    assert_eq!(rx.try_iter().collect::<Vec<_>>(), [Cmd::Cancel(a.clone())], "only a working order is chased");
    o.set(&a, State::Cancelled, "");
    o.stop("test");
    assert_eq!((o.route, rx.try_iter().collect::<Vec<_>>()), (Route::Tell, vec![Cmd::Cancel(b)]));
    assert_eq!(o.alarm.as_deref(), Some("test"));
}

fn rule(act: Act, lots: f64) -> Vec<Rule> {
    vec![Rule { on: true, metric: Metric::Price, above: true, level: 1.0, act, lots }]
}

#[test]
fn an_alert_trades_in_practice() {
    let mut w = World::new(3, Maker::default(), vec![]);
    w.orders.route = Route::Practice;
    w.warm_up();
    w.eng.set_rules(rule(Act::Buy, 3.0));
    w.run_for(30.0);
    assert_eq!(w.eng.you.q, 3.0);
    let q = w.orders.list.last().unwrap().clone();
    assert_eq!((q.state, q.qty, q.filled), (State::Practised, 300.0, 300.0));
    assert!((q.paid / q.filled - w.eng.you.fills[0].2 / 100.0).abs() < 1e-9 && q.fees > 0.0);
    w.eng.set_rules(rule(Act::Close, 1.0));
    w.run_for(30.0);
    assert_eq!(w.eng.you.q, 0.0);
    // The same alert with the account route is refused: the simulator's price is not the market's.
    w.orders.route = Route::Send;
    w.eng.set_rules(rule(Act::Sell, 1.0));
    w.run_for(30.0);
    let q = w.orders.list.last().unwrap();
    assert_eq!(q.state, State::Refused);
    // A new day keeps the record.
    let n = w.orders.list.len();
    w.new_day(4);
    assert_eq!(w.orders.list.len(), n);
}

#[test]
fn a_signal_waits_for_a_better_moment() {
    let mut waits = vec![];
    for seed in 0..6 {
        let mut w = World::new(seed, Maker::default(), vec![]);
        (w.orders.route, w.orders.with.wait) = (Route::Practice, true);
        w.warm_up();
        let act = if seed % 2 == 0 { Act::Buy } else { Act::Sell };
        w.eng.set_rules(rule(act, 1.0));
        let before = w.orders.list.len();
        while w.orders.list.len() == before && w.later().is_none() {
            w.run_for(1.0);
        }
        // One second at a time: it goes in the first second whose forecast favours it, and after a minute whatever happens.
        let (t0, side) = (w.eng.now, if act == Act::Buy { 1.0 } else { -1.0 });
        let mut n = 0;
        while w.orders.list.len() == before {
            assert!(side * w.eng.quotes.alpha < BETTER && n < WAIT, "held too long");
            w.run_for(1.0);
            n = w.eng.now - t0;
        }
        assert!(side * w.eng.quotes.alpha >= BETTER || n >= WAIT);
        let q = w.orders.list.last().unwrap();
        assert!(q.why.contains(". Waited ") && q.buy == (act == Act::Buy), "{}", q.why);
        waits.push(n);
        // Closing never waits.
        w.eng.set_rules(rule(Act::Close, 1.0));
        w.run_for(3.0);
        assert_eq!(w.later(), None);
    }
    assert!(waits.iter().any(|n| *n > 0), "{waits:?}");
}

#[test]
fn an_alert_trades_options_in_practice() {
    let mut w = World::new(3, Maker::default(), vec![]);
    (w.orders.route, w.orders.with.options) = (Route::Practice, true);
    w.warm_up();
    w.eng.set_rules(rule(Act::Sell, 2.0));
    w.run_for(30.0);
    let (you, mid) = (&w.eng.you, w.eng.mid());
    assert!(you.q == 0.0 && you.opts.len() == 1 && !you.opts[0].call && you.opts[0].n == 2.0);
    let q = w.orders.list.last().unwrap().clone();
    assert_eq!((q.state, q.buy, q.qty, q.opt.as_ref().unwrap().call), (State::Practised, true, 2.0, false));
    // Just bought: down by the spread and the fee, and never by more than was paid.
    let net = you.net(mid);
    assert!(net < 0.0 && net > -0.2 * 100.0 * q.paid, "{net} on {}", 100.0 * q.paid);
    let worst = -(100.0 * q.paid + q.fees);
    for px in [1.0, 5_000.0, 20_000.0, 1e6] {
        let v: f64 = you.opts.iter().map(|o| 100.0 * o.n * o.worth(1e4, px, 0.3).price).sum();
        assert!(you.cash - you.fees + v >= worst - 1e-6);
    }
    w.eng.set_rules(rule(Act::Close, 1.0));
    w.run_for(30.0);
    assert!(w.eng.you.opts.is_empty() && w.eng.you.opt == 0.0 && w.eng.you.net(w.eng.mid()) < 0.0);
}

#[test]
fn option_prices_agree_with_the_textbook() {
    // SciPy's normal distribution gives the same price; then put-call parity, and slopes against differences.
    let (s, k, t, v) = (49.0, 50.0, 0.3846, 0.20);
    let (c, p) = (options::price(s, k, t, v, true), options::price(s, k, t, v, false));
    assert!((c.price - p.price - (s - k)).abs() < 1e-6 && (c.delta - p.delta - 1.0).abs() < 1e-9);
    assert!((c.price - 1.980132).abs() < 1e-5, "{}", c.price);
    let f = |s: f64, t: f64, v: f64| options::price(s, k, t, v, true).price;
    assert!((c.delta - (f(s + 0.01, t, v) - f(s - 0.01, t, v)) / 0.02).abs() < 1e-4);
    assert!((c.gamma - (f(s + 0.1, t, v) - 2.0 * f(s, t, v) + f(s - 0.1, t, v)) / 0.01).abs() < 1e-3);
    assert!((c.vega - f(s, t, v + 0.005) + f(s, t, v - 0.005)).abs() < 1e-4);
    assert!((c.theta + f(s, t, v) - f(s, t - 1.0 / 365.0, v)).abs() < 1e-3);
    for v in [0.05, 0.2, 0.9] {
        assert!((options::implied(s, k, t, options::price(s, k, t, v, false).price, false).unwrap() - v).abs() < 1e-5);
    }
    assert_eq!((options::implied(s, k, t, 60.0, true), options::price(60.0, 50.0, 0.0, 0.2, true).price), (None, 10.0));
    // IBKR Canada: US$0.65 a contract, US$1 at least, plus the assumed exchange and clearing fees.
    assert!((options::fee(1.0, 2.0) - 1.10).abs() < 1e-9 && (options::fee(10.0, 2.0) - 7.5).abs() < 1e-9 && (options::fee(10.0, 0.04) - 3.5).abs() < 1e-9);
    assert_eq!(options::label(&Opt { expiry: "20270115".into(), strike: 605.0, call: true }), "Jan 15 605 call");
    assert_eq!((options::pick([590.0, 600.0, 612.0], 600.0, 0.02, true), options::pick([590.0, 600.0, 612.0], 600.0, 0.02, false)), (Some(612.0), Some(590.0)));
}

#[test]
fn new_york_time_and_market_hours() {
    let at = |s: &str| {
        let f = time::macros::format_description!("[year]-[month]-[day] [hour]:[minute]");
        time::PrimitiveDateTime::parse(s, f).unwrap()
    };
    for (utc, ny) in [("2026-12-22 14:30", "2026-12-22 09:30"), ("2026-07-01 13:30", "2026-07-01 09:30"), ("2026-03-08 06:59", "2026-03-08 01:59"), ("2026-03-08 07:00", "2026-03-08 03:00"),
                      ("2026-11-01 05:59", "2026-11-01 01:59"), ("2026-11-01 06:00", "2026-11-01 01:00"), ("2027-01-01 03:00", "2026-12-31 22:00")] {
        assert_eq!(new_york(at(utc).assume_utc().unix_timestamp()), at(ny), "{utc}");
    }
    use ibapi::contracts::TradingSession::{Closed, Open};
    let hours = [Closed(at("2026-12-25 00:00").date()), Open { start: at("2026-12-24 09:30"), end: at("2026-12-24 13:00") }, Open { start: at("2026-12-28 09:30"), end: at("2026-12-28 16:00") }];
    let d = |s: &str| Some(at(s).date());
    assert_eq!(session(&hours, at("2026-12-24 10:00")), (true, d("2026-12-24 00:00")));
    assert_eq!(session(&hours, at("2026-12-24 08:00")), (false, d("2026-12-24 00:00")));
    assert_eq!(session(&hours, at("2026-12-24 13:00")), (false, d("2026-12-28 00:00")));
    assert_eq!(session(&hours, at("2026-12-29 10:00")), (false, None));
}

#[test]
fn a_daily_idea_becomes_orders() {
    let f = temp("signal.json");
    std::fs::write(&f, r#"{"asof":"2026-12-18","trade_on":"2026-12-21","close":{"SPY":600.0,"XLE":50.0,"XLK":100.0},
        "ideas":[{"id":"R5","family":"Sector reversal","claim":"Laggards bounce","verdict":"Failed","weights":{"XLE":0.5,"XLK":-0.5}}]}"#).unwrap();
    let d = Daily::load(Some(f.clone())).unwrap();
    let _ = std::fs::remove_file(&f);
    let (mut o, _rx) = paper(Route::Ask, None);
    o.held.insert("SPY".into(), Held { symbol: "SPY".into(), opt: None, n: 4.0, cost: 590.0 });
    o.held.insert("XLE".into(), Held { symbol: "XLE".into(), opt: None, n: 49.8f64.round(), cost: 50.0 });
    // SPY goes, XLK is sold short, and XLE is close enough to leave alone.
    assert_eq!(d.prepare(&d.ideas[0], 5_000.0, &mut o), 2);
    let got: Vec<_> = o.list.iter().map(|q| (q.words(), q.limit, q.state)).collect();
    assert_eq!(got, [("Sell 25 XLK".into(), 99.0, State::Waiting), ("Sell 4 SPY".into(), 594.0, State::Waiting)]);
    o.age(now() + 9_999);
    assert_eq!(o.list[0].state, State::Waiting, "a basket waits for the next open, not two minutes");
    let dir = std::env::temp_dir().join(format!("northbook-test-baskets-{}", std::process::id()));
    let csv = d.basket(&d.ideas[0], 5_000.0, &Orders::new(Route::Tell, Limits::default(), None), &dir).unwrap();
    let text = std::fs::read_to_string(&csv).unwrap();
    assert!(text.contains("BUY,50,XLE,STK,SMART,USD,DAY,LMT,50.50,FALSE,NB-R5-2026-12-21") && text.contains("SELL,25,XLK"), "{text}");
    let _ = std::fs::remove_file(&csv);
    let _ = std::fs::remove_dir(&dir);
    std::fs::write(&f, "{}").unwrap();
    assert!(Daily::load(Some(f.clone())).is_none());
    let _ = std::fs::remove_file(&f);
}

/// A recorded day in the format of northbook/collect/tape.py: a quote every second, with a trade every third.
fn tape(name: &str, secs: u64) -> PathBuf {
    let mut raw = vec![];
    let mut uint = |mut v: u64| {
        while v > 127 {
            raw.push((v & 127) as u8 | 128);
            v >>= 7;
        }
        raw.push(v as u8);
    };
    let zig = |v: i64| ((v << 1) ^ (v >> 63)) as u64;
    let (mut last, mut mid, mut r) = ([0i64; 3], 2_000_000i64, northbook::mt::Mt::new(9));
    for t in 0..secs {
        mid += 100 * (2.0 * r.normal()).round() as i64;
        uint(if t == 0 { 0 } else { 1_000_000 << 1 });
        for (k, p) in [(0, mid - 100), (1, mid + 100)] {
            uint(zig(p - last[k]));
            last[k] = p;
        }
        uint(300);
        uint(500);
        if t % 3 == 0 {
            uint(1);
            uint(zig(mid + 100 - last[2]));
            last[2] = mid + 100;
            uint(100);
        }
    }
    let head = format!(r#"{{"symbol":"SPY","day":"20261218","quotes":{secs},"trades":{},"start":34200.0,"credit":"test"}}"#, secs / 3 + 1);
    let mut z = flate2::write::GzEncoder::new(vec![], flate2::Compression::fast());
    z.write_all(&raw).unwrap();
    let f = temp(name);
    let mut out = b"NBT1".to_vec();
    out.extend((head.len() as u32).to_le_bytes());
    out.extend(head.as_bytes());
    out.extend(z.finish().unwrap());
    std::fs::write(&f, out).unwrap();
    f
}

#[test]
fn a_recorded_day_plays_through() {
    let f = tape("day.nbt", 3_000);
    let t = Tape::open(&f).unwrap();
    let first: Vec<_> = t.clone().take(2).collect();
    assert_eq!(first[0].0, 0.0);
    let mut w = World::new(1, Maker::default(), vec![]);
    w.orders.route = Route::Practice;
    w.replay(t);
    assert_eq!((w.src.symbol(), w.src.live()), ("SPY", false));
    w.warm_up();
    assert!(w.eng.ready() && !w.over && (w.eng.mid() - 20_000.0).abs() < 2_000.0, "{}", w.eng.mid());
    w.eng.set_rules(rule(Act::Buy, 1.0));
    w.run_for(60.0);
    let q = w.orders.list.last().unwrap();
    assert_eq!((q.state, q.price, w.eng.you.q), (State::Practised, Price::Recorded, 1.0));
    w.run_for(9_000.0);
    assert!(w.over && !w.play && w.eng.now > 2_900);
    // A cut-off file is an error, not a crash.
    let raw = std::fs::read(&f).unwrap();
    std::fs::write(&f, &raw[..raw.len() / 2]).unwrap();
    assert!(Tape::open(&f).is_err());
    std::fs::write(&f, b"NBT1").unwrap();
    assert!(Tape::open(&f).is_err());
    let _ = std::fs::remove_file(&f);
}

// --- over a real socket. Needs the lab's Python environment: `cargo test --test orders -- --ignored`

struct Gateway(Child, u16);
impl Gateway {
    fn start(port: u16, more: &[&str]) -> Gateway {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let c = Command::new(root.join(".venv/Scripts/python.exe")).args(["-m", "northbook.ibkr.fakegateway", "--port", &port.to_string()]).args(more).current_dir(root).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let t = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(t.elapsed().as_secs() < 30, "the stand-in gateway did not start");
            std::thread::sleep(Duration::from_millis(100));
        }
        Gateway(c, port)
    }
}
impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(w: &Mutex<World>, what: &str, f: impl Fn(&World) -> bool) {
    let t = Instant::now();
    while !f(&feed::take(w)) {
        assert!(t.elapsed().as_secs() < 25, "{what}: {:?} {:?} {:#?}", feed::take(w).link, feed::take(w).orders.paper, feed::take(w).orders.list.last());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Prices and the paper account both connected.
fn desk(port: u16, route: Route) -> Arc<Mutex<World>> {
    let w = Arc::new(Mutex::new(World::new(1, Maker::default(), vec![])));
    // SPY is near $600 there.
    feed::take(&w).orders.limits = Limits { order: 25_000.0, position: 25_000.0, ..Limits::default() };
    feed::take(&w).orders.route = route;
    feed::connect(w.clone(), port, "SPY".into(), || ());
    broker::connect(w.clone(), port, || ());
    until(&w, "prices", |w| w.link == Link::Live && w.src == Source::Ib { symbol: "SPY".into(), stand_in: true });
    until(&w, "account", |w| matches!(w.orders.paper, Paper::Live { stand_in: true, .. }) && w.orders.positions_in && w.orders.pnl.is_some());
    w
}

/// Raise a signal as if an alert had fired. Returns once there is a record of it.
fn fire(w: &Mutex<World>, act: Act, lots: f64) -> String {
    let n = feed::take(w).orders.list.len();
    feed::take(w).eng.fired.push(Fired { act, lots, why: "test".into() });
    until(w, "a record of the signal", |w| w.orders.list.len() > n);
    feed::take(w).orders.list[n].key.clone()
}

fn is(w: &Mutex<World>, k: &str, s: State) {
    until(w, &format!("{k} to be {s:?}"), |w| w.orders.list.iter().any(|o| o.key == k && o.state == s));
}

#[test]
#[ignore]
fn shares_go_out_fill_and_come_back() {
    let g = Gateway::start(4921, &[]);
    let w = desk(g.1, Route::Ask);
    let k = fire(&w, Act::Buy, 0.2);
    is(&w, &k, State::Waiting);
    assert!(feed::take(&w).orders.release(&k, false));
    is(&w, &k, State::Filled);
    until(&w, "position", |w| w.orders.held.get("SPY").is_some_and(|h| h.n == 20.0));
    until(&w, "fee", |w| w.orders.list.last().unwrap().fees > 0.3);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!(feed::take(&w).orders.exposure("SPY"), 20.0, "the fresh position list counts the fill once");
    // Held in TWS, then cancelled from here.
    feed::take(&w).orders.route = Route::Hold;
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Held);
    feed::take(&w).orders.cancel(&k, "Cancelling: you asked");
    is(&w, &k, State::Cancelled);
    assert_eq!(feed::take(&w).orders.find(&k).unwrap().note, "You asked");
    // Closing sells what is held, straight away on the last route.
    feed::take(&w).orders.route = Route::Send;
    let k = fire(&w, Act::Close, 1.0);
    is(&w, &k, State::Filled);
    until(&w, "flat", |w| w.orders.held.is_empty());
    let k = fire(&w, Act::Close, 1.0);
    is(&w, &k, State::Skipped);
    // The gateway goes while an order is open, and a new one has never heard of it.
    feed::take(&w).orders.route = Route::Hold;
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Held);
    drop(g);
    is(&w, &k, State::Unknown);
    until(&w, "failure", |w| matches!(w.orders.paper, Paper::Failed(_)) && w.orders.alarm.is_some());
    let g = Gateway::start(4921, &[]);
    broker::connect(w.clone(), g.1, || ());
    is(&w, &k, State::Cancelled);
    assert!(feed::take(&w).orders.find(&k).unwrap().note.contains("no longer open at IBKR"));
}

#[test]
#[ignore]
fn options_are_found_quoted_bought_and_sold() {
    let g = Gateway::start(4922, &[]);
    let w = desk(g.1, Route::Send);
    feed::take(&w).orders.with.options = true;
    let k = fire(&w, Act::Buy, 2.0);
    is(&w, &k, State::Filled);
    let q = feed::take(&w).orders.find(&k).unwrap().clone();
    let o = q.opt.clone().unwrap();
    println!("{} at {} ({}), fees {}", q.words(), q.paid / q.filled, q.note, q.fees);
    let left = (northbook::orders::day(now()), o.expiry.clone());
    assert!(o.call && q.buy && q.qty == 2.0 && o.strike % 5.0 == 0.0 && (o.strike - feed::take(&w).eng.mid() / 100.0).abs() <= 2.6, "{o:?} {left:?}");
    let name = what("SPY", Some(&o));
    until(&w, "position", |w| w.orders.held.get(&name).is_some_and(|h| h.n == 2.0 && (h.cost - q.paid / q.filled).abs() < 0.02));
    // A sell signal buys a put rather than selling anything short.
    let k = fire(&w, Act::Sell, 1.0);
    is(&w, &k, State::Filled);
    assert!(feed::take(&w).orders.find(&k).is_some_and(|q| q.buy && !q.opt.as_ref().unwrap().call));
    until(&w, "both", |w| w.orders.held.len() == 2);
    fire(&w, Act::Close, 1.0);
    until(&w, "both sold", |w| w.orders.held.is_empty() && w.orders.list.iter().all(|o| o.state == State::Filled) && w.orders.list.len() == 4);
    // A forecast of a fraction of a cent never pays for an option's spread.
    feed::take(&w).orders.limits.worth = true;
    feed::take(&w).eng.quotes.alpha = 0.4;
    let k = fire(&w, Act::Follow, 1.0);
    is(&w, &k, State::Skipped);
    println!("{}", feed::take(&w).orders.find(&k).unwrap().note);
}

#[test]
#[ignore]
fn late_option_quotes_are_never_sent_unasked() {
    let g = Gateway::start(4923, &["--delayed"]);
    let w = desk(g.1, Route::Send);
    feed::take(&w).orders.with.options = true;
    let k = fire(&w, Act::Buy, 1.0);
    is(&w, &k, State::Refused);
    assert!(feed::take(&w).orders.find(&k).unwrap().note.contains("15 minutes old"));
    feed::take(&w).orders.route = Route::Ask;
    let k = fire(&w, Act::Buy, 1.0);
    is(&w, &k, State::Waiting);
    assert!(feed::take(&w).orders.find(&k).unwrap().note.contains("15 minutes old"));
}

#[test]
#[ignore]
fn a_closed_market_takes_baskets_but_not_alerts() {
    let g = Gateway::start(4924, &["--session", "closed"]);
    let w = desk(g.1, Route::Send);
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Refused);
    assert!(feed::take(&w).orders.find(&k).unwrap().note.contains("market is closed"));
    let next = new_york(now() + 72 * 3600).date();
    let put = |on: String, symbol: &str| {
        let s = Signal { symbol: symbol.into(), shares: 5.0, why: "test".into(), price: Price::Close, bid: 60.0, ask: 60.0, edge: None };
        let mut w = feed::take(&w);
        let k = w.orders.add(&s, 61.0, State::Waiting, Some(("R5".into(), on)));
        assert!(w.orders.release(&k, false));
        k
    };
    let k = put(next.to_string(), "XLE");
    is(&w, &k, State::Working);
    until(&w, "IBKR's note", |w| w.orders.list.iter().any(|o| o.key == k && o.note.contains("09:30:00")));
    let late = put(day(now()).to_string(), "XLE");
    is(&w, &late, State::Refused);
    assert!(feed::take(&w).orders.find(&late).unwrap().note.contains("This signal is for"));
    // Listed in Toronto, or not listed at all.
    for (s, why) in [("DLR.U", "US listings only"), ("NOPE", "NOPE")] {
        let k = put(next.to_string(), s);
        is(&w, &k, State::Refused);
        assert!(feed::take(&w).orders.find(&k).unwrap().note.contains(why));
    }
    feed::take(&w).orders.stop("test");
    is(&w, &k, State::Cancelled);
}
