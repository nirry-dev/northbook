//! What happens to a signal, what is waiting for the user's yes, and everything that was ordered.

use super::Tab;
use super::costs::{field, limit};
use super::theme::*;
use crate::broker::new_york;
use crate::daily::{self, Daily};
use crate::engine::{Act, Engine};
use crate::feed::{Link, World};
use crate::fmt::*;
use crate::lab::Real;
use crate::orders::{Order, Orders, PATIENCE, Paper, Price, Route, State, With, now};
use crate::rules::PROFILES;
use eframe::egui::*;
use std::path::PathBuf;

/// What the button that stops orders does, and what is said once it has.
pub const STOP: &str = "Cancel every open order and only write signals down";
pub const STOPPED: &str = "All orders were stopped. Signals are only written down until you change that";
/// The ports of a paper account's IB Gateway and TWS.
pub const PORTS: [(u16, &str); 2] = [(4002, "IB Gateway"), (7497, "TWS")];

pub struct Page {
    /// Daily ideas instead of live signals.
    pub daily: bool,
    pub idea: String,
    pub capital: f64,
    pub ideas: Option<Daily>,
    /// Where files for TWS go, and the lab's folder.
    dir: Option<PathBuf>,
    lab: Option<PathBuf>,
    said: String,
    busy: Option<daily::Update>,
}

impl Page {
    pub fn new(dir: Option<PathBuf>, capital: f64) -> Page {
        // Tests have no folder of their own and must not see this computer's files.
        let lab = dir.as_ref().and_then(|_| daily::lab());
        let mut p = Page { daily: false, idea: String::new(), capital, ideas: None, dir, lab, said: String::new(), busy: None };
        p.read();
        p
    }

    /// The window is closing.
    pub fn quit(&mut self) {
        self.busy = None;
    }

    fn read(&mut self) {
        self.ideas = Daily::load(self.lab.as_ref().map(|d| d.join("data").join("signal.json")));
    }

    fn listen(&mut self) {
        while let Some(m) = self.busy.as_ref().and_then(|b| b.try_recv().ok()) {
            match m {
                Ok(line) => self.said = line,
                Err(end) => {
                    self.busy = None;
                    self.read();
                    self.said = end.map_or(String::new(), |e| format!("The update failed: {e}"));
                }
            }
        }
    }
}

pub fn colour(s: State) -> Color32 {
    match s {
        State::Waiting | State::Practised | State::Filled => TEAL,
        State::Sending | State::Working | State::Held | State::Pricing => INDIGO,
        State::Refused | State::Unknown => RED,
        _ => EDGE,
    }
}

/// Whether the same thing has stood in this place long enough for a click to be meant for it. Orders come and go on
/// their own, so the one under the pointer can change just before a click, or between the two of a double click.
fn settled(ui: &Ui, place: (&str, usize), what: &str) -> bool {
    let (id, t) = (Id::unique(("settled", place)), ui.input(|i| i.time));
    ui.data_mut(|d| {
        let was = d.get_temp_mut_or_insert_with(id, || (what.to_string(), t));
        if was.0 != what {
            *was = (what.to_string(), t);
        }
        t - was.1 > 0.7
    })
}

/// Send and Skip for one waiting order.
pub fn answer(ui: &mut Ui, o: &mut Orders, key: &str, place: (&str, usize)) {
    let meant = settled(ui, place, key);
    if ui.button("Skip").clicked() && meant {
        o.cancel(key, "");
    }
    let b = Button::new(RichText::new(if o.route == Route::Hold { "Put in TWS" } else { "Send" }).font(strong(14.5))).stroke(Stroke::new(1.5, TEAL));
    let no = o.unready(o.list.iter().any(|q| q.key == key && q.closing));
    if ui.add_enabled(no.is_none(), b).on_hover_text("To the paper account").on_disabled_hover_text(no.unwrap_or_default()).clicked() && meant {
        o.release(key, o.route == Route::Hold);
    }
}

/// The order and its price: "Buy 100 SPY at $600.12 or less".
pub fn sentence(o: &Order) -> String {
    if o.limit <= 0.0 { o.words() } else { format!("{} at {} or {}", o.words(), usd(o.limit, 2), if o.buy { "less" } else { "more" }) }
}

