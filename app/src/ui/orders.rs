//! What happens to a signal, what is waiting for the user's yes, and everything that was ordered.

use super::Tab;
use super::costs::{field, limit};
use super::theme::*;
use crate::daily::{self, Daily};
use crate::engine::Act;
use crate::feed::{Source, World};
use crate::fmt::*;
use crate::orders::{Order, Orders, Paper, Route, State, With, now};
use crate::rules::PROFILES;
use eframe::egui::*;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;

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
    busy: Option<Receiver<Result<String, Option<String>>>>,
}

impl Page {
    pub fn new(dir: Option<PathBuf>, capital: f64) -> Page {
        // Tests have no folder of their own and must not see this computer's files.
        let lab = dir.as_ref().and_then(|_| daily::lab());
        let mut p = Page { daily: false, idea: String::new(), capital, ideas: None, dir, lab, said: String::new(), busy: None };
        p.read();
        p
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

/// `proof` says what waiting for the forecast did on recorded days.
pub fn show(ui: &mut Ui, w: &mut World, s: &mut Page, port: u16, proof: &str) -> Option<Tab> {
    let mut go = None;
    rail(ui, "orders-rail", |ui| account(ui, &mut w.orders, port));
    CentralPanel::no_frame().show(ui, |ui| {
        wide(ui, |ui| {
            let o = &w.orders;
            let n = o.list.iter().filter(|o| o.state == State::Waiting).count();
            let out = o.closing().join(" and ");
            let text = match (n, o.route) {
                (1, _) => "One order is waiting for you.".to_string(),
                (2.., _) => format!("{n} orders are waiting for you."),
                // A position on its way out is still sold when the loss limit stops everything else.
                (_, Route::Tell) if !out.is_empty() => format!("Signals are written down. {out} is still being sold."),
                (_, Route::Practice) if !out.is_empty() => format!("Signals trade inside this app only. {out} is still being sold."),
                (_, Route::Practice) => "Signals trade inside this app only.".into(),
                _ if !o.way_out().paper() => "Signals are written down. Nothing is ordered.".into(),
                _ if o.cut => "TWS has lost its connection to IBKR, so nothing is sent.".into(),
                _ if !matches!(o.paper, Paper::Live { .. }) => "The paper account isn't connected, so nothing is sent.".into(),
                (_, Route::Tell) => "Signals are written down. Closing a position still goes out.".into(),
                (_, Route::Ask) => "Orders wait for your yes.".into(),
                (_, Route::Hold) => "Orders appear in TWS unsent.".into(),
                (_, Route::Send) => "Orders go straight to the paper account.".into(),
            };
            ui.label(head(text, 22.0));
            ui.label(dim("Northbook sends orders to IBKR paper accounts only. It has no way to trade real money."));
            ui.add_space(8.0);
            choose(ui, &mut s.daily, &[(false, "Live signals"), (true, "Daily ideas")]);
            ui.add_space(4.0);
            if s.daily { daily(ui, &mut w.orders, s) } else { go = live(ui, w, proof) }
            waiting(ui, &mut w.orders);
            rule(ui);
            record(ui, &mut w.orders);
        })
    });
    go
}

fn live(ui: &mut Ui, w: &mut World, proof: &str) -> Option<Tab> {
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
            choose(ui, &mut o.with.days, &With::DAYS.map(|d| (d, ["7 days", "30 days", "60 days", "90 days"][With::DAYS.iter().position(|x| *x == d).unwrap()])));
            ui.add_space(8.0);
            choose(ui, &mut o.with.away, &With::AWAY);
        }
    });
    if o.with.options {
        ui.label(small(if o.route == Route::Practice {
            "A buy signal buys a call, a sell signal buys a put. You can lose what you pay and no more. Practice prices come from a model that charges a fifth more movement than it expects, about what S&P 500 options have cost. Spreads are mostly from early 2024 and may well be wider now."
        } else {
            "A buy signal buys a call, a sell signal buys a put. You can lose what you pay and no more. IBKR lists and quotes the contracts, and live quotes need its options data subscription."
        }));
    }
    if !w.orders.with.options && w.orders.route != Route::Tell {
        ui.checkbox(&mut w.orders.with.wait, "Wait up to a minute for a better moment").on_hover_text("Holds a buy or a sell until the forecast says the price is about to move against it. Closing a position never waits");
        ui.label(small(match w.later() {
            Some((1, s)) => format!("One signal is waiting, {s} s at most."),
            Some((n, s)) => format!("{n} signals are waiting, the first {s} s at most."),
            None => format!("{proof}."),
        }));
    }
    let n = w.eng.rules.iter().filter(|r| r.on && r.act.trades()).count();
    ui.horizontal(|ui| {
        ui.label(match n { 0 => "None of your alerts trades yet.".to_string(), 1 => "One of your alerts trades.".into(), n => format!("{n} of your alerts trade.") });
        if ui.button(if n == 0 { "Set one up" } else { "Change them" }).on_hover_text("Alerts can buy, sell, trade the forecast or close a position").clicked() {
            go = Some(Tab::Alerts);
        }
        if n > 0 && w.orders.route.paper() && w.src.price() != crate::orders::Price::Ibkr && !matches!((&w.src, &w.orders.paper), (Source::Ib { stand_in: true, .. }, Paper::Live { stand_in: true, .. })) {
            ui.label(small("Prices are not live now, so orders to the account will be refused."));
        }
    });
    go
}

