//! The Rust port against numbers written by the Python lab (tests/export_parity.py).

use northbook::engine::{Engine, Maker};
use northbook::exec::{self, Plan};
use northbook::lab::{Judge, Lab};
use northbook::models::schedule;
use northbook::rules::Fees;
use northbook::sim::{Shock, Sim};
use serde_json::Value;
use std::sync::Arc;

fn refs() -> Value {
    serde_json::from_slice(include_bytes!("parity.json")).unwrap()
}
fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(f64::NAN)
}
fn fs(v: &Value) -> Vec<f64> {
    v.as_array().unwrap().iter().flat_map(|q| if q.is_array() { fs(q) } else { vec![f(q)] }).collect()
}

/// Feed a simulated session to the engine as a data vendor would: the trade, then the quote it leaves.
fn play(seed: u32, t_end: f64, mut at: impl FnMut(&Engine)) -> Engine {
    let mut s = Sim::new(t_end, seed, 1.0, Shock::NONE);
    let mut e = Engine::new(Maker::default(), vec![], 10000.0);
    let mut old = None;
    while let Some(v) = s.next(None) {
        let b = old.unwrap_or(v.book);
        if v.kind <= 1 {
            e.trade(v.t, if v.kind == 0 { b.pa } else { b.pb }, v.size);
        }
        e.quote(v.t, v.book);
        old = Some(v.book);
        at(&e);
    }
    e
}

#[test]
fn simulator_matches_event_for_event() {
    for t in refs()["tapes"].as_array().unwrap() {
        let shock = if t["shock"].is_null() { Shock::NONE } else { Shock::liquidity(600.0, 300.0) };
        let mut s = Sim::new(f(&t["T"]), f(&t["seed"]) as u32, f(&t["coupling"]), shock);
        let orders: Vec<Vec<f64>> = t["orders"].as_array().unwrap().iter().map(fs).collect();
        let (at, rows) = (fs(&t["at"]), t["rows"].as_array().unwrap());
        let (mut n, mut k, mut j) = (0usize, 0, 0);
        while let Some(e) = s.next(orders.get(j).map(|o| (o[0], o[1]))) {
            if let Some(px) = e.own {
                let want = fs(&t["fills"][j]);
                assert!((px - want[1]).abs() < 1e-9 && e.size == want[0], "fill {j}: {px} {want:?}");
                j += 1;
            }
            if k < at.len() && at[k] as usize == n {
                let r = fs(&rows[k]);
                let got = [e.t, e.kind as f64, e.book.pb, e.book.qb, e.book.pa, e.book.qa, e.size, e.fair, e.regime as f64];
                for (a, b) in got.iter().zip(&r) {
                    assert!((a - b).abs() < 1e-6, "event {n}: {got:?} vs {r:?}");
                }
                k += 1;
            }
            n += 1;
        }
        assert_eq!((n, k, j), (f(&t["n"]) as usize, at.len(), orders.len()));
    }
}

#[test]
fn fees_match() {
    for r in refs()["fees"].as_array().unwrap() {
        let fee = Fees { tiered: r[0].as_bool().unwrap(), venue: 0.0030 };
        let got = fee.order(f(&r[1]), f(&r[2]), r[3].as_bool().unwrap(), true);
        assert!((got - f(&r[4])).abs() < 1e-9, "{r}: {got}");
    }
}