/// What an order comes to and how long its price still counts: "$4,093, 96 s left".
pub fn stakes(o: &Order) -> String {
    let all = usd(o.worth(), 0);
    if o.basket.is_some() { all } else { format!("{all}, {} s left", (PATIENCE - (now() - o.at)).max(0)) }
}

/// What happens to a signal as things are.
fn headline(w: &World) -> String {
    let o = &w.orders;
    let n = o.list.iter().filter(|o| o.state == State::Waiting).count();
    let out = o.closing().join(" and ");
    let still = match (out.is_empty(), o.open()) {
        (false, _) => format!("{out} is still being sold."),
        (_, 0) => String::new(),
        (_, 1) => "One order is still open at IBKR.".into(),
        (_, n) => format!("{n} orders are still open at IBKR."),
    };
    match (n, o.route) {
        (1, _) => "One order is waiting for you.".to_string(),
        (2.., _) => format!("{n} orders are waiting for you."),
        // A position on its way out is still sold when the loss limit stops everything else.
        (_, Route::Tell) if !still.is_empty() => format!("Signals are written down. {still}"),
        (_, Route::Practice) => format!("Signals trade inside this app only. {still}").trim_end().into(),
        _ if !o.way_out().paper() => "Signals are written down. Nothing is ordered.".into(),
        _ if o.cut => "TWS has lost its connection to IBKR, so nothing is sent.".into(),
        _ if !matches!(o.paper, Paper::Live { .. }) => "The paper account isn't connected, so nothing is sent.".into(),
        _ if w.src.price() == Price::Simulated => "Prices are simulated now, so no signal is sent.".into(),
        _ if w.src.price() == Price::Recorded => "This is a recorded day, so no signal is sent.".into(),
        (_, Route::Tell) => "Signals are written down. Closing a position still goes out.".into(),
        (_, Route::Ask) => "Orders wait for your yes.".into(),
        (_, Route::Hold) => "Orders appear in TWS unsent.".into(),
        (_, Route::Send) => "Orders go straight to the paper account.".into(),
    }
}

/// `real` says what waiting for a better moment, the forecast and options did on recorded days.
pub fn show(ui: &mut Ui, w: &mut World, s: &mut Page, port: &mut u16, real: &Real) -> Option<Tab> {
    let mut go = None;
    rail(ui, "orders-rail", |ui| account(ui, &mut w.orders, port));
    CentralPanel::no_frame().show(ui, |ui| {
        wide(ui, |ui| {
            ui.label(head(headline(w), 22.0));
            ui.label(dim("Northbook sends orders to IBKR paper accounts only. It has no way to trade real money."));
            ui.add_space(8.0);
            choose(ui, &mut s.daily, &[(false, "Live signals"), (true, "Daily ideas")]);
            ui.add_space(4.0);
            if s.daily { daily(ui, &mut w.orders, s) } else { go = live(ui, w, *port, real) }
            waiting(ui, &mut w.orders);
            rule(ui);
            record(ui, &mut w.orders);
        })
    });
    go
}

/// What waiting would have done so far, on a buy and a sell made up every minute.
fn today(e: &Engine) -> String {
    match e.trial.saved() {
        None => "After half an hour of prices, what it would have done today shows here.".into(),
        Some((v, more)) => format!("Tried every minute today, it would have {} {}¢ a share, give or take {}¢.", if v < 0.0 { "cost" } else { "saved" }, num(v.abs(), 2), num(more, 2)),
    }
}

/// One thing that an order needs: a filled dot when it is there, a ring and a way to get it when it is not.
fn need(ui: &mut Ui, ok: bool, yes: &str, no: &str, fix: Option<&str>) -> bool {
    // All of it goes on one line, or on the next one.
    let long = |s: &str| ui.painter().layout_no_wrap(s.into(), body(14.5), INK).size().x;
    let whole = 10.0 + 8.0 + long(if ok { yes } else { no }) + fix.filter(|_| !ok).map_or(0.0, |f| 8.0 + long(f) + 24.0);
    if ui.available_size_before_wrap().x < whole {
        ui.end_row();
    }
    let (r, resp) = ui.allocate_exact_size(vec2(10.0, 18.0), Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, if ok { "There" } else { "Missing" }));
    if ok {
        ui.painter().circle_filled(r.center(), 4.5, TEAL);
    } else {
        ui.painter().circle_stroke(r.center(), 4.0, Stroke::new(1.5, DIM));
    }
    ui.label(if ok { dim(yes) } else { RichText::new(no) });
    !ok && fix.is_some_and(|f| ui.add(slight(f)).clicked())
}

