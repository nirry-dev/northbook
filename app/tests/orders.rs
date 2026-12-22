//! From a signal to an order: every route, every check, and the stand-in gateway over a real socket.

use northbook::broker::{self, new_york, session};
use northbook::daily::Daily;
use northbook::engine::{Act, Engine, FEE_TAKE, Fired, Maker, Metric, Rule, Ticker, WAIT, fee_sell, leans, likeliest};
use northbook::feed::{self, Link, Source, World};
use northbook::options;
use northbook::orders::{Cmd, Held, Limits, News, Opt, Orders, Paper, Price, Route, Signal, State, day, now, what};
use northbook::sim::Book;
use northbook::tape::Tape;
use std::collections::BTreeMap;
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

fn own(symbol: &str, n: f64, cost: f64) -> Held {
    Held { symbol: symbol.into(), opt: None, n, cost, id: 0 }
}

/// What the broker thread and IBKR do with an order that was just sent: number it, then say it is working.
fn working(o: &mut Orders, k: &str) {
    let n = o.list.len() as i32;
    o.find(k).unwrap().id = Some(n);
    o.set(k, State::Working, "");
}

fn sent(rx: &Receiver<Cmd>) -> Vec<Cmd> {
    rx.try_iter().collect()
}

fn state(o: &mut Orders, k: &str) -> (State, String) {
    let q = o.find(k).unwrap();
    (q.state, q.note.clone())
}

/// What the user is told, which they then dismiss.
fn hush(o: &mut Orders) -> Option<String> {
    let a = o.alarm();
    o.alarms.clear();
    a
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
    no(&|o| o.paper = Paper::Off, signal(100.0), "isn't connected");
    no(&|o| o.paper = Paper::Live { account: "U123".into(), stand_in: false }, signal(100.0), "Live accounts are refused");
    no(&|_| (), Signal { price: Price::Simulated, ..signal(100.0) }, "came from the simulator");
    no(&|_| (), Signal { price: Price::Recorded, ..signal(100.0) }, "recorded day");
    no(&|_| (), Signal { price: Price::StandIn, ..signal(100.0) }, "stand-in gateway");
    no(&|o| o.positions_in = false, signal(100.0), "positions yet");
    no(&|o| o.pnl = None, signal(100.0), "loss limit can't be checked");
    no(&|o| o.pnl = Some(-251.0), signal(100.0), "down $251 today");
    no(&|_| (), signal(300.0), "over your $5,000 limit for one order");
    no(&|o| { o.held.insert("SPY".into(), own("SPY", 400.0, 20.0)); }, signal(200.0), "over your $10,000 limit");
    no(&|o| o.limits.per_day = 0, signal(100.0), "daily limit");
    no(&|o| o.limits.profile = 2, signal(-10.0), "TFSA account cannot sell short");
    no(&|o| o.limits.order = 25_000.0, signal(2000.0), "over the $25,000 cap");
    no(&|_| (), signal(0.5), "whole number");
    // Getting out is allowed past the loss, size and count limits.
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 500.0, 20.0));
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
    // Reopened: what was open is unknown, what waited has expired, and sending without asking is off. An order that had
    // no number yet never left. One held in TWS is still there, as far as anyone can tell.
    o.route = Route::Send;
    let (a, h) = (o.act(&signal(20.0)), o.act(&signal(30.0)));
    working(&mut o, &a);
    o.set(&h, State::Held, "");
    let mut o = Orders::new(Route::Send, Limits::default(), Some(f.clone()));
    assert_eq!((o.route, state(&mut o, &a).0, state(&mut o, &w).0), (Route::Ask, State::Unknown, State::Expired));
    assert_eq!((state(&mut o, &k).0, state(&mut o, &h).0), (State::Cancelled, State::Held));
    assert_eq!(o.sent_today(), 2, "the daily count survives a restart");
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
    let q = o.find(&k).unwrap();
    assert_eq!((q.state, q.remarks().as_str()), (State::Working, "40 of 100 filled at $20.00"));
    assert_eq!(o.exposure("SPY"), 100.0);
    o.cancel(&k, "Cancelling: you asked");
    o.set(&k, State::Cancelled, "");
    o.fill(&k, "e2", 60.0, 20.02);
    let q = o.find(&k).unwrap();
    assert_eq!((q.state, q.filled, q.fees), (State::Filled, 100.0, 0.5));
    assert!((q.paid / q.filled - 20.012).abs() < 1e-9 && o.held["SPY"].n == 100.0);
}

#[test]
fn a_damaged_record_loses_only_what_is_damaged() {
    let dir = std::env::temp_dir().join(format!("northbook-test-record-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join("orders.jsonl");
    let new = || Orders::new(Route::Tell, Limits::default(), Some(f.clone()));
    let mut o = new();
    let k: Vec<_> = (0..3).map(|_| o.act(&signal(100.0))).collect();
    let text = std::fs::read(&f).unwrap();
    let line: Vec<_> = text.split(|b| *b == b'\n').collect();
    // The second line is noise that isn't even text, and the last was cut off when the computer went down.
    let broken = [line[0], &[0xff, 0x00, 0xc3], line[2], &line[1][..40]].join(&b'\n');
    std::fs::write(&f, &broken).unwrap();
    let mut o = new();
    let keys = |o: &Orders| o.list.iter().map(|q| q.key.clone()).collect::<Vec<_>>();
    assert_eq!(keys(&o), [k[0].clone(), k[2].clone()]);
    assert_eq!(hush(&mut o).unwrap(), "Part of Northbook's record of your orders was damaged, so an order may be missing here. Look in TWS for what is open. The damaged file is kept as orders.old.jsonl");
    assert_eq!(std::fs::read(dir.join("orders.old.jsonl")).unwrap(), broken);
    let mut o = new();
    assert_eq!((keys(&o), o.alarm()), (vec![k[0].clone(), k[2].clone()], None), "said once");
    // Its own names go on where IBKR has not seen them, however soon it is opened again.
    let n = o.act(&signal(50.0));
    assert!(!k.contains(&n), "{n}");
    // A line that was cut off is no damage by itself, and doesn't swallow the next.
    let mut half = std::fs::read(&f).unwrap();
    half.extend(&line[1][..40]);
    std::fs::write(&f, &half).unwrap();
    let mut o = new();
    assert_eq!((o.list.len(), o.alarm()), (3, None));
    let n = o.act(&signal(50.0));
    assert!(keys(&new()).contains(&n));
    // A record that can't be opened is said, and nothing is sent without one.
    std::fs::remove_file(&f).unwrap();
    std::fs::create_dir(&f).unwrap();
    let mut o = new();
    assert!(hush(&mut o).unwrap().starts_with("Northbook can't read its record of your orders: "));
    let (p, rx) = paper(Route::Send, Some(f.clone()));
    o = p;
    let k = o.act(&signal(100.0));
    assert_eq!((state(&mut o, &k), sent(&rx)), ((State::Refused, "Northbook couldn't write its order record, so nothing was sent".into()), vec![]));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_order_left_in_tws_waits_for_its_own_day() {
    let (mut o, _rx) = paper(Route::Hold, None);
    let (t, night) = (now(), 86_400);
    let put = |o: &mut Orders, basket: Option<(String, String)>| {
        let k = o.add(&signal(10.0), 20.0, State::Held, basket);
        o.find(&k).unwrap().sent = t;
        k
    };
    let (alert, idea) = (put(&mut o, None), put(&mut o, Some(("R5".into(), day(t + 3 * night).to_string()))));
    o.age(t + 2 * night);
    let left = "It was left unsent. TWS drops it when the day ends";
    assert_eq!((state(&mut o, &alert), state(&mut o, &idea).0), ((State::Expired, left.into()), State::Held));
    // Sent from there after the day it was made, it is the user's own, and no minute ends it.
    o.heard(&alert, News::Open, 0.0, 10.0);
    assert_eq!(state(&mut o, &alert), (State::Working, "Sent from TWS".into()));
    o.age(now() + 3_600);
    assert_eq!(state(&mut o, &alert).0, State::Working);
    o.age(t + 4 * night);
    assert_eq!(state(&mut o, &idea), (State::Expired, left.into()));
}

#[test]
fn after_a_restart_a_position_is_closed_as_before_but_never_unasked() {
    for (route, saved, out) in [(Route::Tell, Some(Route::Send), Route::Ask), (Route::Tell, Some(Route::Hold), Route::Hold), (Route::Tell, None, Route::Tell), (Route::Practice, Some(Route::Ask), Route::Practice)] {
        let mut o = Orders::new(route, Limits::default(), None);
        o.spare(saved);
        assert_eq!((o.route, o.way_out()), (route, out));
    }
}

#[test]
fn an_unknown_order_is_ours_only_by_its_name() {
    let mut o = Orders::new(Route::Tell, Limits::default(), None);
    for key in ["", "NB-", "scale-in-4", "NB-A1-2026-12-22", "NB-6fa3c1-", "XNB-6fa3c1-4"] {
        o.stray(key, "Buy 1 SPY".into());
        assert_eq!(o.alarm(), None, "{key}");
    }
    o.stray("NB-6fa3c1-4", "Buy 10 SPY".into());
    assert_eq!(hush(&mut o).as_deref(), Some("IBKR has an order from Northbook open that is not in its record: Buy 10 SPY. Look in TWS"));
    o.stray("NB-6fa3c1-4", "Buy 10 SPY".into());
    assert_eq!(o.alarm(), None, "said once");
}

#[test]
fn the_loss_limit_speaks_the_accounts_currency() {
    let (mut o, _rx) = paper(Route::Send, None);
    (o.pnl, o.money) = (Some(-300.0), Some("CAD".into()));
    let k = o.act(&signal(100.0));
    assert_eq!(state(&mut o, &k), (State::Refused, "The paper account is down C$300 today, past your C$250 limit".into()));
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
    working(&mut o, &a);
    sent(&rx);
    // One that IBKR never looked up is given up after 20 seconds, and does not count as sent.
    o.age(now() + 19);
    assert_eq!((state(&mut o, &b).0, o.sent_today()), (State::Sending, 2));
    o.age(now() + 21);
    assert_eq!((state(&mut o, &b).0, o.sent_today()), (State::Cancelled, 1));
    // One that chases a quote is cancelled after a minute, once.
    o.age(now() + 62);
    o.age(now() + 63);
    assert_eq!(sent(&rx), [Cmd::Cancel(a.clone())]);
    // One in TWS is the user's until the day ends.
    let h = o.act(&signal(10.0));
    o.set(&h, State::Held, "");
    o.age(now() + 600);
    assert_eq!(state(&mut o, &h).0, State::Held);
    o.age(now() + 90_000);
    assert_eq!(state(&mut o, &h).0, State::Expired);
}

#[test]
fn stop_reaches_orders_on_their_way() {
    let (mut o, rx) = paper(Route::Send, None);
    o.with.options = true;
    let (p, _) = (o.act(&signal(100.0)), o.with.options = false);
    let (a, b) = (o.act(&signal(100.0)), o.act(&signal(50.0)));
    working(&mut o, &a);
    sent(&rx);
    o.stop("test");
    // The first was being priced, the third had no number yet, so neither can leave any more.
    assert_eq!((o.route, sent(&rx)), (Route::Tell, vec![Cmd::Cancel(a.clone())]));
    assert_eq!([&p, &a, &b].map(|k| state(&mut o, k).0), [State::Skipped, State::Working, State::Cancelled]);
    assert_eq!((o.sent_today(), o.alarm().as_deref()), (1, Some("test")));
    // The line to IBKR is down: say so, and remember to cancel once it is back.
    let (mut o, rx) = paper(Route::Send, None);
    let (a, h) = (o.act(&signal(100.0)), o.act(&signal(50.0)));
    working(&mut o, &a);
    o.set(&h, State::Held, "");
    drop(rx);
    o.lost();
    assert_eq!([&a, &h].map(|k| state(&mut o, k).0), [State::Unknown, State::Held]);
    o.stop("test");
    assert_eq!(o.alarm().as_deref(), Some("IBKR can't be reached, so 2 orders may still be open there. Cancel them in TWS, or connect again and Northbook does. test"));
    assert!(o.list.iter().all(|q| q.unwanted && q.remarks() == "Cancelling: everything was stopped. IBKR can't be reached, so Northbook asks again once it can"));
    o.stop("test");
    assert_eq!(o.alarm().as_deref().unwrap().matches("test").count(), 1, "a second press repeats nothing");
}

#[test]
fn closing_cancels_first_and_sells_what_is_really_held() {
    for (route, got) in [(Route::Send, 0.0), (Route::Send, 40.0), (Route::Hold, 0.0), (Route::Hold, 40.0)] {
        let (mut o, rx) = paper(route, None);
        let b = o.act(&signal(100.0));
        working(&mut o, &b);
        if route == Route::Hold {
            o.set(&b, State::Held, "");
        }
        sent(&rx);
        // A loss past the limit and no orders left today: neither holds a way out back.
        (o.pnl, o.limits.per_day) = (Some(-9000.0), 0);
        o.close("SPY", "test", Price::Ibkr, 20.10, 20.11);
        assert_eq!(sent(&rx), [Cmd::Cancel(b.clone())], "nothing is sold while the buy may still fill");
        assert_eq!(o.closing(), ["SPY"]);
        let k = o.act(&signal(10.0));
        assert_eq!(state(&mut o, &k), (State::Refused, "SPY is being closed".into()));
        // Part of it fills before the cancel gets there.
        if got > 0.0 {
            o.fill(&b, "e1", got, 20.0);
        }
        o.set(&b, State::Cancelled, "");
        o.carry_on("SPY", Price::Ibkr, 20.10, 20.11);
        if got > 0.0 {
            assert_eq!(sent(&rx), [], "IBKR's list may not have that fill yet");
            o.moved.clear();
            o.carry_on("SPY", Price::Ibkr, 20.20, 20.21);
            let q = o.list.last().unwrap().clone();
            assert_eq!((q.buy, q.qty, q.limit, q.closing), (false, got, 20.18, true));
            assert_eq!(sent(&rx), [Cmd::Place { key: q.key.clone(), hold: route == Route::Hold }]);
            o.set(&q.key, if route == Route::Hold { State::Held } else { State::Working }, "");
            o.carry_on("SPY", Price::Ibkr, 20.20, 20.21);
            assert_eq!(o.closing().is_empty(), route == Route::Hold, "in TWS the user goes on with it");
            o.fill(&q.key, "e2", got, 20.2);
            o.moved.clear();
            o.held.remove("SPY");
            o.carry_on("SPY", Price::Ibkr, 20.20, 20.21);
        } else {
            assert_eq!(o.list.last().unwrap().note, "There is no position to close");
        }
        assert!(o.closing().is_empty() && o.alarm().is_none() && sent(&rx).is_empty(), "{:?}", o.alarm());
    }
}

#[test]
fn a_position_is_sold_once() {
    // Two alerts ask to close it. The newer order takes the older one's place.
    let (mut o, rx) = paper(Route::Ask, None);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.close("SPY", "one", Price::Ibkr, 20.0, 20.01);
    o.close("SPY", "two", Price::Ibkr, 20.0, 20.01);
    let keys: Vec<_> = o.list.iter().map(|q| q.key.clone()).collect();
    assert_eq!(keys.iter().map(|k| o.release(k, false)).collect::<Vec<_>>(), [false, true]);
    assert_eq!(sent(&rx).len(), 1);
    // A third while the sale is open changes nothing.
    o.close("SPY", "three", Price::Ibkr, 20.0, 20.01);
    assert_eq!((o.list.last().unwrap().note.as_str(), sent(&rx).len()), ("It is already being closed", 0));
    // Sold by hand in TWS before the yes: there is nothing to sell any more, and only as much as is left can go.
    for (left, why) in [(0.0, "There is nothing left to close"), (30.0, "Only 30 are left to close")] {
        let (mut o, rx) = paper(Route::Ask, None);
        o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
        o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
        o.held.insert("SPY".into(), own("SPY", left, 20.0));
        let k = o.list[0].key.clone();
        assert!(!o.release(&k, false) && sent(&rx).is_empty());
        assert_eq!(state(&mut o, &k), (State::Refused, why.into()));
        // It says so if anything is still held.
        o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
        assert_eq!(o.alarm().as_deref(), (left > 0.0).then_some("SPY is still held. Only 30 are left to close"));
    }
    // IBKR's report of a position can come before the fill behind it. Until the list is sent again, the smaller number counts.
    let (mut o, _rx) = paper(Route::Send, None);
    let k = o.act(&signal(100.0));
    working(&mut o, &k);
    o.fill(&k, "e1", 40.0, 20.0);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.fill(&k, "e2", 60.0, 20.0);
    assert_eq!((o.held["SPY"].n, o.moved["SPY"].n), (160.0, 100.0));
    let q = |n: f64| northbook::orders::Order { closing: true, buy: false, qty: n, ..o.list[0].clone() };
    assert_eq!((o.refuse(&q(60.0)), o.refuse(&q(100.0))), (None, Some("Only 60 are left to close".into())));
}

#[test]
fn a_sale_that_does_not_fill_follows_the_price() {
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    for (round, bid) in [19.5, 19.0, 18.5].into_iter().enumerate() {
        let k = o.list.last().unwrap().key.clone();
        assert_eq!(sent(&rx), [Cmd::Place { key: k.clone(), hold: false }]);
        working(&mut o, &k);
        o.age(now() + 62);
        assert_eq!(sent(&rx), [Cmd::Cancel(k.clone())]);
        o.carry_on("SPY", Price::Ibkr, bid, bid + 0.01);
        assert!(sent(&rx).is_empty(), "one at a time");
        o.heard(&k, News::Cancelled, 0.0, 100.0);
        list(&mut o, &[("SPY", 100.0)]);
        o.carry_on("SPY", Price::Ibkr, bid, bid + 0.01);
        assert_eq!(o.list.len(), (round + 2).min(3));
        if round < 2 {
            assert_eq!(o.list.last().unwrap().limit, bid - 0.01);
        }
    }
    assert_eq!(o.alarm().as_deref(), Some("SPY is still held after 3 tries. Not filled within a minute"));
    assert!(sent(&rx).is_empty() && o.closing().is_empty());
    // Cancelled by hand in TWS: that is the user's word, so it is not sent again.
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let k = o.list[0].key.clone();
    working(&mut o, &k);
    o.set(&k, State::Cancelled, "");
    o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
    assert_eq!((o.list.len(), o.alarm().as_deref()), (1, Some("SPY is still held. Its sale was cancelled in TWS or by IBKR")));
    assert_eq!(sent(&rx).len(), 1);
    // IBKR never confirms the cancel of an open buy: say so rather than sell blind.
    let b = o.act(&signal(10.0));
    working(&mut o, &b);
    o.alarms.clear();
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    o.age(now() + 21);
    assert!(o.closing().is_empty() && o.alarm().as_deref().unwrap().starts_with("SPY may still be held. IBKR did not confirm"));
}

#[test]
fn large_and_odd_positions_can_be_closed() {
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 100.5, 590.0));
    o.close("SPY", "test", Price::Ibkr, 600.0, 600.01);
    let q = o.list[0].clone();
    assert_eq!((q.state, q.qty, sent(&rx).len()), (State::Sending, 100.0, 1), "$60,000 is over the cap, which is for getting in");
    working(&mut o, &q.key);
    o.fill(&q.key, "e", 100.0, 600.0);
    o.moved.clear();
    o.carry_on("SPY", Price::Ibkr, 600.0, 600.01);
    assert!(o.alarm().as_deref().unwrap().starts_with("0.5000 of a share of SPY is still held"), "{:?}", o.alarm());
    // More than is held is not a way out.
    o.held.insert("SPY".into(), own("SPY", 100.0, 590.0));
    let k = o.act(&Signal { bid: 600.0, ask: 600.01, ..signal(-101.0) });
    assert!(state(&mut o, &k).1.contains("over the $25,000 cap"));
    // The way out of a short position is to buy, and an open purchase counts towards it.
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", -2000.0, 20.0));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let q = o.list[0].clone();
    assert_eq!((q.buy, q.qty, q.state, sent(&rx).len()), (true, 2000.0, State::Sending, 1));
}

#[test]
fn a_close_needs_the_account_and_a_loss_stop_lets_it_finish() {
    let (mut o, _rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.lost();
    o.paper = Paper::Off;
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    assert_eq!(o.list[0].state, State::Refused);
    assert_eq!(o.alarm().as_deref(), Some("SPY was not closed. The paper account isn't connected"));
    // Connected a moment ago, IBKR has yet to list the positions. The sale waits for them.
    let (mut o, rx) = paper(Route::Send, None);
    o.link(false, false);
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    o.age(now() + 600);
    assert_eq!((o.closing(), o.list.len(), o.alarm().as_deref()), (vec!["SPY"], 0, None));
    list(&mut o, &[("SPY", 100.0)]);
    o.carry_on("SPY", Price::Ibkr, 19.0, 19.01);
    assert_eq!((o.list[0].qty, o.list[0].limit, sent(&rx).len()), (100.0, 18.99, 1));
    // The connection comes back while an option's sale waits for its quote or for a yes. It is offered again after the list.
    for route in [Route::Send, Route::Ask] {
        let (mut o, rx) = paper(route, None);
        let opt = Opt { expiry: "20270122".into(), strike: 600.0, call: true };
        o.held.insert("SPY Jan 22 600 call".into(), Held { opt: Some(opt.clone()), ..own("SPY", 2.0, 14.0) });
        o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
        let k = o.list[0].key.clone();
        assert_eq!((state(&mut o, &k).0, sent(&rx)), (State::Pricing, vec![Cmd::Price(k.clone())]));
        let held = o.held.clone();
        o.link(false, false);
        let q = o.find(&k).unwrap();
        (q.limit, q.state) = (13.88, State::Waiting);
        o.route_on(&k);
        assert!(!o.release(&k, false));
        o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
        o.age(now() + 5);
        assert_eq!((state(&mut o, &k).0, o.list.len(), o.closing().len(), o.alarm().as_deref()), (State::Cancelled, 1, 1, None));
        o.listed(held, Instant::now() + Duration::from_secs(2));
        o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
        let again = o.list[1].key.clone();
        assert_eq!((state(&mut o, &again).0, o.list[1].qty, sent(&rx)), (State::Pricing, 2.0, vec![Cmd::Price(again)]));
    }
    // Or while the broker thread looks it up to send it.
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let k = o.list[0].key.clone();
    assert_eq!((state(&mut o, &k).0, sent(&rx).len(), o.sent_today()), (State::Sending, 1, 1));
    o.link(false, false);
    let why = o.refuse(&o.list[0]).unwrap();
    o.decline(&k, why);
    assert_eq!((state(&mut o, &k).0, o.sent_today(), o.closing()), (State::Cancelled, 0, vec!["SPY"]));
    list(&mut o, &[("SPY", 100.0)]);
    o.carry_on("SPY", Price::Ibkr, 19.0, 19.01);
    assert_eq!((o.list[1].limit, sent(&rx).len(), o.alarm().as_deref()), (18.99, 1, None));
    // One that is turned down on its way out has not been sent, so it does not count toward the day's orders.
    let (mut o, _rx) = paper(Route::Send, None);
    let b = o.act(&signal(10.0));
    assert_eq!(o.sent_today(), 1);
    o.decline(&b, "The market is closed");
    assert_eq!((state(&mut o, &b), o.sent_today()), ((State::Refused, "The market is closed".into()), 0));
    // The daily loss limit cancels the buy but leaves the sale alone.
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    let b = o.act(&Signal { symbol: "XLE".into(), ..signal(10.0) });
    working(&mut o, &b);
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let s = o.list[1].key.clone();
    working(&mut o, &s);
    sent(&rx);
    o.halt("down too much", true);
    assert_eq!((o.route, sent(&rx)), (Route::Tell, vec![Cmd::Cancel(b)]));
    // It is pulled after its minute, and sold again at the new price although the route is off.
    o.age(now() + 62);
    o.set(&s, State::Cancelled, "");
    o.carry_on("SPY", Price::Ibkr, 19.0, 19.01);
    assert_eq!((o.list.last().unwrap().limit, sent(&rx).len()), (18.99, 2));
    // The connection goes in the middle of it.
    o.lost();
    assert!(o.alarm().as_deref().unwrap().starts_with("SPY may still be held. The paper connection closed"));
    // Positions can still be closed by the route there was, until the user picks one or stops everything.
    let (mut o, rx) = paper(Route::Send, None);
    let end: [fn(&mut Orders); 3] = [|_| (), |o| o.choose(Route::Tell), |o| o.stop("test")];
    for (n, end) in end.into_iter().enumerate() {
        o.choose(Route::Send);
        o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
        o.halt("down too much", true);
        o.halt("down too much", true);
        end(&mut o);
        o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
        assert_eq!((o.route, o.way_out(), sent(&rx).len()), if n == 0 { (Route::Tell, Route::Send, 1) } else { (Route::Tell, Route::Tell, 0) });
        o.stop("test");
        o.list.clear();
    }
    // Stopped by hand, practice stops too. The loss limit leaves it alone.
    for (spare, left) in [(true, Route::Practice), (false, Route::Tell)] {
        let (mut o, _rx) = paper(Route::Practice, None);
        o.halt("test", spare);
        assert_eq!((o.route, o.way_out()), (left, left));
    }
}

#[test]
fn a_second_close_takes_what_the_first_left() {
    let (mut o, rx) = paper(Route::Send, None);
    let call = Opt { expiry: "20270122".into(), strike: 600.0, call: true };
    let name = "SPY Jan 22 600 call";
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.held.insert(name.into(), Held { opt: Some(call), ..own("SPY", 2.0, 14.0) });
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let (s, c) = (o.list[0].key.clone(), o.list[1].key.clone());
    assert_eq!(o.closing(), ["SPY", name]);
    working(&mut o, &s);
    o.cancel(&c, "");
    assert_eq!((o.closing(), sent(&rx).len()), (vec!["SPY"], 2));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let again = o.list.last().unwrap().clone();
    assert_eq!((again.what().as_str(), again.qty, sent(&rx)), (name, 2.0, vec![Cmd::Price(again.key.clone())]));
    assert_eq!((state(&mut o, &s).0, o.closing()), (State::Working, vec!["SPY", name]));
    // With all of it on sale there is nothing to add.
    working(&mut o, &again.key);
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    assert_eq!((o.list.last().unwrap().note.as_str(), sent(&rx).len()), ("It is already being closed", 0));
    // An option that a signal is still looking for goes by the stock's name. It is dropped, and the stock's sale is not.
    o.cancel(&again.key, "");
    o.heard(&again.key, News::Cancelled, 0.0, 2.0);
    list(&mut o, &[("SPY", 100.0)]);
    o.held.insert(name.into(), Held { opt: again.opt.clone(), ..own("SPY", 2.0, 14.0) });
    o.with.options = true;
    let b = o.act(&signal(100.0));
    assert_eq!((state(&mut o, &b).0, o.find(&b).unwrap().what().as_str()), (State::Pricing, "SPY"));
    sent(&rx);
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let last = o.list.last().unwrap().key.clone();
    assert_eq!((state(&mut o, &b), state(&mut o, &s).0, sent(&rx)), ((State::Skipped, "Replaced: the position is being closed".into()), State::Working, vec![Cmd::Price(last)]));
}

#[test]
fn shares_sold_by_hand_are_not_sold_again() {
    for (had, left) in [(20.0, 0.0), (20.0, 5.0), (-20.0, -5.0)] {
        let (mut o, rx) = paper(Route::Send, None);
        o.held.insert("SPY".into(), own("SPY", had, 20.0));
        o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
        let k = o.list[0].key.clone();
        working(&mut o, &k);
        sent(&rx);
        let t = now();
        // A part that filled is counted in both, whichever comes first.
        o.heard(&k, News::Open, 4.0, 16.0);
        o.held.insert("SPY".into(), own("SPY", had * 0.8, 20.0));
        o.age(t);
        o.age(t + 9);
        assert!(sent(&rx).is_empty());
        o.held.insert("SPY".into(), own("SPY", left, 20.0));
        o.age(t + 10);
        o.age(t + 12);
        assert!(sent(&rx).is_empty(), "a report of a fill may be on its way");
        o.age(t + 13);
        assert_eq!(sent(&rx), [Cmd::Cancel(k.clone())]);
        o.heard(&k, News::Cancelled, 4.0, 16.0);
        list(&mut o, &[("SPY", left)]);
        o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
        assert_eq!(state(&mut o, &k), (State::Cancelled, "Less is held now than it would sell".into()));
        assert_eq!(o.list[1..].iter().map(|q| q.signed()).collect::<Vec<_>>(), if left == 0.0 { vec![] } else { vec![-left] });
        assert_eq!(o.alarm(), None);
    }
    // IBKR's position can come before the fill behind it. Both count then, until the next list, and that is no sale by hand.
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 20.0, 20.0));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let k = o.list[0].key.clone();
    working(&mut o, &k);
    sent(&rx);
    o.held.insert("SPY".into(), own("SPY", 16.0, 20.0));
    o.fill(&k, "e1", 4.0, 20.0);
    assert_eq!(o.held["SPY"].n, 12.0);
    for t in [0, 9] {
        o.age(now() + t);
    }
    assert!(sent(&rx).is_empty());
}

