//! Every control, used the way a person would and checked for its effect.

mod common;
use common::*;
use eframe::egui::accesskit::Role;
use eframe::egui::{Event, Key, Modifiers, Rect, UserAttentionType, ViewportCommand, ViewportEvent, ViewportId, vec2};
use egui_kittest::kittest::{NodeT, Queryable};
use northbook::engine::{Act, Maker, Metric, Rule};
use northbook::feed::{Link, Source};
use northbook::lab::Proof;
use northbook::orders::{Paper, Price, Route, Signal, State, Until};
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
/// Every text on the screen.
fn texts(h: &H) -> Vec<String> {
    h.query_all_by(|_| true).flat_map(|n| [n.accesskit_node().label(), n.accesskit_node().value()]).flatten().collect()
}
/// Check that a text is on the screen, word for word.
fn says(h: &H, s: &str) {
    let all = texts(h);
    assert!(all.iter().any(|l| l == s), "not on the screen: {s}\n{all:#?}");
}
/// Pick one from a drop-down list.
fn pick(h: &mut H, list: &str, item: &str) {
    h.get_by_role_and_label(Role::ComboBox, list).click();
    h.run_steps(3);
    let last = h.get_all_by_label(item).last().unwrap();
    last.click();
    h.run_steps(3);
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
    assert!(rows.len() >= 40);
    let count = |v: Proof| rows.iter().filter(|q| q.verdict == v).count();
    h.get_by_label(&format!("{} of {} claims hold on real data.", count(Proof::Holds), rows.len()));
    for q in &rows {
        h.get_by_label_contains(&format!("{}. {}. {}.", q.claim, q.result, q.verdict.name()));
        // One answer in every recording, or the claim isn't settled.
        let all = |v: Proof| q.seen.iter().all(|s| s.verdict == v);
        assert!(q.seen.is_empty() || q.verdict == Proof::Open || all(q.verdict), "{}", q.claim);
        for s in &q.seen {
            assert!(s.low <= s.mean && s.mean <= s.high, "{}", q.claim);
            // A settled range lies clear of its one mark, or inside its two.
            let clear = match q.marks[..] {
                [m] => s.low > m || s.high < m,
                [a, b] => a <= s.low && s.high <= b || s.high < a || s.low > b,
                _ => panic!("{}", q.claim),
            };
            assert!(clear || s.verdict == Proof::Open, "{}: {s:?}", q.claim);
        }
    }
    // Each answer can be looked at alone.
    for v in Proof::ALL {
        click(&mut h, &format!("{} {}", if v == Proof::Holds { "Hold" } else { v.name() }, count(v)));
        for q in &rows {
            assert_eq!(h.query_by_label_contains(&format!("{}. {}.", q.claim, q.result)).is_some(), q.verdict == v, "{}", q.claim);
        }
    }
    // The older evidence is shown with the idea it belongs to.
    tab(&mut h, Tab::Ideas);
    let k = h.state().lab.ideas.iter().position(|i| i.id == "T63S").unwrap();
    h.state_mut().ideas.sel = k;
    h.run_steps(2);
    h.get_by_label("Sharpe, 1929 to 2005");
    // And each of the ten models says how it did.
    tab(&mut h, Tab::Desk);
    for (i, m) in northbook::ui::tiles::MODELS.iter().enumerate() {
        h.state_mut().desk.pick = Some(i);
        h.run_steps(2);
        assert!(h.query_by_label(&r.tiles[i].text).is_some(), "{}", m.name);
    }
}

#[test]
fn the_desk_offers_the_settings_that_did_best() {
    let mut h = open(SIZE, 1);
    let t = h.state().lab.real.tuned.clone();
    click(&mut h, "Tuned");
    let m = w!(h).eng.maker.clone();
    assert_eq!((m.gamma, m.lots), (t.gamma, t.lots));
    assert!(t.text.contains("lost"));
    click(&mut h, "Reset");
    assert_eq!(w!(h).eng.maker, Maker::default());
}