fn live(ui: &mut Ui, w: &mut World, port: u16, real: &Real) -> Option<Tab> {
    let mut go = None;
    let o = &mut w.orders;
    ui.label("When a signal fires");
    let mut r = o.route;
    // Past the loss limit "Only tell me" is on, and a click on it stops closing positions too.
    if choose(ui, &mut r, &Route::ALL.map(|r| (r, r.name()))) {
        o.choose(r);
    }
    ui.label(small(if o.route != Route::Tell || o.way_out() == Route::Tell { o.route.what().to_string() } else {
        format!("Your loss limit stopped everything but closing a position, which still follows: {}. Pick a route to start again.", o.way_out().name().to_lowercase())
    }));
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label("Trade with");
        choose(ui, &mut o.with.options, &[(false, "Shares"), (true, "Calls and puts")]);
        if o.with.options {
            ui.add_space(8.0);
            ui.label("Expires in about");
            let c = ComboBox::from_id_salt("days").width(84.0).selected_text(format!("{} days", o.with.days)).show_ui(ui, |ui| {
                for d in With::DAYS {
                    ui.selectable_value(&mut o.with.days, d, format!("{d} days"));
                }
            });
            named(&c.response, "Days to expiry".into(), &format!("{} days", o.with.days));
            ui.add_space(8.0);
            ui.label("Strike");
            let name = |v: f64| With::AWAY.iter().find(|a| a.0 == v).map_or("", |a| a.1);
            let c = ComboBox::from_id_salt("away").width(170.0).selected_text(name(o.with.away)).show_ui(ui, |ui| {
                for (v, n) in With::AWAY {
                    ui.selectable_value(&mut o.with.away, v, n);
                }
            });
            named(&c.response, "Strike".into(), name(o.with.away));
        }
    });
    if o.route == Route::Hold && port == 4002 {
        ui.label("IB Gateway can't show an order that wasn't sent. For this, choose TWS on the right.");
    }
    if o.with.options {
        ui.label(small(format!("A buy signal buys a call, a sell signal buys a put. You can lose what you pay and no more. {} {}", real.beside.options, if o.route == Route::Practice {
            "Practice prices come from a model that charges a fifth more movement than it expects, about what S&P 500 options have cost. Spreads are mostly from early 2024 and may well be wider now."
        } else {
            "IBKR lists and quotes the contracts, and live quotes need its options data subscription."
        })));
    }
    if !w.orders.with.options && w.orders.route != Route::Tell {
        ui.checkbox(&mut w.orders.with.wait, "Wait up to a minute for a better moment").on_hover_text("Holds a buy until 70% of the shares at the best prices are bids, and a sell until 70% are offers, because the price then tends to move away. Closing a position never waits");
        ui.label(small(match w.later() {
            Some((1, s)) => format!("One signal is waiting, {s} s at most."),
            Some((n, s)) => format!("{n} signals are waiting, the first {s} s at most."),
            None => format!("{} {}", real.waiting.says(w.src.symbol()), today(&w.eng)),
        }));
    }
    let of = |r: &&crate::engine::Rule| r.on && r.act.trades();
    let (n, here) = (w.eng.rules.iter().filter(of).count(), w.eng.rules.iter().filter(of).filter(|r| !w.eng.elsewhere(r)).count());
    if w.eng.rules.iter().any(|r| r.on && r.act == Act::Follow) && !real.beside.forecast.is_empty() {
        ui.label(small(&real.beside.forecast));
    }
    ui.horizontal_wrapped(|ui| {
        let alerts = match (here, n) { (0, 0) => "None of your alerts trades yet".to_string(), (0, _) => "Your alerts that trade wait for another stock's prices".into(), (1, _) => "One of your alerts trades".into(), (h, _) => format!("{h} of your alerts trade") };
        if need(ui, here > 0, &alerts, &alerts, Some(if n == 0 { "Set one up" } else { "Change them" })) {
            go = Some(Tab::Alerts);
        }
        if w.orders.way_out().paper() {
            let live = w.src.live() && w.link == Link::Live;
            ui.add_space(6.0);
            if need(ui, live, "Live prices", "Prices are not live, so nothing is sent", Some("Connect prices")) {
                go = Some(Tab::Desk);
            }
            ui.add_space(6.0);
            if live && w.shut {
                need(ui, false, "", "The market is closed", None);
                ui.add_space(6.0);
            }
            need(ui, w.orders.away().is_none(), "Paper account", "Paper account not connected", None);
        }
    });
    go
}