#[test]
fn what_the_user_sends_from_tws_is_theirs() {
    let (mut o, rx) = paper(Route::Hold, None);
    let k = o.act(&signal(10.0));
    working(&mut o, &k);
    o.set(&k, State::Held, "");
    sent(&rx);
    o.heard(&k, News::Open, 0.0, 10.0);
    o.age(now() + 7_200);
    assert_eq!((state(&mut o, &k), sent(&rx).len()), ((State::Working, "Sent from TWS".into()), 0));
    // Sent while nobody was listening: its first fill tells.
    let k = o.act(&signal(20.0));
    working(&mut o, &k);
    o.set(&k, State::Held, "");
    o.fill(&k, "e1", 5.0, 20.0);
    o.heard(&k, News::Open, 5.0, 15.0);
    sent(&rx);
    o.age(now() + 7_200);
    assert_eq!((state(&mut o, &k).0, sent(&rx).len()), (State::Working, 0));
    // The daily loss limit and a close still reach it.
    o.halt("test", true);
    assert_eq!(sent(&rx).len(), 2);
}

#[test]
fn what_has_stopped_being_true_is_taken_back() {
    let (mut o, _rx) = paper(Route::Send, None);
    let k = o.act(&signal(100.0));
    working(&mut o, &k);
    let lines = |o: &mut Orders| {
        o.age(now());
        o.alarms.iter().map(|a| a.0.split(['.', ',']).next().unwrap().to_string()).collect::<Vec<_>>()
    };
    o.link(true, false);
    o.stop("test");
    assert_eq!(lines(&mut o), ["TWS has lost its connection to IBKR", "test", "TWS can't reach IBKR"]);
    o.link(false, false);
    assert_eq!(lines(&mut o), ["test", "TWS can't reach IBKR"]);
    list(&mut o, &[]);
    o.heard(&k, News::Cancelled, 0.0, 100.0);
    assert_eq!(lines(&mut o), ["test"]);
    // A position that is still there, until it is not.
    o.alarms.clear();
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.route = Route::Send;
    let (send, live) = (o.send.clone(), o.paper.clone());
    o.lost();
    o.paper = Paper::Off;
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    assert_eq!(lines(&mut o), ["SPY was not closed"]);
    (o.send, o.paper) = (send, live);
    o.link(false, false);
    list(&mut o, &[("SPY", 100.0)]);
    assert_eq!(lines(&mut o), ["SPY was not closed"]);
    list(&mut o, &[("XLE", 100.0)]);
    assert_eq!(lines(&mut o), Vec::<String>::new());
    // No prices, until there are.
    let (mut w, _rx) = live_desk();
    w.heard = Instant::now() - Duration::from_secs(121);
    w.pass(1.0);
    assert_eq!(lines(&mut w.orders), ["No new SPY price for 2 minutes"]);
    w.orders.alarms.clear();
    w.pass(1.5);
    assert_eq!(lines(&mut w.orders), Vec::<String>::new());
    w.quote(2.0, at(2_000.0));
    w.heard = Instant::now() - Duration::from_secs(121);
    w.pass(3.0);
    assert_eq!(lines(&mut w.orders).len(), 1);
    w.quote(4.0, at(2_000.0));
    assert_eq!(lines(&mut w.orders), Vec::<String>::new());
    // Or until the user looks at other prices.
    w.heard = Instant::now() - Duration::from_secs(121);
    w.pass(5.0);
    assert_eq!(lines(&mut w.orders).len(), 1);
    w.go_live(Source::Ib { symbol: "QQQ".into(), stand_in: false }, 2_000.0);
    assert_eq!(lines(&mut w.orders), ["One alert waits until SPY prices are on again"]);
    w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 2_000.0);
    w.quote(6.0, at(2_000.0));
    w.orders.alarms.clear();
    // An outage matters to an alert that trades, even with nothing open.
    let mut said = |needed| {
        w.orders.link(false, false);
        w.orders.link(true, needed);
        lines(&mut w.orders)
    };
    assert_eq!((said(false), said(true)), (vec![], vec!["TWS has lost its connection to IBKR".to_string()]));
    assert!(w.trades());
    w.orders.halt("test", true);
    assert!(w.trades(), "it can still close a position");
    w.orders.stop("test");
    assert!(!w.trades());
    w.orders.choose(Route::Send);
    w.eng.set_rules(vec![Rule { on: false, ..rule(Act::Close, 1.0)[0] }]);
    assert!(!w.trades());
}

/// Live prices with an alert on them that trades.
fn live_desk() -> (World, Receiver<Cmd>) {
    let (mut w, rx) = live(Route::Send);
    w.eng.set_rules(vec![Rule { above: false, home: Ticker::new("SPY"), ..rule(Act::Close, 1.0)[0] }]);
    w.quote(0.0, at(2_000.0));
    (w, rx)
}

#[test]
fn an_order_in_another_account_is_not_called_over() {
    let (mut o, _rx) = paper(Route::Send, None);
    let (a, b) = (o.act(&signal(10.0)), o.act(&signal(20.0)));
    for (k, account) in [(&a, "DU1"), (&b, "DU2")] {
        working(&mut o, k);
        o.set(k, State::Unknown, "");
        o.find(k).unwrap().account = account.into();
    }
    let asked = o.doubtful();
    o.missing(&asked, true);
    assert_eq!(state(&mut o, &a), (State::Cancelled, "It is no longer open at IBKR".into()));
    assert_eq!(state(&mut o, &b), (State::Expired, "It went to another paper account, DU2. Look for it there".into()));
}

#[test]
fn another_account_ends_no_word_of_the_last() {
    let to = |o: &mut Orders, account: &str, held: &[(&str, f64)]| {
        let (tx, rx) = channel();
        (o.send, o.paper) = (Some(tx), Paper::Live { account: account.into(), stand_in: false });
        o.link(false, false);
        let asked = o.doubtful();
        o.missing(&asked, true);
        list(o, held);
        o.age(now());
        rx
    };
    let gone = |o: &mut Orders| {
        o.lost();
        o.paper = Paper::Off;
    };
    // An order that could not be cancelled, and a position that was being sold.
    for close in [false, true] {
        for (account, held, kept) in [("DU1", vec![], false), ("DU2", vec![], true), ("DU2", vec![("SPY", 5.0)], true)] {
            let (mut o, _rx) = paper(Route::Send, None);
            if close {
                o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
                o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
            } else {
                o.act(&signal(100.0));
            }
            let k = o.list[0].key.clone();
            working(&mut o, &k);
            o.find(&k).unwrap().account = "DU1".into();
            gone(&mut o);
            if !close {
                o.stop("test");
                o.alarms.remove(0);
            }
            let was = o.alarm();
            assert_eq!(was.as_deref(), Some(if close { "SPY may still be held. The paper connection closed while it was being sold, so look in TWS" } else { "IBKR can't be reached, so one order may still be open there. Cancel it in TWS, or connect again and Northbook does" }));
            let _rx = to(&mut o, account, &held);
            assert_eq!(o.alarm(), was.filter(|_| kept), "{close} {account} {held:?}");
            // Until the user has read it, whatever this account holds.
            gone(&mut o);
            let _rx = to(&mut o, account, &[]);
            assert_eq!((hush(&mut o).is_some(), o.closing().len()), (kept, 0));
        }
    }
    // A close that was asked for as the new account came up is about that one.
    let (mut o, _rx) = paper(Route::Send, None);
    gone(&mut o);
    o.paper = Paper::Live { account: "DU2".into(), stand_in: false };
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let _rx = to(&mut o, "DU2", &[("SPY", 5.0)]);
    o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
    assert_eq!((o.closing(), o.list.last().unwrap().qty), (vec!["SPY"], 5.0));
    // The same after a restart.
    for (account, n) in [("DU1", 0), ("DU2", 1)] {
        let f = temp("home.jsonl");
        let (mut o, _rx) = paper(Route::Send, Some(f.clone()));
        o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
        o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
        let k = o.list[0].key.clone();
        o.find(&k).unwrap().account = "DU1".into();
        working(&mut o, &k);
        drop(o);
        let mut o = Orders::new(Route::Send, Limits::default(), Some(f.clone()));
        assert_eq!(o.alarms.len(), 1);
        let _rx = to(&mut o, account, &[]);
        assert_eq!(o.alarms.len(), n, "{account}: {:?}", o.alarm());
        let _ = std::fs::remove_file(&f);
    }
}

