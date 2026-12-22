//! The live desk: one large chart, the ten models under it, and the two things you control beside it.

use super::plot::*;
use super::theme::*;
use super::tiles;
use crate::engine::{Engine, Maker, PARENT, likeliest};
use crate::feed::{FIRST, Link, Source, World};
use crate::fmt::*;
use crate::lab::{Real, Tuned};
use crate::tape;
use eframe::egui::{self, *};
use std::path::PathBuf;

pub struct Desk {
    /// The open model, or none for the market chart.
    pub pick: Option<usize>,
    pub window: usize,
    pub lots: f64,
    pub connect: bool,
    /// Recorded days on this computer, looked up when the dialog opens.
    tapes: Option<Vec<(PathBuf, tape::Head)>>,
    day: String,
    symbol: String,
    bad: String,
}

impl Default for Desk {
    fn default() -> Self {
        Desk { pick: None, window: 900, lots: 5.0, connect: false, tapes: None, day: String::new(), symbol: "SPY".into(), bad: String::new() }
    }
}

pub fn time_ticks(clock0: f64, a: f64, b: f64, n: f64) -> Vec<f64> {
    let s = [5.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 900.0, 1800.0, 3600.0, 7200.0].into_iter().find(|s| (b - a) / s <= n && (*s >= 60.0 || b - a < 180.0)).unwrap_or(14400.0);
    let mut v = ((a + clock0) / s).ceil() * s;
    let mut out = vec![];
    while v <= b + clock0 {
        out.push(v - clock0);
        v += s;
    }
    out
}

pub fn time_label(clock0: f64, a: f64, b: f64) -> impl Fn(f64) -> String {
    let fine = b - a < 180.0;
    move |v| if fine { clock(v + clock0) } else { hour(v + clock0) }
}

pub fn show(ui: &mut Ui, w: &mut World, d: &mut Desk, port: &mut u16, real: &Real) {
    rail(ui, "desk-rail", |ui| {
        practice(ui, w, d);
        rule(ui);
        maker(ui, w, &real.tuned);
    });
    CentralPanel::no_frame().show(ui, |ui| {
        // In a low window, or under a stack of warnings, there is more than fits.
        ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            wide(ui, |ui| {
                transport(ui, w, d);
                ui.add_space(6.0);
                if !w.eng.ready() {
                    return warming(ui, w);
                }
                let tiles_h = 256.0;
                let main_h = (ui.available_height() - tiles_h - 26.0).max(240.0);
                ui.allocate_ui_with_layout(vec2(ui.available_width(), main_h), Layout::top_down(Align::Min), |ui| {
                    ui.set_min_height(main_h);
                    match d.pick {
                        Some(i) => tiles::open(ui, w, d, &real.tiles[i], i),
                        None => market(ui, w, d, main_h),
                    }
                });
                ui.add_space(10.0);
                tiles::strip(ui, w, d, &real.tiles, tiles_h);
            });
            follow(ui);
        });
    });
    if d.connect {
        connect(ui, w, d, port);
    }
}

fn transport(ui: &mut Ui, w: &mut World, d: &mut Desk) {
    let sim = w.src == Source::Sim;
    ui.horizontal(|ui| {
        if w.over {
            ui.label(RichText::new("The day is over").font(strong(14.5)));
            if primary(ui, "Play it again").clicked() {
                w.play_again();
            }
        } else if !w.src.live() {
            let label = if w.play { "Pause" } else { "Play" };
            let b = Button::new(RichText::new(label).font(strong(14.5))).min_size(vec2(70.0, 30.0));
            if ui.add_enabled(w.eng.ready(), b).on_hover_text("Space").clicked() {
                w.play = !w.play;
            }
            choose(ui, &mut w.speed, &[(1.0, "1×"), (10.0, "10×"), (60.0, "60×"), (300.0, "300×")]);
        }
        if w.over || !w.src.live() {
            ui.add_space(6.0);
        }
        ui.label(RichText::new(clock(w.clock0 + w.eng.now as f64)).font(strong(17.0))).on_hover_text(if matches!(w.src, Source::Sim) { "The simulated market's time" } else { "New York time" });
        if w.eng.ready() {
            let s = w.eng.state;
            let i = likeliest(&s);
            let (r, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
            ui.painter().rect_filled(r, 2.0, REGIME[i]);
            ui.label(format!("{}, {} sure", STATES[i], pct(s[i], 0))).on_hover_text("What the hidden Markov model makes of the last minutes");
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Prices").on_hover_text("Choose where prices come from").clicked() {
                d.connect = true;
            }
            if sim {
                if ui.button("New day").on_hover_text("Start another simulated day. Your settings stay").clicked() {
                    w.new_day(w.seed.wrapping_mul(1103515245).wrapping_add(12345) % 100_000);
                }
                let on = w.shocked();
                let b = Button::new(if on { "Shock running" } else { "Shock the market" });
                if ui.add_enabled(!on && !w.over && w.eng.ready(), b).on_hover_text("Take away 80% of resting orders for five minutes and send in sellers").clicked() {
                    w.shock();
                }
            }
        });
    });
}