fn daily(ui: &mut Ui, o: &mut Orders, s: &mut Page) {
    s.listen();
    ui.horizontal(|ui| {
        if s.busy.is_some() {
            ui.spinner();
        } else if ui.add_enabled(s.lab.is_some(), Button::new("Update")).on_hover_text("Get new prices and work the ideas out again. Uses IBKR if it is running, then Tiingo if you have set a key, else IEX's free file, which some mornings comes only after the open").on_disabled_hover_text("The lab folder this program was built from is gone").clicked() {
            let ctx = ui.ctx().clone();
            s.busy = s.lab.clone().map(|l| daily::update(l, move || ctx.request_repaint()));
            s.said = "Starting the lab".into();
        }
        ui.label(small(match &s.ideas {
            _ if s.busy.is_some() => s.said.clone(),
            Some(d) => format!("Prices to {}. Orders are for the open on {}. Without IBKR or a Tiingo key, an update downloads about 10 GB.", date(&d.asof), date(&d.trade_on)),
            None => "No daily signals yet. Without IBKR or a Tiingo key, an update downloads about 10 GB.".into(),
        }));
    });
    let Some(d) = s.ideas.clone() else {
        if s.busy.is_none() {
            ui.label(small(&s.said));
        }
        return;
    };
    if !d.ideas.iter().any(|i| i.id == s.idea) {
        s.idea = d.ideas.first().map(|i| i.id.clone()).unwrap_or_default();
    }
    let Some(idea) = d.ideas.iter().find(|i| i.id == s.idea) else { return };
    ui.horizontal(|ui| {
        let name = format!("{}: {}", idea.id, idea.claim);
        let c = ComboBox::from_id_salt("idea").width(430.0).selected_text(&name).truncate().show_ui(ui, |ui| {
            for i in &d.ideas {
                ui.selectable_value(&mut s.idea, i.id.clone(), format!("{}: {}", i.id, i.claim));
            }
        });
        named(&c.response, "Daily idea".into(), &name);
        let l = ui.label("with");
        draft(ui, vec2(100.0, 30.0), "capital", &mut s.capital, |v| field(v, "$", 0, 50.0, 500.0..=250_000.0)).labelled_by(l.id).on_hover_text("Capital for this idea, in US dollars");
    });
    ui.label(small(&idea.verdict));
    let (lines, trades) = (d.lines(idea, s.capital, o), d.trades(idea, s.capital, o));
    let (over, none) = (d.over(now()), trades.is_empty());
    if let Some(why) = &over {
        ui.label(format!("{why}."));
    } else if none {
        ui.label(dim(if lines.is_empty() { "It wants to hold nothing at the next open." } else { "The account already holds what it wants, so there is nothing to do." }));
    }
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 18.0;
        for l in trades.iter().take(24) {
            ui.label(RichText::new(l.says()).color(if over.is_some() { DIM } else { INK })).on_hover_text(format!("Wants {} shares, about {}. Holds {}", num(l.want, 0), usd(l.want * l.close, 0), num(l.have, 0)));
        }
        if trades.len() > 24 {
            ui.label(dim(format!("and {} more", trades.len() - 24)));
        }
    });
    ui.horizontal(|ui| {
        let why = over.clone().unwrap_or_else(|| if none { "Nothing needs to be traded".into() } else { "Connect the paper account first. The orders start from what it holds".into() });
        if ui.add_enabled(!none && over.is_none() && o.positions_in, Button::new("Prepare these orders")).on_hover_text("List them below for your yes").on_disabled_hover_text(&why).clicked() {
            s.said = d.prepare(idea, s.capital, o, now()).map_or_else(|e| e, |_| String::new());
        }
        if let Some(dir) = &s.dir {
            if ui.add_enabled(!none && over.is_none(), Button::new("Save for TWS")).on_hover_text("A basket file. In TWS choose File, Import, Basket").on_disabled_hover_text(&why).clicked() {
                s.said = match d.basket(idea, s.capital, o, &dir.join("baskets"), now()) {
                    Ok(f) => {
                        let _ = std::process::Command::new("explorer").arg("/select,").arg(&f).spawn();
                        format!("Saved {}{}", f.file_name().unwrap_or_default().to_string_lossy(), if o.positions_in { "" } else { ". It assumes you hold none of these funds, because the paper account isn't connected" })
                    }
                    Err(e) => e,
                };
            }
        }
        if s.busy.is_none() {
            ui.label(small(&s.said));
        }
    });
}

