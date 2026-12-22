//! Every control, used the way a person would and checked for its effect.

mod common;
use common::*;
use eframe::egui::accesskit::Role;
use eframe::egui::{Event, Key, Modifiers, ViewportCommand, ViewportEvent, ViewportId, vec2};
use egui_kittest::kittest::Queryable;
use northbook::engine::{Act, Maker, Metric, Rule};
use northbook::feed::{Link, Source};
use northbook::orders::{Paper, Price, Route, Signal, State};
use northbook::rules::Fx;
use northbook::sim::Book;
use northbook::ui::{Settings, Tab};

const SIZE: [f32; 2] = [1440.0, 900.0];

fn click(h: &mut H, label: &str) {
    h.get_by_label(label).click();
    h.run_steps(3);
}
fn nudge(h: &mut H, label: &str, key: Key, n: usize) {
    h.get_by_label(label).focus();
    h.run(); // egui locks the arrow keys to a slider one frame after it gets focus
    for _ in 0..n {
        h.key_press(key);
        h.run_steps(1);
    }
    h.run_steps(2);
}
macro_rules! w {
    ($h:expr) => {
        $h.state().world.lock().unwrap()
    };
}

#[test]
fn tabs_by_click_and_key() {
    let mut h = open(SIZE, 1);
    for (t, name) in [(Tab::Ideas, "Ideas"), (Tab::Execution, "Execution"), (Tab::Costs, "Costs"), (Tab::Alerts, "Alerts"), (Tab::Orders, "Orders"), (Tab::Real, "Real data"), (Tab::Desk, "Desk")] {
        click(&mut h, name);
        assert_eq!(h.state().tab, t);
    }
    h.key_press_modifiers(Modifiers::CTRL, Key::Num4);
    h.run_steps(2);
    assert_eq!(h.state().tab, Tab::Costs);
}

#[test]
fn real_data_shows_every_claim() {
    let mut h = open(SIZE, 1);
    tab(&mut h, Tab::Real);
    let r = h.state().lab.real.clone();
    let rows: Vec<_> = r.sections.iter().flat_map(|s| &s.rows).collect();
    assert!(rows.len() >= 13);
    h.get_by_label(&format!("{} of {} claims held up on real data.", rows.iter().filter(|q| q.passed).count(), rows.len()));
    for q in rows {
        h.get_by_label(&format!("{}. {}. {}", q.claim, q.result, if q.passed { "Passed" } else { "Failed" }));
        // A range that passes lies on one side of zero.
        assert!(!q.passed || q.range.is_none_or(|[lo, _, hi]| lo > 0.0 || hi < 0.0), "{}", q.claim);
    }
    // The older evidence is shown with the idea it belongs to.
    tab(&mut h, Tab::Ideas);
    let k = h.state().lab.ideas.iter().position(|i| i.id == "T63S").unwrap();
    h.state_mut().ideas.sel = k;
    h.run_steps(2);
    h.get_by_label("Sharpe, 1929 to 2005");
}

#[test]
fn playback() {
    let mut h = open(SIZE, 1);
    assert!(w!(h).play);
    click(&mut h, "Pause");
    assert!(!w!(h).play);
    h.key_press(Key::Space);
    h.run_steps(2);
    assert!(w!(h).play);
    click(&mut h, "300×");
    assert_eq!(w!(h).speed, 300.0);
    let seed = w!(h).seed;
    click(&mut h, "New day");
    assert_ne!(w!(h).seed, seed);
    assert!(!w!(h).eng.ready());
    h.get_by_label("Running the first half hour");
    w!(h).warm_up();
    assert_eq!(w!(h).speed, 300.0);
}

#[test]
fn speed_is_honoured() {
    let h = open(SIZE, 1);
    let mut w = h.state().world.lock().unwrap();
    for speed in [1.0, 10.0, 60.0, 300.0] {
        w.speed = speed;
        let t = w.eng.now;
        for _ in 0..200 {
            w.tick(0.02, std::time::Duration::from_secs(1));
        }
        let ran = (w.eng.now - t) as f64;
        assert!((ran - 4.0 * speed).abs() <= 2.0 + 0.01 * speed, "{speed}: {ran}");
    }
}

#[test]
fn a_shock_drains_the_book_and_drops_the_price() {
    let mut h = open(SIZE, 3);
    run(&mut h, 60.0);
    let before = w!(h).eng.mid();
    click(&mut h, "Shock the market");
    run(&mut h, 120.0);
    assert!(w!(h).shocked());
    assert!(w!(h).eng.mid() < before - 10.0);
    run(&mut h, 200.0);
    assert!(!w!(h).shocked());
}

#[test]
fn practice_orders_move_the_account_and_the_market() {
    let mut h = open(SIZE, 3);
    click(&mut h, "10,000");
    let ask = w!(h).eng.book.unwrap().pa;
    let label = format!("Buy {:.2}", ask / 100.0);
    click(&mut h, &label);
    run(&mut h, 2.0);
    {
        let w = w!(h);
        assert_eq!(w.eng.you.q, 100.0);
        let o = w.last_order.unwrap();
        assert!(o.px > ask, "a 10,000-share order should walk the book: {} vs {ask}", o.px);
        assert!(o.cost > 0.0);
        let net = w.eng.you.net(w.eng.mid());
        assert!((net - (100.0 * (w.eng.mid() - o.px) - w.eng.you.fees)).abs() < 1e-6);
    }
    click(&mut h, "Close your position");
    run(&mut h, 2.0);
    assert_eq!(w!(h).eng.you.q, 0.0);
    click(&mut h, "500");
    h.key_press(Key::S);
    h.run_steps(2);
    run(&mut h, 2.0);
    assert_eq!(w!(h).eng.you.q, -5.0);
}