pub const STATES: [&str; 3] = ["Calm", "Active", "Stress"];

fn warming(ui: &mut Ui, w: &World) {
    ui.add_space(ui.available_height() * 0.3);
    ui.vertical_centered(|ui| {
        let live = w.src.live();
        let off = live && (w.link != Link::Live || w.shut);
        if live && !off && w.eng.book.is_some() {
            ui.label(head(format!("{} {}", w.src.symbol(), price(w.eng.mid(), 2)), 30.0));
            ui.add_space(4.0);
        }
        ui.label(head(match (live, off) { (true, true) if w.shut => "The market is closed", (true, true) => "No live prices", (true, _) => "Collecting prices for the first fit", _ => "Running the first half hour" }, 22.0));
        ui.add_space(4.0);
        ui.label(dim(if off {
            "The models start once prices come.".to_string()
        } else if live {
            format!("The models need {FIRST} minutes of prices. {} minutes in.", w.eng.now / 60)
        } else {
            format!("The models need {FIRST} minutes of prices before they say anything.")
        }));
        ui.add_space(12.0);
        ui.visuals_mut().extreme_bg_color = LINE;
        ui.add(ProgressBar::new(w.warm()).desired_width(340.0).desired_height(6.0).fill(TEAL));
    });
}

/// The forecast now, and how well it has done so far today: in full, and for a narrow window.
fn forecast(e: &Engine) -> [String; 2] {
    let now = signed(e.quotes.alpha, 1);
    let (long, short) = match e.scored {
        ..1800 => ("Too early to say how good it is".to_string(), "Too early to judge".into()),
        _ if e.explained() > 0.0 => (format!("So far it explained {} of the moves", pct(e.explained(), 1)), format!("So far it explained {}", pct(e.explained(), 1))),
        _ => ("So far it did worse than expecting no change".into(), "So far of no use".into()),
    };
    [format!("Forecast for the next 30 seconds: {now}¢. {long}"), format!("Next 30 seconds: {now}¢. {short}")]
}

/// Why the price on the chart is not the market's now, or none.
fn stale(w: &World) -> Option<&'static str> {
    match w.src.live() {
        true if w.link != Link::Live => Some("No live prices. This is the last one"),
        true if w.shut => Some("The market is closed. This is its last price"),
        true if w.silence().is_some() => Some("No new price is coming in. This is the last one"),
        _ => None,
    }
}

const LINES: [(&str, Color32); 4] = [("Price", INK), ("Estimated fair value", INDIGO), ("Your maker's quotes", TEAL), ("▲▼ Your buys and sells", DIM)];

