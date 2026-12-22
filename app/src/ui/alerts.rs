//! Rules that watch the market for you, and a record of what happened.

use super::orders::amount;
use super::theme::*;
use crate::engine::{Act, ELSEWHERE, MODELS, Metric, Rule, Ticker};
use crate::feed::{Link, SILENT, World};
use crate::fmt::*;
use eframe::egui::*;

/// How many alerts there can be.
pub const MOST: usize = 8;

pub fn defaults() -> Vec<Rule> {
    let r = |on, metric, above, level, act| Rule { on, metric, above, level, act, lots: 1.0, home: Ticker::ANY };
    vec![r(true, Metric::Stress, true, 60.0, Act::Tell), r(true, Metric::MakerPnl, false, -1000.0, Act::StopQuoting), r(false, Metric::Shortfall, true, 120.0, Act::Pause)]
}

pub struct Alerts {
    pub only: bool,
}

/// How many of the alerts that are on see the market now, and why the others don't.
fn watching(w: &World) -> String {
    let on = w.eng.rules.iter().filter(|r| r.on).count();
    // The simulator and recorded days race through the half hour that the models need. Live prices can't.
    let wait = w.eng.rules.iter().filter(|r| r.on && w.eng.waits(r).is_some_and(|x| w.src.live() || x == ELSEWHERE)).count();
    let dead = w.src.live() && w.link != Link::Live;
    match on - wait {
        _ if on == 0 => "No alerts are on.".into(),
        // After a lost connection the last prices stay on the screen.
        _ if dead || w.src.live() && w.orders.cut => "No alert is watching the market. Its prices have stopped.".into(),
        _ if w.src.live() && w.shut => "The market is closed. Your alerts watch again when it opens.".into(),
        _ if w.silence().is_some_and(|s| s >= SILENT) => format!("No alert is watching the market. No price has come for {} minutes.", w.silence().unwrap_or(0) / 60),
        0 => "No alert is watching the market yet.".into(),
        1 => "One alert is watching the market.".into(),
        n => format!("{n} alerts are watching the market."),
    }
}

pub fn show(ui: &mut Ui, w: &mut World, s: &mut Alerts) {
    CentralPanel::no_frame().show(ui, |ui| {
        wide(ui, |ui| {
            ui.label(head(watching(w), 22.0));
            ui.label(dim("Each one fires once when its limit is crossed. It can fire again after the value has been back inside for a minute. Alerts only work while Northbook is open."));
            let late = w.eng.rules.iter().filter(|r| r.on && w.src.live() && w.eng.waits(r) == Some(MODELS)).count();
            if late > 0 {
                ui.label(format!("{} until the models have seen half an hour of prices, {} from now.", if late == 1 { "One alert waits".into() } else { format!("{late} alerts wait") }, match w.minutes() { 1 => "a minute".into(), n => format!("about {n} minutes") }));
            }
            if w.eng.rules.iter().any(|r| r.act.trades()) {
                let (route, out) = (w.orders.route, w.orders.way_out());
                ui.label(dim(format!("{}: {}. Changing one switches it off, so tick it again when it's ready.", if route == out {
                    "Alerts that trade follow the Orders page, now set to"
                } else {
                    "Your loss limit stopped alerts that buy or sell. One that closes a position still follows"
                }, out.name().to_lowercase())));
            }
            ui.add_space(8.0);
            // The journal always keeps some room.
            ScrollArea::vertical().id_salt("rules").max_height((ui.available_height() - 210.0).max(80.0)).show(ui, |ui| rules(ui, w));
            ui.add_space(2.0);
            if ui.add_enabled(w.eng.rules.len() < MOST, Button::new("Add an alert")).on_disabled_hover_text(format!("There can be {MOST} alerts")).clicked() {
                let p = w.eng.metric(Metric::Price);
                let level = if p.is_finite() { (101.0 * p).round() / 100.0 } else { 100.0 };
                w.eng.add_rule(Rule { on: true, level, ..Rule::default() });
            }
            ui.add_space(4.0);
            rule(ui);
            journal(ui, w, s);
        })
    });
}

/// How many hundred shares fit in one order, 100 shares at the most.
fn fits(price: f64, limit: f64) -> f64 {
    if price > 0.0 { ((limit / price).floor() / 100.0).clamp(0.01, 1.0) } else { 1.0 }
}