fn waiting(ui: &mut Ui, o: &mut Orders) {
    let list: Vec<Order> = o.list.iter().rev().filter(|o| o.state == State::Waiting).cloned().collect();
    if list.is_empty() {
        return;
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        ui.label(head("Waiting for you", 17.0));
        if list.len() > 1 {
            let meant = settled(ui, ("all", 0), &format!("{} {}", list.len(), list[0].key));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("Skip all").clicked() && meant {
                    list.iter().for_each(|q| o.cancel(&q.key, ""));
                }
                let no = list.iter().find_map(|q| o.unready(q.closing));
                if ui.add_enabled(no.is_none(), Button::new("Send all")).on_disabled_hover_text(no.unwrap_or_default()).clicked() && meant {
                    // Oldest first: a basket lists its sales before its purchases.
                    list.iter().rev().for_each(|q| { o.release(&q.key, o.route == Route::Hold); });
                }
            });
        }
    });
    // In a low window the record below keeps some room.
    let n = list.len().min(if ui.available_height() < 420.0 { 2 } else { 4 });
    let h = 44.0 * n as f32 + 8.0 * (n - 1) as f32;
    ScrollArea::vertical().id_salt("waiting").max_height(h).show(ui, |ui| {
        for (i, q) in list.iter().enumerate() {
            ui.push_id(&q.key, |ui| {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
                ui.painter().rect_filled(row, 6.0, PANEL);
                ui.scope_builder(UiBuilder::new().max_rect(row.shrink2(vec2(14.0, 5.0))).layout(Layout::right_to_left(Align::Center)), |ui| {
                    answer(ui, o, &q.key, ("list", i));
                    ui.label(small(stakes(q)));
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new(sentence(q)).font(strong(14.5)));
                        let more = if q.note.is_empty() { q.why.clone() } else { q.note.clone() };
                        ui.add(Label::new(dim(&more)).truncate()).on_hover_text(format!("{}\n{}", q.why, q.note));
                    });
                });
            });
        }
        follow(ui);
    });
}

