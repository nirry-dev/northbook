//! Odd market data, and the IBKR connection over a real socket to the stand-in gateway.

mod common;
use common::*;
use northbook::engine::{Act, Engine, Fired, Maker};
use northbook::feed::{self, Link, Source, World};
use northbook::mt::Mt;
use northbook::orders::{Route, State};
use northbook::sim::Book;
use northbook::ui::Tab;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Put an engine with its own history on the desk and draw every view of it.
fn draw_all(e: Engine) {
    let mut h = open([1440.0, 900.0], 1);
    {
        let mut w = h.state().world.lock().unwrap();
        w.eng = e;
        w.src = Source::Ib { symbol: "TEST".into(), stand_in: false };
    }
    h.run_steps(2);
    for i in 0..10 {
        h.state_mut().desk.pick = Some(i);
        h.run_steps(2);
    }
    tab(&mut h, Tab::Alerts);
}

#[test]
fn a_closed_market_breaks_nothing() {
    let mut e = Engine::new(Maker::default(), vec![], 68000.0);
    e.quote(0.0, Book { pb: 68000.0, qb: 0.0, pa: 68004.0, qa: 0.0 });
    e.advance(4000.0);
    assert!(e.ready() && e.quotes.r.is_finite() && e.cap.is_finite() && e.quotes.alpha.is_finite());
    draw_all(e);
}

#[test]
fn a_thin_market_breaks_nothing() {
    let (mut e, mut r) = (Engine::new(Maker::default(), vec![], 1234.5), Mt::new(4));
    let mut m = 1234.0;
    for t in 0..4000 {
        if t % 37 == 0 {
            m += (3.0 * r.normal()).round();
            e.quote(t as f64, Book { pb: m, qb: 0.4, pa: m + 1.0 + r.below(9) as f64, qa: 2.0 });
        }
        if t % 211 == 0 {
            e.trade(t as f64 + 0.5, m, 0.01);
        }
    }
    assert!(e.ready() && e.hawkes.is_none() && e.quotes.r.is_finite());
    draw_all(e);
}

struct Gateway(Child, u16);
impl Gateway {
    fn start(port: u16, speed: &str) -> Gateway {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let c = Command::new(root.join(".venv/Scripts/python.exe")).args(["-m", "northbook.ibkr.fakegateway", "--port", &port.to_string(), "--speed", speed]).current_dir(root).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let t = Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(t.elapsed().as_secs() < 20, "the stand-in gateway did not start");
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

fn until(w: &Mutex<World>, secs: u64, what: &str, f: impl Fn(&World) -> bool) {
    let t = Instant::now();
    while !f(&w.lock().unwrap()) {
        assert!(t.elapsed().as_secs() < secs, "{what}: {:?}", w.lock().unwrap().link);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Needs the lab's Python environment: `cargo test --test feed -- --ignored`
#[test]
#[ignore]
fn ibkr_connection() {
    let g = Gateway::start(4911, "60");
    let w = Arc::new(Mutex::new(World::new(1, Maker::default(), vec![])));
    w.lock().unwrap().pace = 60.0;
    // Canadian listings and unknown symbols are refused before any price request.
    for (sym, why) in [("DLR.U", "US listings only"), ("NOPE", "")] {
        feed::connect(w.clone(), g.1, sym.into(), || ());
        until(&w, 15, sym, |w| matches!(&w.link, Link::Failed(s) if s.contains(why)));
        println!("{sym}: {:?}", w.lock().unwrap().link);
        assert_eq!(w.lock().unwrap().src, Source::Sim);
    }
    feed::connect(w.clone(), g.1, "SPY".into(), || ());
    until(&w, 15, "quotes", |w| w.link == Link::Live);
    assert_eq!(w.lock().unwrap().src, Source::Ib { symbol: "SPY".into(), stand_in: true });
    until(&w, 25, "trades", |w| w.eng.signed > 200);
    until(&w, 50, "first fit", |w| w.eng.ready());
    {
        let mut w = w.lock().unwrap();
        let mid = w.eng.mid();
        w.order(2.0);
        assert_eq!(w.eng.you.q, 2.0);
        println!("mid {mid}, {} trades, order flow R2 {:.2}, Kyle {:.3}, k {:.2}", w.eng.signed, w.eng.ofi.r2, w.eng.kyle.b, w.eng.k);
        // Trades are signed against the quote before them; if they were matched to the wrong quote these collapse.
        assert!(w.eng.ofi.r2 > 0.4 && w.eng.kyle.b > 0.02);
    }
    // The gateway goes just as a signal starts waiting for a better moment, with the forecast well against it.
    let mut desk = loop {
        let now = w.lock().unwrap();
        if now.eng.quotes.alpha.abs() > 0.3 {
            break now;
        }
        drop(now);
        std::thread::sleep(Duration::from_millis(5));
    };
    (desk.orders.route, desk.orders.with.wait) = (Route::Practice, true);
    let act = if desk.eng.quotes.alpha > 0.0 { Act::Sell } else { Act::Buy };
    desk.eng.fired.push(Fired { act, lots: 1.0, why: "test".into() });
    drop(g);
    drop(desk);
    until(&w, 10, "disconnect", |w| matches!(&w.link, Link::Failed(s) if s.contains("connection to IBKR was lost")));
    {
        let w = w.lock().unwrap();
        let q = w.orders.list.last().expect("a record of the signal");
        assert_eq!((q.state, q.note.as_str(), w.later()), (State::Skipped, "Its prices stopped while it waited for a better moment", None));
    }
    println!("after the gateway stopped: {:?}", w.lock().unwrap().link);
    w.lock().unwrap().new_day(3);
    w.lock().unwrap().warm_up();
    assert_eq!((w.lock().unwrap().src.clone(), true), (Source::Sim, true));
}