#[test]
fn engine_matches() {
    let r = refs();
    let runs = r["live"].as_array().unwrap();
    let show = std::env::var("SHOW").is_ok();
    let bad: Vec<String> = std::thread::scope(|sc| {
        let hs: Vec<_> = runs
            .iter()
            .map(|run| {
                sc.spawn(move || {
                    let mut left: Vec<&Value> = run["snaps"].as_array().unwrap().iter().collect();
                    left.reverse();
                    let mut bad = vec![];
                    let mut chk = |t: usize, what: &str, got: Vec<f64>, want: Vec<f64>, abs: f64, rel: f64| {
                        for (i, (a, b)) in got.iter().zip(&want).enumerate() {
                            if !((a - b).abs() <= abs + rel * b.abs()) {
                                bad.push(format!("seed {} t {t} {what}[{i}]: {a:.6} vs {b:.6}", run["seed"]));
                            }
                        }
                        assert_eq!(got.len(), want.len(), "{what}");
                    };
                    play(f(&run["seed"]) as u32, f(&run["T"]), |e| {
                        let Some(s) = left.last() else { return };
                        if e.now < f(&s["t"]) as usize || !e.ready() {
                            return;
                        }
                        let t = e.now;
                        let w = |k: &str| fs(&Value::Array(vec![s[k].clone()]));
                        let (g, h, m, l) = (e.garch.as_ref().unwrap(), e.hawkes.as_ref().unwrap(), e.hmm.as_ref().unwrap(), e.level.as_ref().unwrap());
                        chk(t, "ofi", vec![e.ofi.b, e.ofi.se, e.ofi.r2, e.ofi_next.r2], w("ofi"), 1e-9, 1e-7);
                        chk(t, "kyle", vec![e.kyle.b, e.kyle.se, e.kyle.r2], w("kyle"), 1e-9, 1e-7);
                        chk(t, "k", vec![e.k], w("k"), 1e-9, 1e-7);
                        chk(t, "level", vec![l.steady_gain()], vec![northbook::models::Level { q: f(&s["level"][0]), r: f(&s["level"][1]) }.steady_gain()], 0.003, 0.0);
                        chk(t, "x", vec![e.x], w("x"), 0.02, 0.0);
                        chk(t, "hawkes", vec![h.branching(), e.hawkes_fit.0], fs(&s["hawkes"])[7..].to_vec(), 0.01, 0.0);
                        chk(t, "hawkes mu", h.mu.to_vec(), fs(&s["hawkes"])[..2].to_vec(), 0.005, 0.0);
                        chk(t, "hawkes beta", vec![h.beta], vec![fs(&s["hawkes"])[6]], 0.0, 0.03);
                        chk(t, "garch sd", vec![e.var.sqrt()], vec![f(&s["var"]).sqrt()], 0.0, 0.01);
                        chk(t, "garch ab", vec![g.alpha, g.beta], fs(&s["garch"])[1..3].to_vec(), 0.02, 0.0);
                        chk(t, "hmm mu", m.mu.to_vec(), fs(&s["hmm"])[..3].to_vec(), 0.02, 0.0);
                        chk(t, "state", e.state.to_vec(), w("state"), 0.01, 0.0);
                        chk(t, "w", e.w[e.fit()].to_vec(), w("w"), 0.02, 0.02);
                        chk(t, "r2", vec![e.explained()], w("r2"), 0.002, 0.0);
                        chk(t, "es", vec![e.tail.as_ref().unwrap().es], w("es"), 5.0 * f(&s["es_se"]), 0.02);
                        // Both makers' limits come from random paths, so their positions can differ a little. Their prices are compared as if they held nothing.
                        let flat = |r: f64, q: f64, var: f64| r + q / 3.0 * 0.01 * var / 30.0 * 600.0;
                        let (q, held) = (fs(&s["quotes"]), fs(&s["maker"])[0]);
                        chk(t, "quotes", vec![flat(e.quotes.r, e.mine.q, e.var), e.quotes.half, e.quotes.alpha], vec![flat(q[0], held, f(&s["var"])), q[3], q[4]], 0.06, 0.0);
                        chk(t, "sale", { let a = e.sale.as_ref().unwrap(); vec![a.x, a.sold, a.plan.cost, a.plan.sd] }, [0, 1, 3, 4].map(|i| fs(&s["sale"])[i]).to_vec(), 1e-6, 0.02);
                        if show {
                            println!("seed {} t {t} maker q {} fills {} net {:.1} | py {:?} | cap {:.2} py {:.2}", run["seed"], e.mine.q, e.mine.fills.len(), e.mine.net(e.mid()), fs(&s["maker"]), e.cap, f(&s["cap"]));
                        }
                        let q = fs(&s["maker"]);
                        chk(t, "fills", vec![e.mine.fills.len() as f64], vec![q[3]], 3.0, 0.08);
                        chk(t, "edge", vec![e.edge.m, e.edge.scale(), e.edge.p_positive()], fs(&s["edge"])[..2].iter().chain([&f(&s["edge"][3])]).copied().collect(), 0.05, 0.0);
                        left.pop();
                    });
                    assert!(left.is_empty());
                    bad
                })
            })
            .collect();
        hs.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    assert!(bad.is_empty(), "{} differences\n{}", bad.len(), bad.join("\n"));
}

/// Block trades agreed elsewhere are reported at prices the market never saw. They must change nothing.
#[test]
fn a_trade_far_from_the_quote_is_left_out() {
    let clean = play(7, 4000.0, |_| ());
    let mut s = Sim::new(4000.0, 7, 1.0, Shock::NONE);
    let mut e = Engine::new(Maker::default(), vec![], 10000.0);
    let (mut old, mut next, mut n) = (None, 60.0, 0);
    while let Some(v) = s.next(None) {
        let b = old.unwrap_or(v.book);
        if v.t > next {
            // 0.11% to 11% away, to either side, as on the recorded days.
            let far = b.mid() * [0.0011, 0.005, 0.02, 0.11][n % 4];
            e.trade(v.t, if n % 3 == 0 { b.pb - far } else { b.pa + far }, 5000.0);
            (next, n) = (next + 7.0, n + 1);
        }
        if v.kind <= 1 {
            e.trade(v.t, if v.kind == 0 { b.pa } else { b.pb }, v.size);
        }
        e.quote(v.t, v.book);
        old = Some(v.book);
    }
    assert!(n > 500);
    let all = |e: &Engine| [e.h.alpha.tail(1000), e.h.level.tail(1000), e.h.flow.tail(1000), e.h.net.tail(1000), e.h.lb.tail(1000)].concat();
    assert!(all(&clean).iter().zip(&all(&e)).all(|(a, b)| a == b || a.is_nan() && b.is_nan()));
    assert!(all(&clean).iter().any(|a| *a != 0.0));
}

/// The lab with each day's returns, or none where they have not been made.
fn daily() -> Option<Lab> {
    let f = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../data/returns.bin");
    if !f.exists() {
        println!("skipped: data/returns.bin is made from your own prices, see the README");
        return None;
    }
    let l = Lab::load(Some(&f));
    assert!(l.daily, "data/returns.bin does not belong to app/assets/lab.json");
    Some(l)
}

#[test]
fn official_rules_give_the_registered_verdicts() {
    // Without the returns the lab's own results stand in for them.
    let bare = Lab::load(None);
    assert!(!bare.daily && bare.curve(0, &bare.official()).is_empty());
    registered(&bare);
    assert!(bare.judge(&Judge { luck: 0.5, regimes: 0, pbo: 1.0, ..bare.official() }).rows.iter().filter(|r| r.pass).count() > 1);
    if let Some(l) = daily() {
        registered(&l);
    }
}

#[test]
fn the_finding_counts_the_verdicts() {
    let mut l = Lab::load(None);
    let say = |l: &mut Lab, v: [&str; 3]| {
        let vault = l.ideas.iter().find_map(|i| i.official.vault.clone());
        for (i, v) in l.ideas.iter_mut().zip(v.into_iter().chain(std::iter::repeat("rejected"))) {
            (i.official.verdict, i.official.vault) = (v.into(), if v == "rejected" { None } else { vault.clone() });
        }
        for i in l.ideas.iter_mut().skip(3) {
            (i.official.verdict, i.official.vault) = ("rejected".into(), None);
        }
        l.finding()
    };
    assert_eq!(l.finding(), "One of 31 ideas passed research. None survived the held-back years.");
    assert_eq!(say(&mut l, ["failed vault", "accepted", "failed vault"]), "3 of 31 ideas passed research. One survived the held-back years.");
    assert_eq!(say(&mut l, ["accepted", "rejected", "accepted"]), "2 of 31 ideas passed research. 2 survived the held-back years.");
    assert_eq!(say(&mut l, ["rejected"; 3]), "None of 31 ideas passed research.");
}

#[test]
fn returns_of_another_run_are_not_used() {
    let Some(l) = daily() else { return };
    let n = 8 * (l.dates.len() + l.ideas.iter().map(|i| 2 * i.days).sum::<usize>()) + l.split - l.start;
    let f = std::env::temp_dir().join(format!("northbook-returns-{}.bin", std::process::id()));
    for size in [n, n - 1, 0] {
        std::fs::write(&f, vec![0u8; size]).unwrap();
        assert!(!Lab::load(Some(&f)).daily, "{size}");
    }
    std::fs::remove_file(f).unwrap();
}

fn registered(l: &Lab) {
    let v = l.judge(&l.official());
    for (r, i) in v.rows.iter().zip(&l.ideas) {
        let o = &i.official;
        for (what, a, b, tol) in [("sharpe", r.sharpe, o.sharpe, 1e-6), ("luck", r.luck, o.beats_luck, 0.006), ("double", r.double, o.double_cost, 1e-6), ("cost", r.cost_year, o.cost_year, 1e-9)] {
            assert!((a - b).abs() < tol, "{} {what}: {a} vs {b}", i.id);
        }
        assert_eq!(r.regimes, o.regimes, "{} regimes", i.id);
        assert_eq!(r.pass, o.verdict.to_lowercase().starts_with("pass") || i.official.vault.is_some(), "{} {}", i.id, o.verdict);
    }
    assert!((v.pbo - l.pbo).abs() < 0.005, "pbo {} vs {}", v.pbo, l.pbo);
}

#[test]
fn held_back_years_are_only_there_for_ideas_that_passed() {
    let Some(l) = daily() else { return };
    for i in &l.ideas {
        assert_eq!(i.days > l.split, i.official.vault.is_some(), "{}", i.id);
        assert_eq!(i.gross.len(), i.days);
    }
}

#[test]
fn schedule_matches() {
    let r = refs();
    let s = schedule(600.0, 1200.0, 40, 3.3466, 2.4979, 2.0);
    for (a, b) in s.hold.iter().zip(fs(&r["schedule"]["hold"])) {
        assert!((a - b).abs() < 0.02, "{a} {b}");
    }
    assert!((s.cost / f(&r["schedule"]["cost"]) - 1.0).abs() < 1e-3 && (s.sd / f(&r["schedule"]["sd"]) - 1.0).abs() < 1e-3);
}

#[test]
fn execution_study_matches() {
    let l = Lab::load(None);
    let e = &l.exec;
    for (shock, want) in [(false, &e.normal), (true, &e.shock)] {
        let (tx, rx) = std::sync::mpsc::channel();
        let p = Plan { lots: 600.0, minutes: 20.0, urgency: 2.0, shock, runs: 400 };
        exec::run(p, e.sigma, e.eta, Arc::new(exec::Job::default()), tx, || ());
        let (_, got) = rx.recv().unwrap();
        for (a, b) in got.iter().zip(want) {
            println!("{shock} {:20} {:9.1} ± {:5.1} sd {:7.1} es {:8.1} | {:9.1} ± {:5.1} sd {:7.1} es {:8.1}", b.name, a.mean, a.se, a.sd, a.worst, b.mean, b.se, b.sd, b.es);
            assert!((a.mean - b.mean).abs() < 0.02 * b.mean.abs() + 1.0 && (a.sd / b.sd - 1.0).abs() < 0.01 && (a.worst / b.es - 1.0).abs() < 0.01);
        }
    }
}

/// Orders to expect in the next seconds, against the same rates followed in small steps.
#[test]
fn hawkes_expects_what_small_steps_give() {
    use northbook::models::Hawkes;
    for (al, beta) in [([[0.5, 0.2], [0.1, 0.4]], 1.0), ([[0.0, 0.0], [0.0, 0.0]], 3.0), ([[0.9, 0.3], [0.3, 0.9]], 1.2), ([[0.3, 0.0], [0.0, 0.3]], 0.3), ([[2.0, 1.0], [0.5, 3.0]], 20.0)] {
        let h = Hawkes { mu: [0.2, 0.1], al, beta, nll: 0.0 };
        for t in [0.5, 1.0, 10.0] {
            let (mut l, mut n) = ([2.0, 0.3], [0.0; 2]);
            let dt = t / 200_000.0;
            for _ in 0..200_000 {
                let k: [f64; 2] = std::array::from_fn(|i| beta * (h.mu[i] - l[i]) + al[i][0] * l[0] + al[i][1] * l[1]);
                for i in 0..2 {
                    n[i] += dt * (l[i] + 0.5 * dt * k[i]);
                    l[i] += dt * k[i];
                }
            }
            let e = h.expected([2.0, 0.3], t);
            assert!((0..2).all(|i| (e[i] - n[i]).abs() < 1e-3 * n[i].max(1.0)), "{al:?} {beta} {t}: {e:?} {n:?}");
        }
    }
    // A rate that fades within a thousandth of a second must not blow up.
    let h = Hawkes { mu: [0.02, 0.02], al: [[1000.0, 0.0], [10.0, 3000.0]], beta: 22026.0, nll: 0.0 };
    let e = h.expected([0.02, 0.02], 1.0);
    assert!(e.iter().all(|v| (0.02..0.05).contains(v)), "{e:?}");
}
