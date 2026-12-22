//! Renders every page to target/shots for a person to look at. Run with --ignored. ONLY=desk,costs draws only some, and
//! AT=1180x760 draws them at another size.

mod common;
use common::*;
use northbook::engine::{Act, Metric, Rule, Ticker};
use northbook::feed::{Link, Source, World};
use northbook::orders::{Held, Opt, Paper, Price, Retry, Route, Signal, State, Until};
use northbook::sim::Book;
use northbook::ui::Tab;

/// A paper account with a few orders in each state.
fn account(h: &mut H) {
    let mut w = h.state().world.lock().unwrap();
    let o = &mut w.orders;
    (o.route, o.paper, o.positions_in, o.pnl) = (Route::Ask, Paper::Live { account: "DU0000000".into(), stand_in: false }, true, Some(-18.4));
    let opt = Opt { expiry: "20270122".into(), strike: 715.0, call: true };
    o.held.insert("SPY".into(), Held { symbol: "SPY".into(), opt: None, n: 7.0, cost: 715.31, id: 0 });
    o.held.insert("SPY Jan 22 715 call".into(), Held { symbol: "SPY".into(), opt: Some(opt.clone()), n: 1.0, cost: 14.2, id: 0 });
    let s = |n: f64, why: &str| Signal { symbol: "SPY".into(), shares: n, why: why.into(), price: Price::Ibkr, bid: 715.9, ask: 715.91, edge: None };
    for (n, st, note) in [(5.0, State::Told, ""), (300.0, State::Refused, "$214,884 is over the $25,000 cap for one order"), (7.0, State::Filled, ""), (-7.0, State::Expired, "Two minutes passed, so the price is out of date"),
                          (7.0, State::Skipped, "The forecast is 0.3¢ a share. Getting in and out costs 11.4¢"), (3.0, State::Working, ""), (6.0, State::Waiting, "")] {
        let k = o.add(&s(n, "Price forecast went above 0.30¢, now 0.31¢"), 716.27, st, None);
        let q = o.find(&k).unwrap();
        q.note = note.into();
        if st == State::Filled {
            (q.filled, q.paid, q.fees) = (7.0, 7.0 * 715.31, 0.38);
        }
    }
    let k = o.add(&s(100.0, "Price went above $715.00, now $715.02"), 14.2, State::Filled, None);
    let q = o.find(&k).unwrap();
    (q.qty, q.opt, q.filled, q.paid, q.fees) = (1.0, Some(opt), 1.0, 14.2, 1.1);
}

/// SPY from IBKR for so many seconds, moving as the simulator does.
fn live(h: &mut H, secs: usize) {
    let mut sim = World::new(11, Default::default(), vec![]);
    let mut w = h.state().world.lock().unwrap();
    w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 71_590.0);
    w.clock0 = 34_200.0;
    let spy = Ticker::new("SPY");
    let r = |metric, above, level, act, lots| Rule { on: true, metric, above, level, act, lots, home: spy };
    w.eng.set_rules(vec![r(Metric::Price, false, 706.0, Act::Close, 1.0), r(Metric::Forecast, true, 0.6, Act::Follow, 0.07), Rule { home: Ticker::new("QQQ"), ..r(Metric::Price, true, 640.0, Act::Buy, 0.05) }, r(Metric::Stress, true, 60.0, Act::Tell, 1.0)]);
    w.orders.route = Route::Ask;
    (w.orders.paper, w.orders.positions_in, w.orders.pnl, w.orders.money) = (Paper::Live { account: "DU0000000".into(), stand_in: false }, true, Some(-18.4), Some("CAD".into()));
    let mut n = 0;
    while w.eng.now < secs {
        sim.run_for(1.0);
        let (b, t) = (sim.eng.book.unwrap(), n as f64);
        w.quote(t, Book { pb: b.pb + 61_590.0, pa: b.pa + 61_590.0, ..b });
        if n % 2 == 0 {
            let px = if n % 4 == 0 { b.pa } else { b.pb };
            w.trade(t + 0.1, px + 61_590.0, 1.0);
        }
        n += 1;
    }
    w.pass(n as f64);
}