#[test]
fn a_position_that_is_gone_is_not_called_held() {
    let call = Opt { expiry: "20270122".into(), strike: 600.0, call: true };
    let name = "SPY Jan 22 600 call";
    let (mut o, _rx) = paper(Route::Send, None);
    let both = |shares: f64, calls: f64| {
        let all = [("SPY", own("SPY", shares, 20.0)), (name, Held { opt: Some(call.clone()), ..own("SPY", calls, 14.0) })];
        (all.into_iter().filter(|h| h.1.n != 0.0).map(|(k, h)| (k.to_string(), h)).collect::<BTreeMap<_, _>>(), Instant::now() + Duration::from_secs(2))
    };
    let said = |o: &mut Orders, shares, calls| {
        let (held, asked) = both(shares, calls);
        o.listed(held, asked);
        o.age(now());
        o.alarms.iter().map(|a| a.0.split(" is still").next().unwrap().to_string()).collect::<Vec<_>>()
    };
    said(&mut o, 100.0, 2.0);
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    for k in [0, 1].map(|n| o.list[n].key.clone()) {
        o.set(&k, State::Refused, "test");
    }
    o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
    assert_eq!(said(&mut o, 100.0, 2.0), ["SPY", name]);
    assert_eq!(said(&mut o, 100.0, 0.0), ["SPY"]);
    assert_eq!(said(&mut o, 100.5, 0.0), ["SPY"]);
    assert_eq!(said(&mut o, 0.0, 2.0), Vec::<String>::new());
    // One that was not closed at all is about everything on the stock.
    o.positions_in = true;
    o.paper = Paper::Off;
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    assert_eq!(said(&mut o, 0.0, 2.0), ["SPY was not closed. The paper account isn't connected"]);
    assert_eq!(said(&mut o, 0.0, 0.0), Vec::<String>::new());
}

fn rule(act: Act, lots: f64) -> Vec<Rule> {
    vec![Rule { on: true, metric: Metric::Price, above: true, level: 1.0, act, lots, ..Rule::default() }]
}

#[test]
fn changing_an_alert_never_sets_off_a_trade() {
    let mut w = World::new(3, Maker::default(), vec![]);
    w.orders.route = Route::Practice;
    w.warm_up();
    let watch = Rule { on: false, metric: Metric::Position, above: true, level: 5000.0, act: Act::Tell, lots: 1.0, ..Rule::default() };
    w.eng.set_rules([rule(Act::Buy, 1.0), vec![watch]].concat());
    w.run_for(5.0);
    assert_eq!(w.orders.list.len(), 1);
    // Ticking, dragging, adding and removing others leaves the one that has fired alone.
    w.eng.change_rule(1, Rule { on: true, ..watch });
    for k in 0..5 {
        w.eng.change_rule(1, Rule { on: true, level: 5000.0 + k as f64, ..watch });
        w.run_for(1.0);
    }
    w.eng.add_rule(watch);
    w.run_for(1.0);
    w.eng.remove_rule(1);
    w.run_for(1.0);
    assert_eq!((w.orders.list.len(), w.eng.rules.len()), (1, 2));
    // A new level, typed one digit at a time, switches it off.
    for level in [2.0, 20.0, 200.0, 2.0] {
        let r = Rule { on: true, level, ..w.eng.rules[0] };
        w.eng.change_rule(0, r);
        assert!(!w.eng.rules[0].on);
        w.run_for(2.0);
    }
    // Ticked again while its limit is already passed, it waits for the next time.
    let r = Rule { on: true, ..w.eng.rules[0] };
    w.eng.change_rule(0, r);
    assert!(w.eng.rules[0].on && w.eng.spent(0));
    w.run_for(120.0);
    assert_eq!(w.orders.list.len(), 1);
    // Ticked inside its limit, it fires as soon as that is crossed.
    let px = w.eng.mid() / 100.0;
    w.eng.change_rule(0, Rule { on: false, level: px + 0.05, ..r });
    w.eng.change_rule(0, Rule { on: true, level: px + 0.05, ..r });
    w.run_for(1.0);
    assert!(!w.eng.spent(0));
    while w.eng.mid() / 100.0 <= px + 0.05 && !w.over {
        assert_eq!(w.orders.list.len(), 1);
        w.run_for(1.0);
    }
    w.run_for(3.0);
    assert_eq!((w.orders.list.len(), w.over), (2, false));
    // One that only tells can be set up while it is on.
    w.eng.change_rule(1, Rule { on: true, metric: Metric::Price, above: true, level: 1.0, act: Act::Tell, lots: 1.0, ..Rule::default() });
    let n = w.eng.log.iter().filter(|n| n.alert.is_some()).count();
    w.run_for(3.0);
    assert_eq!(w.eng.log.iter().filter(|n| n.alert.is_some()).count(), n + 1);
}

#[test]
fn decimal_dust_in_a_price_makes_no_trade() {
    // 100 times 270.03 is a hair under 27,003, so a trade at the middle of a quote once counted as a sale.
    let dust = 100.0 * 270.03;
    assert_ne!(dust, 27_003.0);
    let mut w = live(Route::Tell).0;
    w.quote(0.0, Book { pb: 100.0 * 270.02, qb: 3.0, pa: 100.0 * 270.04, qa: 3.0 });
    w.trade(0.5, dust, 1.0);
    assert_eq!(w.eng.signed, 0, "a trade at the middle has no side");
    w.trade(0.6, 100.0 * 270.04, 1.0);
    assert_eq!(w.eng.signed, 1);
    // The maker's practice quotes stand at whole cents, and are first in line only where the market's are the same.
    w.quote(1.0, Book { pb: dust, qb: 3.0, pa: 100.0 * 270.07, qa: 3.0 });
    assert_eq!(w.eng.book.map(|b| (b.pb, b.pa)), Some((27_003.0, 27_007.0)));
}

/// Half an hour and more of live prices, one quote a second, so that the models are ready.
fn half_an_hour(w: &mut World, level: f64) {
    for t in 0..2_000 {
        w.quote(t as f64, at(level + (t % 3) as f64));
    }
    assert!(w.eng.ready());
}

#[test]
fn a_short_break_goes_on_and_a_long_one_starts_the_models_again() {
    let (mut w, rx) = live(Route::Practice);
    let spy = Ticker::new("SPY");
    w.eng.set_rules([Act::Tell, Act::Buy].map(|act| Rule { home: spy, above: act == Act::Tell, ..rule(act, 1.0)[0] }).to_vec());
    half_an_hour(&mut w, 2_000.0);
    w.order(2.0);
    assert!(w.eng.spent(0) && !w.eng.spent(1) && w.eng.you.q == 2.0 && w.orders.alarm().is_none());
    let clock = w.clock0;
    let said = |w: &World| w.eng.log.iter().map(|n| (w.clock0 + n.t, n.text.clone())).collect::<Vec<_>>();
    // Four minutes without a quote: the same models go on, and the user hears what their alerts missed.
    w.quote(2_240.0, at(2_001.0));
    assert!(w.eng.ready() && w.eng.now == 2_240);
    assert!(hush(&mut w.orders).unwrap().starts_with("No SPY prices came from "));
    let before = said(&w);
    // Six minutes: they start again. What is the user's goes on, at the same time of day.
    w.quote(2_600.0, at(2_002.0));
    assert_eq!((w.eng.ready(), w.eng.now, w.clock0), (false, 0, clock + 2_600.0));
    assert!(hush(&mut w.orders).unwrap().ends_with("so your alerts saw nothing of that time"));
    let after = said(&w);
    assert_eq!(after[..before.len()], before[..]);
    assert_eq!(after.last().unwrap().1, "The models start again, because prices were away for a while");
    assert!(w.eng.spent(0) && !w.eng.spent(1) && w.eng.you.q == 2.0 && w.eng.you.fills.len() == 1);
    for t in 2_601..4_600 {
        w.quote(t as f64, at(2_000.0 + (t % 3) as f64));
    }
    assert!(w.eng.ready() && w.orders.alarm().is_none() && w.eng.log.iter().filter(|n| n.alert.is_some()).count() == 1 && sent(&rx).is_empty());
    // Nothing is said of a break that nobody's alert was watching in.
    w.eng.set_rules(vec![]);
    w.quote(6_000.0, at(2_002.0));
    assert_eq!((w.eng.now, w.orders.alarm()), (0, None));
}

#[test]
fn the_models_start_again_when_the_market_opens() {
    let mut w = live(Route::Tell).0;
    w.eng.set_rules(rule(Act::Tell, 1.0));
    w.shut = true;
    half_an_hour(&mut w, 2_000.0);
    // Through a quiet night the engine stands still, and nobody is told that no prices come.
    w.heard = Instant::now() - Duration::from_secs(1_000);
    w.pass(3_000.0);
    w.pass(50_000.0);
    assert_eq!(w.eng.now, 1_999);
    let clock = w.clock0;
    w.shut = false;
    w.quote(50_001.0, at(2_050.0));
    assert_eq!((w.eng.ready(), w.eng.now, w.clock0, w.orders.alarm()), (false, 0, clock + 50_001.0, None), "a closed market is no break");
    assert_eq!(w.eng.log.iter().filter(|n| n.text == "The market opened, so the models start again").count(), 1);
    // The same when prices came right up to the bell.
    let mut w = live(Route::Tell).0;
    w.shut = true;
    half_an_hour(&mut w, 2_000.0);
    w.shut = false;
    w.quote(2_000.0, at(2_001.0));
    assert_eq!((w.eng.ready(), w.eng.now), (false, 0));
}

#[test]
fn connecting_the_same_stock_again_goes_on_with_the_day() {
    let mut w = live(Route::Practice).0;
    half_an_hour(&mut w, 2_000.0);
    w.order(3.0);
    let (clock, said) = (w.clock0, w.eng.log.len());
    let spy = Source::Ib { symbol: "SPY".into(), stand_in: false };
    w.disconnect();
    w.go_live(spy.clone(), 2_003.0);
    // The new connection counts its seconds from zero.
    for t in 0..10 {
        w.quote(t as f64, at(2_003.0));
    }
    assert!(w.eng.ready() && (2_005..2_015).contains(&w.eng.now) && w.eng.you.q == 3.0 && w.eng.log.len() == said, "{}", w.eng.now);
    assert_eq!(w.clock0, clock, "feed.rs sets it from the computer's clock");
    // After a long break the models don't wait for a quote before they start again.
    let pace = std::mem::replace(&mut w.pace, 1e6);
    std::thread::sleep(Duration::from_millis(2));
    w.go_live(spy.clone(), 2_003.0);
    assert_eq!((w.eng.ready(), w.eng.now, w.eng.you.q), (false, 0, 3.0));
    w.pace = pace;
    // Another stock is another day.
    w.go_live(Source::Ib { symbol: "QQQ".into(), stand_in: false }, 2_003.0);
    assert!(!w.eng.ready() && w.eng.now == 0 && w.eng.you.q == 0.0);
}

#[test]
fn an_alert_that_fired_stays_so_while_other_prices_are_on() {
    let (mut w, rx) = live(Route::Send);
    let stop = Rule { above: false, level: 19.5, home: Ticker::new("SPY"), ..rule(Act::Close, 1.0)[0] };
    w.eng.set_rules(vec![stop]);
    w.quote(0.0, at(2_000.0));
    w.quote(1.0, at(1_940.0));
    w.pass(2.0);
    assert_eq!((sent(&rx).len(), w.fired()), (1, vec![true]));
    // The simulator, then another stock below the same limit. The alert is for neither.
    w.new_day(5);
    w.warm_up();
    assert_eq!((w.fired(), w.eng.rules[0].on, w.eng.waits(&w.eng.rules[0])), (vec![true], true, Some("its own prices")));
    w.go_live(Source::Ib { symbol: "QQQ".into(), stand_in: false }, 1_000.0);
    w.quote(0.0, at(1_000.0));
    w.pass(9.0);
    assert!(w.eng.elsewhere(&w.eng.rules[0]) && sent(&rx).is_empty() && !w.trades());
    // Back below its limit it doesn't sell a second time, and once it has been above for a minute it can again.
    w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 1_940.0);
    w.quote(0.0, at(1_940.0));
    w.pass(90.0);
    assert!(sent(&rx).is_empty() && w.eng.spent(0) && w.trades());
    w.quote(91.0, at(2_000.0));
    w.pass(160.0);
    assert_eq!(w.fired(), [false]);
}

#[test]
fn an_alert_keeps_its_stock_until_it_is_moved() {
    let mut w = live(Route::Tell).0;
    let [spy, qqq] = ["SPY", "QQQ"].map(Ticker::new);
    let below = Rule { above: false, level: 19.5, home: spy, ..rule(Act::Tell, 1.0)[0] };
    w.eng.set_rules(vec![below, Rule { metric: Metric::Stress, above: true, level: -1.0, home: Ticker::ANY, ..below }]);
    half_an_hour(&mut w, 1_900.0);
    assert!(w.eng.spent(0) && w.eng.spent(1));
    // An alert on the models is for whatever is on, so another stock can set it off again.
    w.go_live(Source::Ib { symbol: "QQQ".into(), stand_in: false }, 1_800.0);
    w.quote(0.0, at(1_800.0));
    assert!(w.eng.spent(0) && !w.eng.spent(1));
    // Changing one that belongs to a stock doesn't move it. Moving it past its limit there doesn't set it off.
    w.eng.change_rule(0, Rule { level: 19.0, ..below });
    assert_eq!((w.eng.rules[0].home, w.eng.elsewhere(&w.eng.rules[0])), (spy, true));
    w.pass(120.0);
    w.eng.adopt(0);
    assert_eq!((w.eng.rules[0].home, w.eng.spent(0)), (qqq, true));
    w.pass(121.0);
    assert!(w.eng.log.iter().all(|n| n.alert.is_none()));
}

#[test]
fn what_an_alert_says_is_true() {
    let mut w = live(Route::Tell).0;
    w.eng.set_rules(vec![Rule { level: 20.0, ..rule(Act::Pause, 1.0)[0] }]);
    w.quote(0.0, at(1_990.0));
    w.pass(1.0);
    w.quote(1.5, Book { pb: 2_000.0, qb: 3.0, pa: 2_000.8, qa: 3.0 });
    w.pass(3.0);
    // Nobody can pause the real market, and "$20.00, above your $20.00 limit" would make no sense.
    assert_eq!(w.eng.log.iter().filter(|n| n.alert.is_some()).map(|n| n.text.as_str()).collect::<Vec<_>>(), ["Price is $20.004, above your $20.000 limit"]);
    assert!(!w.eng.pause);
}

#[test]
fn what_needs_a_price_knows_whether_it_has_one() {
    let mut w = live(Route::Tell).0;
    half_an_hour(&mut w, 2_000.0);
    // Practice fills at the price of now, so an old one will not do.
    assert!(w.tradable());
    w.heard = Instant::now() - Duration::from_secs(31);
    assert!(!w.tradable());
    w.quote(2_000.0, at(2_000.0));
    assert!(w.tradable());
    // The computer may sleep when nothing watches the market, and when the market is closed.
    assert!(!w.needed());
    w.eng.set_rules(rule(Act::Tell, 1.0));
    assert!(w.needed());
    w.shut = true;
    assert!(!w.needed());
    w.shut = false;
    w.eng.set_rules(vec![Rule { home: Ticker::new("QQQ"), ..rule(Act::Tell, 1.0)[0] }]);
    assert!(!w.needed());
    w.eng.set_rules(rule(Act::Tell, 1.0));
    w.disconnect();
    assert!(!w.needed() && !w.tradable());
}

#[test]
fn the_models_know_what_they_have_seen() {
    // A busy stock has more trades in 25 minutes than are kept, so those cover less time. Its rate is still 20 a second.
    let mut e = Engine::new(Maker::default(), vec![], 2_000.0);
    for t in 0..2_000 {
        e.quote(t as f64, at(2_000.0));
        for k in 0..20 {
            e.trade(t as f64 + 0.025 + 0.05 * k as f64, if k % 2 == 0 { 2_001.0 } else { 1_999.0 }, 1.0);
        }
    }
    let h = e.hawkes.as_ref().unwrap();
    let rate = (h.mu[0] + h.mu[1]) / (1.0 - h.branching());
    assert!((rate - 20.0).abs() < 1.0, "{rate}");
    // Quotes away from the best price are hardly ever reached where it hardly ever moves.
    for moves in [0, 5] {
        let mut e = Engine::new(Maker::default(), vec![], 2_000.0);
        for t in 0..2_000 {
            e.quote(t as f64, at(2_000.0 + (t / 300).min(moves) as f64));
        }
        e.advance(2_000.0);
        assert!(e.ready());
        assert_eq!(e.k, 4.0, "{moves}");
        // What a sale is expected to cost has half the spread and the fees in it.
        let s = e.sale.as_ref().unwrap();
        assert!(((s.expect - s.plan.cost) / s.x - (1.0 + FEE_TAKE + fee_sell(2_000.0))).abs() < 1e-9, "{} {}", s.expect, s.plan.cost);
    }
    // What was said of the past stays as it was said.
    let mut w = World::new(7, Maker::default(), vec![]);
    w.warm_up();
    let was = w.eng.reg.clone();
    w.run_for(1_500.0);
    assert!(was.len() > 20 && w.eng.reg.len() > was.len() + 20);
    assert_eq!(w.eng.reg[..was.len() - 1], was[..was.len() - 1]);
    // Two states as likely as each other are the calmer one, whatever the last digit says.
    assert_eq!([[0.4, 0.4 + 1e-12, 0.2], [0.3, 0.5, 0.2], [0.0, 0.5, 0.5]].map(|p| likeliest(&p)), [0, 1, 1]);
}

#[test]
fn a_day_that_is_over_can_be_played_again() {
    let f = tape("again.nbt", 60);
    let mut w = World::new(1, Maker::default(), rule(Act::Tell, 1.0));
    w.replay(Tape::open(&f).unwrap());
    w.run_for(100.0);
    let (day, last) = (w.src.clone(), w.eng.mid());
    assert!(w.over && w.eng.now > 50);
    w.play_again();
    assert!(!w.over && w.eng.now == 0 && w.src == day && w.eng.rules.len() == 1);
    w.run_for(100.0);
    assert_eq!((w.over, w.eng.mid()), (true, last));
    let _ = std::fs::remove_file(&f);
    // The simulator makes the same day of the same number.
    let mut w = World::new(7, Maker::default(), vec![]);
    w.warm_up();
    w.run_for(600.0);
    let first = (w.eng.now, w.eng.mid());
    w.play_again();
    w.warm_up();
    w.run_for(600.0);
    assert_eq!((w.eng.now, w.eng.mid()), first);
}

#[test]
fn two_practice_orders_that_cancel_out_are_not_left_open() {
    let mut w = World::new(3, Maker::default(), vec![]);
    w.orders.route = Route::Practice;
    w.warm_up();
    w.eng.set_rules([rule(Act::Buy, 1.0), rule(Act::Sell, 1.0)].concat());
    w.run_for(5.0);
    let note = "It and an order the other way cancelled out, so neither was traded";
    assert_eq!(w.orders.list.iter().map(|o| (o.state, o.note.as_str())).collect::<Vec<_>>(), [(State::Skipped, note); 2]);
    // The next order is filled on its own account, not on theirs.
    w.order(2.0);
    w.run_for(5.0);
    assert_eq!((w.eng.you.q, w.orders.list.iter().map(|o| o.filled).sum::<f64>()), (2.0, 0.0));
}