#[test]
fn orders_fill_while_paused() {
    let mut h = open(SIZE, 3);
    w!(h).play = false;
    h.run_steps(2);
    h.key_press(Key::B);
    h.run_steps(2);
    let t = w!(h).eng.now;
    w!(h).tick(0.02, std::time::Duration::from_millis(9));
    assert_eq!(w!(h).eng.you.q, 5.0);
    let (now, play) = { let w = w!(h); (w.eng.now, w.play) };
    assert!(now - t <= 1 && !play);
}

#[test]
fn maker_controls_change_what_it_does() {
    let mut h = open(SIZE, 5);
    run(&mut h, 300.0);
    {
        let w = w!(h);
        assert_eq!(w.eng.mine.net(w.eng.mid()), w.eng.base.net(w.eng.mid()), "same settings, same result");
        assert!(!w.eng.mine.fills.is_empty());
    }
    nudge(&mut h, "Order size", Key::ArrowRight, 3);
    assert_eq!(w!(h).eng.maker.lots, 6.0);
    nudge(&mut h, "Loss budget", Key::ArrowRight, 2);
    assert_eq!(w!(h).eng.maker.budget, 500.0);
    nudge(&mut h, "Caution about its position", Key::ArrowRight, 3);
    assert!(w!(h).eng.maker.gamma > 0.01);
    click(&mut h, "Lean on the price forecast");
    click(&mut h, "Stand down in stress");
    let m = w!(h).eng.maker;
    assert!(!m.forecast && !m.gate);
    run(&mut h, 300.0);
    {
        let w = w!(h);
        assert_ne!(w.eng.mine.net(w.eng.mid()), w.eng.base.net(w.eng.mid()));
    }
    click(&mut h, "Reset");
    assert_eq!(w!(h).eng.maker, Maker::default());
    click(&mut h, "Start over");
    let w = w!(h);
    assert_eq!((w.eng.mine.fills.len(), w.eng.edge.n), (0, 0));
}

#[test]
fn stop_quoting_stops_new_fills() {
    let mut h = open(SIZE, 5);
    run(&mut h, 300.0);
    click(&mut h, "Stop quoting");
    assert!(!w!(h).eng.maker.on);
    run(&mut h, 3.0);
    let n = w!(h).eng.mine.fills.len();
    run(&mut h, 300.0);
    assert_eq!(w!(h).eng.mine.fills.len(), n);
    assert!(w!(h).eng.base.fills.len() > n, "the default maker keeps going");
    let q = w!(h).eng.mine.q;
    if q != 0.0 {
        click(&mut h, "Close position");
        assert_eq!(w!(h).eng.mine.q, 0.0);
    }
    click(&mut h, "Start quoting");
    assert!(w!(h).eng.maker.on);
}

#[test]
fn every_model_opens_and_closes() {
    let mut h = open(SIZE, 5);
    run(&mut h, 400.0);
    for (i, m) in northbook::ui::tiles::MODELS.iter().enumerate() {
        h.get_by(|n| n.label().is_some_and(|l| l.starts_with(&format!("{}: ", m.name)))).click();
        h.run_steps(3);
        assert_eq!(h.state().desk.pick, Some(i));
        // Hover across the large chart so every readout is drawn.
        for x in [100.0, 400.0, 700.0, 1000.0] {
            for y in [260.0, 400.0, 560.0] {
                h.hover_at(eframe::egui::pos2(x, y));
                h.run_steps(1);
            }
        }
        if i % 2 == 0 {
            click(&mut h, "Back to the market");
        } else {
            h.key_press(Key::Escape);
            h.run_steps(2);
        }
        assert_eq!(h.state().desk.pick, None);
    }
    for t in ["5 min", "30 min", "1 h"] {
        click(&mut h, t);
    }
    assert_eq!(h.state().desk.window, 3600);
    for l in ["Price", "Your maker's quotes", "Maker, default settings"] {
        click(&mut h, l);
    }
}

#[test]
fn ideas_without_each_days_returns() {
    let mut h = open(SIZE, 1);
    tab(&mut h, Tab::Ideas);
    h.get_by_label("One of 31 ideas passed research. None survived the held-back years.");
    h.get_by(|n| [n.label(), n.value()].into_iter().flatten().any(|l| l.starts_with("Costs, hedge and years are locked.")));
    let j = h.state().ideas.judge;
    for l in ["Trading costs", "Yearly cost of that hedge", "Research starts"] {
        nudge(&mut h, l, Key::ArrowRight, 3);
    }
    click(&mut h, "Fixed");
    click(&mut h, "Measure it among winners only");
    assert!(h.state().ideas.judge == j);
    // The pass marks still count.
    nudge(&mut h, "Must beat luck by", Key::ArrowLeft, 45);
    h.get_by(|n| [n.label(), n.value()].into_iter().flatten().any(|l| l.ends_with("of 31 ideas pass your rules.")));
    click(&mut h, "Reset");
    assert!(h.state().ideas.judge == j);
}