fn market(ui: &mut Ui, w: &World, d: &mut Desk, height: f32) {
    let e = &w.eng;
    let mut on = vec![];
    ui.horizontal(|ui| {
        let name = match &w.src {
            Source::Sim => "Simulated stock".to_string(),
            Source::Tape { symbol, .. } | Source::Ib { symbol, .. } => symbol.clone(),
        };
        ui.label(head(name, 22.0));
        ui.label(RichText::new(price(e.mid(), 3)).font(strong(22.0)));
        ui.add_space(10.0);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            choose(ui, &mut d.window, &[(3600, "1 h"), (1800, "30 min"), (900, "15 min"), (300, "5 min")]);
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                if let Some(s) = stale(w) {
                    return ui.add(Label::new(RichText::new(s).font(body(13.0))).truncate());
                }
                let [long, short] = forecast(e);
                let fits = ui.painter().layout_no_wrap(long.clone(), body(13.0), DIM).size().x <= ui.available_width();
                ui.add(Label::new(small(if fits { &long } else { &short })).truncate()).on_hover_text(long)
            });
        });
    });
    ui.horizontal(|ui| {
        on = legend(ui, "market", &LINES);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            // The strip under the chart.
            for (s, c) in STATES.iter().zip(REGIME).rev() {
                ui.label(small(*s));
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 5.0), Sense::hover());
                ui.painter().rect_filled(r, 0.0, c);
            }
        });
    });
    let n = d.window.min(e.h.mid.len());
    let (x0, x1) = ((e.now - n + 1) as f64, e.now as f64 + n as f64 * 0.012);
    let xs = |i: usize| x0 + i as f64;
    let (mid, lvl, band, bid, ask) = (e.h.mid.tail(n), e.h.level.tail(n), e.h.band.tail(n), e.h.bid.tail(n), e.h.ask.tail(n));
    let width = ui.available_width();
    let low = (0.28 * height).clamp(84.0, 116.0);
    let h1 = (height - low - 114.0).max(90.0);
    let y = span(mid.iter().chain(&lvl), 0.12);
    let y = at_least(y, 6.0);
    let text = format!("Price over the last {} minutes, now {}", n / 60, price(e.mid(), 2));
    let g = plot(ui, vec2(width, h1), [58.0, 10.0, 6.0, 10.0], (x0, x1), y, &text);
    g.grid_y(5, dollars);
    // The state of the market along the foot of the chart.
    let st = e.reg.len();
    for k in 0..(n / 60 + 1).min(st) {
        let p = e.reg[st - 1 - k];
        let i = likeliest(&p);
        let end = (e.now / 60 * 60) as f64 - 60.0 * k as f64;
        let r = Rect::from_x_y_ranges(g.sx((end - 60.0).max(x0))..=g.sx(end) - 1.0, g.r.bottom() + 3.0..=g.r.bottom() + 8.0);
        if r.width() > 0.0 {
            g.p.rect_filled(r, 0.0, REGIME[i]);
        }
    }
    if on[1] {
        g.band((0..n).map(|i| (xs(i), lvl[i] - band[i], lvl[i] + band[i])), fade(INDIGO, 0.16));
        g.line((0..n).map(|i| (xs(i), lvl[i])), fade(INDIGO, 0.9), 1.5);
    }
    if on[2] {
        for q in [&bid, &ask] {
            g.steps((0..n).map(|i| (xs(i), q[i])), fade(TEAL, 0.6), 1.0);
        }
    }
    if on[0] {
        g.line((0..n).map(|i| (xs(i), mid[i])), INK, 1.6);
    }
    if on[3] {
        for (t, lots, px) in e.you.fills.iter().filter(|f| f.0 >= x0) {
            mark(&g.c, g.at(*t, *px), *lots > 0.0, 1.0);
        }
    }

    // Profit of the three accounts on the same time axis.
    let (net, base, you) = (e.h.net.tail(n), e.h.base.tail(n), e.h.you.tail(n));
    // Options leave no fills on the chart, but every trade leaves a fee.
    let traded = !e.you.fills.is_empty() || e.you.fees != 0.0;
    ui.add_space(2.0);
    let names: &[(&str, Color32)] = &[("Maker, your settings", TEAL), ("Maker, default settings", DIM), ("Your own trades", INDIGO)];
    let mut on2 = vec![];
    ui.horizontal(|ui| {
        ui.label(RichText::new("Profit after fees").font(strong(13.5)));
        ui.add_space(6.0);
        on2 = legend(ui, "profit", if traded { names } else { &names[..2] });
    });
    let zero = [0.0];
    let shown: Vec<&Vec<f64>> = [&net, &base, &you].into_iter().zip(on2.iter()).filter(|q| *q.1).map(|q| q.0).collect();
    let y2 = span(shown.iter().flat_map(|v| v.iter()).chain(&zero), 0.12);
    let y2 = at_least(y2, 10.0);
    let g2 = plot(ui, vec2(width, low), [58.0, 10.0, 4.0, 22.0], (x0, x1), y2, "Profit after fees of your maker, the default maker and your own trades");
    g2.grid_y(3, |v, _| usd(v, 0));
    g2.hline(0.0, EDGE);
    for ((v, c), on) in [(&base, DIM), (&net, TEAL), (&you, INDIGO)].into_iter().zip([1, 0, 2].map(|i| on2.get(i).copied().unwrap_or(false))) {
        if on {
            g2.line((0..n).map(|i| (xs(i), v[i])), c, 1.8);
        }
    }
    g2.grid_x(&time_ticks(w.clock0, x0, x1, 9.0), time_label(w.clock0, x0, x1));
    if let Some(x) = g.hover().or(g2.hover()) {
        let i = ((x - x0).round().max(0.0) as usize).min(n - 1);
        let mut rows = vec![row(&clock(w.clock0 + xs(i)), "".into(), Color32::TRANSPARENT), row("Price", price(mid[i], 3), INK), row("Fair value", price(lvl[i], 3), INDIGO)];
        let back = (e.now / 60).saturating_sub(xs(i).max(1.0) as usize - 1) / 60;
        if let Some(p) = st.checked_sub(1 + back).and_then(|k| e.reg.get(k)) {
            rows.push(row("Market", STATES[likeliest(p)].to_lowercase(), REGIME[likeliest(p)]));
        }
        if bid[i].is_finite() || ask[i].is_finite() {
            rows.push(row("Quotes", format!("{} / {}", num(bid[i] / 100.0, 2), num(ask[i] / 100.0, 2)), TEAL));
        }
        rows.push(row("Maker", usd(net[i], 0), TEAL));
        rows.push(row("Default maker", usd(base[i], 0), DIM));
        if traded {
            rows.push(row("You", usd(you[i], 0), INDIGO));
        }
        g.vline(xs(i), fade(INK, 0.35));
        g2.vline(xs(i), fade(INK, 0.35));
        g.dot(xs(i), mid[i], 3.5, INK);
        if g.hover().is_some() { &g } else { &g2 }.readout(g.sx(xs(i)), &rows);
    }
}