#[test]
fn another_stock_switches_trading_alerts_off() {
    let f = tape("other.nbt", 60);
    let mut w = World::new(1, Maker::default(), [rule(Act::Buy, 1.0), rule(Act::Tell, 1.0)].concat());
    w.new_day(2);
    assert!(w.eng.rules.iter().all(|r| r.on), "a new simulated day is the same stock");
    w.replay(Tape::open(&f).unwrap());
    assert_eq!(w.eng.rules.iter().map(|r| r.on).collect::<Vec<_>>(), [false, true]);
    assert!(w.eng.log.iter().any(|n| n.text.contains("now for SPY")), "{:?}", w.eng.log.iter().map(|n| &n.text).collect::<Vec<_>>());
    let _ = std::fs::remove_file(&f);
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
        // One second at a time: it goes in the first second with 70% of the shares at the best prices on its side, and after
        // a minute whatever happens.
        let ready = |w: &World| {
            let b = w.eng.signals()[3];
            0.5 + 0.5 * (if act == Act::Buy { b } else { -b }) >= 0.7
        };
        let t0 = w.eng.now;
        let mut n = 0;
        while w.orders.list.len() == before {
            assert!(!ready(&w) && n < WAIT, "held too long");
            w.run_for(1.0);
            n = w.eng.now - t0;
        }
        assert!(ready(&w) || n >= WAIT);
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
fn practice_options_have_to_cover_their_costs_too() {
    let mut w = World::new(3, Maker::default(), vec![]);
    (w.orders.route, w.orders.with.options) = (Route::Practice, true);
    w.warm_up();
    w.eng.set_rules(rule(Act::Follow, 2.0));
    w.run_for(30.0);
    let q = w.orders.list.last().unwrap().clone();
    assert!(q.state == State::Skipped && q.qty == 2.0 && q.opt.is_some() && q.note.starts_with("The forecast is worth"), "{q:?}");
    assert!(w.eng.you.opts.is_empty() && w.eng.you.cash == 0.0 && w.eng.you.fees == 0.0);
    // A book in balance forecasts nothing, so there is nothing to follow. It is said, and nothing is traded.
    w.orders.limits.worth = false;
    let mut idle = 0;
    let q = loop {
        w.eng.set_rules(rule(Act::Follow, 2.0));
        w.run_for(5.0);
        let q = w.orders.list.last().unwrap().clone();
        if q.edge != Some(0.0) {
            break q;
        }
        assert_eq!((q.state, q.note.as_str(), w.eng.you.opts.len()), (State::Skipped, "There is no forecast either way", 0));
        idle += 1;
        assert!(idle < 60);
    };
    assert!(q.state == State::Practised && w.eng.you.opts.len() == 1 && idle > 0, "{q:?}");
}

/// A desk on live prices, minutes after it was connected, and a paper account that holds 100 shares.
fn live(route: Route) -> (World, Receiver<Cmd>) {
    let mut w = World::new(1, Maker::default(), vec![]);
    let (o, rx) = paper(route, None);
    w.orders = o;
    w.orders.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 2_000.0);
    (w, rx)
}

/// A quote two cents wide.
fn at(mid: f64) -> Book {
    Book { pb: mid - 1.0, qb: 3.0, pa: mid + 1.0, qa: 3.0 }
}

/// IBKR's next list of what the account holds, asked for long enough after the last fill to count it.
fn list(o: &mut Orders, held: &[(&str, f64)]) {
    let held = held.iter().map(|(s, n)| (s.to_string(), own(s, *n, 20.0))).collect::<BTreeMap<_, _>>();
    o.listed(held, Instant::now() + Duration::from_secs(2));
}

#[test]
fn an_alert_on_the_price_does_not_wait_for_the_models() {
    let below = |act, level| Rule { on: true, metric: Metric::Price, above: false, level, act, lots: 1.0, ..Rule::default() };
    let stress = Rule { metric: Metric::Stress, above: true, ..below(Act::Tell, -1.0) };
    let (mut w, rx) = live(Route::Send);
    w.eng.set_rules(vec![below(Act::Close, 19.5), stress, below(Act::Follow, 1e6)]);
    w.quote(0.0, at(2_000.0));
    w.pass(5.0);
    assert_eq!([0, 1, 2].map(|i| w.eng.known(&w.eng.rules[i])), [true, false, false]);
    assert!(sent(&rx).is_empty() && w.eng.log.iter().all(|n| n.alert.is_none()));
    w.quote(5.0, at(1_940.0));
    w.pass(7.0);
    let q = w.orders.list.last().unwrap().clone();
    assert_eq!((q.buy, q.qty, q.limit, sent(&rx)), (false, 100.0, 19.38, vec![Cmd::Place { key: q.key.clone(), hold: false }]));
    // What needs the models speaks up once they are ready, and not before.
    assert_eq!((w.eng.ready(), w.orders.list.len()), (false, 1));
    for t in (100..=2_000).step_by(100) {
        w.pass(t as f64);
    }
    assert!(w.eng.ready() && w.eng.log.iter().any(|n| n.text.starts_with(Metric::Stress.name())) && w.orders.list.len() > 1);
    // Ticked before the first quote, there is nothing to cross yet: it goes off if that turns out to be past its limit.
    // Ticked on a price past its limit, it waits for the next time.
    for (known, orders) in [(false, 1), (true, 0)] {
        let (mut w, _rx) = live(Route::Send);
        w.eng.set_rules(vec![Rule { on: false, ..below(Act::Close, 20.5) }]);
        if known {
            w.quote(0.0, at(2_000.0));
        }
        w.eng.change_rule(0, below(Act::Close, 20.5));
        w.quote(1.0, at(2_000.0));
        w.pass(30.0);
        assert_eq!(w.orders.list.len(), orders);
    }
    // Ticked seconds after the connection came up and crossed seconds later.
    let (mut w, rx) = live(Route::Send);
    w.eng.set_rules(vec![Rule { on: false, ..below(Act::Close, 19.5) }]);
    w.quote(0.0, at(2_000.0));
    w.pass(2.0);
    w.eng.change_rule(0, below(Act::Close, 19.5));
    w.quote(2.5, at(1_940.0));
    w.pass(3.0);
    assert_eq!((w.orders.list.len(), sent(&rx).len()), (1, 1));
}

#[test]
fn a_stop_crossed_while_nothing_can_be_sold_is_not_used_up() {
    let stop = Rule { on: true, metric: Metric::Price, above: false, level: 19.5, act: Act::Close, lots: 1.0, ..Rule::default() };
    type Set = fn(&mut World);
    let cases: [(&str, Set, Set, Option<&str>); 4] = [
        ("TWS to reach IBKR again", |w| w.orders.link(true, false), |w| w.orders.link(false, false), Some("Northbook waits for TWS to reach IBKR again")),
        ("the paper account", |w| { w.orders.lost(); w.orders.paper = Paper::Failed("gone".into()) }, |w| w.orders.paper = Paper::Live { account: "DU1".into(), stand_in: false }, Some("Northbook waits for the paper account")),
        ("the market to open", |w| w.shut = true, |w| w.shut = false, None),
        ("the paper account", |w| w.orders.positions_in = false, |_| (), None),
    ];
    for (what, away, back, told) in cases {
        for (then, sold) in [(1_930.0, true), (2_000.0, false)] {
            let (mut w, rx) = live(Route::Send);
            let line = w.orders.send.clone();
            w.eng.set_rules(vec![stop, Rule { act: Act::Tell, ..stop }]);
            w.quote(0.0, at(2_000.0));
            w.pass(1.0);
            away(&mut w);
            for t in 2..200 {
                w.quote(t as f64, at(1_940.0 - (t % 2) as f64 * 10.0));
                w.pass(t as f64 + 0.5);
            }
            // Said once and not sold, while the alert that only tells has told.
            assert_eq!((w.eng.waits(&stop), w.eng.waits(&w.eng.rules[1]), w.orders.list.len(), w.eng.log.iter().filter(|n| n.alert.is_some()).count()), (Some(what), None, 0, 1));
            let said = told.map(|t| format!("Price is $19.40, below your $19.50 limit, but SPY can't be sold yet. {t}"));
            assert_eq!(w.orders.alarm(), said);
            // Where quotes stopped for a while, the last one says nothing about the price now.
            let gap = what != "the paper account";
            w.quote(300.0, at(if gap { 3_960.0 - then } else { then }));
            back(&mut w);
            w.orders.send = line;
            w.orders.pnl = Some(0.0);
            w.pass(302.0);
            assert!(told.is_none() || w.orders.list.is_empty(), "the account's positions come first");
            list(&mut w.orders, &[("SPY", 100.0)]);
            w.pass(303.0);
            if gap {
                assert_eq!((w.orders.list.len(), w.eng.waits(&stop)), (0, Some("a new price")), "{what}");
                w.quote(303.2, at(then));
                w.pass(304.0);
            }
            w.orders.age(now());
            assert_eq!((w.eng.waits(&stop), w.orders.list.len(), sent(&rx).len(), w.orders.alarm()), if sold { (None, 1, 1, None) } else { (None, 0, 0, None) }, "{what}");
            // Not sold, it still stands.
            w.quote(305.0, at(1_920.0));
            w.pass(306.0);
            assert_eq!(w.orders.list.len(), 1);
        }
    }
    // Crossed by the last quote before the wait, with none after it until the wait is over.
    for (_, away, back, _) in [cases[0], cases[2]] {
        let (mut w, rx) = live(Route::Send);
        w.eng.set_rules(vec![stop]);
        w.quote(0.0, at(2_000.0));
        w.pass(1.0);
        w.quote(1.2, at(1_940.0));
        away(&mut w);
        w.pass(60.0);
        back(&mut w);
        list(&mut w.orders, &[("SPY", 100.0)]);
        w.pass(62.0);
        assert_eq!((w.eng.waits(&stop), w.orders.list.len()), (Some("a new price"), 0));
        w.quote(63.0, at(2_100.0));
        w.pass(64.0);
        assert_eq!((w.eng.waits(&stop), w.orders.list.len(), sent(&rx).len()), (None, 0, 0));
    }
    // Practice needs no account.
    let (mut w, _rx) = live(Route::Practice);
    w.orders.paper = Paper::Off;
    w.quote(0.0, at(2_000.0));
    assert_eq!(w.eng.waits(&stop), None);
}

#[test]
fn word_of_a_waiting_stop_ends_with_the_wait() {
    let stop = |level| Rule { on: true, metric: Metric::Price, above: false, level, act: Act::Close, lots: 1.0, ..Rule::default() };
    let start = || {
        let (mut w, rx) = live(Route::Send);
        w.eng.set_rules(vec![stop(19.5), stop(19.45)]);
        w.quote(0.0, at(2_000.0));
        w.pass(1.0);
        w.orders.link(true, false);
        (w, rx)
    };
    let step = |w: &mut World, t: usize, mid| {
        w.quote(t as f64, at(mid));
        w.pass(t as f64 + 0.5);
        w.orders.age(now());
        w.orders.alarm().map_or(vec![], |a| a.split(" can't be sold yet").filter_map(|s| s.split("your $").nth(1)).map(|s| s[..5].to_string()).collect::<Vec<_>>())
    };
    // Each stop is named while its price is past it, and until that has been back inside for a minute.
    let (mut w, _rx) = start();
    assert_eq!(step(&mut w, 2, 1_947.0), Vec::<String>::new(), "seen from the next second on");
    for (from, to, mid, named) in [(3, 100, 1_947.0, &["19.50"][..]), (100, 200, 1_940.0, &["19.45", "19.50"]), (200, 260, 1_947.0, &["19.45", "19.50"]), (262, 300, 1_947.0, &["19.50"]), (300, 360, 2_000.0, &["19.50"]), (362, 400, 2_000.0, &[])] {
        for t in from..to {
            let said = step(&mut w, t, mid);
            assert!(said == named || t == from, "{t}: {said:?}, not {named:?}");
        }
    }
    // Dismissed, it is not said again while the price goes to and fro.
    let (mut w, _rx) = start();
    let mut n = 0;
    for t in 2..600 {
        n += usize::from(!step(&mut w, t, if t % 2 == 0 { 1_949.0 - (t % 3) as f64 } else { 1_955.0 }).is_empty());
        w.orders.alarms.clear();
    }
    assert_eq!(n, 1);
    // Switched off, it waits for nothing. New prices for the same stock change nothing.
    let (mut w, _rx) = start();
    for t in 2..5 {
        step(&mut w, t, 1_947.0);
    }
    w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 1_947.0);
    assert_eq!([0, 5, 59].map(|t| step(&mut w, t, 2_000.0).len()), [1, 1, 1]);
    assert_eq!(step(&mut w, 62, 2_000.0).len(), 0);
    // Nor does a break after which the models start again.
    let (mut w, _rx) = start();
    for t in 2..5 {
        step(&mut w, t, 1_947.0);
    }
    assert_eq!([0, 5, 58].map(|t| step(&mut w, 400 + t, 2_000.0).len()), [1, 1, 1]);
    assert_eq!((step(&mut w, 462, 2_000.0).len(), w.eng.now), (0, 62));
    let (mut w, _rx) = start();
    for t in 2..5 {
        step(&mut w, t, 1_947.0);
    }
    w.eng.change_rule(0, Rule { on: false, ..stop(19.5) });
    assert_eq!(step(&mut w, 5, 1_947.0).len(), 0);
}

#[test]
fn your_profit_is_the_accounts_where_signals_go_there() {
    let loss = Rule { on: true, metric: Metric::YourPnl, above: false, level: -200.0, act: Act::Close, lots: 1.0, ..Rule::default() };
    let (mut w, rx) = live(Route::Send);
    w.orders.pnl = None;
    w.quote(0.0, at(2_000.0));
    w.eng.set_rules(vec![loss]);
    // A loss in practice is no reason to sell anything in the account.
    w.eng.you.cash = -500.0;
    w.pass(2.0);
    assert_eq!((w.eng.waits(&loss), w.orders.list.len()), (Some("the paper account"), 0));
    w.orders.pnl = Some(-199.0);
    w.pass(4.0);
    assert_eq!((w.eng.waits(&loss), w.orders.list.len()), (None, 0));
    w.orders.pnl = Some(-201.0);
    w.pass(6.0);
    let q = w.orders.list.last().unwrap();
    assert_eq!((q.buy, q.qty, q.why.as_str(), sent(&rx).len()), (false, 100.0, "Your profit after fees is −$201, below your −$200 limit", 1));
    // A route to the account makes another profit count. Past the limit already, nothing has crossed it.
    let (mut w, rx) = live(Route::Practice);
    w.eng.set_rules(vec![loss]);
    w.quote(0.0, at(2_000.0));
    w.pass(2.0);
    (w.orders.route, w.orders.pnl) = (Route::Send, Some(-599.0));
    w.pass(4.0);
    assert!(w.eng.spent(0) && w.orders.list.is_empty() && sent(&rx).is_empty());
    // Back inside for a minute, it stands again. An outage with the loss in it does not disarm it.
    w.orders.pnl = Some(-100.0);
    w.pass(70.0);
    w.orders.link(true, false);
    w.pass(80.0);
    w.orders.link(false, false);
    list(&mut w.orders, &[("SPY", 100.0)]);
    w.orders.pnl = Some(-599.0);
    w.quote(85.0, at(2_000.0));
    w.pass(90.0);
    assert_eq!(sent(&rx).len(), 1);
    // Nor does connecting the prices of the same stock again.
    let (mut w, rx) = live(Route::Send);
    w.orders.pnl = Some(-199.0);
    w.eng.set_rules(vec![loss]);
    w.quote(0.0, at(2_000.0));
    w.pass(2.0);
    w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 2_000.0);
    w.orders.pnl = Some(-201.0);
    w.quote(0.0, at(2_000.0));
    w.pass(2.0);
    assert_eq!((w.orders.list.len(), sent(&rx).len()), (1, 1));
    // It has fired now, and doing that again does not set it off again.
    w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 2_000.0);
    w.quote(0.0, at(2_000.0));
    w.pass(2.0);
    assert_eq!((w.orders.list.len(), sent(&rx).len()), (1, 0));
    // Past the loss limit a position can still be closed there, so that profit still counts.
    w.orders.halt("test", true);
    w.pass(3.0);
    assert_eq!(w.eng.account, Some(Some(-201.0)));
    w.orders.stop("test");
    w.pass(4.0);
    assert_eq!(w.eng.account, None);
    // Nor has anything crossed it when the route changes back, before or after that profit is known. An alert that had
    // fired stays spent, and one that is inside its limit then stands.
    for (first, later, n) in [(Some(-201.0), -201.0, 0), (None, -201.0, 0), (None, -150.0, 1)] {
        w.orders.link(false, false);
        w.orders.pnl = first;
        w.orders.choose(Route::Send);
        let t = w.eng.now as f64;
        w.pass(t + 2.0);
        list(&mut w.orders, &[("SPY", 100.0)]);
        w.orders.pnl = Some(later);
        w.pass(t + 4.0);
        assert!(sent(&rx).is_empty(), "{first:?} {later}");
        w.orders.pnl = Some(-300.0);
        w.pass(t + 6.0);
        assert_eq!(sent(&rx).len(), n, "{first:?} {later}");
        w.orders.stop("test");
        sent(&rx);
        w.pass(t + 8.0);
    }
    // The same when the route changes while there are no prices.
    let (mut w, rx) = live(Route::Practice);
    w.eng.set_rules(vec![loss]);
    w.orders.pnl = Some(-599.0);
    w.quote(0.0, at(2_000.0));
    w.pass(2.0);
    w.disconnect();
    w.orders.choose(Route::Send);
    w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 2_000.0);
    w.quote(0.0, at(2_000.0));
    w.pass(3.0);
    assert!(w.eng.spent(0) && sent(&rx).is_empty());
    // A loss that crosses the limit while TWS is away is not forgotten when the models start again after a break.
    let (mut w, rx) = live(Route::Send);
    w.orders.pnl = Some(-199.0);
    w.eng.set_rules(vec![loss]);
    w.quote(0.0, at(2_000.0));
    w.pass(2.0);
    w.orders.link(true, false);
    w.orders.pnl = Some(-201.0);
    w.pass(4.0);
    assert_eq!((w.orders.owing.len(), sent(&rx).len()), (1, 0));
    w.quote(400.0, at(2_000.0));
    w.orders.link(false, false);
    w.orders.pnl = Some(-201.0);
    list(&mut w.orders, &[("SPY", 100.0)]);
    w.quote(402.0, at(2_000.0));
    w.pass(404.0);
    assert_eq!((w.eng.now, sent(&rx).len()), (4, 1));
    // One that only tells does so about a loss that is there from the start.
    for first in [None, Some(-300.0)] {
        let mut w = World::new(1, Maker::default(), vec![Rule { act: Act::Tell, ..loss }]);
        w.orders = paper(Route::Ask, None).0;
        w.orders.pnl = first;
        w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 2_000.0);
        w.quote(0.0, at(2_000.0));
        w.pass(3.0);
        w.orders.pnl = Some(-300.0);
        w.pass(6.0);
        assert_eq!(w.eng.log.iter().filter(|n| n.alert.is_some()).count(), 1);
    }
}