#[test]
fn ideas_react_to_the_rules() {
    let Some((mut h, _dir)) = open_daily(SIZE, 1) else { return };
    tab(&mut h, Tab::Ideas);
    h.get_by_label("One of 31 ideas passed research. None survived the held-back years.");
    assert_eq!(h.state().ideas.tried, 0);
    nudge(&mut h, "Must beat luck by", Key::ArrowLeft, 45);
    let l = h.state().ideas.judge.luck;
    assert!((l - 0.5).abs() < 0.011, "{l}");
    assert!(h.state().ideas.tried > 0);
    h.get_by(|n| [n.label(), n.value()].into_iter().flatten().any(|l| l.ends_with("of 31 ideas pass your rules.")));
    nudge(&mut h, "Trading costs", Key::ArrowRight, 40);
    assert!((h.state().ideas.judge.costs - 3.0).abs() < 1e-9);
    click(&mut h, "Reset");
    nudge(&mut h, "Must beat luck by", Key::ArrowLeft, 7);
    nudge(&mut h, "Must beat luck by", Key::ArrowRight, 7);
    nudge(&mut h, "Trading costs", Key::ArrowRight, 7);
    nudge(&mut h, "Trading costs", Key::ArrowLeft, 7);
    h.get_by_label("One of 31 ideas passed research. None survived the held-back years.");
    let l = h.state().lab.clone();
    assert!(h.state().ideas.judge == l.official());
    click(&mut h, "Measure it among winners only");
    h.get_by_label("No idea passes your rules.");
    click(&mut h, "None");
    click(&mut h, "Fixed");
    nudge(&mut h, "Yearly cost of that hedge", Key::ArrowRight, 5);
    nudge(&mut h, "Research starts", Key::ArrowRight, 5);
    nudge(&mut h, "Research ends", Key::ArrowLeft, 5);
    assert!(h.state().ideas.judge.from == l.start + 105 && h.state().ideas.judge.to < l.split);
    nudge(&mut h, "Research ends", Key::ArrowRight, 9);
    assert_eq!(h.state().ideas.judge.to, l.split, "research can never reach into the held-back years");
    click(&mut h, "Sort by Idea");
    h.get_by(|n| n.label().is_some_and(|l| l.starts_with("1-day sector") || l.starts_with("Sectors that lagged over 1 day "))).click();
    h.run_steps(2);
    assert_eq!(l.ideas[h.state().ideas.sel].id, "R1");
}

#[test]
fn execution_reacts_and_remembers() {
    let mut h = open(SIZE, 1);
    tab(&mut h, Tab::Execution);
    settle(&mut h);
    assert_eq!(h.state().exec.past.len(), 1);
    let first = h.state().exec.plan;
    click(&mut h, "Liquidity shock at minute 5 of the sale");
    settle(&mut h);
    nudge(&mut h, "Urgency of your plan", Key::ArrowRight, 20);
    settle(&mut h);
    let e = &h.state().exec;
    let last = e.past.last().unwrap();
    assert!(last.0 == e.plan && last.0.shock && last.0.urgency > 3.9);
    assert!(last.1[2].mean < last.1[1].mean, "selling sooner beats even slices when a shock is coming");
    click(&mut h, &format!("Go back to {} shares, {} min, urgency 2.0", "60,000", 20));
    assert!(h.state().exec.plan == first);
    settle(&mut h);
}

#[test]
fn costs_and_order_checks() {
    let mut h = open(SIZE, 1);
    tab(&mut h, Tab::Costs);
    h.get_by_label("Buying and selling $10,000 worth costs $5.57, or 0.056%.");
    click(&mut h, "Already hold US dollars");
    assert_eq!(h.state().costs.fx, Fx::Held);
    h.get_by_label("Buying and selling $10,000 worth costs $1.57, or 0.016%.");
    click(&mut h, "Include selling it again");
    click(&mut h, "Fixed");
    h.get_by_label("Buying $10,000 worth costs $1.00, or 0.010%.");
    h.get_by_label("This order would pass every check.");
    h.state_mut().costs.order.venue = 5;
    h.run_steps(2);
    h.get_by_label("One check would stop this order.");
    h.get_by(|n| n.value().is_some_and(|l| l.contains("does not accept API orders")) || n.label().is_some_and(|l| l.contains("does not accept API orders")));
    h.state_mut().costs.order.venue = 2;
    click(&mut h, "Sell");
    click(&mut h, "Live");
    h.state_mut().costs.order.profile = 2;
    h.run_steps(2);
    h.get_by_label("Several checks would stop this order.");
}