fn maker(ui: &mut Ui, w: &mut World, tuned: &Tuned) {
    let e = &mut w.eng;
    let best = Maker { gamma: tuned.gamma, lots: tuned.lots, ..Maker::default() };
    ui.horizontal(|ui| {
        ui.label(head("Market maker", 17.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(e.maker != Maker::default(), Button::new("Reset")).on_hover_text("Back to the default settings").clicked() {
                e.maker = Maker::default();
            }
            if ui.add_enabled(e.maker != best, Button::new("Tuned")).on_hover_text(&tuned.text).clicked() {
                e.maker = best;
            }
        });
    });
    ui.label(small("It posts a bid and an ask and tries to earn the gap. It only practises. On recorded days it lost money. Change how it behaves and compare it with the defaults on the same market."));
    ui.add_space(4.0);
    let m = &mut e.maker;
    ui.checkbox(&mut m.on, "Quoting");
    ui.add_enabled_ui(m.on, |ui| {
        knob(ui, "Caution about its position", num(m.gamma, 3), "Risk aversion in the Avellaneda-Stoikov model. Higher moves the quotes harder to get back to zero shares", Slider::new(&mut m.gamma, 0.001..=0.1).logarithmic(true));
        knob(ui, "Order size", format!("{} shares", num(100.0 * m.lots, 0)), "Shares in each quote", Slider::new(&mut m.lots, 1.0..=10.0).step_by(1.0));
        knob(ui, "Loss budget", usd(m.budget, 0), "The average loss it accepts in the worst 2.5% of the next 30 minutes. This caps its position, but it always takes one order", Slider::new(&mut m.budget, 50.0..=2000.0).step_by(50.0));
        ui.checkbox(&mut m.forecast, "Lean on the price forecast").on_hover_text("Move both quotes toward where the forecast expects the price to go");
        ui.checkbox(&mut m.gate, "Stand down in stress").on_hover_text("When stress is likelier than not, only quote to close the position");
    });
    let mid = e.mid();
    let (a, b) = (e.mine.net(mid), e.base.net(mid));
    ui.add_space(4.0);
    pair(ui, "Profit, your settings", usd(a, 0), tone(a));
    pair(ui, "Profit, default settings", usd(b, 0), tone(b));
    pair(ui, "Its position", format!("{} shares", num(100.0 * e.mine.q, 0)), INK);
    ui.horizontal(|ui| {
        if ui.add_enabled(e.mine.q.abs() > 1e-9, Button::new("Close its position")).on_hover_text("Sell or buy it back at the current quote").clicked() {
            if let Some(b) = e.book {
                e.mine.flatten(&b);
                e.say("You", "Closed the maker's position at the market".into());
            }
        }
        if ui.button("Start over").on_hover_text("Set both makers back to zero").clicked() {
            e.restart_makers();
        }
    });
}