/// The orders made up every minute do what the rule says, worked out again from every second's quote.
#[test]
fn the_daily_check_of_waiting_matches_the_rule() {
    for seed in 0..4 {
        // In half of them the book seldom leans, so that most orders wait the whole minute.
        let size = |r: &mut northbook::mt::Mt| if seed < 2 { 1.0 + r.below(20) as f64 } else { 10.0 + r.below(16) as f64 };
        let mut e = Engine::new(Maker::default(), vec![], 10000.0);
        let mut rng = northbook::mt::Mt::new(seed);
        let mut mid = 10000.0;
        let (mut px, mut book) = (vec![], vec![]);
        // Half an hour open, two minutes closed, then open again.
        for t in 0..4000usize {
            mid += rng.below(3) as f64 - 1.0;
            let b = Book { pb: mid - 1.0, qb: size(&mut rng), pa: mid + rng.below(2) as f64, qa: size(&mut rng) };
            e.shut = (1800..1920).contains(&t);
            // The quote that stands when a second ends is the one that counts for it.
            e.quote(t as f64 + 0.5, b);
            px.push([b.pa, b.pb]);
            book.push((b.qb - b.qa) / (b.qb + b.qa));
        }
        e.advance(4000.0);
        // Second t of the engine closes with quote t - 1.
        let at = |t: usize| px[t - 1];
        let mut saved = vec![];
        for s in (60..4000).step_by(60).filter(|s| !(1800..1920).contains(s)) {
            let one = |i: usize| {
                let go = (s..s + WAIT).find(|t| *t < 4000 && 0.4 <= if i == 0 { book[t - 1] } else { -book[t - 1] }).unwrap_or(s + WAIT);
                (go < 4000).then(|| [1.0, -1.0][i] * (at(s + 1)[i] - at(go + 1)[i]))
            };
            saved.extend(one(0).zip(one(1)).map(|(a, b)| 0.5 * (a + b)));
        }
        let (n, mean) = (saved.len() as f64, saved.iter().sum::<f64>() / saved.len() as f64);
        let more = 2.0 * (saved.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n / (n - 1.0)).sqrt();
        let got = e.trial.saved().unwrap();
        assert_eq!(e.trial.n, saved.len());
        assert!((got.0 - mean).abs() < 1e-9 && (got.1 - more).abs() < 1e-9, "{got:?} against {mean} and {more}");
    }
    assert!(leans(0.4, true) && !leans(0.39, true) && leans(-0.4, false) && !leans(0.9, false));
    // Too early to say.
    let mut w = World::new(3, Maker::default(), vec![]);
    w.run_for(1500.0);
    assert!(w.eng.trial.saved().is_none() && w.eng.scored == 0);
}

#[test]
fn a_waiting_signal_never_vanishes() {
    let gone = |w: &World| w.orders.list.last().map(|q| (q.state, q.note.clone()));
    let mut w = World::new(1, Maker::default(), vec![]);
    (w.orders.route, w.orders.with.wait) = (Route::Practice, true);
    w.warm_up();
    // One whose better moment isn't now.
    while leans(w.eng.signals()[3], true) {
        w.run_for(1.0);
    }
    w.eng.fired.push(Fired { act: Act::Buy, lots: 1.0, why: "test".into() });
    w.run_for(0.1);
    assert_eq!((w.later().map(|l| l.0), w.orders.list.len()), (Some(1), 0));
    w.new_day(2);
    assert_eq!((w.later(), gone(&w)), (None, Some((State::Skipped, "Its prices were switched off while it waited for a better moment".into()))));
}

#[test]
fn an_old_or_recorded_price_opens_nothing() {
    let (mut w, rx) = live(Route::Send);
    let fire = |w: &mut World, act| {
        w.eng.fired.push(Fired { act, lots: 1.0, why: "test".into() });
        w.pass(1.0);
        w.orders.list.last().unwrap().clone()
    };
    w.quote(0.0, at(2_000.0));
    w.heard = Instant::now() - Duration::from_secs(29);
    assert_eq!((w.silence(), fire(&mut w, Act::Buy).state, sent(&rx).len()), (None, State::Sending, 1));
    w.orders.list.clear();
    w.heard = Instant::now() - Duration::from_secs(31);
    let q = fire(&mut w, Act::Buy);
    assert_eq!((q.state, q.note.as_str(), sent(&rx).len()), (State::Refused, "The last price is 31 s old", 0));
    // Getting out is still tried, and says that the price is old. The loss limit changes neither.
    for halted in [false, true] {
        if halted {
            w.orders.halt("test", true);
            hush(&mut w.orders);
        }
        let q = fire(&mut w, Act::Close);
        assert_eq!((q.state, q.qty, sent(&rx).len()), (State::Sending, 100.0, 1));
        assert_eq!(hush(&mut w.orders).as_deref(), Some("The last SPY price is 31 s old, so its sale may not fill"));
        w.orders.set(&q.key, State::Cancelled, "");
        w.orders.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
        hush(&mut w.orders);
    }
    // After two minutes the user is told once, if anything depends on the price.
    w.heard = Instant::now() - Duration::from_secs(121);
    w.orders.stop("test");
    w.orders.alarms.clear();
    w.pass(2.0);
    assert_eq!(w.orders.alarm(), None);
    w.eng.set_rules(vec![Rule { home: Ticker::new("QQQ"), ..rule(Act::Buy, 1.0)[0] }]);
    w.pass(3.0);
    assert_eq!(w.orders.alarm(), None, "it waits for QQQ's prices anyway");
    w.eng.set_rules(rule(Act::Tell, 1.0));
    w.pass(4.0);
    assert_eq!(hush(&mut w.orders).as_deref(), Some("No new SPY price for 2 minutes, so your alerts can't see the market"));
    w.eng.set_rules(rule(Act::Buy, 1.0));
    w.pass(5.0);
    assert_eq!(w.orders.alarm(), None);
    w.quote(6.0, at(2_000.0));
    assert_eq!(w.silence(), None);

    // A recorded day of the same stock neither closes anything nor cancels what is open for real.
    let f = tape("closes.nbt", 60);
    let (o, rx) = paper(Route::Send, None);
    let mut w = World::new(1, Maker::default(), vec![]);
    w.orders = o;
    w.orders.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    let k = w.orders.act(&signal(10.0));
    working(&mut w.orders, &k);
    w.orders.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    assert_eq!(sent(&rx).len(), 2);
    w.replay(Tape::open(&f).unwrap());
    w.orders.set(&k, State::Cancelled, "");
    w.run_for(20.0);
    assert!(sent(&rx).is_empty() && w.orders.closing() == ["SPY"], "a recorded price can't go on with a real close");
    w.orders.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
    let s = w.orders.list.last().unwrap().key.clone();
    assert_eq!(sent(&rx), [Cmd::Place { key: s.clone(), hold: false }]);
    working(&mut w.orders, &s);
    w.orders.stop("test");
    w.orders.set(&s, State::Working, "");
    w.orders.route = Route::Send;
    w.orders.alarms.clear();
    sent(&rx);
    w.eng.fired.push(Fired { act: Act::Close, lots: 1.0, why: "test".into() });
    w.run_for(5.0);
    let q = w.orders.list.last().unwrap();
    assert!(q.state == State::Refused && q.note.contains("recorded day") && w.orders.alarm().is_none() && sent(&rx).is_empty(), "{q:?}");
    let _ = std::fs::remove_file(&f);
}

#[test]
fn a_fill_that_ibkr_counts_but_has_not_reported_is_not_sold_again() {
    for (news, said) in [(News::Filled, 100.0), (News::Cancelled, 40.0), (News::Cancelled, 0.0)] {
        let (mut o, rx) = paper(Route::Send, None);
        o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
        o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
        let k = o.list[0].key.clone();
        working(&mut o, &k);
        o.age(now() + 62);
        assert_eq!(sent(&rx).len(), 2);
        // Its end comes before its fills, and so may a list that was asked for too early to count them.
        o.heard(&k, news, said, 100.0 - said);
        assert_eq!(o.short(), said > 0.0);
        o.listed(BTreeMap::from([("SPY".into(), own("SPY", 100.0, 20.0))]), Instant::now());
        o.carry_on("SPY", Price::Ibkr, 19.0, 19.01);
        assert!(sent(&rx).is_empty() && o.closing() == ["SPY"], "{news:?} {said}");
        // Once a list counts them, what is left is sold, though their reports are still missing.
        if said == 100.0 { list(&mut o, &[]) } else { list(&mut o, &[("SPY", 100.0 - said)]) }
        o.carry_on("SPY", Price::Ibkr, 19.0, 19.01);
        let now = sent(&rx);
        if said == 100.0 {
            assert!(now.is_empty() && o.closing().is_empty() && o.list.len() == 1 && o.alarm().is_none());
        } else {
            let q = o.list.last().unwrap();
            assert_eq!((q.qty, q.limit, now), (100.0 - said, 18.99, vec![Cmd::Place { key: q.key.clone(), hold: false }]));
        }
        if said > 0.0 {
            o.fill(&k, "e1", said, 20.0);
            assert!(!o.short() && o.find(&k).unwrap().filled == said);
        }
    }
}

#[test]
fn stop_says_what_it_could_not_do_and_does_it_later() {
    // TWS has lost IBKR. A cancel would get no answer, so the user hears that, and it goes out again afterwards.
    let (mut o, rx) = paper(Route::Send, None);
    let k = o.act(&signal(100.0));
    working(&mut o, &k);
    sent(&rx);
    o.link(true, false);
    assert!(hush(&mut o).unwrap().starts_with("TWS has lost its connection to IBKR"));
    let n = o.act(&signal(10.0));
    assert_eq!(state(&mut o, &n), (State::Refused, "TWS has lost its connection to IBKR".into()));
    o.stop("test");
    assert_eq!(o.alarm().as_deref(), Some("TWS can't reach IBKR, so one order may still be open there. Northbook cancels it as soon as it can. test"));
    assert!(o.find(&k).unwrap().remarks().ends_with("IBKR can't be reached, so Northbook asks again once it can"));
    sent(&rx);
    o.link(false, false);
    assert_eq!(sent(&rx), [Cmd::Cancel(k.clone())]);
    assert!(!o.find(&k).unwrap().remarks().contains("can't be reached"));
    // It answers nothing: asked again every few seconds, later once a minute, and said once.
    o.alarms.clear();
    o.positions_in = true;
    let repeats = |o: &mut Orders, after: i64| {
        o.find(&k).unwrap().again -= after;
        o.insist();
        o.insist();
        sent(&rx).len()
    };
    assert_eq!((repeats(&mut o, 4), repeats(&mut o, 2)), (0, 1));
    o.age(now() + 21);
    assert_eq!(hush(&mut o).as_deref(), Some("IBKR hasn't confirmed that an order was cancelled. It may still be open, so look in TWS"));
    assert!(o.find(&k).unwrap().remarks().ends_with("IBKR hasn't confirmed it"));
    o.age(now() + 22);
    assert_eq!(o.alarm(), None);
    assert_eq!((repeats(&mut o, 59), repeats(&mut o, 2)), (0, 1));
    // One left unsent in TWS and stopped while disconnected is cancelled over the next connection too.
    let h = { o.route = Route::Hold; o.act(&signal(20.0)) };
    let id = o.list.len() as i32;
    o.pnl = Some(0.0);
    let h = if state(&mut o, &h).0 == State::Refused { o.route = Route::Hold; o.act(&signal(20.0)) } else { h };
    o.find(&h).unwrap().id = Some(id);
    o.set(&h, State::Held, "");
    o.lost();
    o.stop("test");
    let (tx, rx) = channel();
    (o.send, o.paper) = (Some(tx), Paper::Live { account: "DU1".into(), stand_in: false });
    o.link(false, false);
    assert_eq!(sent(&rx), [Cmd::Cancel(k), Cmd::Cancel(h)]);

    // A signal that waits for a better moment is dropped too.
    let mut w = World::new(3, Maker::default(), vec![]);
    (w.orders.route, w.orders.with.wait) = (Route::Practice, true);
    w.warm_up();
    while w.later().is_none() {
        w.eng.set_rules(rule(Act::Buy, 1.0));
        w.run_for(1.0);
    }
    let n = w.orders.list.len();
    w.orders.stop("test");
    w.run_for(1.0);
    let q = w.orders.list.last().unwrap();
    assert_eq!((w.later(), w.orders.list.len(), q.state), (None, n + 1, State::Skipped));
    assert_eq!((q.qty, q.note.as_str()), (100.0, "Everything was stopped while it waited for a better moment"));
}

#[test]
fn an_order_ibkr_still_has_is_never_written_off() {
    let (mut o, rx) = paper(Route::Send, None);
    let k = o.act(&signal(10.0));
    working(&mut o, &k);
    sent(&rx);
    // Made larger in TWS: it goes on after the first ten.
    o.found(&k, 1, 30.0, Some(20.05));
    o.heard(&k, News::Open, 0.0, 30.0);
    o.fill(&k, "e1", 10.0, 20.0);
    o.heard(&k, News::Open, 10.0, 20.0);
    let q = o.find(&k).unwrap().clone();
    assert_eq!((q.state, q.qty, q.limit, q.part().as_deref()), (State::Working, 30.0, 20.05, Some("10 of 30 filled at $20.00")));
    assert_eq!(o.exposure("SPY"), 30.0);
    // The same, but heard of only after the first ten had filled it.
    let k = o.act(&signal(10.0));
    working(&mut o, &k);
    o.fill(&k, "e2", 10.0, 20.0);
    assert_eq!(state(&mut o, &k).0, State::Filled);
    o.heard(&k, News::Open, 10.0, 20.0);
    assert_eq!(state(&mut o, &k), (State::Working, "IBKR has it open after all".into()));
    assert_eq!(hush(&mut o).as_deref(), Some("IBKR turned out to have an order open that looked finished: Buy 30 SPY"));
    // Not in the first list after a start: TWS may not have its orders back yet, so it still counts and nothing doubles it.
    o.lost();
    let ask = o.doubtful();
    assert!(ask.contains(&k));
    o.missing(&ask, false);
    let q = o.find(&k).unwrap();
    assert_eq!((q.state, q.note.as_str()), (State::Unknown, "IBKR doesn't list it yet. Northbook asks again in a few seconds"));
    assert_eq!(o.exposure("SPY"), 40.0, "both, less the twenty that are held only in a list that is gone");
    o.heard(&k, News::Open, 10.0, 20.0);
    assert_eq!(state(&mut o, &k), (State::Working, String::new()));
    o.missing(&[k.clone()], true);
    assert_eq!(state(&mut o, &k), (State::Cancelled, "It is no longer open at IBKR".into()));
    // Sent yesterday evening for today's open, or for a day that is over.
    for (days, end) in [(0, State::Cancelled), (1, State::Expired)] {
        let on = day(now() - days * 86_400).to_string();
        let k = o.add(&signal(10.0), 20.0, State::Working, Some(("R5".into(), on)));
        o.find(&k).unwrap().sent = now() - 86_400 * (days + 1);
        o.missing(&[k.clone()], true);
        assert_eq!(state(&mut o, &k).0, end);
    }
}

#[test]
fn an_unsent_sale_is_replaced_and_a_new_route_counts_at_once() {
    // The sale lies in TWS. A second alert to close, a moment later or at once, cancels it and leaves one at the price now.
    for moment in [true, false] {
        let (mut o, rx) = paper(Route::Hold, None);
        o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
        o.close("SPY", "one", Price::Ibkr, 20.0, 20.01);
        let a = o.list[0].key.clone();
        o.set(&a, State::Held, "");
        if moment {
            o.carry_on("SPY", Price::Ibkr, 19.0, 19.01);
            assert!(o.closing().is_empty());
        }
        assert_eq!(sent(&rx).len(), 1);
        o.close("SPY", "two", Price::Ibkr, 18.0, 18.01);
        assert_eq!(sent(&rx), [Cmd::Cancel(a.clone())], "never two at once");
        o.heard(&a, News::Cancelled, 0.0, 100.0);
        list(&mut o, &[("SPY", 100.0)]);
        o.carry_on("SPY", Price::Ibkr, 18.0, 18.01);
        let q = o.list.last().unwrap();
        assert_eq!((q.limit, sent(&rx)), (17.99, vec![Cmd::Place { key: q.key.clone(), hold: true }]));
    }
    // The route changes while a sale is working. That one is left to finish, and what follows it goes the new way.
    for (route, left) in [(Route::Tell, None), (Route::Ask, Some(State::Waiting))] {
        let (mut o, rx) = paper(Route::Send, None);
        o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
        o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
        let k = o.list[0].key.clone();
        working(&mut o, &k);
        o.choose(route);
        o.age(now() + 62);
        o.heard(&k, News::Cancelled, 0.0, 100.0);
        sent(&rx);
        list(&mut o, &[("SPY", 100.0)]);
        o.carry_on("SPY", Price::Ibkr, 19.0, 19.01);
        assert!(sent(&rx).is_empty(), "{route:?}");
        assert_eq!(o.list.get(1).map(|q| q.state), left);
        assert_eq!(o.alarm().as_deref(), left.is_none().then_some("SPY is still held. You changed the route while it was being sold"));
    }
}