/// How one alert stands, and whether that needs attention.
fn stands(w: &World, i: usize, r: &Rule) -> (String, bool) {
    let e = &w.eng;
    if e.elsewhere(r) {
        return (format!("Waits for {} prices", r.home.name()), false);
    }
    let mut say = vec![];
    let waits = e.waits(r).filter(|_| r.on && w.src.live());
    let known = e.known(r);
    let hit = known && r.on && if r.above { e.metric(r.metric) > r.level } else { e.metric(r.metric) < r.level };
    if known {
        let whose = if r.metric == Metric::YourPnl && e.account.is_some() { " in the paper account" } else { "" };
        let way = match e.quotes.alpha { a if r.metric != Metric::Forecast || a == 0.0 => "", a if a > 0.0 => " up", _ => " down" };
        say.push(format!("Now {}{way}{whose}{}", r.metric.text(e.metric(r.metric), 0), if hit { ", past the limit" } else { "" }));
        if hit && r.act.trades() && e.spent(i) {
            say.push("It waits for the next time".into());
        }
    }
    if let Some(x) = waits {
        say.push(format!("{} {x}", if known { "It waits for" } else { "Waits for" }));
    }
    if r.act == Act::Pause && w.src.live() {
        say.push("A live market can't be paused, so this only tells you".into());
    }
    if r.act == Act::Follow && known && r.metric != Metric::Forecast {
        say.push(match e.quotes.alpha { 0.0 => "There is no forecast now".into(), a => format!("The forecast is {}¢ {}", num(a.abs(), 2), if a > 0.0 { "up" } else { "down" }) });
    }
    let (worth, most) = (r.lots * e.mid(), w.orders.limits.order);
    let mut wrong = false;
    if r.act.trades() && r.act != Act::Close && !w.orders.with.options && worth.is_finite() {
        wrong = worth > most;
        say.push(if wrong { format!("About {}, over your {} limit for one order, so it would be refused", usd(worth, 0), usd(most, 0)) } else { format!("About {}", usd(worth, 0)) });
    }
    if r.act.trades() && !r.on {
        say.push("Off until you tick it".into());
    }
    (say.join(". "), hit || wrong)
}