fn practice(ui: &mut Ui, w: &mut World, d: &mut Desk) {
    ui.label(head("Practice trading", 17.0));
    ui.label(small(match w.src {
        Source::Sim => "Your orders move the simulated market. Nothing is sent to IBKR.",
        Source::Tape { .. } => "Filled inside this app at the recorded quote. Nothing is sent to IBKR.",
        Source::Ib { .. } => "Filled inside this app at the live quote. Nothing is sent to IBKR.",
    }));
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        ui.label("Shares");
        choose(ui, &mut d.lots, &[(1.0, "100"), (5.0, "500"), (20.0, "2,000"), (100.0, "10,000")]);
    });
    let Some(b) = w.eng.book else { return };
    let can = w.tradable();
    let why = if w.over { "The day is over" } else if !w.eng.ready() { "The models are not ready yet" } else if w.waiting() { "Your last order is still being filled" } else { "No price is coming in now" };
    ui.horizontal(|ui| {
        let size = vec2((RAIL - 34.0 - 8.0) / 2.0, 36.0);
        let mut go = |ui: &mut Ui, text: String, c: Color32, lots: f64, key: &str| {
            let b = Button::new(RichText::new(text).font(strong(14.5))).min_size(size).stroke(Stroke::new(1.5, c));
            if ui.add_enabled(can, b).on_hover_text(key).on_disabled_hover_text(why).clicked() {
                w.order(lots);
            }
        };
        go(ui, format!("Buy at {}", price(b.pa, 2)), INDIGO, d.lots, "B");
        go(ui, format!("Sell at {}", price(b.pb, 2)), RED, -d.lots, "S");
    });
    let mid = w.eng.mid();
    let you = &w.eng.you;
    let net = you.net(mid);
    pair(ui, "Your position", format!("{} shares", num(100.0 * you.q, 0)), INK);
    let options: f64 = you.opts.iter().map(|o| o.n).sum();
    if options > 0.0 {
        pair(ui, "Your options", format!("{} worth {}", num(options, 0), usd(you.opt, 0)), INK);
    }
    pair(ui, "Your profit after fees", usd(net, 2), tone(net));
    if let Some(o) = w.last_order {
        let n = 100.0 * o.lots.abs();
        ui.label(small(format!("{} {} at {}. That cost {}, or {}¢ a share, against the mid price.", if o.lots > 0.0 { "Bought" } else { "Sold" }, num(n, 0), price(o.px, 3), usd(o.cost, 2), num(100.0 * o.cost / n, 2))));
    }
    let q = you.q;
    if ui.add_enabled(can && (q != 0.0 || options > 0.0), Button::new("Close your position")).clicked() {
        if q != 0.0 {
            w.order(-q);
        }
        if options > 0.0 {
            w.sell_options();
        }
    }
}