#[test]
#[ignore]
fn shots() {
    let jobs: Vec<(&str, fn(&mut H))> = vec![
        ("desk", |h| {
            h.state().world.lock().unwrap().order(20.0);
            run(h, 200.0);
            h.state().world.lock().unwrap().order(-5.0);
            run(h, 200.0);
        }),
        ("ideas", |h| {
            tab(h, Tab::Ideas);
            h.state_mut().ideas.judge.winners_only = true;
            h.state_mut().ideas.judge.pbo = 0.4;
            h.state_mut().ideas.judge.luck = 0.6;
            h.run_steps(3);
            h.hover_at(eframe::egui::pos2(863.0, 295.0));
        }),
        // The same page as someone sees it who has no daily returns.
        ("ideas-bare", |h| {
            tab(h, Tab::Ideas);
            h.state_mut().ideas.judge.luck = 0.6;
        }),
        ("connect", |h| h.state_mut().desk.connect = true),
        ("hover", |h| h.hover_at(eframe::egui::pos2(620.0, 330.0))),
        ("m1h", |h| {
            h.state_mut().desk.pick = Some(1);
            h.run_steps(2);
            h.hover_at(eframe::egui::pos2(500.0, 400.0));
        }),
        ("execution", |h| {
            tab(h, Tab::Execution);
            settle(h);
        }),
        ("costs", |h| tab(h, Tab::Costs)),
        ("alerts", |h| {
            tab(h, Tab::Alerts);
            h.state().world.lock().unwrap().shock();
            run(h, 600.0);
        }),
        ("orders", |h| {
            tab(h, Tab::Orders);
            account(h);
        }),
        ("orders-options", |h| {
            tab(h, Tab::Orders);
            account(h);
            let mut w = h.state().world.lock().unwrap();
            (w.orders.route, w.orders.with.options) = (Route::Hold, true);
            w.orders.list.retain(|o| o.state != State::Waiting);
        }),
        ("orders-practice", |h| {
            tab(h, Tab::Orders);
            let mut w = h.state().world.lock().unwrap();
            (w.orders.route, w.orders.with.options) = (Route::Practice, true);
        }),
        ("orders-daily", |h| {
            tab(h, Tab::Orders);
            account(h);
            let close = r#"{"asof":"2026-12-18","trade_on":"2026-12-21","close":{"SPY":716.2,"XLB":44.1,"XLE":45.0,"XLF":54.9,"XLK":146.0,"XLU":43.2,"XLV":155.1},"ideas":[{"id":"R5","family":"Sector reversal","claim":"Sectors that lagged over 5 days bounce back","verdict":"Failed in the lab: a dollar traded on it lost money after costs. Fine for paper, not for savings.","weights":{"XLB":0.25,"XLE":0.25,"XLK":-0.3,"XLU":-0.2}}]}"#;
            let s = h.state_mut();
            (s.orders.daily, s.orders.ideas) = (true, serde_json::from_str(close).ok());
        }),
        ("asked", |h| {
            tab(h, Tab::Desk);
            account(h);
        }),
        ("real", |h| tab(h, Tab::Real)),
        ("real-lower", |h| {
            tab(h, Tab::Real);
            h.hover_at(eframe::egui::pos2(600.0, 600.0));
            for _ in 0..8 {
                h.event(eframe::egui::Event::MouseWheel { unit: eframe::egui::MouseWheelUnit::Point, delta: eframe::egui::vec2(0.0, -185.0), modifiers: Default::default(), phase: eframe::egui::TouchPhase::Move, source: eframe::egui::MouseWheelSource::Wheel });
                h.run_steps(4);
            }
        }),
        ("alerts-trade", |h| {
            tab(h, Tab::Alerts);
            let mut w = h.state().world.lock().unwrap();
            let mut r = w.eng.rules.clone();
            (r[0].act, r[0].lots, r[2].act, r[2].on) = (Act::Follow, 3.0, Act::Close, true);
            w.eng.set_rules(r);
        }),
        ("alerts-early", |h| {
            tab(h, Tab::Alerts);
            let mut w = h.state().world.lock().unwrap();
            w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 71_590.0);
            let r = |metric, above, level, act| Rule { on: true, metric, above, level, act, lots: 1.0, ..Rule::default() };
            w.eng.set_rules(vec![r(Metric::Price, false, 712.0, Act::Close), r(Metric::Stress, true, 60.0, Act::Tell), r(Metric::YourPnl, false, -200.0, Act::Close)]);
            w.orders.route = Route::Send;
            w.quote(0.0, Book { pb: 71_589.0, qb: 3.0, pa: 71_591.0, qa: 3.0 });
            w.pass(100.0);
            w.heard -= std::time::Duration::from_secs(45);
        }),
        ("desk-over", |h| run(h, 30_000.0)),
        ("desk-early", |h| live(h, 700)),
        ("desk-live", |h| live(h, 4_000)),
        ("orders-live", |h| {
            live(h, 4_000);
            tab(h, Tab::Orders);
        }),
        ("alerts-live", |h| {
            live(h, 4_000);
            tab(h, Tab::Alerts);
        }),
        ("desk-lost", |h| {
            live(h, 4_000);
            let mut w = h.state().world.lock().unwrap();
            (w.link, w.again) = (Link::Failed("The connection to IBKR was lost. Check that TWS or IB Gateway is still running".into()), Some(Retry::after((4002, "SPY".into()), 0)));
            w.orders.lost();
            (w.orders.paper, w.orders.again) = (Paper::Failed("The connection to IBKR was lost. Check that TWS or IB Gateway is still running".into()), Some(Retry::after(4002, 0)));
            for i in 0..5 {
                w.orders.warn(["SPY prices stopped, so your alerts can't see the market. Northbook keeps trying to get them back", "The connection to IBKR was lost. Check that TWS or IB Gateway is still running. Your alerts can't trade until the paper account is back. Northbook keeps trying to get it back",
                    "This computer's clock is 3 minutes behind IBKR's. Set it right, because market hours and the age of orders go by it", "No SPY prices came from 10:31 to 10:34, so your alerts saw nothing of that time", "SPY was not closed. The paper account isn't connected"][i], Until::Read);
            }
        }),
        ("orders-trouble", |h| {
            tab(h, Tab::Orders);
            account(h);
            let mut w = h.state().world.lock().unwrap();
            let o = &mut w.orders;
            // A closing sale half filled, then TWS loses IBKR and everything is stopped.
            (o.route, o.send) = (Route::Send, Some(std::sync::mpsc::Sender::clone(&Box::leak(Box::new(std::sync::mpsc::channel())).0)));
            o.close("SPY", "Price went below $712.00, now $711.98", Price::Ibkr, 711.97, 711.98);
            let k = o.list.iter().rev().find(|q| q.closing && q.opt.is_none()).map(|q| q.key.clone());
            if let Some(k) = k {
                o.fill(&k, "e1", 3.0, 711.97);
            }
            o.link(true, false);
            o.stop("You stopped everything");
        }),
        ("m0", |h| h.state_mut().desk.pick = Some(0)),
        ("m1", |h| h.state_mut().desk.pick = Some(1)),
        ("m2", |h| h.state_mut().desk.pick = Some(2)),
        ("m3", |h| h.state_mut().desk.pick = Some(3)),
        ("m4", |h| h.state_mut().desk.pick = Some(4)),
        ("m5", |h| h.state_mut().desk.pick = Some(5)),
        ("m6", |h| h.state_mut().desk.pick = Some(6)),
        ("m7", |h| h.state_mut().desk.pick = Some(7)),
        ("m8", |h| h.state_mut().desk.pick = Some(8)),
        ("m9", |h| h.state_mut().desk.pick = Some(9)),
    ];
    let only = std::env::var("ONLY").unwrap_or_default();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/shots");
    std::fs::create_dir_all(&dir).unwrap();
    let at = std::env::var("AT").ok().and_then(|s| s.split_once('x').and_then(|(w, h)| Some([w.parse().ok()?, h.parse().ok()?])));
    let (size, tail) = at.map_or(([1440.0, 900.0], String::new()), |s: [f32; 2]| (s, format!("-{}", s[0])));
    std::thread::scope(|s| {
        for (name, size) in [("small", [1180.0, 760.0]), ("large", [1920.0, 1040.0])].into_iter().filter(|_| only.is_empty()) {
            let dir = &dir;
            s.spawn(move || {
                let (mut h, _dir) = open_daily(size, 7).map_or_else(|| (open(size, 7), None), |(h, d)| (h, Some(d)));
                run(&mut h, 900.0);
                h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
            });
        }
        for (name, f) in jobs.iter().filter(|j| only.is_empty() || only.split(',').any(|o| o == j.0)) {
            let (dir, tail) = (&dir, &tail);
            s.spawn(move || {
                let daily = if name.ends_with("bare") { None } else { open_daily(size, 2082) };
                let (mut h, _dir) = daily.map_or_else(|| (open(size, 2082), None), |(h, d)| (h, Some(d)));
                run(&mut h, 1500.0);
                f(&mut h);
                h.run_steps(3);
                h.render().unwrap().save(dir.join(format!("{name}{tail}.png"))).unwrap();
            });
        }
    });
}