fn daily(ui: &mut Ui, o: &mut Orders, s: &mut Page) {
    s.listen();
    ui.horizontal(|ui| {
        if s.busy.is_some() {
            ui.spinner();
        } else if ui.add_enabled(s.lab.is_some(), Button::new("Update")).on_hover_text("Get new prices and work the ideas out again. Uses IBKR if it is running, then Tiingo if you have set a key, else IEX's free file: about 10 GB a day, and some mornings it comes only after the open").on_disabled_hover_text("The lab folder this program was built from is gone").clicked() {
            let ctx = ui.ctx().clone();
            s.busy = s.lab.clone().map(|l| daily::update(l, move || ctx.request_repaint()));
            s.said = "Starting the lab".into();
        }
        ui.label(small(match &s.ideas {
            _ if s.busy.is_some() => s.said.clone(),
            Some(d) => format!("Prices to {}. Orders are for the open on {}.", date(&d.asof), date(&d.trade_on)),
            None => "No daily signals yet.".into(),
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
        ComboBox::from_id_salt("idea").width(430.0).selected_text(format!("{}: {}", idea.id, idea.claim)).truncate().show_ui(ui, |ui| {
            for i in &d.ideas {
                ui.selectable_value(&mut s.idea, i.id.clone(), format!("{}: {}", i.id, i.claim));
            }
        });
        ui.label("with");
        draft(ui, vec2(100.0, 30.0), "capital", &mut s.capital, |v| field(v, "$", 0, 50.0, 500.0..=250_000.0)).on_hover_text("Capital for this idea, in US dollars");
    });
    ui.label(small(&idea.verdict));
    let lines = d.lines(idea, s.capital, o);
    if lines.is_empty() {
        ui.label(dim("It wants to hold nothing at the next open."));
    }
    ui.horizontal_wrapped(|ui| {
        for l in lines.iter().take(24) {
            let t = l.trade();
            ui.label(RichText::new(format!("{} {}", l.symbol, num(l.want, 0))).color(INK)).on_hover_text(format!("Wants {} shares, holds {}. {}", num(l.want, 0), num(l.have, 0), if t == 0.0 { "Nothing to do".into() } else { format!("{} {}", if t > 0.0 { "Buy" } else { "Sell" }, num(t.abs(), 0)) }));
            ui.add_space(8.0);
        }
    });
    ui.horizontal(|ui| {
        let b = ui.add_enabled(!lines.is_empty() && o.positions_in, Button::new("Prepare these orders")).on_hover_text("List them below for your yes");
        if b.on_disabled_hover_text(if o.positions_in { "It wants nothing traded" } else { "Connect the paper account first. The orders start from what it holds" }).clicked() {
            s.said = if d.prepare(idea, s.capital, o) == Some(0) { "The account already holds this. Nothing to do.".into() } else { String::new() };
        }
        if let Some(dir) = &s.dir {
            if ui.add_enabled(!lines.is_empty(), Button::new("Save for TWS")).on_hover_text("A basket file. In TWS choose File, Import, Basket").clicked() {
                s.said = match d.basket(idea, s.capital, o, &dir.join("baskets")) {
                    Ok(f) => {
                        let _ = std::process::Command::new("explorer").arg("/select,").arg(&f).spawn();
                        format!("Saved {}{}", f.file_name().unwrap_or_default().to_string_lossy(), if o.positions_in { "" } else { ". It assumes you hold none of these funds, because the paper account isn't connected" })
                    }
                    Err(e) => format!("Could not save it: {e}"),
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
    let h = 44.0 * list.len().min(4) as f32 + 8.0 * (list.len().min(4) - 1) as f32;
    ScrollArea::vertical().id_salt("waiting").max_height(h).show(ui, |ui| {
        for (i, q) in list.iter().enumerate() {
            ui.push_id(&q.key, |ui| {
                let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
                ui.painter().rect_filled(row, 6.0, PANEL);
                ui.scope_builder(UiBuilder::new().max_rect(row.shrink2(vec2(14.0, 5.0))).layout(Layout::right_to_left(Align::Center)), |ui| {
                    answer(ui, o, &q.key, ("list", i));
                    if q.basket.is_none() {
                        ui.label(small(format!("{} s left", (crate::orders::PATIENCE - (now() - q.at)).max(0))));
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.label(RichText::new(sentence(q)).font(strong(14.5)));
                        let more = if q.note.is_empty() { q.why.clone() } else { q.note.clone() };
                        ui.add(Label::new(dim(&more)).truncate()).on_hover_text(format!("{}\n{}", q.why, q.note));
                    });
                });
            });
        }
    });
}

fn record(ui: &mut Ui, o: &mut Orders) {
    ui.label(head("What happened", 17.0));
    let rows: Vec<Order> = o.list.iter().rev().filter(|o| o.state != State::Waiting).cloned().collect();
    if rows.is_empty() {
        ui.label(dim("Nothing yet. Signals and orders appear here."));
        return;
    }
    let today = local(now()).date();
    ScrollArea::vertical().id_salt("record").auto_shrink([false; 2]).show_rows(ui, 28.0, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for (i, q) in range.clone().zip(&rows[range]) {
            ui.push_id(&q.key, |ui| {
                let meant = settled(ui, ("record", i), &q.key);
                let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                let (what, name) = (if q.filled > 0.0 && matches!(q.state, State::Filled | State::Practised) { format!("{} at {}", q.words(), usd(q.paid / q.filled, 2)) } else { sentence(q) }, q.state.name());
                let more = q.remarks();
                let note = if more.is_empty() { q.why.clone() } else { more.clone() };
                resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{what}. {name}. {note}")));
                let (p, y) = (ui.painter(), r.center().y);
                let d = local(q.at).date();
                let when = if d == today { clock_of(q.at) } else { format!("{} {}", &d.month().to_string()[..3], d.day()) };
                p.text(pos2(r.left(), y), Align2::LEFT_CENTER, when, body(14.0), DIM);
                p.circle_filled(pos2(r.left() + 82.0, y), 4.0, colour(q.state));
                p.text(pos2(r.left() + 94.0, y), Align2::LEFT_CENTER, name, body(14.0), INK);
                p.text(pos2(r.left() + 222.0, y), Align2::LEFT_CENTER, &what, strong(14.0), INK);
                // Asking again does no harm, and helps when the first cancel got lost.
                let can = q.state.open() && (!q.unwanted || matches!(o.paper, Paper::Live { .. }));
                let x0 = r.left() + 560.0;
                let x1 = r.right() - if can { 80.0 } else { 0.0 };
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

/// A Unix time on this computer's clock.
fn local(at: i64) -> time::OffsetDateTime {
    let off = time::UtcOffset::current_local_offset().unwrap_or(time::UtcOffset::UTC);
    time::OffsetDateTime::from_unix_timestamp(at).unwrap_or(time::OffsetDateTime::UNIX_EPOCH).to_offset(off)
}

fn clock_of(at: i64) -> String {
    let t = local(at);
    format!("{}:{:02}:{:02}", t.hour(), t.minute(), t.second())
}

fn account(ui: &mut Ui, o: &mut Orders, port: u16) {
    ui.label(head("Paper account", 17.0));
    let app = if port == 7497 { "TWS" } else { "IB Gateway" };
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
            ui.label(RichText::new("Not connected").font(strong(14.5)));
            ui.add(Label::new(s).wrap());
            if primary(ui, "Try again").clicked() {
                o.wish = Some(port);
            }
        }
        Paper::Live { account, stand_in } => {
            pair(ui, "Connected to", if stand_in { "Stand-in gateway".into() } else { account }, INK);
            if stand_in {
                ui.label(small("Not IBKR: a practice server on this computer with made-up prices."));
            }
            pair(ui, "Today", o.pnl.map_or("not known yet".into(), |p| usd(p, 2)), tone(o.pnl.unwrap_or(0.0)));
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
                    pair(ui, name, if o.moved.contains_key(name) { "counting a trade".into() } else { format!("{} at {}", num(h.n, 0), usd(h.cost, 2)) }, INK);
                }
                if o.held.len() > 12 {
                    ui.label(small(format!("and {} more", o.held.len() - 12)));
                }
            }
        }
    }
    rule(ui);
    ui.label(head("Your limits", 17.0));
    ui.label(small("Checked before anything is sent. Selling to get out of a position is always allowed. The day's loss is in the account's base currency, as IBKR reports it."));
    ui.add_space(2.0);
    let l = &mut o.limits;
    limit(ui, "One order", &mut l.order, "$", 50.0, 100.0..=crate::rules::MAX_NOTIONAL);
    limit(ui, "One stock or option", &mut l.position, "$", 50.0, 100.0..=crate::rules::MAX_NOTIONAL);
    let mut n = l.per_day as f64;
    limit(ui, "Orders a day", &mut n, "", 0.2, 1.0..=200.0);
    l.per_day = n.round() as u32;
    limit(ui, "Stop after losing", &mut l.loss, "$", 10.0, 10.0..=10_000.0);
    ui.horizontal(|ui| {
        let t = ui.label("Account type");
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ComboBox::from_id_salt("profile").width(110.0).selected_text(PROFILES[l.profile]).show_ui(ui, |ui| {
                for (i, p) in PROFILES.iter().enumerate() {
                    ui.selectable_value(&mut l.profile, i, *p);
                }
            }).response.labelled_by(t.id).on_hover_text("Only a margin account may sell short");
        });
    });
    ui.checkbox(&mut l.worth, "Skip trades that can't cover costs").on_hover_text("When an alert trades the forecast, compare it with the spread and fees of getting in and out");
    rule(ui);
    let busy = o.way_out().paper() || o.open() > 0 || !o.closing().is_empty() || o.list.iter().any(|o| matches!(o.state, State::Waiting | State::Pricing));
    let b = Button::new(RichText::new("Stop everything").font(strong(14.5))).stroke(Stroke::new(1.5, RED));
    let r = ui.add_enabled_ui(busy, |ui| ui.add_sized([RAIL - 34.0, 36.0], b)).inner;
    if r.on_hover_text("Cancel every open order and only write signals down").clicked() {
        o.stop("Everything was stopped. Signals are only written down until you change that");
    }
}

/// Which of the user's rules can trade, for the alert page.
pub fn amount(a: Act, options: bool, lots: f64) -> String {
    match (a, options) {
        (Act::Close, _) => String::new(),
        (_, true) => format!("{} contract{}", num(lots, 0), if lots == 1.0 { "" } else { "s" }),
        _ => format!("{} shares", num(100.0 * lots, 0)),
    }
}