fn connect(ui: &mut Ui, w: &mut World, d: &mut Desk, port: &mut u16) {
    let ctx = ui.ctx().clone();
    let key = Id::unique("symbol");
    let mut sym: String = ctx.data(|q| q.get_temp(key)).unwrap_or("SPY".into());
    let tapes = d.tapes.get_or_insert_with(|| tape::found(tape::folder())).clone();
    let m = modal(&ctx, "connect", 430.0, |ui| {
        ui.label(head("Where prices come from", 20.0));
        ui.add_space(4.0);
        ui.label(dim("Use the built-in simulator, a recorded day, or live ticks from TWS or IB Gateway on this computer. Northbook only connects to paper accounts."));
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let l = ui.label("US stock or fund");
            ui.add(TextEdit::singleline(&mut sym).desired_width(90.0).char_limit(8)).labelled_by(l.id);
        });
        sym = sym.trim_start().to_uppercase();
        ui.horizontal(|ui| {
            ui.label("Connect to");
            choose(ui, port, &super::orders::PORTS);
        });
        ui.add_space(6.0);
        match &w.link {
            Link::Busy(s) => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(s);
                });
            }
            Link::Failed(s) => {
                ui.label(RichText::new(if w.again.is_some() { "Connecting again soon" } else { "Could not connect" }).font(strong(14.5)));
                ui.add(Label::new(s).wrap());
            }
            Link::Live => {
                ui.label(if w.eng.ready() { "Connected.".into() } else { format!("Connected. The models need {FIRST} minutes of prices before the first fit.") });
            }
            Link::Off => {}
        }
        ui.add_space(8.0);
        ui.horizontal(|ui| {
            let busy = matches!(w.link, Link::Busy(_));
            if !busy && primary(ui, if w.link == Link::Live { "Reconnect" } else { "Connect" }).clicked() && !sym.trim().is_empty() {
                w.wish = Some((*port, sym.trim().to_string()));
            }
            if (busy || w.src != Source::Sim) && ui.button("Use the simulator").clicked() {
                d.bad.clear();
                if w.src == Source::Sim { w.disconnect() } else { w.new_day(w.seed) }
                d.connect = false;
            }
            if ui.button("Close").clicked() {
                d.connect = false;
            }
        });
        if tapes.is_empty() {
            return;
        }
        rule(ui);
        ui.label("Or replay a real day");
        ui.horizontal(|ui| {
            let mut days: Vec<&str> = tapes.iter().map(|t| t.1.day.as_str()).collect();
            days.dedup();
            if !days.contains(&d.day.as_str()) {
                d.day = days[0].into();
            }
            let c = ComboBox::from_id_salt("tape-day").width(120.0).selected_text(date(&d.day)).show_ui(ui, |ui| {
                for v in days {
                    ui.selectable_value(&mut d.day, v.into(), date(v));
                }
            });
            named(&c.response, "Recorded day".into(), &date(&d.day));
            let on: Vec<_> = tapes.iter().filter(|t| t.1.day == d.day).collect();
            if !on.iter().any(|t| t.1.symbol == d.symbol) {
                d.symbol = on[0].1.symbol.clone();
            }
            let c = ComboBox::from_id_salt("tape-symbol").width(90.0).selected_text(&d.symbol).show_ui(ui, |ui| {
                for t in &on {
                    ui.selectable_value(&mut d.symbol, t.1.symbol.clone(), &t.1.symbol);
                }
            });
            named(&c.response, "Recorded stock".into(), &d.symbol);
            if ui.button("Play it").clicked() {
                if let Some(t) = on.iter().find(|t| t.1.symbol == d.symbol) {
                    match tape::Tape::open(&t.0) {
                        Ok(t) => {
                            w.replay(t);
                            d.connect = false;
                            d.bad.clear();
                        }
                        Err(e) => d.bad = e,
                    }
                }
            }
        });
        if !d.bad.is_empty() {
            ui.label(&d.bad);
        }
        ui.label(small(&tapes[0].1.credit));
    });
    if m.should_close() {
        d.connect = false;
    }
    if !d.connect {
        d.tapes = None;
    }
    ctx.data_mut(|q| q.insert_temp(key, sym));
}