fn record(ui: &mut Ui, o: &mut Orders) {
    let rows: Vec<Order> = o.list.iter().rev().filter(|o| o.state != State::Waiting).cloned().collect();
    ui.horizontal(|ui| {
        ui.label(head("What happened", 17.0));
        if !rows.is_empty() && away(here(), now()) {
            ui.label(small("Times are this computer's, not New York's."));
        }
    });
    if rows.is_empty() {
        ui.label(dim("Nothing yet. Signals and orders appear here."));
        return;
    }
    let today = local(now()).date();
    let told = |q: &Order| if q.filled > 0.0 && matches!(q.state, State::Filled | State::Practised) { format!("{} at {}", q.words(), usd(q.paid / q.filled, 2)) } else { sentence(q) };
    // Each column is as wide as it has to be, so that the reason keeps the most room.
    let widest = |ui: &Ui, f: FontId, s: &dyn Fn(&Order) -> String| rows.iter().map(|q| ui.painter().layout_no_wrap(s(q), f.clone(), INK).size().x).fold(0.0, f32::max);
    let col = 94.0 + widest(ui, body(14.0), &|q| q.state.name().into()) + 22.0;
    let why = col + widest(ui, strong(14.0), &told) + 22.0;
    ScrollArea::vertical().id_salt("record").auto_shrink([false; 2]).show_rows(ui, 28.0, rows.len(), |ui, range| {
        paged(ui);
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, q) in range.clone().zip(&rows[range]) {
            ui.push_id(&q.key, |ui| {
                let meant = settled(ui, ("record", i), &q.key);
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                let (what, name) = (told(q), q.state.name());
                let more = q.remarks();
                let note = if more.is_empty() { q.why.clone() } else { more.clone() };
                resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{what}. {name}. {note}")));
                let (p, y) = (ui.painter(), r.center().y);
                let d = local(q.at).date();
                let when = if d == today { clock_of(q.at) } else { day_of(q.at) };
                p.text(pos2(r.left(), y), Align2::LEFT_CENTER, when, body(14.0), DIM);
                p.circle_filled(pos2(r.left() + 82.0, y), 4.0, colour(q.state));
                p.text(pos2(r.left() + 94.0, y), Align2::LEFT_CENTER, name, body(14.0), INK);
                p.text(pos2(r.left() + col, y), Align2::LEFT_CENTER, &what, strong(14.0), INK);
                // Asking again does no harm, and helps when the first cancel got lost.
                let can = q.state.open() && (!q.unwanted || matches!(o.paper, Paper::Live { .. }));
                let (x0, x1) = (r.left() + why, r.right() - if can { 80.0 } else { 0.0 });
                let mut job = text::LayoutJob::simple_singleline(note.clone(), body(14.0), DIM);
                job.wrap = text::TextWrapping::truncate_at_width((x1 - x0).max(40.0));
                let g = ui.painter().layout_job(job);
                ui.painter().galley(pos2(x0, y - 0.5 * g.size().y), g, DIM);
                let mut tip = q.why.clone();
                if !more.is_empty() {
                    tip += &format!("\n{more}");
                }
                if q.fees > 0.0 {
                    tip += &format!("\nFees {}", usd(q.fees, 2));
                }
                resp.on_hover_text(tip);
                if can {
                    let b = Rect::from_min_max(pos2(r.right() - 70.0, r.top() + 1.0), pos2(r.right(), r.bottom() - 1.0));
                    if ui.put(b, Button::new("Cancel").small()).clicked() && meant {
                        o.cancel(&q.key, "Cancelling: you asked");
                    }
                }
            });
        }
    });
}

/// How far this computer's clock is from UTC.
fn here() -> time::UtcOffset {
    time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC)
}

/// Whether a clock so far from UTC shows another time than New York's, where the market is.
pub fn away(off: time::UtcOffset, at: i64) -> bool {
    let (t, ny) = (at_offset(at, off), new_york(at));
    (t.hour(), t.minute()) != (ny.hour(), ny.minute())
}

fn at_offset(at: i64, off: time::UtcOffset) -> time::OffsetDateTime {
    time::OffsetDateTime::from_unix_timestamp(at).unwrap_or(time::OffsetDateTime::UNIX_EPOCH).to_offset(off)
}

/// A Unix time on this computer's clock.
fn local(at: i64) -> time::OffsetDateTime {
    at_offset(at, here())
}

pub fn clock_of(at: i64) -> String {
    let t = local(at);
    format!("{}:{:02}:{:02}", t.hour(), t.minute(), t.second())
}

pub fn day_of(at: i64) -> String {
    let d = local(at).date();
    format!("{} {}", &d.month().to_string()[..3], d.day())
}