#[test]
fn the_forecast_is_shown_with_its_record() {
    let mut h = open(SIZE, 1);
    h.get_by_label_contains("Too early to");
    run(&mut h, 2400.0);
    let e = 100.0 * w!(h).eng.explained();
    assert!(e > 0.0, "{e}");
    h.get_by_label_contains(&format!("So far it explained {e:.1}% of the moves"));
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
    let label = format!("Buy at ${:.2}", ask / 100.0);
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
    click(&mut h, "Stop the maker");
    assert!(!w!(h).eng.maker.on);
    run(&mut h, 3.0);
    let n = w!(h).eng.mine.fills.len();
    run(&mut h, 300.0);
    assert_eq!(w!(h).eng.mine.fills.len(), n);
    assert!(w!(h).eng.base.fills.len() > n, "the default maker keeps going");
    let q = w!(h).eng.mine.q;
    if q != 0.0 {
        click(&mut h, "Close its position");
        assert_eq!(w!(h).eng.mine.q, 0.0);
    }
    // Another day doesn't start it again.
    click(&mut h, "New day");
    run(&mut h, 60.0);
    assert!(!w!(h).eng.maker.on && w!(h).eng.mine.fills.is_empty());
    click(&mut h, "Start the maker");
    assert!(w!(h).eng.maker.on);
}