#[test]
fn what_is_left_of_a_close_is_never_left_unsaid() {
    let call = Opt { expiry: "20270115".into(), strike: 21.0, call: true };
    let name = what("SPY", Some(&call));
    let with = |route| {
        let (mut o, rx) = paper(route, None);
        o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
        o.held.insert(name.clone(), Held { opt: Some(call.clone()), n: 2.0, ..own("SPY", 0.0, 1.0) });
        o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
        (o, rx)
    };
    let of = |o: &Orders, opt: bool| o.list.iter().rev().find(|q| q.opt.is_some() == opt).unwrap().key.clone();
    // IBKR won't quote the option. The shares are still sold, and the user hears about the option.
    let (mut o, rx) = with(Route::Send);
    let (s, c) = (of(&o, false), of(&o, true));
    assert_eq!(o.closing().len(), 2);
    let mut out = sent(&rx);
    out.sort_by_key(|c| matches!(c, Cmd::Place { .. }));
    assert_eq!(out, [Cmd::Price(c.clone()), Cmd::Place { key: s.clone(), hold: false }]);
    o.set(&c, State::Refused, "IBKR sent no quote");
    o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
    assert_eq!((hush(&mut o), o.closing()), (Some(format!("{name} is still held. IBKR sent no quote")), vec!["SPY"]));
    working(&mut o, &s);
    o.age(now() + 62);
    o.heard(&s, News::Cancelled, 0.0, 100.0);
    list(&mut o, &[("SPY", 100.0)]);
    o.carry_on("SPY", Price::Ibkr, 19.0, 19.01);
    assert_eq!((of(&o, false) != s, sent(&rx).len()), (true, 2), "the shares are offered again");
    // The connection goes. Nothing is being sold then, unless IBKR turns out to have the sale open.
    let s = of(&o, false);
    working(&mut o, &s);
    let (send, live) = (o.send.clone(), o.paper.clone());
    o.lost();
    assert_eq!((state(&mut o, &s).0, o.closing().len()), (State::Unknown, 0));
    (o.send, o.paper) = (send, live);
    o.link(false, false);
    o.heard(&s, News::Open, 0.0, 100.0);
    assert_eq!((state(&mut o, &s).0, o.closing()), (State::Working, vec!["SPY"]));
    // The user skips one of the two sales. That is their word on that one only.
    let (mut o, rx) = with(Route::Ask);
    let (s, c) = (of(&o, false), of(&o, true));
    sent(&rx);
    o.cancel(&c, "");
    o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
    assert_eq!((state(&mut o, &c).0, o.closing(), o.alarm().as_deref()), (State::Skipped, vec!["SPY"], None));
    assert!(o.release(&s, false));
    // The app stops while the close waits for a cancel, so nothing is on sale yet. The next start tells of it, once.
    let f = temp("waiting");
    let start = || {
        let mut o = Orders::new(Route::Ask, Limits::default(), Some(f.clone()));
        (hush(&mut o), o.list.iter().filter(|q| q.symbol == "SPY").map(|q| (q.words(), q.state)).collect::<Vec<_>>(), o.closing().len())
    };
    let (mut o, _rx) = paper(Route::Send, Some(f.clone()));
    let b = o.act(&Signal { symbol: "SPY".into(), ..signal(10.0) });
    working(&mut o, &b);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
    assert_eq!((o.closing(), o.list.len()), (vec!["SPY"], 1));
    let buy = || ("Buy 10 SPY".to_string(), State::Unknown);
    let copy = std::fs::read(&f).unwrap();
    assert_eq!(start(), (Some("SPY may still be held. Northbook closed while it was being sold, so connect the paper account or look in TWS".into()), vec![buy(), ("Close SPY".into(), State::Expired)], 0));
    assert_eq!(start(), (None, vec![buy()], 0));
    // Once a sale is out, that is what the next start asks about.
    std::fs::write(&f, copy).unwrap();
    o.heard(&b, News::Cancelled, 0.0, 10.0);
    list(&mut o, &[("SPY", 100.0)]);
    o.carry_on("SPY", Price::Ibkr, 20.0, 20.01);
    assert_eq!(o.list.len(), 2);
    let s = o.list[1].key.clone();
    working(&mut o, &s);
    assert_eq!(start().1, vec![("Buy 10 SPY".into(), State::Cancelled), ("Sell 100 SPY".into(), State::Unknown)]);
    // Given up on purpose, there is nothing to tell.
    let (mut o, _rx) = paper(Route::Send, Some(temp("stopped")));
    let b = o.act(&Signal { symbol: "SPY".into(), ..signal(10.0) });
    working(&mut o, &b);
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    o.stop("test");
    assert_eq!(Orders::new(Route::Ask, Limits::default(), o.file.clone()).alarm(), None);
    // The app stops in the middle. When it starts again it says what may still be held, and later what is.
    let f = temp("closing");
    let (mut o, _rx) = paper(Route::Send, Some(f.clone()));
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let k = o.list[0].key.clone();
    working(&mut o, &k);
    let mut o = Orders::new(Route::Send, Limits::default(), Some(f.clone()));
    assert_eq!(hush(&mut o).as_deref(), Some("SPY may still be held. Northbook closed while it was being sold, so connect the paper account or look in TWS"));
    let (tx, rx) = channel();
    (o.send, o.paper) = (Some(tx), Paper::Live { account: "DU1".into(), stand_in: false });
    o.link(false, false);
    o.missing(&[k], true);
    list(&mut o, &[("SPY", 100.0)]);
    o.age(now());
    assert!(o.alarm().as_deref().is_some_and(|a| a.starts_with("SPY is still held. ")) && o.closing().is_empty() && sent(&rx).is_empty(), "{:?}", o.alarm());
    let _ = std::fs::remove_file(&f);
    // An option goes by its own name then too.
    let (mut o, _rx) = paper(Route::Send, Some(f.clone()));
    o.held.insert(name.clone(), Held { opt: Some(call), n: 2.0, ..own("SPY", 0.0, 1.0) });
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let told = Orders::new(Route::Ask, Limits::default(), Some(f.clone())).alarm();
    assert!(told.as_deref().is_some_and(|a| a.starts_with(&format!("{name} may still be held. "))), "{told:?}");
    let _ = std::fs::remove_file(&f);
}

#[test]
fn the_loss_limit_covers_orders_that_are_already_out() {
    for route in [Route::Tell, Route::Practice, Route::Ask] {
        let (mut o, rx) = paper(route, None);
        o.pnl = Some(-600.0);
        assert_eq!(o.past().is_some(), route.paper(), "nothing is out, so only the route could add to it");
        o.pnl = Some(0.0);
        o.route = Route::Send;
        let k = o.act(&signal(10.0));
        working(&mut o, &k);
        o.route = route;
        o.pnl = Some(-600.0);
        assert_eq!(o.past(), Some(600.0));
        sent(&rx);
        o.halt("test", true);
        assert_eq!((sent(&rx), o.past()), (vec![Cmd::Cancel(k)], None), "once is enough");
    }
    // A sale that gets out of a position is no reason to stop.
    let (mut o, _rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    (o.route, o.pnl) = (Route::Tell, Some(-600.0));
    assert_eq!(o.past(), None);
}

#[test]
fn trades_in_one_stock_do_not_hold_up_the_way_out_of_another() {
    let (mut o, rx) = paper(Route::Send, None);
    o.held.insert("SPY".into(), own("SPY", 100.0, 20.0));
    let k = o.act(&Signal { symbol: "XLE".into(), ..signal(100.0) });
    working(&mut o, &k);
    o.fill(&k, "e1", 10.0, 20.0);
    sent(&rx);
    o.close("SPY", "test", Price::Ibkr, 20.0, 20.01);
    let q = o.list.last().unwrap();
    assert_eq!((o.moved.keys().map(|k| k.as_str()).collect::<Vec<_>>(), q.symbol.as_str(), sent(&rx).len()), (vec!["XLE"], "SPY", 1));
}

#[test]
fn a_long_list_never_forgets_an_order_that_counts() {
    let (mut o, rx) = paper(Route::Send, None);
    let k = o.act(&signal(10.0));
    working(&mut o, &k);
    o.route = Route::Tell;
    for _ in 0..1_500 {
        o.act(&signal(10.0));
    }
    assert!(o.list.len() <= 600 && o.find(&k).is_some() && o.sent_today() == 1, "{} left", o.list.len());
    // The same after a restart, which keeps fewer.
    let f = temp("long");
    std::fs::write(&f, o.list.iter().map(|q| serde_json::to_string(q).unwrap() + "\n").collect::<String>()).unwrap();
    let mut back = Orders::new(Route::Tell, Limits::default(), Some(f));
    assert_eq!((back.list.len(), back.sent_today(), state(&mut back, &k).0), (300, 1, State::Unknown));
    sent(&rx);
    o.stop("You stopped everything");
    assert_eq!(sent(&rx), [Cmd::Cancel(k)], "the stop button still reaches it");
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
    // What practice orders pay to get in and out: measured where it could be, and the same share for any other stock.
    assert!(options::SPREADS.windows(2).all(|w| w[0].0 < w[1].0) && options::SPREADS.iter().all(|s| s.1 > 0.0 && s.2 >= 0.01));
    assert_eq!(["AAPL", "TLT", "SPY", "SIM"].map(|s| (100.0 * options::spread(s, 10.0, false)).round()), [100.0, 40.0, 13.0, 140.0]);
    assert_eq!(options::spread("AAPL", 0.2, false), 0.11);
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
    // The Orders page says so when the computer's own time is another: Vancouver always, Winnipeg in summer
    // too, Toronto never.
    let off = |h| time::UtcOffset::from_hms(h, 0, 0).unwrap();
    for (utc, h, other) in [("2026-12-22 14:30", -8, true), ("2026-12-22 14:30", -5, false), ("2026-07-01 13:30", -7, true), ("2026-07-01 13:30", -5, true), ("2026-07-01 13:30", -4, false)] {
        assert_eq!(northbook::ui::orders::away(off(h), at(utc).assume_utc().unix_timestamp()), other, "{utc} at {h}");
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
    let day = new_york(now() + 86_400).date().to_string();
    std::fs::write(&f, r#"{"asof":"2026-12-18","trade_on":"DAY","close":{"SPY":600.0,"XLE":50.0,"XLK":100.0},
        "ideas":[{"id":"R5","family":"Sector reversal","claim":"Laggards bounce","verdict":"Failed","weights":{"XLE":0.5,"XLK":-0.5}}]}"#.replace("DAY", &day)).unwrap();
    let d = Daily::load(Some(f.clone())).unwrap();
    let _ = std::fs::remove_file(&f);
    let (mut o, _rx) = paper(Route::Ask, None);
    o.held.insert("SPY".into(), own("SPY", 4.0, 590.0));
    o.held.insert("XLE".into(), own("XLE", 49.8, 50.0));
    // SPY goes, XLK is sold short, and XLE is close enough to leave alone.
    assert_eq!(d.trades(&d.ideas[0], 5_000.0, &o).iter().map(|l| l.says()).collect::<Vec<_>>(), ["Sell all 4 SPY", "Sell 25 XLK"]);
    assert_eq!(d.prepare(&d.ideas[0], 5_000.0, &mut o, now()), Ok(2));
    let got: Vec<_> = o.list.iter().map(|q| (q.words(), q.limit, q.state)).collect();
    assert_eq!(got, [("Sell 25 XLK".into(), 99.0, State::Waiting), ("Sell 4 SPY".into(), 594.0, State::Waiting)]);
    o.age(now() + 9_999);
    assert_eq!(o.list[0].state, State::Waiting, "a basket waits for the next open, not two minutes");
    // Nothing is prepared before the account says what it holds.
    let mut off = Orders::new(Route::Ask, Limits::default(), None);
    assert_eq!(d.prepare(&d.ideas[0], 5_000.0, &mut off, now()), Err("Connect the paper account first. The orders start from what it holds".into()));
    // They were for one day's open. After that day neither orders nor a file for TWS can be made of them.
    assert_eq!(d.over(now()), None);
    let bell = (0..72).map(|h| now() + 3_600 * h).find(|t| new_york(*t).date().to_string() == day && new_york(*t).hour() == 16).unwrap();
    assert_eq!((d.over(bell - 3_600), d.over(bell).is_some()), (None, true), "at the closing bell of the day itself");
    let late = now() + 3 * 86_400;
    let why = d.over(late).unwrap();
    assert!(why.ends_with("which has passed. Press Update for new ones"), "{why}");
    assert_eq!((d.prepare(&d.ideas[0], 5_000.0, &mut o, late), o.list.len()), (Err(why.clone()), 2));
    assert_eq!(d.basket(&d.ideas[0], 5_000.0, &off, &std::env::temp_dir(), late), Err(why));
    // If that changes in the meantime, the order would overshoot, so it is refused. A sent order that fills changes nothing.
    o.held.insert("SPY".into(), own("SPY", 1.0, 590.0));
    let keys: Vec<_> = o.list.iter().map(|q| q.key.clone()).collect();
    assert_eq!(keys.iter().map(|k| o.release(k, false)).collect::<Vec<_>>(), [true, false]);
    assert!(state(&mut o, &keys[1]).1.starts_with("What you hold of SPY has changed since this was prepared"));
    let q = o.find(&keys[0]).unwrap().clone();
    assert_eq!((q.from, o.refuse(&q)), (Some(0.0), None), "asked again as it leaves");
    let dir = std::env::temp_dir().join(format!("northbook-test-baskets-{}", std::process::id()));
    let csv = d.basket(&d.ideas[0], 5_000.0, &off, &dir, now()).unwrap();
    let text = std::fs::read_to_string(&csv).unwrap();
    assert!(text.contains(&format!("BUY,50,XLE,STK,SMART,USD,DAY,LMT,50.50,FALSE,NB-R5-{day}")) && text.contains("SELL,25,XLK"), "{text}");
    let _ = std::fs::remove_file(&csv);
    let _ = std::fs::remove_dir(&dir);
    // Those that nobody sent end with their day.
    let (mut o, _rx) = paper(Route::Ask, None);
    assert_eq!(d.prepare(&d.ideas[0], 5_000.0, &mut o, now()), Ok(2));
    o.age(late);
    assert!(o.list.iter().all(|q| (q.state, q.note.as_str()) == (State::Expired, "The day it was for has passed")), "{:?}", o.list);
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
        let c = Command::new(root.join(".venv/Scripts/python.exe")).args(["-m", "northbook.ibkr.fakegateway", "--steer", "--port", &port.to_string()]).args(more).current_dir(root).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let t = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(t.elapsed().as_secs() < 30, "the stand-in gateway did not start");
            std::thread::sleep(Duration::from_millis(100));
        }
        Gateway(c, port)
    }
    fn steer(&self, line: &str) {
        steer(self.1, line);
    }
}
/// Have it do what a person can do in TWS, or be difficult. See FakeGateway.steer.
fn steer(port: u16, line: &str) {
    assert_eq!(ask(port, line), "ok\n", "{line}");
}
fn ask(port: u16, line: &str) -> String {
    let mut s = std::net::TcpStream::connect(("127.0.0.1", port + 1000)).unwrap();
    let mut said = String::new();
    writeln!(s, "{line}").unwrap();
    std::io::BufRead::read_line(&mut std::io::BufReader::new(s), &mut said).unwrap();
    said
}
impl Drop for Gateway {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(w: &Mutex<World>, what: &str, f: impl Fn(&World) -> bool) {
    within(w, 25, what, f);
}
fn within(w: &Mutex<World>, secs: u64, what: &str, f: impl Fn(&World) -> bool) {
    let t = Instant::now();
    loop {
        {
            let w = feed::take(w);
            if f(&w) {
                return;
            }
            let o = &w.orders;
            assert!(t.elapsed().as_secs() < secs, "{what}: {:?} {:?} {:?} {:?} {:#?}", w.link, o.paper, o.alarm(), o.held, o.list.last());
        }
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
    account(&w);
    w
}

fn account(w: &Mutex<World>) {
    until(w, "account", |w| matches!(w.orders.paper, Paper::Live { stand_in: true, .. }) && w.orders.positions_in && w.orders.pnl.is_some());
}

fn note(w: &Mutex<World>, k: &str) -> (State, String) {
    state(&mut feed::take(w).orders, k)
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
    assert_eq!(feed::take(&w).orders.find(&k).unwrap().account, "DUSTANDIN");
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
    // The gateway goes while one order is open and another is unsent in TWS. A new one has never heard of either.
    g.steer("fills off");
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Working);
    feed::take(&w).orders.route = Route::Hold;
    let h = fire(&w, Act::Buy, 0.1);
    is(&w, &h, State::Held);
    drop(g);
    is(&w, &k, State::Unknown);
    until(&w, "failure", |w| matches!(w.orders.paper, Paper::Failed(_)) && w.orders.alarm().is_some());
    assert_eq!(note(&w, &h).0, State::Held);
    let g = Gateway::start(4921, &[]);
    broker::connect(w.clone(), g.1, || ());
    is(&w, &k, State::Cancelled);
    assert!(note(&w, &k).1.contains("no longer open at IBKR"));
    account(&w);
    feed::take(&w).orders.cancel(&h, "Cancelling: you asked");
    is(&w, &h, State::Cancelled);
    assert_eq!(note(&w, &h).1, "TWS no longer has it");
}

/// IB Gateway restarts itself every night, and Windows can install an update.
#[test]
#[ignore]
fn connections_that_end_come_back_by_themselves() {
    let g = Gateway::start(4948, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    {
        let mut w = feed::take(&w);
        w.eng.set_rules(vec![Rule { above: false, home: Ticker::new("SPY"), ..rule(Act::Close, 1.0)[0] }]);
        assert!(w.trades() && w.needed());
    }
    until(&w, "a while on the clock", |w| w.eng.now >= 3);
    let (before, at) = { let w = feed::take(&w); (w.eng.now, Instant::now()) };
    drop(g);
    until(&w, "both to end", |w| matches!(w.link, Link::Failed(_)) && matches!(w.orders.paper, Paper::Failed(_)));
    {
        let w = feed::take(&w);
        let all: Vec<_> = w.orders.alarms.iter().map(|a| a.0.clone()).collect();
        assert!(all.iter().any(|a| a == "SPY prices stopped, so your alerts can't see the market. Northbook keeps trying to get them back"), "{all:?}");
        assert!(all.iter().any(|a| a.ends_with("Your alerts can't trade until the paper account is back. Northbook keeps trying to get it back")), "{all:?}");
        assert!(w.again.is_some() && w.orders.again.is_some() && w.needed());
    }
    let g = Gateway::start(4948, &[]);
    within(&w, 60, "both to come back", |w| w.link == Link::Live && matches!(w.orders.paper, Paper::Live { .. }) && w.orders.positions_in);
    until(&w, "a price", |w| w.silence().is_none() && w.orders.alarm().is_none());
    {
        let w = feed::take(&w);
        let gone = at.elapsed().as_secs() as usize;
        assert!((before + gone - 3..=before + gone + 3).contains(&w.eng.now), "the clock went on: {before} + {gone} is not {}", w.eng.now);
        assert!(w.again.is_none() && w.orders.again.is_none() && w.trades());
    }
    // Switched off by the user, they stay off.
    feed::take(&w).disconnect();
    drop(g);
    std::thread::sleep(Duration::from_secs(1));
    let w = feed::take(&w);
    assert!(w.link == Link::Off && w.again.is_none());
}

#[test]
#[ignore]
fn the_account_says_its_currency_and_the_time() {
    let g = Gateway::start(4949, &[]);
    g.steer("ahead 600");
    let w = desk(g.1, Route::Ask);
    until(&w, "the currency", |w| w.orders.money.as_deref() == Some("CAD"));
    until(&w, "a word about the clock", |w| w.orders.alarm().is_some());
    assert_eq!(hush(&mut feed::take(&w).orders).unwrap(), "This computer's clock is 10 minutes behind IBKR's. Set it right, because market hours and the age of orders go by it");
    // A few seconds are nothing to worry anyone about.
    g.steer("ahead 5");
    broker::connect(w.clone(), g.1, || ());
    account(&w);
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(feed::take(&w).orders.alarm(), None);
}

#[test]
#[ignore]
fn an_order_that_is_not_in_the_record_is_named() {
    let g = Gateway::start(4950, &[]);
    let w = desk(g.1, Route::Send);
    g.steer("fills off");
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Working);
    feed::take(&w).orders.send.take().unwrap().send(Cmd::Stop).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    // Another Northbook, whose record is gone.
    let w = Arc::new(Mutex::new(World::new(1, Maker::default(), vec![])));
    broker::connect(w.clone(), g.1, || ());
    until(&w, "a word about it", |w| w.orders.alarm().is_some());
    account(&w);
    assert_eq!(feed::take(&w).orders.alarm().unwrap(), "IBKR has an order from Northbook open that is not in its record: buy 10 SPY. Look in TWS");
}

#[test]
#[ignore]
fn an_order_left_in_tws_is_the_users() {
    let g = Gateway::start(4925, &[]);
    let w = desk(g.1, Route::Hold);
    g.steer("fills off");
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Held);
    // Transmitted a minute and a half later, it is the user's, and no minute ends it.
    feed::take(&w).orders.find(&k).unwrap().sent -= 90;
    g.steer("transmit");
    is(&w, &k, State::Working);
    feed::take(&w).orders.age(now() + 3_600);
    assert_eq!(note(&w, &k), (State::Working, "Sent from TWS".into()));
    g.steer("drop SPY");
    is(&w, &k, State::Cancelled);
    // One still unsent outlives a new connection, and can be cancelled over it.
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Held);
    broker::connect(w.clone(), g.1, || ());
    account(&w);
    assert_eq!(note(&w, &k).0, State::Held);
    feed::take(&w).orders.cancel(&k, "Cancelling: you asked");
    is(&w, &k, State::Cancelled);
    assert_eq!(note(&w, &k).1, "You asked");
    // One that is transmitted while nobody listens is found again.
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Held);
    feed::take(&w).orders.send.take().unwrap().send(Cmd::Stop).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    g.steer("transmit");
    assert_eq!(note(&w, &k).0, State::Held);
    broker::connect(w.clone(), g.1, || ());
    is(&w, &k, State::Working);
    g.steer("drop SPY");
    is(&w, &k, State::Cancelled);
    // One that was deleted there meanwhile, of which TWS says nothing until it is asked to cancel it. It would have sold the
    // position short, so a close first makes sure of it.
    feed::spawn(w.clone(), || ());
    holds(&g, &w, 20.0);
    let k = fire(&w, Act::Close, 1.0);
    is(&w, &k, State::Held);
    feed::take(&w).orders.send.take().unwrap().send(Cmd::Stop).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    g.steer("discard");
    broker::connect(w.clone(), g.1, || ());
    account(&w);
    assert_eq!(note(&w, &k).0, State::Held);
    g.steer("fills on");
    feed::take(&w).orders.choose(Route::Send);
    fire(&w, Act::Close, 1.0);
    is(&w, &k, State::Cancelled);
    until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty());
    g.steer("have SPY 0");
    assert_eq!((sales(&w), feed::take(&w).orders.alarm()), (vec![(20.0, 0.0, State::Cancelled), (20.0, 20.0, State::Filled)], None));
}