fn account(ui: &mut Ui, o: &mut Orders, port: &mut u16) {
    ui.label(head("Paper account", 17.0));
    let app = PORTS.iter().find(|p| p.0 == *port).map_or("TWS", |p| p.1);
    if !matches!(o.paper, Paper::Live { .. } | Paper::Busy(_)) {
        choose(ui, port, &PORTS);
    }
    let port = *port;
    match o.paper.clone() {
        Paper::Off => {
            ui.label(small(format!("Not connected. Start {app}, sign in to a paper account, turn on API connections and turn off Read-Only API.")));
            if primary(ui, "Connect").clicked() {
                o.wish = Some(port);
            }
        }
        Paper::Busy(s) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(s);
            });
        }
        Paper::Failed(s) => {
            ui.label(RichText::new(if o.again.is_some() { "Connecting again soon" } else { "Not connected" }).font(strong(14.5)));
            ui.add(Label::new(s).wrap());
            if primary(ui, if o.again.is_some() { "Try now" } else { "Try again" }).clicked() {
                o.wish = Some(port);
            }
        }
        Paper::Live { account, stand_in } => {
            pair(ui, "Connected to", if stand_in { "Stand-in gateway".into() } else { account }, INK);
            if stand_in {
                ui.label(small("Not IBKR: a practice server on this computer with made-up prices."));
            }
            pair(ui, "Profit today", o.pnl.map_or("not known yet".into(), |p| money(p, o.money.as_deref().unwrap_or("USD"), 2)), tone(o.pnl.unwrap_or(0.0)));
            pair(ui, "Sent today", format!("{} of {}", o.sent_today(), o.limits.per_day), INK);
            for s in o.closing() {
                pair(ui, "Closing", s.into(), INK);
            }
            if o.cut {
                ui.label("TWS has lost its connection to IBKR. Nothing can be sent or cancelled until it is back.");
            } else if !o.positions_in {
                ui.label(small("Asking IBKR what the account holds."));
            } else {
                if o.held.is_empty() {
                    pair(ui, "Holding", "nothing".into(), INK);
                }
                for (name, h) in o.held.iter().take(12) {
                    // Right after a fill, IBKR's list and its report of the fill can disagree.
                    let unit = match (h.opt.is_some(), h.n.abs() == 1.0) { (true, true) => "contract", (true, _) => "contracts", (_, true) => "share", _ => "shares" };
                    pair(ui, name, if o.moved.contains_key(name) { "counting a trade".into() } else { format!("{} {unit}, {} {}", num(h.n, 0), if h.n < 0.0 { "sold at" } else { "paid" }, usd(h.cost, 2)) }, INK);
                }
                if o.held.len() > 12 {
                    ui.label(small(format!("and {} more", o.held.len() - 12)));
                }
            }
        }
    }
    rule(ui);
    ui.label(head("Your limits", 17.0));
    let own = o.money.clone().unwrap_or("USD".into());
    ui.label(small(format!("Checked before anything is sent. Selling to get out of a position is always allowed. Orders are in US dollars, and the day's loss is in {}.", if o.money.is_none() { "the account's own currency".into() } else if own == "USD" { "US dollars too".into() } else { format!("the account's {own}") })));
    ui.add_space(2.0);
    let sign = match own.as_str() { "USD" => "$", "CAD" => "C$", _ => "" };
    let l = &mut o.limits;
    limit(ui, "One order", &mut l.order, "$", 50.0, 100.0..=crate::rules::MAX_NOTIONAL);
    limit(ui, "One stock or option", &mut l.position, "$", 50.0, 100.0..=crate::rules::MAX_NOTIONAL);
    let mut n = l.per_day as f64;
    limit(ui, "Orders a day", &mut n, "", 0.2, 1.0..=200.0);
    l.per_day = n.round() as u32;
    limit(ui, "Stop after losing", &mut l.loss, sign, 10.0, 10.0..=10_000.0);
    ui.horizontal(|ui| {
        ui.label("Account type");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let c = ComboBox::from_id_salt("profile").width(110.0).selected_text(PROFILES[l.profile]).show_ui(ui, |ui| {
                for (i, p) in PROFILES.iter().enumerate() {
                    ui.selectable_value(&mut l.profile, i, *p);
                }
            });
            named(&c.response, "Account type".into(), PROFILES[l.profile]);
            c.response.on_hover_text("Only a margin account may sell short");
        });
    });
    ui.checkbox(&mut l.worth, "Skip trades that can't cover costs").on_hover_text("When an alert trades the forecast, compare it with the spread and fees of getting in and out");
    rule(ui);
    let b = Button::new(RichText::new("Stop all orders").font(strong(14.5))).stroke(Stroke::new(1.5, RED));
    let r = ui.add_enabled_ui(o.busy(), |ui| ui.add_sized([RAIL - 34.0, 36.0], b)).inner;
    if r.on_hover_text(STOP).on_disabled_hover_text("Nothing is open, and signals are only written down").clicked() {
        o.stop(STOPPED);
    }
}

/// How much an alert trades: "6 shares", "1 contract".
pub fn amount(a: Act, options: bool, lots: f64) -> String {
    let (n, one) = if options { (lots.round().max(1.0), "contract") } else { ((100.0 * lots).round(), "share") };
    if a == Act::Close { String::new() } else { format!("{} {one}{}", num(n, 0), if n == 1.0 { "" } else { "s" }) }
}