/// A sentence for each model about what it says right now.
pub fn says(e: &Engine, i: usize) -> String {
    let c = |v: f64, d: usize| format!("{}¢", num(v, d));
    let Some(g) = &e.garch else { return String::new() };
    match i {
        0 => {
            let t = e.tail.as_ref().unwrap();
            let most = e.maker.most(t.es.max(1e-6));
            format!("Holding 100 shares for 30 minutes loses {} on average in the worst 2.5% of simulated paths. {}", usd(t.es, 0), if e.maker.budget < e.maker.lots * t.es {
                format!("A {} budget is less than one order can lose, so the maker holds {} shares at most.", usd(e.maker.budget, 0), num(100.0 * most, 0))
            } else {
                format!("A {} budget allows {} shares.", usd(e.maker.budget, 0), num(100.0 * most, 0))
            })
        }
        1 => {
            let (s, l) = (e.var.sqrt(), g.long_run().sqrt());
            if g.half_life() > 240.0 {
                return format!("A normal 30-second move is now {}. Today's data show no sign of bursts fading, so there is no long-run level to compare it with yet.", c(s, 1));
            }
            let fade = g.half_life() * 0.5;
            format!("A normal 30-second move is now {}, {} the long-run {}. Half of a burst fades in {}.", c(s, 1), if s > l * 1.05 { "above" } else if s < l * 0.95 { "below" } else { "close to" }, c(l, 1), if fade < 1.5 { "about a minute".into() } else { format!("{} minutes", num(fade, 0)) })
        }
        2 => {
            let m = e.hmm.as_ref().unwrap();
            let k = likeliest(&e.state);
            format!("The market looks {} ({} sure). Such spells last about {} minutes.", ["calm", "active", "stressed"][k], pct(e.state[k], 0), num(1.0 / (1.0 - m.a[k][k]), 0))
        }
        3 => {
            let Some(h) = &e.hawkes else { return "Too few trades so far to say whether they come in bursts.".into() };
            format!("About {} of trades are echoes of earlier ones. Half of that reaction is over in {} seconds.", pct(h.branching().min(1.0), 0), num(2f64.ln() / h.beta, 2))
        }
        4 => {
            let p = e.edge.p_positive();
            if e.edge.n == 0 {
                return "The maker has no fills to judge it by yet.".into();
            }
            format!("Its {} fills earned {} a share on average before fees and {} after. Chance the maker has a real edge: {}.", num(e.edge.n as f64, 0), c(e.raw.mean(), 2), c(e.edge.mean(), 2), if p < 0.001 { "under 0.1%".into() } else { pct(p, if p < 0.1 { 1 } else { 0 }) })
        }
        5 => {
            let l = e.level.unwrap();
            format!("Trades bounce about {} around fair value, so each new trade moves the estimate {} of the way to its price.", c(l.r.sqrt(), 1), pct(l.steady_gain(), 0))
        }
        6 => format!("Buying 1,000 shares more than are sold moves the price {} (standard error {}).", c(10.0 * e.kyle.b, 1), c(10.0 * e.kyle.se, 1)),
        7 => format!("Order flow explains {} of price moves in the same ten seconds, but {} of the next ten.", pct(e.ofi.r2, 0), pct(e.ofi_next.r2.max(0.0), 1)),
        8 => {
            let q = &e.quotes;
            let s = |v: Option<f64>, n: &str| v.map_or(format!("no {n}"), |p| format!("{n} {}", price(p, 2)));
            let d = q.r - e.mid();
            format!("Quoting {} and {}. Given its forecast and the {} shares it holds, it values the stock {} {} the mid price.", s(q.bid, "bid"), s(q.ask, "ask"), num(100.0 * e.mine.q, 0), c(d.abs(), 1), if d < 0.0 { "below" } else { "above" })
        }
        _ => {
            let s = e.sale.as_ref().unwrap();
            format!("Selling {} shares over {} minutes: {} sold, {} left.", num(100.0 * s.x, 0), num(PARENT / 60.0, 0), num(100.0 * s.sold, 0), num(100.0 * (s.x - s.sold), 0))
        }
    }
}

/// Dollars a sale has cost so far against the price when it began.
pub fn sale_cost(e: &Engine) -> f64 {
    e.sale.as_ref().map_or(0.0, |s| s.sold * s.arrive - s.cash)
}

pub fn cursor(r: Response) -> Response {
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}