#[test]
fn alerts_fire_once_and_act() {
    let mut h = open(SIZE, 3);
    tab(&mut h, Tab::Alerts);
    w!(h).eng.set_rules(vec![]);
    h.run_steps(2);
    h.get_by_label("No alerts are on.");
    click(&mut h, "Add an alert");
    assert_eq!(w!(h).eng.rules.len(), 1);
    let px = w!(h).eng.mid() / 100.0;
    w!(h).eng.set_rules(vec![
        Rule { on: true, metric: Metric::Price, above: false, level: px - 0.15, act: Act::Pause, lots: 1.0 },
        Rule { on: true, metric: Metric::Price, above: false, level: px - 0.10, act: Act::StopQuoting, lots: 1.0 },
        Rule { on: false, metric: Metric::Price, above: true, level: 0.0, act: Act::StopQuoting, lots: 1.0 },
    ]);
    w!(h).shock();
    run(&mut h, 200.0);
    {
        let w = w!(h);
        assert!(!w.play && !w.eng.maker.on);
        assert_eq!(w.eng.log.iter().filter(|n| n.alert.is_some()).count(), 2);
    }
    click(&mut h, "Resume the market");
    assert!(w!(h).play);
    click(&mut h, "Alerts only");
    assert!(h.state().alerts.only);
    h.get_all_by_label("Remove").next().unwrap().click();
    h.run_steps(3);
    assert_eq!(w!(h).eng.rules.len(), 2);
}