#[test]
#[ignore]
fn one_lookup_holds_up_neither_the_others_nor_a_sale() {
    let g = Gateway::start(4936, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    holds(&g, &w, 20.0);
    g.steer("mute XLF XLB");
    // Four orders of a daily idea are sent at once, and IBKR never answers about two of them. That takes 20 seconds.
    let keys: Vec<_> = {
        let mut w = feed::take(&w);
        let day = new_york(now()).date().to_string();
        ["XLB", "XLF", "XLE", "XLK"].map(|s| {
            let s = Signal { symbol: s.into(), shares: 5.0, why: "test".into(), price: Price::Close, bid: 60.0, ask: 60.0, edge: None };
            let k = w.orders.add(&s, 200.0, State::Waiting, Some(("R5".into(), day.clone())));
            assert!(w.orders.release(&k, false));
            k
        }).into()
    };
    // Meanwhile a position is sold as quickly as ever.
    let t = Instant::now();
    fire(&w, Act::Close, 1.0);
    until(&w, "flat", |w| !w.orders.held.contains_key("SPY") && w.orders.closing().is_empty());
    println!("sold in {:?}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(4));
    is(&w, &keys[0], State::Cancelled);
    is(&w, &keys[1], State::Cancelled);
    // The other two have waited for 20 seconds by now, and that is nobody's fault but the queue's.
    for k in &keys[2..] {
        is(&w, k, State::Filled);
        let q = feed::take(&w).orders.find(k).unwrap().clone();
        assert!(q.sent - q.at >= 15, "its time starts when it leaves");
    }
    assert_eq!(feed::take(&w).orders.alarm(), None);
}

#[test]
#[ignore]
fn many_options_are_sold_at_once() {
    let g = Gateway::start(4942, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    (feed::take(&w).orders.with.options, feed::take(&w).orders.limits.per_day) = (true, 200);
    let kinds = [(7, 0.0), (30, 0.0), (60, 0.0), (7, 0.02), (30, 0.02)];
    for (n, (days, away)) in kinds.into_iter().enumerate() {
        (feed::take(&w).orders.with.days, feed::take(&w).orders.with.away) = (days, away);
        fire(&w, Act::Buy, 1.0);
        until(&w, "an option", |w| w.orders.held.len() > n);
    }
    until(&w, "a quiet account", |w| w.orders.open() == 0 && w.orders.moved.is_empty());
    // TWS ends the quote of an option that has not traded today after eleven seconds. One after the other that takes a minute.
    g.steer("snap 11000");
    let t = Instant::now();
    fire(&w, Act::Close, 1.0);
    until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty());
    println!("sold in {:?}", t.elapsed());
    let o = &feed::take(&w).orders;
    assert_eq!((o.list.iter().filter(|q| q.closing).map(|q| (q.filled, q.state)).collect::<Vec<_>>(), o.alarm()), (vec![(1.0, State::Filled); kinds.len()], None));
    assert!(t.elapsed() < Duration::from_secs(20));
}

#[test]
#[ignore]
fn a_slow_acknowledgement_is_waited_for() {
    let g = Gateway::start(4937, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    feed::take(&w).orders.with.options = true;
    // A paper TWS once took 13.1 s over an option order.
    g.steer("slow 13100");
    let b = fire(&w, Act::Buy, 1.0);
    is(&w, &b, State::Filled);
    until(&w, "position", |w| w.orders.held.len() == 1 && w.orders.moved.is_empty());
    fire(&w, Act::Close, 1.0);
    until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty());
    let o = &feed::take(&w).orders;
    assert_eq!(o.list.iter().map(|q| (q.buy, q.qty, q.filled, q.state, q.unwanted)).collect::<Vec<_>>(), [(true, 1.0, 1.0, State::Filled, false), (false, 1.0, 1.0, State::Filled, false)]);
    assert_eq!(o.alarm(), None);
}

#[test]
#[ignore]
fn a_stop_crossed_while_the_account_is_away_sells_once_it_is_back() {
    let g = Gateway::start(4938, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    // SPY is near $600, so this one is past its limit from its first look at the price.
    let stop = Rule { on: true, metric: Metric::Price, above: false, level: 900.0, act: Act::Close, lots: 1.0, ..Rule::default() };
    let away: [(&str, &str, &str); 2] = [("outage on", "outage off", "TWS to reach IBKR again"), ("hangup 62", "", "the paper account")];
    for (go, back, what) in away {
        holds(&g, &w, 20.0);
        let n = feed::take(&w).orders.list.len();
        g.steer(go);
        until(&w, "the account to be away", |w| w.orders.away().is_some());
        feed::take(&w).eng.set_rules(vec![stop]);
        until(&w, "word of it", |w| w.orders.alarm().is_some_and(|a| a.contains(&format!("but SPY can't be sold yet. Northbook waits for {what}"))));
        std::thread::sleep(Duration::from_secs(1));
        {
            let w = feed::take(&w);
            assert_eq!((w.orders.list.len(), w.eng.waits(&stop)), (n, Some(what)));
        }
        if back.is_empty() {
            broker::connect(w.clone(), g.1, || ());
        } else {
            g.steer(back);
        }
        until(&w, "flat", |w| w.orders.list.len() > n && w.orders.held.is_empty() && w.orders.closing().is_empty());
        g.steer("have SPY 0");
        assert_eq!(sales(&w).last(), Some(&(20.0, 20.0, State::Filled)));
        until(&w, "nothing left to say", |w| w.orders.alarm().is_none());
        feed::take(&w).eng.set_rules(vec![]);
    }
    // The connection to the account goes while an alert would trade in it, and nothing else would tell.
    feed::take(&w).eng.set_rules(vec![Rule { level: 1.0, ..stop }]);
    g.steer("hangup 62");
    until(&w, "word of it", |w| w.orders.alarm().is_some_and(|a| a.ends_with("Your alerts can't trade until the paper account is back. Northbook keeps trying to get it back")));
    broker::connect(w.clone(), g.1, || ());
    account(&w);
    until(&w, "nothing left to say", |w| w.orders.alarm().is_none());
    g.steer("outage on");
    until(&w, "word of an outage", |w| w.orders.alarm().is_some_and(|a| a.starts_with("TWS has lost its connection to IBKR")));
    g.steer("outage off");
    until(&w, "nothing left to say", |w| w.orders.alarm().is_none());
}

#[test]
#[ignore]
fn prices_lost_in_an_outage_are_asked_for_again() {
    let g = Gateway::start(4943, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    holds(&g, &w, 20.0);
    let stop = Rule { on: true, metric: Metric::Price, above: false, level: 900.0, act: Act::Close, lots: 1.0, ..Rule::default() };
    until(&w, "trades", |w| !w.eng.trades.is_empty());
    g.steer("frozen on");
    g.steer("outage on");
    until(&w, "the outage", |w| w.orders.cut);
    feed::take(&w).eng.set_rules(vec![stop]);
    until(&w, "word of it", |w| w.orders.alarm().is_some_and(|a| a.contains("but SPY can't be sold yet")));
    // IBKR is back, and serves nothing that was asked for before. The stop waits for a price from after the outage.
    g.steer("refuse 1");
    g.steer("outage lost");
    g.steer("frozen off");
    until(&w, "the account", |w| w.orders.away().is_none());
    std::thread::sleep(Duration::from_secs(1));
    let n = {
        let w = feed::take(&w);
        assert_eq!((w.eng.waits(&stop), w.orders.closing().len()), (Some("a new price"), 0));
        w.eng.now
    };
    // It allows a new request for the same stock every 15 seconds, and turns the first one down.
    within(&w, 45, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty() && !w.orders.list.is_empty());
    assert_eq!((sales(&w), feed::take(&w).orders.alarm()), (vec![(20.0, 20.0, State::Filled)], None));
    until(&w, "trades too", |w| w.eng.trades.back().is_some_and(|t| t.0 > (n + 15) as f64));
}

#[test]
#[ignore]
fn a_request_for_prices_that_is_turned_down_is_made_again() {
    let g = Gateway::start(4944, &[]);
    let w = desk(g.1, Route::Tell);
    feed::spawn(w.clone(), || ());
    g.steer("refuse 1");
    within(&w, 45, "trades", |w| !w.eng.trades.is_empty());
    assert_eq!(feed::take(&w).link, Link::Live);
}

#[test]
#[ignore]
fn prices_that_are_always_turned_down_are_given_up() {
    let g = Gateway::start(4945, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    feed::take(&w).eng.set_rules(vec![Rule { on: true, metric: Metric::Price, above: false, level: 1.0, act: Act::Close, lots: 1.0, ..Rule::default() }]);
    g.steer("refuse 3");
    let t = Instant::now();
    within(&w, 60, "the end", |w| matches!(w.link, Link::Failed(_)));
    assert!(t.elapsed().as_secs() > 40, "given up after {:?}", t.elapsed());
    let w = feed::take(&w);
    assert!(matches!(&w.link, Link::Failed(e) if e.starts_with("IBKR would not send SPY prices")), "{:?}", w.link);
    assert!(w.orders.alarm().is_some_and(|a| a.starts_with("SPY prices stopped")), "{:?}", w.orders.alarm());
}

#[test]
#[ignore]
fn shares_sold_by_hand_during_a_sale_are_not_sold_again() {
    let g = Gateway::start(4939, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    for left in [0.0, 5.0] {
        feed::take(&w).orders.list.clear();
        holds(&g, &w, 20.0);
        g.steer("fills off");
        let a = fire(&w, Act::Close, 1.0);
        is(&w, &a, State::Working);
        // In TWS the user sells by hand what this sale is still trying to.
        g.steer(&format!("hold SPY USD {left} 600"));
        is(&w, &a, State::Cancelled);
        assert_eq!(note(&w, &a).1, "Less is held now than it would sell");
        g.steer("fills on");
        until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty() && !w.orders.short());
        g.steer("have SPY 0");
        let all = [(20.0, 0.0, State::Cancelled), (5.0, 5.0, State::Filled)];
        assert_eq!((sales(&w), feed::take(&w).orders.alarm()), (all[..if left == 0.0 { 1 } else { 2 }].to_vec(), None));
    }
}

#[test]
#[ignore]
fn a_tws_that_does_not_answer_is_named_after_one_try() {
    let g = Gateway::start(4940, &[]);
    let port = g.1;
    let h = std::thread::spawn(move || steer(port, "hang 34"));
    std::thread::sleep(Duration::from_millis(300));
    let w = Arc::new(Mutex::new(World::new(1, Maker::default(), vec![])));
    broker::connect(w.clone(), port, || ());
    feed::connect(w.clone(), port, "SPY".into(), || ());
    let says = |e: &str| e == "TWS or IB Gateway is there but doesn't answer. Look whether it asks about the connection, or restart it if it hangs. Then connect again";
    within(&w, 33, "both to give up", |w| matches!(&w.orders.paper, Paper::Failed(e) if says(e)) && matches!(&w.link, Link::Failed(e) if says(e)));
    // Once it answers again, so does everything else.
    h.join().unwrap();
    broker::connect(w.clone(), port, || ());
    account(&w);
}

#[test]
#[ignore]
fn a_stop_does_not_wait_for_a_lookup() {
    let g = Gateway::start(4926, &[]);
    let w = desk(g.1, Route::Send);
    g.steer("fills off");
    g.steer("mute XLF");
    let a = fire(&w, Act::Buy, 0.1);
    is(&w, &a, State::Working);
    // IBKR never answers about XLF, and an order for SPY queues behind it.
    let b = {
        let s = Signal { symbol: "XLF".into(), shares: 5.0, why: "test".into(), price: Price::Close, bid: 60.0, ask: 60.0, edge: None };
        let mut w = feed::take(&w);
        let k = w.orders.add(&s, 200.0, State::Waiting, Some(("R5".into(), new_york(now()).date().to_string())));
        assert!(w.orders.release(&k, false));
        k
    };
    let c = fire(&w, Act::Buy, 0.1);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!([&b, &c].map(|k| note(&w, k).0), [State::Sending; 2]);
    let t = Instant::now();
    feed::take(&w).orders.stop("test");
    assert_eq!([&b, &c].map(|k| note(&w, k).0), [State::Cancelled; 2]);
    is(&w, &a, State::Cancelled);
    println!("the open order was cancelled in {:?}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(2));
    // Once the lookup has given up, new orders go out, and those two stay where they are.
    feed::take(&w).orders.route = Route::Send;
    g.steer("fills on");
    let d = fire(&w, Act::Buy, 0.2);
    is(&w, &d, State::Filled);
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!([&b, &c].map(|k| note(&w, k).0), [State::Cancelled; 2]);
    assert_eq!(feed::take(&w).orders.held["SPY"].n, 20.0);
}

#[test]
#[ignore]
fn positions_elsewhere_are_not_ours_to_sell() {
    let g = Gateway::start(4927, &[]);
    g.steer("hold SHOP CAD 100 90");
    g.steer("hold SPY USD 50 600 DU2");
    g.steer("hold XLE USD 40.5 50");
    let w = desk(g.1, Route::Send);
    assert_eq!(feed::take(&w).orders.held.iter().map(|(k, h)| (k.clone(), h.n)).collect::<Vec<_>>(), [("XLE".to_string(), 40.5)]);
    let k = fire(&w, Act::Close, 1.0);
    assert_eq!(note(&w, &k), (State::Skipped, "There is no position to close".into()));
    // Whole shares are sold, and the rest is named.
    feed::take(&w).orders.close("XLE", "test", Price::StandIn, 50.0, 50.01);
    until(&w, "the sale", |w| w.orders.list.last().is_some_and(|q| q.symbol == "XLE" && q.qty == 40.0 && q.state == State::Filled));
    until(&w, "the new list", |w| w.orders.moved.is_empty() && w.orders.held.get("XLE").is_some_and(|h| h.n == 0.5));
    feed::take(&w).orders.carry_on("XLE", Price::StandIn, 50.0, 50.01);
    assert!(feed::take(&w).orders.alarm().as_deref().unwrap().starts_with("0.5000 of a share of XLE is still held"));
    // Sold by hand in TWS between the question and the yes.
    g.steer("hold SPY USD 30 600");
    until(&w, "a purchase by hand", |w| w.orders.held.get("SPY").is_some_and(|h| h.n == 30.0));
    feed::take(&w).orders.route = Route::Ask;
    let k = fire(&w, Act::Close, 1.0);
    is(&w, &k, State::Waiting);
    g.steer("hold SPY USD 0 600");
    until(&w, "the sale by hand", |w| !w.orders.held.contains_key("SPY"));
    assert!(!feed::take(&w).orders.release(&k, false));
    assert_eq!(note(&w, &k), (State::Refused, "There is nothing left to close".into()));
}

#[test]
#[ignore]
fn closing_waits_for_a_buy_and_follows_the_price() {
    let g = Gateway::start(4928, &[]);
    let w = desk(g.1, Route::Send);
    g.steer("fills off");
    let b = fire(&w, Act::Buy, 0.2);
    is(&w, &b, State::Working);
    let k = fire(&w, Act::Close, 1.0);
    assert_eq!((note(&w, &b).0, note(&w, &k)), (State::Cancelled, (State::Skipped, "There is no position to close".into())));
    // IBKR reports the position before the fill, and the alert to close comes in the same moment: it sells 20, not 40.
    g.steer("early on");
    g.steer("fills on");
    let b = fire(&w, Act::Buy, 0.2);
    is(&w, &b, State::Filled);
    g.steer("fills off");
    let s = fire(&w, Act::Close, 1.0);
    is(&w, &s, State::Working);
    // A minute goes by, so it is cancelled and offered again at the price then.
    feed::take(&w).orders.age(now() + 62);
    is(&w, &s, State::Cancelled);
    until(&w, "a second sale", |w| w.orders.list.last().is_some_and(|q| q.key != s && q.closing && q.state == State::Working));
    g.steer("fills on");
    until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty());
    let o = &feed::take(&w).orders;
    assert_eq!(o.list.iter().filter(|q| q.closing).map(|q| (q.qty, q.state)).collect::<Vec<_>>(), [(20.0, State::Cancelled), (20.0, State::Filled)]);
    assert_eq!(o.alarm(), None);
}

/// Shares held from before.
fn holds(g: &Gateway, w: &Mutex<World>, n: f64) {
    g.steer(&format!("hold SPY USD {n} 600"));
    until(w, "what it holds", |w| w.orders.held.get("SPY").is_some_and(|h| h.n == n));
}

/// How much each sale to get out of a position was for, and what came of it.
fn sales(w: &Mutex<World>) -> Vec<(f64, f64, State)> {
    feed::take(w).orders.list.iter().filter(|q| q.closing).map(|q| (q.qty, q.filled, q.state)).collect()
}

#[test]
#[ignore]
fn late_reports_never_sell_a_position_twice() {
    let g = Gateway::start(4929, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    holds(&g, &w, 40.0);
    // The end of a sale arrives 2.5 s before the fill and the position behind it. Another alert to close comes in between.
    g.steer("late 2500");
    let a = fire(&w, Act::Close, 1.0);
    is(&w, &a, State::Filled);
    assert_eq!(feed::take(&w).orders.find(&a).unwrap().filled, 0.0);
    let b = fire(&w, Act::Close, 1.0);
    assert_eq!(note(&w, &b), (State::Skipped, "There is no position to close".into()));
    until(&w, "the fill", |w| w.orders.list.iter().any(|q| q.key == a && q.filled == 40.0));
    g.steer("have SPY 0");
    // Eight of twenty are sold as the cancel arrives, and that is not reported at once either. Twelve are left to sell.
    holds(&g, &w, 20.0);
    g.steer("fills off");
    g.steer("cut 8");
    let a = fire(&w, Act::Close, 1.0);
    is(&w, &a, State::Working);
    feed::take(&w).orders.find(&a).unwrap().sent -= 61;
    is(&w, &a, State::Cancelled);
    g.steer("fills on");
    until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty() && !w.orders.short());
    assert_eq!(sales(&w), [(40.0, 40.0, State::Filled), (20.0, 8.0, State::Cancelled), (12.0, 12.0, State::Filled)]);
    g.steer("have SPY 0");
    assert_eq!(feed::take(&w).orders.alarm(), None);
}

#[test]
#[ignore]
fn a_gateway_that_hangs_sells_a_position_once() {
    let g = Gateway::start(4930, &[]);
    let w = desk(g.1, Route::Send);
    feed::spawn(w.clone(), || ());
    let port = g.1;
    let hang = |s| {
        let h = std::thread::spawn(move || steer(port, &format!("hang {s}")));
        std::thread::sleep(Duration::from_millis(300));
        h
    };
    // It stops for 12 s while SPY has never been looked up. The sale has not left, so it is simply tried again.
    holds(&g, &w, 10.0);
    let h = hang(12);
    let a = fire(&w, Act::Close, 1.0);
    is(&w, &a, State::Cancelled);
    assert_eq!(note(&w, &a).1, northbook::orders::SLOW);
    h.join().unwrap();
    until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty());
    assert_eq!(sales(&w).last(), Some(&(10.0, 10.0, State::Filled)));
    feed::take(&w).orders.list.clear();
    // It stops for 32 s as the sale goes out. After 30 the sale is taken back, and until it answers nothing is certain.
    holds(&g, &w, 20.0);
    for s in ["fills off", "late 1500", "cut 8"] {
        g.steer(s);
    }
    let h = hang(32);
    let a = fire(&w, Act::Close, 1.0);
    within(&w, 40, "the order to be taken back", |w| w.orders.list.last().unwrap().unwanted);
    assert!(note(&w, &a).1.contains("did not acknowledge"));
    h.join().unwrap();
    is(&w, &a, State::Cancelled);
    g.steer("fills on");
    until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty() && !w.orders.short());
    assert_eq!(sales(&w), [(20.0, 8.0, State::Cancelled), (12.0, 12.0, State::Filled)]);
    g.steer("have SPY 0");
}

#[test]
#[ignore]
fn a_stop_during_an_outage_is_carried_out_after_it() {
    let g = Gateway::start(4931, &[]);
    let w = desk(g.1, Route::Hold);
    feed::spawn(w.clone(), || ());
    g.steer("fills off");
    let h = fire(&w, Act::Buy, 0.1);
    is(&w, &h, State::Held);
    feed::take(&w).orders.choose(Route::Send);
    let a = fire(&w, Act::Buy, 0.1);
    is(&w, &a, State::Working);
    // TWS is still there, but cut off from IBKR.
    g.steer("outage on");
    until(&w, "the outage", |w| w.orders.cut && w.orders.alarm().as_deref().is_some_and(|a| a.contains("lost its connection to IBKR")));
    let n = fire(&w, Act::Buy, 0.1);
    assert_eq!(note(&w, &n), (State::Refused, "TWS has lost its connection to IBKR".into()));
    feed::take(&w).orders.stop("test");
    assert!(feed::take(&w).orders.alarm().as_deref().unwrap().starts_with("TWS can't reach IBKR, so 2 orders may still be open there"));
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!([&a, &h].map(|k| note(&w, k).0), [State::Working, State::Held]);
    g.steer("outage off");
    is(&w, &a, State::Cancelled);
    is(&w, &h, State::Cancelled);
    account(&w);
    // A cancel that gets lost without a word is repeated.
    g.steer("deaf on");
    feed::take(&w).orders.choose(Route::Send);
    let a = fire(&w, Act::Buy, 0.1);
    is(&w, &a, State::Working);
    feed::take(&w).orders.stop("again");
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(note(&w, &a).0, State::Working);
    g.steer("deaf off");
    is(&w, &a, State::Cancelled);
    // One left unsent in TWS and stopped while Northbook is disconnected goes over the next connection.
    feed::take(&w).orders.choose(Route::Hold);
    let h = fire(&w, Act::Buy, 0.1);
    is(&w, &h, State::Held);
    feed::take(&w).orders.send.take().unwrap().send(Cmd::Stop).unwrap();
    feed::take(&w).orders.stop("once more");
    broker::connect(w.clone(), g.1, || ());
    is(&w, &h, State::Cancelled);
    assert_eq!(note(&w, &h).1, "Everything was stopped");
}

#[test]
#[ignore]
fn daily_orders_outlive_a_restart_of_tws() {
    let g = Gateway::start(4932, &["--session", "closed"]);
    let w = desk(g.1, Route::Send);
    let next = new_york(now() + 72 * 3600).date().to_string();
    let k = {
        let s = Signal { symbol: "XLE".into(), shares: 5.0, why: "test".into(), price: Price::Close, bid: 60.0, ask: 60.0, edge: None };
        let mut w = feed::take(&w);
        let k = w.orders.add(&s, 61.0, State::Waiting, Some(("R5".into(), next)));
        assert!(w.orders.release(&k, false));
        k
    };
    is(&w, &k, State::Working);
    // TWS drops everyone, and has its own orders back only four seconds after the next connection.
    g.steer("restart 4");
    until(&w, "the lost connection", |w| matches!(w.orders.paper, Paper::Failed(_)));
    broker::connect(w.clone(), g.1, || ());
    until(&w, "a first list without it", |w| w.orders.list[0].note.contains("doesn't list it yet"));
    assert_eq!((note(&w, &k).0, feed::take(&w).orders.exposure("XLE")), (State::Unknown, 5.0));
    is(&w, &k, State::Working);
    g.steer("expect XLE PreSubmitted 0 5");
    // It stays so when TWS is asked again, ten seconds after the connection.
    std::thread::sleep(Duration::from_secs(9));
    assert_eq!(note(&w, &k).0, State::Working);
}

#[test]
#[ignore]
fn a_size_changed_in_tws_is_followed() {
    let g = Gateway::start(4933, &[]);
    let w = desk(g.1, Route::Send);
    g.steer("fills off");
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Working);
    g.steer("edit SPY 30");
    until(&w, "the new size", |w| w.orders.list[0].qty == 30.0);
    g.steer("part SPY 10");
    until(&w, "ten of them", |w| w.orders.list[0].filled == 10.0);
    std::thread::sleep(Duration::from_millis(300));
    let q = feed::take(&w).orders.list[0].clone();
    assert!(q.state == State::Working && q.part().unwrap().starts_with("10 of 30 filled at $"), "{q:?}");
    g.steer("part SPY 20");
    is(&w, &k, State::Filled);
    until(&w, "thirty", |w| w.orders.held.get("SPY").is_some_and(|h| h.n == 30.0) && w.orders.moved.is_empty());
    // Cancelled after a part of it, the record names both.
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Working);
    g.steer("part SPY 4");
    g.steer("drop SPY");
    is(&w, &k, State::Cancelled);
    until(&w, "its fill", |w| w.orders.list[1].filled == 4.0);
    let said = feed::take(&w).orders.list[1].remarks();
    assert!(said.starts_with("4 of 10 filled at $") && said.ends_with(". Cancelled in TWS or by IBKR"), "{said}");
}

#[test]
#[ignore]
fn unanswered_lists_do_not_hold_up_a_stop() {
    let g = Gateway::start(4934, &[]);
    let w = desk(g.1, Route::Send);
    g.steer("fills off");
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Working);
    // After the next connection TWS answers no question at all.
    g.steer("block on");
    broker::connect(w.clone(), g.1, || ());
    until(&w, "a connection", |w| matches!(w.orders.paper, Paper::Live { .. }));
    let n = fire(&w, Act::Buy, 0.1);
    assert!(note(&w, &n).1.starts_with("IBKR hasn't listed the account's positions yet"));
    feed::take(&w).eng.fired.push(Fired { act: Act::Close, lots: 1.0, why: "test".into() });
    until(&w, "the close", |w| w.orders.closing() == ["SPY"]);
    let t = Instant::now();
    feed::take(&w).orders.stop("test");
    assert!(feed::take(&w).orders.closing().is_empty());
    is(&w, &k, State::Cancelled);
    println!("cancelled in {:?}", t.elapsed());
    assert!(t.elapsed() < Duration::from_secs(2) && !feed::take(&w).orders.positions_in);
    // After four questions without an answer it says so and lets go. Connected again, all is well.
    within(&w, 50, "the end", |w| matches!(&w.orders.paper, Paper::Failed(e) if e.starts_with("IBKR has stopped answering")));
    g.steer("block off");
    broker::connect(w.clone(), g.1, || ());
    account(&w);
}