#[test]
fn every_model_opens_and_closes() {
    let mut h = open(SIZE, 5);
    run(&mut h, 400.0);
    for (i, m) in northbook::ui::tiles::MODELS.iter().enumerate() {
        h.get_by(|n| n.label().is_some_and(|l| l.starts_with(&format!("{} ({}): ", m.job, m.name)))).click();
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
    // What needs each day's returns is left out, and it says why.
    let all = texts(&h);
    assert!(all.iter().any(|l| l.starts_with("Costs, the hedge and the years can be changed too, once each day's returns are on this computer.")), "{all:#?}");
    for l in ["Trading costs", "Yearly cost of that hedge", "Research starts", "Research ends", "Measure it among winners only"] {
        assert!(!all.iter().any(|t| t == l), "{l}");
    }
    let j = h.state().ideas.judge;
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
    // The user's own limit for one order counts too, but not for getting out.
    h.state_mut().costs.order.qty = 10.0;
    h.run_steps(2);
    says(&h, "One check would stop this order.");
    says(&h, "$7,150 is over your $5,000 from the Orders page");
    w!(h).orders.limits.order = 8_000.0;
    h.run_steps(2);
    says(&h, "This order would pass every check.");
    says(&h, "$7,150 of your $8,000 from the Orders page");
    w!(h).orders.limits.order = 5_000.0;
    (h.state_mut().costs.order.sell, h.state_mut().costs.order.held) = (true, 10.0);
    h.run_steps(2);
    says(&h, "This order would pass every check.");
    (h.state_mut().costs.order.sell, h.state_mut().costs.order.qty, h.state_mut().costs.order.held) = (false, 5.0, 0.0);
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
        Rule { on: true, metric: Metric::Price, above: false, level: px - 0.15, act: Act::Pause, lots: 1.0, ..Rule::default() },
        Rule { on: true, metric: Metric::Price, above: false, level: px - 0.10, act: Act::StopQuoting, lots: 1.0, ..Rule::default() },
        Rule { on: false, metric: Metric::Price, above: true, level: 0.0, act: Act::StopQuoting, lots: 1.0, ..Rule::default() },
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
    click(&mut h, "TWS");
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
    h.get_by_label("Simulated market, day over");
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
    let s = Settings::load(Some(&path)).0;
    assert_eq!((s.maker.gamma, s.maker.lots, s.maker.budget, s.speed, s.port), (0.1, 10.0, 50.0, 10.0, 4002));
    std::fs::write(&path, "not json").unwrap();
    let (s, lost) = Settings::load(Some(&path));
    assert!(s == Settings { fired: vec![false; 3], ..Settings::default() });
    assert!(lost.unwrap().starts_with("Some of your settings could not be read and are back to how Northbook came."));
    assert_eq!(std::fs::read_to_string(dir.join("settings.old.json")).unwrap(), "not json", "the file is kept for the user");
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
    assert_eq!(Settings::load(Some(&path)).0.speed, 60.0);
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
    pick(&mut h, "Days to expiry", "60 days");
    pick(&mut h, "Strike", "2% out of the money");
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
    click(&mut h, "Stop all orders");
    assert_eq!(w!(h).orders.route, Route::Tell);
    click(&mut h, "Dismiss");
    assert!(w!(h).orders.alarm().is_none());
    // With the account there, it's the simulated prices that keep signals from going out.
    asked(&mut h, &[]);
    h.run_steps(3);
    says(&h, "Prices are simulated now, so no signal is sent.");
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
    let r = Rule { on: true, metric: Metric::Price, above: true, level: 1e6, act: Act::Buy, lots: 1.0, ..Rule::default() };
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
    w!(h).eng.set_rules(vec![Rule { on: true, metric: Metric::Price, above: true, level: 900.0, act: Act::Tell, lots: 1.0, ..Rule::default() }]);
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
    let price = Rule { on: true, metric: Metric::Price, above: false, level: 590.0, act: Act::Tell, lots: 1.0, ..Rule::default() };
    let stress = Rule { metric: Metric::Stress, above: true, level: 60.0, ..price };
    // In the first half hour of live prices an alert on the price works, and one on stress can't yet.
    {
        let mut w = w!(h);
        w.go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 60_000.0);
        w.eng.set_rules(vec![stress]);
        w.quote(0.0, Book { pb: 59_999.0, qb: 3.0, pa: 60_001.0, qa: 3.0 });
    }
    tab(&mut h, Tab::Alerts);
    says(&h, "No alert is watching the market yet.");
    says(&h, "Waits for the models");
    says(&h, "One alert waits until the models have seen half an hour of prices, about 32 minutes from now.");
    w!(h).eng.set_rules(vec![stress, price]);
    h.run_steps(3);
    says(&h, "One alert is watching the market.");
    says(&h, "Now $600.00");
    says(&h, "SPY live from IBKR");
    // Prices that have stopped show their age.
    w!(h).heard -= std::time::Duration::from_secs(45);
    h.run_steps(3);
    says(&h, "SPY, last price 45 s ago");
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
    says(&h, "Signals are written down. SPY is still being sold.");
    // Part of an order filled, and IBKR's list may not count it yet.
    {
        let mut w = w!(h);
        let k = w.orders.list[0].key.clone();
        w.orders.fill(&k, "e1", 40.0, 600.0);
        w.orders.finish(&k, State::Cancelled, "Not filled within a minute");
    }
    h.run_steps(3);
    says(&h, "Sell 100 SPY at $599.69 or more. Cancelled. 40 of 100 filled at $600.00. Not filled within a minute");
    says(&h, "counting a trade");
    w!(h).orders.link(true, false);
    h.run_steps(3);
    says(&h, "TWS has lost its connection to IBKR. Nothing can be sent or cancelled until it is back.");
    // A route to the account says when that can't be reached, and which routes still go out after the loss limit.
    let head = |h: &mut H, set: &dyn Fn(&mut northbook::orders::Orders)| {
        set(&mut w!(h).orders);
        h.run_steps(3);
        ["TWS has lost its connection to IBKR, so nothing is sent.", "The paper account isn't connected, so nothing is sent.", "Orders go straight to the paper account.", "Signals are written down. Closing a position still goes out.",
            "Your loss limit stopped everything but closing a position, which still follows: send it at once. Pick a route to start again.", "Signals are written down. Nothing is ordered."].iter().map(|s| texts(h).iter().any(|t| t == s)).collect::<Vec<_>>()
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
    click(&mut h, "Stop all orders");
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
    says(&h, "The market is closed. Your alerts watch again when it opens.");
    says(&h, "Now $600.00, past the limit. It waits for the market to open");
    says(&h, "Now −$12 in the paper account. It waits for the market to open");
    (w!(h).shut, w!(h).orders.pnl) = (false, None);
    w!(h).pass(1.1);
    h.run_steps(3);
    // The last price is from before the market opened, so it no longer counts as the price now.
    says(&h, "Waits for a new price");
    says(&h, "Waits for the paper account");
    // Ticked while the market is closed and the price past its limit, it will not sell at the open, so no page may say so.
    w!(h).shut = true;
    w!(h).quote(1.15, Book { pb: 59_999.0, qb: 3.0, pa: 60_001.0, qa: 3.0 });
    w!(h).eng.change_rule(0, Rule { on: false, ..close });
    w!(h).eng.change_rule(0, close);
    w!(h).pass(1.2);
    h.run_steps(3);
    says(&h, "Now $600.00, past the limit. It waits for the next time. It waits for the market to open");
    w!(h).shut = false;
    w!(h).quote(1.3, Book { pb: 59_999.0, qb: 3.0, pa: 60_001.0, qa: 3.0 });
    let n = w!(h).orders.list.len();
    w!(h).pass(9.0);
    h.run_steps(3);
    says(&h, "One alert is watching the market.");
    says(&h, "Now $600.00, past the limit. It waits for the next time");
    assert_eq!(w!(h).orders.list.len(), n);
    // It names the route that such an alert really takes.
    let more = "Changing one switches it off, so tick it again when it's ready.";
    says(&h, &format!("Alerts that trade follow the Orders page, now set to: send it at once. {more}"));
    w!(h).orders.halt("test", true);
    h.run_steps(3);
    says(&h, &format!("Your loss limit stopped alerts that buy or sell. One that closes a position still follows: send it at once. {more}"));
    w!(h).orders.stop("test");
    h.run_steps(3);
    says(&h, &format!("Alerts that trade follow the Orders page, now set to: only tell me. {more}"));
    // Nothing is watched any more once the prices have stopped.
    w!(h).link = Link::Failed("gone".into());
    h.run_steps(3);
    says(&h, "No alert is watching the market. Its prices have stopped.");
}

#[test]
fn an_alert_shows_after_an_earlier_one_was_dismissed() {
    let mut h = open(SIZE, 1);
    let tell = Rule { on: true, metric: Metric::Price, above: false, level: 590.0, act: Act::Tell, lots: 1.0, ..Rule::default() };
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
    click(&mut h, "Cancel it first");
    assert!(h.query_by_label("One order is still open").is_none());
    assert_eq!(h.state().world.lock().unwrap().orders.route, Route::Tell);
    assert!(close(&mut h).contains(&ViewportCommand::CancelClose));
    h.run_steps(2);
    click(&mut h, "Leave it open");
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
    assert!(!texts(&h).iter().any(|t| t.starts_with("Cancel")));
    click(&mut h, "Close anyway");
    assert!(!close(&mut h).contains(&ViewportCommand::CancelClose));
    // So does an alert that trades, on live prices.
    let mut h = open(SIZE, 1);
    asked(&mut h, &[]);
    let r = Rule { on: true, metric: Metric::Price, above: false, level: 1.0, act: Act::Buy, lots: 1.0, ..Rule::default() };
    w!(h).eng.set_rules(vec![r]);
    assert!(!close(&mut h).contains(&ViewportCommand::CancelClose));
    let mut h = open(SIZE, 1);
    asked(&mut h, &[]);
    w!(h).go_live(Source::Ib { symbol: "SPY".into(), stand_in: false }, 60_000.0);
    w!(h).eng.set_rules(vec![r]);
    assert!(close(&mut h).contains(&ViewportCommand::CancelClose));
    h.run_steps(2);
    h.get_by_label("Your alerts stop when Northbook closes");
    click(&mut h, "Close anyway");
    assert!(!close(&mut h).contains(&ViewportCommand::CancelClose));
    // Once an order is done it no longer holds the window.
    let mut h = open(SIZE, 1);
    let k = h.state().world.lock().unwrap().orders.add(&s, 716.27, State::Working, None);
    h.state().world.lock().unwrap().orders.set(&k, State::Filled, "");
    assert!(!close(&mut h).contains(&ViewportCommand::CancelClose));
}

#[test]
fn cancelling_to_close_keeps_the_route_for_next_time() {
    let dir = folder("keep");
    let path = dir.0.join("settings.json");
    let mut h = build(SIZE, 1, 0.25, Some(path.clone()));
    asked(&mut h, &[]);
    let s = Signal { symbol: "SPY".into(), shares: 5.0, why: "test".into(), price: Price::Ibkr, bid: 715.9, ask: 715.91, edge: None };
    w!(h).orders.add(&s, 716.27, State::Working, None);
    close(&mut h);
    h.run_steps(2);
    click(&mut h, "Cancel it first");
    assert_eq!(w!(h).orders.route, Route::Tell);
    std::thread::sleep(std::time::Duration::from_millis(1050));
    h.run_steps(2);
    assert_eq!(Settings::load(Some(&path)).0.route, Route::Ask);
}

/// Put the window in front of everything, or down in the taskbar.
fn window(h: &mut H, front: bool) {
    let v = h.input_mut().viewports.entry(ViewportId::ROOT).or_default();
    (v.focused, v.minimized) = (Some(front), Some(!front));
}

/// The way the taskbar button flashes after the next frame, if it does.
fn flashes(h: &mut H) -> Option<UserAttentionType> {
    h.step();
    h.output().viewport_output[&ViewportId::ROOT].commands.iter().find_map(|c| if let ViewportCommand::RequestUserAttention(k) = c { Some(*k) } else { None })
}

#[test]
fn a_window_out_of_sight_flashes_and_comes_back_to_ask() {
    let mut h = open(SIZE, 1);
    let px = w!(h).eng.mid() / 100.0;
    let news = |h: &mut H, i: usize| {
        let mut w = w!(h);
        match i {
            0 => w.orders.warn("Something is wrong", Until::Read),
            1 => _ = w.orders.add(&Signal { symbol: "SPY".into(), shares: 5.0, why: "test".into(), price: Price::Ibkr, bid: 715.9, ask: 715.91, edge: None }, 716.27, State::Waiting, None),
            _ => {
                w.eng.set_rules(vec![Rule { on: true, metric: Metric::Price, above: true, level: px - 5.0, act: Act::Tell, lots: 1.0, ..Rule::default() }]);
                w.run_for(3.0);
                assert!(w.eng.log.iter().any(|n| n.alert.is_some()));
            }
        }
    };
    window(&mut h, false);
    h.run_steps(2);
    for (i, kind) in [UserAttentionType::Critical, UserAttentionType::Critical, UserAttentionType::Informational].into_iter().enumerate() {
        news(&mut h, i);
        assert_eq!(flashes(&mut h), Some(kind), "{i}");
        assert_eq!(flashes(&mut h), None, "it flashes once for each");
    }
    let all = close(&mut h);
    for c in [ViewportCommand::CancelClose, ViewportCommand::Minimized(false), ViewportCommand::Focus] {
        assert!(!all.contains(&c), "an order that waits for a yes holds nothing up: {all:?}");
    }
    w!(h).orders.add(&Signal { symbol: "SPY".into(), shares: 5.0, why: "test".into(), price: Price::Ibkr, bid: 715.9, ask: 715.91, edge: None }, 716.27, State::Working, None);
    let all = close(&mut h);
    for c in [ViewportCommand::CancelClose, ViewportCommand::Minimized(false), ViewportCommand::Focus] {
        assert!(all.contains(&c), "{all:?}");
    }
    // A window that is in front has no need to.
    let mut h = open(SIZE, 1);
    window(&mut h, true);
    for i in 0..3 {
        news(&mut h, i);
        assert_eq!(flashes(&mut h), None, "{i}");
    }
}

#[test]
fn a_key_held_down_trades_once() {
    let mut h = open(SIZE, 1);
    let key = |h: &mut H, key: Key, pressed: bool| {
        h.event(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(1);
        run(h, 1.0);
    };
    let held = |h: &H| 100.0 * w!(h).eng.you.q;
    for _ in 0..6 {
        key(&mut h, Key::B, true);
    }
    assert_eq!(held(&h), 500.0);
    key(&mut h, Key::B, false);
    key(&mut h, Key::B, true);
    key(&mut h, Key::B, false);
    assert_eq!(held(&h), 1000.0);
    // The space bar pauses once as well, and doesn't flicker between the two.
    for _ in 0..4 {
        h.event(Event::Key { key: Key::Space, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
        h.run_steps(1);
        assert!(!w!(h).play);
    }
}

#[test]
fn an_alert_trades_single_shares() {
    let mut h = open(SIZE, 1);
    tab(&mut h, Tab::Alerts);
    w!(h).eng.set_rules(vec![Rule { on: true, metric: Metric::Price, above: true, level: 900.0, act: Act::Buy, lots: 1.0, ..Rule::default() }]);
    h.run_steps(3);
    says(&h, "100 shares");
    let field = |h: &H| h.get_all_by_role(Role::SpinButton).nth(1).unwrap().rect().center();
    for (typed, lots, text) in [("7", 0.07, "7 shares"), ("1", 0.01, "1 share"), ("250", 2.5, "250 shares"), ("0", 0.01, "1 share")] {
        let p = field(&h);
        h.hover_at(p);
        h.get_all_by_role(Role::SpinButton).nth(1).unwrap().click();
        h.run_steps(3);
        for c in typed.chars() {
            h.event(Event::Text(c.into()));
            h.run_steps(1);
        }
        h.key_press(Key::Enter);
        h.run_steps(3);
        assert!((w!(h).eng.rules[0].lots - lots).abs() < 1e-12, "{typed}: {}", w!(h).eng.rules[0].lots);
        says(&h, text);
    }
    // One that is changed to trade starts with what fits in an order. One that doesn't fit says so before it fires.
    let r = Rule { metric: Metric::Stress, above: true, level: 900.0, act: Act::Tell, ..Rule::default() };
    w!(h).eng.set_rules(vec![r]);
    h.run_steps(3);
    pick(&mut h, "Alert 1 of 1, what it does", Act::Buy.name());
    let r = w!(h).eng.rules[0];
    let px = w!(h).eng.mid() / 100.0;
    assert_eq!((r.act, r.lots), (Act::Buy, (5_000.0 / px).floor() / 100.0));
    let over = |h: &H| texts(h).iter().any(|t| t.contains("over your $5,000 limit for one order, so it would be refused"));
    assert!(r.lots < 1.0 && !over(&h));
    w!(h).eng.rules[0].lots = 1.0;
    h.run_steps(3);
    assert!(over(&h));
}

#[test]
fn a_crash_is_told_of_once() {
    let dir = folder("crash");
    std::fs::write(dir.0.join("crash.txt"), "a fault").unwrap();
    let told = |h: &H| texts(h).iter().any(|t| t.contains("If you had orders open, look in TWS. What happened is in crash.old.txt"));
    let h = build(SIZE, 1, 0.25, Some(dir.0.join("settings.json")));
    assert!(told(&h));
    assert_eq!(std::fs::read_to_string(dir.0.join("crash.old.txt")).unwrap(), "a fault");
    assert!(!dir.0.join("crash.txt").exists());
    drop(h);
    assert!(!told(&build(SIZE, 1, 0.25, Some(dir.0.join("settings.json")))));
}

#[test]
fn settings_of_the_version_before_still_count() {
    let dir = folder("before");
    let path = dir.0.join("settings.json");
    let rule = |on: bool, metric: &str, act: &str| format!(r#"{{"on":{on},"metric":"{metric}","above":false,"level":600.0,"act":"{act}","lots":2.0}}"#);
    let old = format!(r#"{{"maker":{{"on":true,"gamma":0.02,"lots":4.0,"budget":500.0,"forecast":true,"gate":false}},"rules":[{},{},{}],"speed":60.0,"port":7497,"tab":"Costs","route":"Ask",
        "with":{{"options":true,"days":30,"away":0.0,"wait":true}},"limits":{{"order":4000.0,"position":8000.0,"per_day":20,"loss":150.0,"profile":0,"worth":true}},"capital":7000.0}}"#, rule(true, "Price", "Tell"), rule(true, "Stress", "Buy"), rule(true, "Price", "Close"));
    std::fs::write(&path, &old).unwrap();
    let (s, lost) = Settings::load(Some(&path));
    assert_eq!(lost, None);
    assert_eq!((s.maker.gamma, s.maker.lots, s.maker.gate, s.speed, s.port, s.tab, s.route, s.capital), (0.02, 4.0, false, 60.0, 7497, Tab::Costs, Route::Ask, 7000.0));
    assert_eq!((s.limits.order, s.limits.position, s.limits.per_day, s.limits.loss, s.with.options, s.with.wait), (4000.0, 8000.0, 20, 150.0, true, true));
    // Those that trade belonged to no stock, so they wait until the user has looked at them.
    assert_eq!(s.rules.iter().map(|r| (r.on, r.act, r.lots)).collect::<Vec<_>>(), [(true, Act::Tell, 2.0), (false, Act::Buy, 2.0), (false, Act::Close, 2.0)]);
    // One value that can't be read costs that value and no other.
    std::fs::write(&path, old.replace(r#""speed":60.0"#, r#""speed":"fast""#)).unwrap();
    let (t, lost) = Settings::load(Some(&path));
    assert!(lost.is_some() && t == Settings { speed: 10.0, ..s });
}

#[test]
fn many_warnings_and_alerts_leave_room_for_the_page() {
    let mut h = open(SIZE, 1);
    for i in 1..=6 {
        w!(h).orders.warn(format!("Trouble {i}"), Until::Read);
    }
    h.run_steps(2);
    let seen = |h: &H| texts(h).into_iter().filter(|t| t.starts_with("Trouble")).collect::<Vec<_>>();
    assert_eq!(seen(&h), ["Trouble 6", "Trouble 5", "Trouble 4"]);
    says(&h, "and 3 more warnings");
    h.get_all_by_label("Dismiss").next().unwrap().click();
    h.run_steps(3);
    assert_eq!(seen(&h), ["Trouble 5", "Trouble 4", "Trouble 3"]);
    click(&mut h, "Dismiss all");
    assert!(seen(&h).is_empty() && w!(h).orders.alarms.is_empty());
    // Three alerts at once take one line.
    let tell = |level: f64| Rule { on: true, metric: Metric::Price, above: true, level, act: Act::Tell, lots: 1.0, ..Rule::default() };
    w!(h).eng.set_rules(vec![tell(1.0), tell(2.0), tell(3.0)]);
    run(&mut h, 3.0);
    assert_eq!(w!(h).eng.log.iter().filter(|n| n.alert.is_some()).count(), 3);
    assert_eq!(h.get_all_by_label("Dismiss").count(), 1);
    click(&mut h, "and 2 more");
    assert_eq!(h.state().tab, Tab::Alerts);
    click(&mut h, "Dismiss");
    assert_eq!(h.query_all_by_label("Dismiss").count(), 0);
}

#[test]
fn what_the_keyboard_is_on_comes_into_view() {
    let small = [1180.0, 760.0];
    let mut h = open(small, 1);
    for i in 1..=6 {
        w!(h).orders.warn(format!("Trouble {i}"), Until::Read);
    }
    h.run_steps(2);
    let place = |h: &H, s: &str| h.get_by_label_contains(s).rect();
    let last = "How to sell big (Almgren-Chriss)";
    assert!(place(&h, last).bottom() > small[1], "the page is taller than the window: {}", place(&h, last));
    h.get_by_label_contains(last).focus();
    h.run_steps(30);
    let r = place(&h, last);
    assert!(r.bottom() <= small[1] && r.top() > 50.0, "{r}");
    // On the page with all the claims too.
    let mut h = open(small, 1);
    tab(&mut h, Tab::Real);
    let claim = h.state().lab.real.sections.last().unwrap().rows.last().unwrap().claim.clone();
    assert!(place(&h, &claim).top() > small[1]);
    h.get_by_label_contains(&claim).focus();
    h.run_steps(30);
    let r = place(&h, &claim);
    assert!(r.bottom() <= small[1] && r.top() > 50.0, "{r}");
}

#[test]
fn a_day_that_is_over_is_played_again() {
    let mut h = open(SIZE, 9);
    let start = w!(h).eng.now;
    run(&mut h, 30000.0);
    says(&h, "The day is over");
    assert!(h.query_by_label("Pause").is_none());
    let end = w!(h).eng.mid();
    click(&mut h, "Play it again");
    assert!(h.query_by_label("The day is over").is_none());
    {
        let w = w!(h);
        assert!(!w.over && w.eng.now < start + 60, "{}", w.eng.now);
    }
    // The same day again, to the same end.
    run(&mut h, 30000.0);
    assert!(w!(h).over && w!(h).eng.mid() == end);
}

/// Every page fits beside its side column, whether that needs a scroll bar or not.
#[test]
fn nothing_runs_under_the_side_column() {
    const RAIL: f32 = northbook::ui::theme::RAIL;
    let check = |h: &H, name: &str, size: [f32; 2]| {
        let edge = size[0] - RAIL;
        for n in h.query_all_by(|_| true) {
            let a = n.accesskit_node();
            let (Some(b), Some(s)) = (a.bounding_box(), a.label().or(a.value())) else { continue };
            let r = Rect::from_x_y_ranges(b.x0 as f32..=b.x1 as f32, b.y0 as f32..=b.y1 as f32);
            // What reaches from side to side is above the page.
            let across = r.top() < 50.0 || r.right() > size[0] - 40.0;
            assert!(across || r.left() >= edge || r.right() <= edge - 17.0, "{name} at {size:?}: {s} reaches {}, and the page ends at {}", r.right(), edge - 18.0);
        }
    };
    for size in [[1180.0, 760.0], SIZE] {
        let mut h = open(size, 1);
        run(&mut h, 1500.0);
        for (i, m) in northbook::ui::tiles::MODELS.iter().enumerate() {
            h.state_mut().desk.pick = Some(i);
            h.run_steps(4);
            check(&h, m.job, size);
        }
        h.state_mut().desk.pick = None;
        for t in [Tab::Desk, Tab::Ideas, Tab::Execution, Tab::Costs, Tab::Orders] {
            tab(&mut h, t);
            h.run_steps(4);
            check(&h, &format!("{t:?}"), size);
        }
        w!(h).orders.route = Route::Ask;
        w!(h).orders.with.options = true;
        asked(&mut h, &[3.0, 4.0]);
        h.run_steps(4);
        check(&h, "orders waiting", size);
    }
}