#[test]
fn connecting_without_ibkr_explains_itself() {
    let mut h = open(SIZE, 1);
    click(&mut h, "Prices");
    click(&mut h, "TWS, paper");
    // Port 9 stands in for "nothing is running".
    northbook::feed::connect(h.state().world.clone(), 9, "SPY".into(), || ());
    let t = std::time::Instant::now();
    while !matches!(w!(h).link, Link::Failed(_)) && t.elapsed().as_secs() < 8 {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    h.run_steps(2);
    h.get_by(|n| [n.label(), n.value()].into_iter().flatten().any(|l| l.contains("Nothing is listening on port 9")));
    assert_eq!(w!(h).src, Source::Sim);
    click(&mut h, "Close");
    assert!(!h.state().desk.connect);
    run(&mut h, 5.0);
}

#[test]
fn a_whole_day_ends_cleanly() {
    let mut h = open([1180.0, 760.0], 9);
    run(&mut h, 30000.0);
    let w = h.state().world.clone();
    let (over, now) = { let w = w.lock().unwrap(); (w.over, w.eng.now) };
    assert!(over && now > 23000);
    h.get_by_label("Simulated market, closed");
    for t in [Tab::Ideas, Tab::Execution, Tab::Costs, Tab::Alerts, Tab::Orders, Tab::Real, Tab::Desk] {
        tab(&mut h, t);
    }
    click(&mut h, "New day");
    assert!(!w.lock().unwrap().over);
}

#[test]
fn settings_survive_and_bad_ones_are_repaired() {
    let dir = std::env::temp_dir().join(format!("northbook-test-{}", std::process::id()));
    let path = dir.join("settings.json");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(&path, r#"{"maker":{"on":false,"gamma":9.0,"lots":55.0,"budget":-1.0,"forecast":false,"gate":true},"speed":7.0,"port":4001}"#).unwrap();
    let s = Settings::load(Some(&path));
    assert_eq!((s.maker.gamma, s.maker.lots, s.maker.budget, s.speed, s.port), (0.1, 10.0, 50.0, 10.0, 4002));
    std::fs::write(&path, "not json").unwrap();
    assert!(Settings::load(Some(&path)) == Settings::default());
    std::fs::remove_file(&path).unwrap();
    let mut h = egui_kittest::Harness::builder().with_size(vec2(1440.0, 900.0)).wgpu().build_eframe({
        let p = path.clone();
        move |c| northbook::ui::App::new(&c.egui_ctx, Some(p), 1, false)
    });
    h.state().world.lock().unwrap().warm_up();
    h.run_steps(2);
    click(&mut h, "60×");
    std::thread::sleep(std::time::Duration::from_millis(1050));
    h.run_steps(2);
    assert_eq!(Settings::load(Some(&path)).speed, 60.0);
    drop(h);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn frames_are_quick() {
    let mut h = open(SIZE, 5);
    run(&mut h, 3600.0);
    h.state_mut().desk.window = 3600;
    let time = |h: &mut H| {
        h.run_steps(3);
        let t = std::time::Instant::now();
        h.run_steps(20);
        t.elapsed().as_secs_f64() * 50.0
    };
    let desk = time(&mut h);
    let l = h.state().lab.clone();
    let t = std::time::Instant::now();
    for k in 0..10 {
        l.judge(&northbook::lab::Judge { costs: 0.1 * k as f64, ..l.official() });
    }
    let judge = t.elapsed().as_secs_f64() * 100.0;
    let mut worst = 0.0f64;
    let world = h.state().world.clone();
    let mut w = world.lock().unwrap();
    for _ in 0..600 {
        let t = std::time::Instant::now();
        w.run_for(1.0);
        worst = worst.max(t.elapsed().as_secs_f64() * 1e3);
    }
    println!("desk frame {desk:.1} ms, re-judging 31 ideas {judge:.1} ms, slowest engine second {worst:.1} ms");
    assert!(desk < 40.0 && judge < 120.0 && worst < 60.0);
}

#[test]
fn the_orders_page_sets_the_route_and_limits() {
    use northbook::orders::{Limits, Route, State};
    let mut h = open(SIZE, 1);
    h.key_press_modifiers(Modifiers::CTRL, Key::Num6);
    h.run_steps(2);
    assert_eq!(h.state().tab, Tab::Orders);
    for r in [Route::Practice, Route::Ask, Route::Hold, Route::Send, Route::Tell] {
        click(&mut h, r.name());
        assert_eq!(w!(h).orders.route, r);
    }
    click(&mut h, "Calls and puts");
    click(&mut h, "60 days");
    click(&mut h, "2% out");
    let with = w!(h).orders.with;
    assert_eq!((with.options, with.days, with.away), (true, 60, 0.02));
    click(&mut h, "Shares");
    click(&mut h, "Skip trades that can't cover costs");
    assert!(!w!(h).orders.with.options && !w!(h).orders.limits.worth);
    assert_eq!(Limits { worth: true, ..w!(h).orders.limits }, Limits::default());
    // A waiting order can be skipped here, or from the bar on any other page, but not sent without an account.
    click(&mut h, Route::Ask.name());
    let ask = |h: &mut H| {
        let s = northbook::orders::Signal { symbol: "SPY".into(), shares: 100.0, why: "test".into(), price: northbook::orders::Price::Ibkr, bid: 20.0, ask: 20.01, edge: None };
        let k = w!(h).orders.add(&s, 20.03, State::Waiting, None);
        h.run_steps(3);
        k
    };
    let k = ask(&mut h);
    h.get_by_label("One order is waiting for you.");
    click(&mut h, "Send");
    assert_eq!(w!(h).orders.find(&k).unwrap().state, State::Waiting);
    click(&mut h, "Skip");
    assert_eq!(w!(h).orders.find(&k).unwrap().state, State::Skipped);
    let k = ask(&mut h);
    tab(&mut h, Tab::Costs);
    h.get_by_label("Buy 100 SPY at $20.03 or less");
    click(&mut h, "Skip");
    assert_eq!(w!(h).orders.find(&k).unwrap().state, State::Skipped);
    // The stop button turns the account route off and says so on every page.
    tab(&mut h, Tab::Orders);
    click(&mut h, "Stop everything");
    assert_eq!(w!(h).orders.route, Route::Tell);
    click(&mut h, "Dismiss");
    assert!(w!(h).orders.alarm().is_none());
    click(&mut h, "Daily ideas");
    assert!(h.state().orders.daily);
    click(&mut h, "Live signals");
    click(&mut h, "Set one up");
    assert_eq!(h.state().tab, Tab::Alerts);
}

/// Waiting orders on a connected account, newest first as the page lists them.
fn asked(h: &mut H, shares: &[f64]) -> Vec<String> {
    let mut w = w!(h);
    let o = &mut w.orders;
    (o.route, o.paper, o.positions_in, o.pnl) = (Route::Ask, Paper::Live { account: "DU0000000".into(), stand_in: false }, true, Some(0.0));
    let k: Vec<String> = shares.iter().map(|n| o.add(&Signal { symbol: "SPY".into(), shares: *n, why: "test".into(), price: Price::Ibkr, bid: 20.0, ask: 20.01, edge: None }, 20.03, State::Waiting, None)).collect();
    k.into_iter().rev().collect()
}
fn states(h: &H, keys: &[String]) -> Vec<bool> {
    let mut w = w!(h);
    keys.iter().map(|k| w.orders.find(k).unwrap().state == State::Waiting).collect()
}

#[test]
fn a_click_reaches_only_the_order_it_was_meant_for() {
    let mut h = open_at(SIZE, 1, 1.0 / 60.0);
    tab(&mut h, Tab::Orders);
    let k = asked(&mut h, &[1.0, 2.0, 3.0]);
    h.run_steps(60);
    let first = |h: &mut H, label: &str| h.get_all_by_label(label).next().unwrap().click();
    // Until the account has been read, a yes would only be refused, so it can't be given.
    for (positions, pnl) in [(false, Some(0.0)), (true, None)] {
        (w!(h).orders.positions_in, w!(h).orders.pnl) = (positions, pnl);
        h.run_steps(2);
        first(&mut h, "Send");
        h.run_steps(3);
        click(&mut h, "Send all");
        assert_eq!(states(&h, &k), [true; 3]);
    }
    (w!(h).orders.positions_in, w!(h).orders.pnl) = (true, Some(0.0));
    h.run_steps(2);
    // The second click of a double click lands on the order that moved up. It must stay.
    first(&mut h, "Send");
    h.run_steps(1);
    first(&mut h, "Send");
    h.run_steps(1);
    assert_eq!(states(&h, &k), [false, true, true]);
    // An order that arrives just before the click takes the first place. It must stay too, and so must the one meant.
    h.run_steps(60);
    let new = asked(&mut h, &[4.0]);
    h.run_steps(1);
    first(&mut h, "Send");
    h.run_steps(1);
    click(&mut h, "Skip all");
    assert_eq!((states(&h, &new), states(&h, &k)), (vec![true], vec![false, true, true]));
    // Once the list has stood still, the buttons work.
    h.run_steps(60);
    first(&mut h, "Skip");
    h.run_steps(60);
    assert_eq!((states(&h, &new), states(&h, &k)), (vec![false], vec![false, true, true]));
    click(&mut h, "Send all");
    assert_eq!(states(&h, &k), [false; 3]);
}

#[test]
fn daily_orders_need_the_account() {
    let mut h = open(SIZE, 1);
    tab(&mut h, Tab::Orders);
    let ideas = r#"{"asof":"2026-12-18","trade_on":"2099-12-21","close":{"SPY":716.2,"XLE":45.0},"ideas":[{"id":"R5","family":"Reversal","claim":"Losers bounce","verdict":"Failed.","weights":{"XLE":0.5}}]}"#;
    (h.state_mut().orders.daily, h.state_mut().orders.ideas) = (true, serde_json::from_str(ideas).ok());
    h.run_steps(3);
    click(&mut h, "Prepare these orders");
    assert!(w!(h).orders.list.is_empty());
    asked(&mut h, &[]);
    h.run_steps(3);
    click(&mut h, "Prepare these orders");
    let w = w!(h);
    assert!(w.orders.list.len() == 1 && w.orders.list[0].symbol == "XLE" && w.orders.list[0].state == State::Waiting);
}

#[test]
fn editing_a_trading_alert_switches_it_off() {
    let mut h = open(SIZE, 1);
    tab(&mut h, Tab::Alerts);
    let r = Rule { on: true, metric: Metric::Price, above: true, level: 1e6, act: Act::Buy, lots: 1.0 };
    w!(h).eng.set_rules(vec![r, Rule { act: Act::Tell, ..r }]);
    h.run_steps(3);
    let below = |h: &mut H, i: usize| {
        h.get_all_by_label("falls below").nth(i).unwrap().click();
        h.run_steps(3);
        let r = w!(h).eng.rules[i];
        (r.on, r.above)
    };
    assert_eq!(below(&mut h, 0), (false, false));
    assert_eq!(below(&mut h, 1), (true, false));
    assert!(w!(h).orders.list.is_empty());
}

#[test]
fn a_number_counts_once_it_is_finished() {
    let mut h = open(SIZE, 1);
    tab(&mut h, Tab::Orders);
    asked(&mut h, &[]);
    (w!(h).orders.route, w!(h).orders.pnl) = (Route::Send, Some(-120.0));
    h.run_steps(3);
    // The account is down $120. On the way from 250 to 500 stand 5 and 50, which would have stopped everything.
    let loss = |h: &H| w!(h).orders.limits.loss;
    let field = |h: &H| h.get_by_role_and_label(Role::SpinButton, "Stop after losing").rect().center();
    let typed = |h: &mut H, end: &dyn Fn(&mut H), text: &str, was: f64| {
        h.get_by_role_and_label(Role::SpinButton, "Stop after losing").click();
        h.run_steps(3);
        for c in text.chars() {
            h.event(Event::Text(c.into()));
            h.run_steps(1);
            assert!(loss(h) == was && w!(h).orders.past().is_none(), "{c}: {}", loss(h));
        }
        end(h);
        h.run_steps(3);
    };
    typed(&mut h, &|h| h.key_press(Key::Enter), "500", 250.0);
    assert_eq!(loss(&h), 500.0);
    typed(&mut h, &|h| h.key_press(Key::Tab), "300", 500.0);
    assert_eq!(loss(&h), 300.0);
    // Dragged down to the bottom and back up, it counts where it is let go.
    let p = field(&h);
    h.drag_at(p);
    h.run_steps(1);
    for dx in [-20.0, -300.0, -20.0, 12.0] {
        h.hover_at(p + vec2(dx, 0.0));
        h.run_steps(2);
        assert_eq!(loss(&h), 300.0, "{dx}");
    }
    h.drop_at(p + vec2(12.0, 0.0));
    h.run_steps(3);
    assert!(loss(&h) > 120.0 && loss(&h) != 300.0, "{}", loss(&h));
    // The same for the level of an alert that is on.
    tab(&mut h, Tab::Alerts);
    w!(h).eng.set_rules(vec![Rule { on: true, metric: Metric::Price, above: true, level: 900.0, act: Act::Tell, lots: 1.0 }]);
    h.run_steps(3);
    h.get_by_role(Role::SpinButton).click();
    h.run_steps(3);
    for c in "800".chars() {
        h.event(Event::Text(c.into()));
        h.run_steps(1);
        assert_eq!(w!(h).eng.rules[0].level, 900.0);
    }
    h.key_press(Key::Enter);
    h.run_steps(3);
    assert!(w!(h).eng.rules[0].level == 800.0 && w!(h).eng.rules[0].on);
}

#[test]
fn the_pages_say_what_is_not_watched_sent_or_certain() {
    let mut h = open(SIZE, 1);
    let says = |h: &H, s: &str| h.query_all_by(|n| [n.label(), n.value()].into_iter().flatten().any(|l| l == s)).count() > 0;
    let price = Rule { on: true, metric: Metric::Price, above: false, level: 590.0, act: Act::Tell, lots: 1.0 };
    let stress = Rule { metric: Metric::Stress, above: true, level: 60.0, ..price };
    // In the first half hour of live prices an alert on the price works, and one on stress can't yet.
    {
        let mut w = w!(h);
        w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 60_000.0);
        w.eng.set_rules(vec![stress]);
        w.quote(0.0, Book { pb: 59_999.0, qb: 3.0, pa: 60_001.0, qa: 3.0 });
    }
    tab(&mut h, Tab::Alerts);
    assert!(says(&h, "No alert is watching the market yet.") && says(&h, "Waits for the models"));
    assert!(says(&h, "One alert waits until the models have seen half an hour of prices, about 32 minutes from now."));
    w!(h).eng.set_rules(vec![stress, price]);
    h.run_steps(3);
    assert!(says(&h, "One alert is watching the market.") && says(&h, "Now $600.00") && says(&h, "SPY live from IBKR"));
    // Prices that have stopped show their age.
    w!(h).heard -= std::time::Duration::from_secs(45);
    h.run_steps(3);
    assert!(says(&h, "SPY from IBKR, last price 45 s ago"));
    // The route is off, but a position is still being sold.
    tab(&mut h, Tab::Orders);
    asked(&mut h, &[]);
    let (tx, _rx) = std::sync::mpsc::channel();
    {
        let mut w = w!(h);
        let o = &mut w.orders;
        o.held.insert("SPY".into(), northbook::orders::Held { symbol: "SPY".into(), opt: None, n: 100.0, cost: 600.0, id: 0 });
        (o.route, o.send, o.pnl) = (Route::Send, Some(tx), Some(0.0));
        o.close("SPY", "test", Price::Ibkr, 600.0, 600.01);
        o.route = Route::Tell;
    }
    h.run_steps(3);
    assert!(says(&h, "Signals are written down. SPY is still being sold."));
    // Part of an order filled, and IBKR's list may not count it yet.
    {
        let mut w = w!(h);
        let k = w.orders.list[0].key.clone();
        w.orders.fill(&k, "e1", 40.0, 600.0);
        w.orders.finish(&k, State::Cancelled, "Not filled within a minute");
    }
    h.run_steps(3);
    assert!(says(&h, "Sell 100 SPY at $599.69 or more. Cancelled. 40 of 100 filled at $600.00. Not filled within a minute"));
    assert!(says(&h, "counting a trade"));
    w!(h).orders.link(true, false);
    h.run_steps(3);
    assert!(says(&h, "TWS has lost its connection to IBKR. Nothing can be sent or cancelled until it is back."));
    // A route to the account says when that can't be reached, and which routes still go out after the loss limit.
    let head = |h: &mut H, set: &dyn Fn(&mut northbook::orders::Orders)| {
        set(&mut w!(h).orders);
        h.run_steps(3);
        ["TWS has lost its connection to IBKR, so nothing is sent.", "The paper account isn't connected, so nothing is sent.", "Orders go straight to the paper account.", "Signals are written down. Closing a position still goes out.",
            "Your loss limit stopped everything but closing a position, which still follows: send it at once. Pick a route to start again.", "Signals are written down. Nothing is ordered."].iter().map(|s| says(h, s)).collect::<Vec<_>>()
    };
    let only = |on: &[usize]| (0..6).map(|n| on.contains(&n)).collect::<Vec<_>>();
    assert_eq!(head(&mut h, &|o| { o.stop("test"); o.choose(Route::Send) }), only(&[0]));
    assert_eq!(head(&mut h, &|o| { o.link(false, false); o.paper = Paper::Off }), only(&[1]));
    assert_eq!(head(&mut h, &|o| (o.paper, o.positions_in, o.pnl) = (Paper::Live { account: "DU0000000".into(), stand_in: false }, true, Some(0.0))), only(&[2]));
    assert_eq!(head(&mut h, &|o| o.halt("test", true)), only(&[3, 4]));
    // Closing goes out only where there is a way.
    assert_eq!(head(&mut h, &|o| o.link(true, false)), only(&[0, 4]));
    assert_eq!(head(&mut h, &|o| { o.link(false, false); o.paper = Paper::Off }), only(&[1, 4]));
    assert_eq!(head(&mut h, &|o| (o.paper, o.positions_in, o.pnl) = (Paper::Live { account: "DU0000000".into(), stand_in: false }, true, Some(0.0))), only(&[3, 4]));
    // "Only tell me" is on by then, and a click on it stops closing positions too.
    click(&mut h, Route::Tell.name());
    assert_eq!(head(&mut h, &|_| ()), only(&[5]));
    assert_eq!(head(&mut h, &|o| { o.choose(Route::Send); o.halt("test", true) }), only(&[3, 4]));
    click(&mut h, "Stop everything");
    assert_eq!(head(&mut h, &|_| ()), only(&[5]));
    click(&mut h, Route::Tell.name());
    click(&mut h, Route::Send.name());
    assert_eq!(head(&mut h, &|_| ()), only(&[2]));
    // An alert that would close a position waits for the market, and its profit is the account's.
    let close = Rule { act: Act::Close, level: 610.0, ..price };
    let profit = Rule { metric: Metric::YourPnl, level: -200.0, ..close };
    {
        let mut w = w!(h);
        w.eng.set_rules(vec![close, profit]);
        (w.shut, w.orders.pnl) = (true, Some(-12.0));
        w.pass(1.0);
    }
    tab(&mut h, Tab::Alerts);
    assert!(says(&h, "No alert is watching the market yet.") && says(&h, "Now $600.00, past the limit. Waits for the market to open") && says(&h, "Now −$12 in the paper account. Waits for the market to open"));
    (w!(h).shut, w!(h).orders.pnl) = (false, None);
    w!(h).pass(1.1);
    h.run_steps(3);
    assert!(says(&h, "Now $600.00, past the limit. Waits for a new price") && says(&h, "Waits for the paper account"));
    // Ticked while the market is closed and the price past its limit, it will not sell at the open, so no page may say so.
    w!(h).shut = true;
    w!(h).eng.change_rule(0, Rule { on: false, ..close });
    w!(h).eng.change_rule(0, close);
    w!(h).pass(1.2);
    h.run_steps(3);
    assert!(says(&h, "Now $600.00, past the limit. It waits for the next time"));
    w!(h).shut = false;
    w!(h).quote(1.3, Book { pb: 59_999.0, qb: 3.0, pa: 60_001.0, qa: 3.0 });
    let n = w!(h).orders.list.len();
    w!(h).pass(9.0);
    h.run_steps(3);
    assert!(says(&h, "One alert is watching the market.") && says(&h, "Now $600.00, past the limit. It waits for the next time") && w!(h).orders.list.len() == n);
    // It names the route that such an alert really takes.
    let more = "Changing one switches it off, so tick it again when it's ready.";
    assert!(says(&h, &format!("Alerts that trade follow the Orders page, now set to: send it at once. {more}")));
    w!(h).orders.halt("test", true);
    h.run_steps(3);
    assert!(says(&h, &format!("Your loss limit stopped alerts that buy or sell. One that closes a position still follows: send it at once. {more}")));
    w!(h).orders.stop("test");
    h.run_steps(3);
    assert!(says(&h, &format!("Alerts that trade follow the Orders page, now set to: only tell me. {more}")));
    // Nothing is watched any more once the prices have stopped.
    w!(h).link = Link::Failed("gone".into());
    h.run_steps(3);
    assert!(says(&h, "No alert is watching the market. Its prices have stopped."));
}

#[test]
fn an_alert_shows_after_an_earlier_one_was_dismissed() {
    let mut h = open(SIZE, 1);
    let tell = Rule { on: true, metric: Metric::Price, above: false, level: 590.0, act: Act::Tell, lots: 1.0 };
    w!(h).eng.set_rules(vec![tell]);
    // Prices are connected twice, and each time the alert goes off.
    for mid in [58_000.0, 57_000.0] {
        {
            let mut w = w!(h);
            w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 60_000.0);
            for (t, m) in [(0.0, 60_000.0), (120.0, mid)] {
                w.quote(t, Book { pb: m - 1.0, qb: 3.0, pa: m + 1.0, qa: 3.0 });
                w.pass(t + 2.0);
            }
        }
        h.run_steps(3);
        let text = format!("Price is ${:.2}, below your $590.00 limit", mid / 100.0);
        assert!(h.query_by_label(&text).is_some());
        click(&mut h, "Dismiss");
        assert!(h.query_by_label(&text).is_none());
    }
}

/// Ask the window to close, and say what the app told the window to do about it.
fn close(h: &mut H) -> Vec<ViewportCommand> {
    h.input_mut().viewports.entry(ViewportId::ROOT).or_default().events.push(ViewportEvent::Close);
    h.step();
    h.output().viewport_output[&ViewportId::ROOT].commands.clone()
}

#[test]
fn closing_with_open_orders_asks_first() {
    let mut h = open(SIZE, 1);
    assert!(!close(&mut h).contains(&ViewportCommand::CancelClose), "nothing is open, so nothing should stop it");
    let s = Signal { symbol: "SPY".into(), shares: 5.0, why: "test".into(), price: Price::Ibkr, bid: 715.9, ask: 715.91, edge: None };
    h.state().world.lock().unwrap().orders.add(&s, 716.27, State::Working, None);
    assert!(close(&mut h).contains(&ViewportCommand::CancelClose));
    h.run_steps(2);
    h.get_by_label("One order is still open");
    click(&mut h, "Stay");
    assert!(h.query_by_label("One order is still open").is_none());
    // Cancelling stops new orders too, and leaves the window open until the broker has answered.
    close(&mut h);
    h.run_steps(2);
    click(&mut h, "Cancel them first");
    assert!(h.query_by_label("One order is still open").is_none());
    assert_eq!(h.state().world.lock().unwrap().orders.route, Route::Tell);
    assert!(close(&mut h).contains(&ViewportCommand::CancelClose));
    h.run_steps(2);
    click(&mut h, "Leave them open");
    assert!(!close(&mut h).contains(&ViewportCommand::CancelClose), "the user has decided");
    // A position on its way out needs the app too, between two sales as well.
    let mut h = open(SIZE, 1);
    asked(&mut h, &[]);
    {
        let mut w = w!(h);
        w.orders.positions_in = false;
        w.orders.close("SPY", "test", Price::Ibkr, 600.0, 600.01);
        assert_eq!((w.orders.open(), w.orders.closing()), (0, vec!["SPY"]));
    }
    assert!(close(&mut h).contains(&ViewportCommand::CancelClose));
    h.run_steps(2);
    h.get_by_label("SPY is still being sold");
    h.get_by_label("Northbook can't go on selling SPY once it is closed.");
    assert!(h.query_by_label("Cancel them first").is_none());
    click(&mut h, "Close anyway");
    assert!(!close(&mut h).contains(&ViewportCommand::CancelClose));
    // Once an order is done it no longer holds the window.
    let mut h = open(SIZE, 1);
    let k = h.state().world.lock().unwrap().orders.add(&s, 716.27, State::Working, None);
    h.state().world.lock().unwrap().orders.set(&k, State::Filled, "");
    assert!(!close(&mut h).contains(&ViewportCommand::CancelClose));
}