#[test]
#[ignore]
fn prices_that_stop_are_not_traded_on() {
    let g = Gateway::start(4935, &[]);
    let w = desk(g.1, Route::Send);
    g.steer("frozen on");
    std::thread::sleep(Duration::from_millis(300));
    feed::take(&w).heard -= Duration::from_secs(31);
    let k = fire(&w, Act::Buy, 0.1);
    assert_eq!(note(&w, &k), (State::Refused, "The last price is 31 s old".into()));
    g.steer("frozen off");
    until(&w, "a new price", |w| w.silence().is_none());
    let k = fire(&w, Act::Buy, 0.1);
    is(&w, &k, State::Filled);
    // An option is picked by the price its signal came with, even if the desk follows another stock by then.
    {
        let mut w = feed::take(&w);
        w.orders.with.options = true;
        w.orders.act(&Signal { symbol: "XLE".into(), shares: 100.0, why: "test".into(), price: Price::StandIn, bid: 86.9, ask: 87.1, edge: None });
    }
    until(&w, "the option", |w| w.orders.list.last().is_some_and(|q| q.symbol == "XLE" && q.state == State::Filled));
    let o = feed::take(&w).orders.list.last().unwrap().opt.clone().unwrap();
    assert!((o.strike - 87.0).abs() <= 3.0, "{o:?}");
    // Connected again at once, twice: the number of the old connection is still taken, and SPY was just asked for.
    for _ in 0..2 {
        feed::connect(w.clone(), g.1, "SPY".into(), || ());
        std::thread::sleep(Duration::from_millis(30));
    }
    until(&w, "prices again", |w| w.link == Link::Live);
}

/// Forty seconds of random signals while the gateway, its user and the line misbehave at random. At no time may more be
/// sold than is held, and in the end the app and the gateway agree on every share and contract. `SEED` picks another course.
#[test]
#[ignore]
fn random_trouble_ends_in_agreement() {
    let seed: u16 = std::env::var("SEED").ok().and_then(|s| s.parse().ok()).unwrap_or(1);
    let g = Gateway::start(14_000 + seed % 1_000, &[]);
    let port = g.1;
    let w = desk(port, Route::Send);
    // An account that can't sell short, so every sale is of something held.
    (feed::take(&w).orders.limits.profile, feed::take(&w).orders.limits.per_day) = (2, 200);
    feed::spawn(w.clone(), || ());
    let mut r = northbook::mt::Mt::new(seed as u32);
    let (mut did, mut ends): (Vec<String>, Vec<(Instant, &str)>) = (vec![], vec![]);
    type Lot = (String, String, f64, bool, f64);
    let theirs = || -> Vec<Lot> {
        let mut l: Vec<Lot> = serde_json::from_str(&ask(port, "holdings")).unwrap();
        l.sort_by(|a, b| a.partial_cmp(b).unwrap());
        l
    };
    let line = |w: &Arc<Mutex<World>>| {
        if matches!(feed::take(w).orders.paper, Paper::Failed(_)) {
            broker::connect(w.clone(), port, || ());
        }
        if matches!(feed::take(w).link, Link::Failed(_)) {
            feed::connect(w.clone(), port, "SPY".into(), || ());
        }
    };
    let t = Instant::now();
    let mut restarts = seed % 3 == 0;
    while t.elapsed() < Duration::from_secs(40) {
        let n = r.below(3) + 1;
        // Once in every third course TWS restarts, and has its own orders back a little later.
        if restarts && t.elapsed().as_secs() > 8 {
            restarts = false;
            did.push(format!("{:.1} restart", t.elapsed().as_secs_f64()));
            steer(port, &format!("restart {n}"));
        }
        let mut end = |s: &'static str| ends.push((Instant::now() + Duration::from_millis(700 * n as u64), s));
        let tws = |s: String| {
            steer(port, &s);
            s
        };
        let act = |act, lots| {
            feed::take(&w).eng.fired.push(Fired { act, lots, why: "chaos".into() });
            format!("{act:?} {lots}")
        };
        did.push(format!("{:.1} ", t.elapsed().as_secs_f64()) + &match r.below(37) {
            0..=7 => act(Act::Buy, 0.1 * n as f64),
            8..=12 => act(Act::Close, 1.0),
            13 | 14 => act(Act::Sell, 0.1),
            15..=17 => {
                feed::take(&w).orders.list.iter_mut().filter(|q| q.state == State::Working).for_each(|q| q.sent -= 61);
                "a minute passes".into()
            }
            18 | 19 => {
                let o = &mut feed::take(&w).orders;
                let k = o.list.iter().find(|q| q.state.open()).map(|q| q.key.clone());
                k.iter().for_each(|k| o.cancel(k, "Cancelling: you asked"));
                format!("cancel {k:?}")
            }
            20 => {
                feed::take(&w).orders.stop("chaos");
                "stop".into()
            }
            21 | 22 => {
                let o = &mut feed::take(&w).orders.with.options;
                *o = !*o;
                format!("options {o}")
            }
            23 => {
                feed::take(&w).orders.choose(Route::Hold);
                "leave it in TWS".into()
            }
            24 => tws("transmit".into()),
            25 => {
                end("fills on");
                tws("fills off".into())
            }
            26 | 27 => tws(format!("late {}", 900 * (n - 1))),
            28 => tws(format!("cut {n}")),
            29 => tws(format!("part SPY {n}")),
            30 => tws(if n == 1 { "edit SPY 35".into() } else { "drop SPY".into() }),
            31 => {
                // After one in three, IBKR serves no prices until it is asked again.
                let after = if n == 1 { "outage lost" } else { "outage off" };
                end(after);
                tws("outage on".into()) + ", then " + after
            }
            32 => {
                std::thread::spawn(move || ask(port, &format!("hang {n}")));
                format!("hang {n}")
            }
            33 => tws("discard".into()),
            34 | 35 => tws(format!("slow {}", 600 * (n - 1))),
            _ => tws("hangup 62".into()),
        });
        std::thread::sleep(Duration::from_millis(40 + 30 * r.below(12) as u64));
        ends.retain(|(at, s)| {
            let wait = Instant::now() < *at;
            if !wait {
                steer(port, s);
            }
            wait
        });
        assert!(theirs().iter().all(|l| l.4 >= 0.0), "sold more than was held: {:?} {did:#?} {:#?}", theirs(), feed::take(&w).orders.list);
        line(&w);
        let mut w = feed::take(&w);
        if w.orders.route != Route::Send && r.below(3) == 0 {
            w.orders.choose(Route::Send);
        }
    }
    // Everything calms down, and the user stops it all.
    for s in ["outage off", "late 0", "cut 0", "slow 0", "fills off"] {
        g.steer(s);
    }
    feed::take(&w).orders.stop("the end");
    let t = Instant::now();
    loop {
        line(&w);
        let (open, sure, mut mine) = {
            let o = &feed::take(&w).orders;
            let lot = |h: &Held| h.opt.as_ref().map_or((h.symbol.clone(), String::new(), 0.0, false, h.n), |p| (h.symbol.clone(), p.expiry.clone(), p.strike, p.call, h.n));
            (o.open(), o.positions_in && o.moved.is_empty() && !o.short(), o.held.values().map(lot).collect::<Vec<Lot>>())
        };
        mine.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let (idle, theirs) = (ask(port, "idle"), theirs());
        if open == 0 && sure && idle == "ok\n" && mine == theirs {
            break;
        }
        let o = &feed::take(&w).orders;
        assert!(t.elapsed().as_secs() < 30, "open {open}, sure {sure}, idle {idle}, holds {mine:?} or {theirs:?} {did:#?} {:?} {:?} {:#?}", o.paper, o.alarm(), o.list.iter().rev().take(6).collect::<Vec<_>>());
        std::thread::sleep(Duration::from_millis(200));
    }
    let any = {
        let o = &feed::take(&w).orders;
        println!("{} signals, {} orders sent, {} filled, {} sales to close", o.list.len(), o.sent_today(), o.list.iter().filter(|q| q.filled > 0.0).count(), o.list.iter().filter(|q| q.closing).count());
        let mut net = BTreeMap::new();
        for q in &o.list {
            *net.entry(q.what()).or_insert(0.0) += if q.buy { q.filled } else { -q.filled };
        }
        net.retain(|_, n| *n != 0.0);
        assert_eq!(net, o.held.iter().map(|(k, h)| (k.clone(), h.n)).collect(), "every fill is on record: {did:#?}");
        !o.held.is_empty()
    };
    // After all that an alert still gets out of everything, even when the day's loss has just ended all other trading.
    g.steer("fills on");
    until(&w, "prices", |w| w.link == Link::Live && w.silence().is_none());
    feed::take(&w).orders.choose(Route::Send);
    feed::take(&w).orders.alarms.clear();
    fire(&w, Act::Close, 1.0);
    until(&w, "flat", |w| w.orders.held.is_empty() && w.orders.closing().is_empty());
    let o = &feed::take(&w).orders;
    let last = o.list.last().unwrap();
    assert_eq!((theirs(), last.state == State::Filled, o.alarm().as_deref().filter(|a| a.contains("SPY"))), (vec![], any, None), "{last:#?}");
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
    let stop = rule(Act::Close, 1.0)[0];
    until(&w, "the market's hours", |w| w.shut && w.eng.waits(&stop) == Some("the market to open"));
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