fn rules(ui: &mut Ui, w: &mut World) {
    let (mut change, mut drop, mut adopt) = (None, None, None);
    let (live, options) = (w.src.live(), w.orders.with.options);
    let many = w.eng.rules.len();
    for (i, was) in w.eng.rules.clone().into_iter().enumerate() {
        let r = &mut was.clone();
        let name = format!("Alert {} of {many}", i + 1);
        ui.push_id(i, |ui| {
            let (row, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 66.0), Sense::hover());
            let (text, loud) = stands(w, i, &was);
            resp.widget_info(|| WidgetInfo::labeled(Role::Group, true, format!("{name}. {text}")));
            ui.painter().rect_filled(row, 6.0, PANEL);
            let area = row.shrink2(vec2(14.0, 5.0));
            let (top, low) = area.split_top_bottom_at_y(area.top() + 32.0);
            ui.scope_builder(UiBuilder::new().max_rect(top).layout(Layout::left_to_right(Align::Center)), |ui| {
                ui.checkbox(&mut r.on, "When").on_hover_text("Turn this alert on or off");
                let old = r.metric;
                let c = ComboBox::from_id_salt("metric").width(196.0).selected_text(r.metric.name()).truncate().show_ui(ui, |ui| {
                    for m in Metric::ALL {
                        ui.selectable_value(&mut r.metric, m, m.name());
                    }
                });
                named(&c.response, format!("{name}, what it watches"), r.metric.name());
                if r.metric != old {
                    let v = if w.eng.known(r) { w.eng.metric(r.metric) } else { 0.0 };
                    let step = r.metric.unit().2;
                    // The price starts 1% away, or the alert would fire at once.
                    r.level = (v * if r.metric == Metric::Price { if r.above { 1.01 } else { 0.99 } } else { 1.0 } / step).round() * step;
                }
                choose(ui, &mut r.above, &[(true, "goes above"), (false, "falls below")]);
                let m = r.metric;
                draft(ui, vec2(100.0, 30.0), "level", &mut r.level, |v| DragValue::new(v).range(-1e9..=1e9).speed(m.unit().2).custom_formatter(move |v, _| m.text(v, 0)).custom_parser(|s| {
                    s.replace([',', '$', ' ', '%', '¢'], "").replace("shares", "").replace('−', "-").parse().ok()
                }))
                .on_hover_text("Its limit. Drag, or click to type");
                ui.label(dim("then"));
                let was_act = r.act;
                let c = ComboBox::from_id_salt("act").width(150.0).height(260.0).selected_text(r.act.name()).show_ui(ui, |ui| {
                    // Nobody can pause the real market.
                    for a in Act::ALL.into_iter().filter(|a| !live || *a != Act::Pause || was_act == Act::Pause) {
                        ui.selectable_value(&mut r.act, a, a.name());
                    }
                });
                named(&c.response, format!("{name}, what it does"), r.act.name());
                if r.act.trades() && !was_act.trades() {
                    r.lots = fits(w.eng.mid() / 100.0, w.orders.limits.order);
                }
                if r.act.trades() && r.act != Act::Close {
                    let a = r.act;
                    let (least, by) = if options { (1.0, 0.05) } else { (0.01, 0.01) };
                    draft(ui, vec2(100.0, 30.0), "lots", &mut r.lots, |v| DragValue::new(v).speed(by).range(least..=100.0).clamp_existing_to_range(false).custom_formatter(move |v, _| amount(a, options, v)).custom_parser(move |s| {
                        let n: f64 = s.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse().ok()?;
                        Some(if options { n.round() } else { n.round() / 100.0 }.max(least))
                    }))
                    .on_hover_text("Drag, or click to type. The Orders page decides where it goes");
                    r.lots = (100.0 * r.lots).round() / 100.0;
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Remove").clicked() {
                        drop = Some(i);
                    }
                });
            });
            ui.scope_builder(UiBuilder::new().max_rect(low).layout(Layout::left_to_right(Align::Center)), |ui| {
                ui.add_space(26.0);
                if w.eng.elsewhere(&was) && ui.add(slight("Use it here")).on_hover_text("Watch the prices that are on now instead").clicked() {
                    adopt = Some(i);
                }
                ui.add(Label::new(small(&text).color(if loud { INK } else { DIM })).truncate());
            });
        });
        if *r != was {
            change = Some((i, *r));
        }
    }
    follow(ui);
    if let Some((i, r)) = change {
        w.eng.change_rule(i, r);
    }
    if let Some(i) = adopt {
        w.eng.adopt(i);
    }
    if let Some(i) = drop {
        w.eng.remove_rule(i);
    }
}

fn journal(ui: &mut Ui, w: &World, s: &mut Alerts) {
    ui.horizontal(|ui| {
        ui.label(head("What happened", 17.0));
        ui.add_space(8.0);
        choose(ui, &mut s.only, &[(false, "Everything"), (true, "Alerts only")]);
        if !w.src.live() {
            ui.add_space(8.0);
            ui.label(small("In the time of the market's day, not of your clock."));
        }
    });
    ui.add_space(2.0);
    let rows: Vec<_> = w.eng.log.iter().rev().filter(|n| !s.only || n.alert.is_some()).collect();
    if rows.is_empty() {
        ui.label(dim(if s.only { "No alert has fired yet." } else { "Nothing yet. Trades you make, changes in the market and alerts appear here." }));
    }
    ScrollArea::vertical().id_salt("log").auto_shrink([false; 2]).show_rows(ui, 24.0, rows.len(), |ui, range| {
        paged(ui);
        ui.spacing_mut().item_spacing.y = 0.0;
        for n in &rows[range] {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            let when = clock(w.clock0 + n.t);
            resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{when} {}: {}", n.who, n.text)));
            let p = ui.painter();
            let y = r.center().y;
            p.text(pos2(r.left(), y), Align2::LEFT_CENTER, when, body(14.0), DIM);
            p.text(pos2(r.left() + 80.0, y), Align2::LEFT_CENTER, n.who, strong(14.0), if n.alert.is_some() { RED } else { INK });
            p.text(pos2(r.left() + 150.0, y), Align2::LEFT_CENTER, &n.text, body(14.0), INK);
        }
    });
}
