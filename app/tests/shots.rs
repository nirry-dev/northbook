//! Renders every page to target/shots for a person to look at. Run with --ignored.

mod common;
use common::*;
use northbook::ui::Tab;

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
    std::thread::scope(|s| {
        for (name, size) in [("small", [1180.0, 760.0]), ("large", [1920.0, 1040.0])] {
            let dir = &dir;
            s.spawn(move || {
                let mut h = open(size, 7);
                run(&mut h, 900.0);
                h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
            });
        }
        for (name, f) in jobs.iter().filter(|j| only.is_empty() || only.split(',').any(|o| o == j.0)) {
            let dir = &dir;
            s.spawn(move || {
                let mut h = open([1440.0, 900.0], 2082);
                run(&mut h, 1500.0);
                f(&mut h);
                h.run_steps(3);
                h.render().unwrap().save(dir.join(format!("{name}.png"))).unwrap();
            });
        }
    });
}
