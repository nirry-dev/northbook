//! Rules that watch the market for you, and a record of what happened.

use super::theme::*;
use super::orders::amount;
use crate::engine::{Act, MODELS, Metric, Rule};
use crate::feed::{Link, World};
use crate::fmt::*;
use eframe::egui::*;

pub fn defaults() -> Vec<Rule> {
    vec![
        Rule { on: true, metric: Metric::Stress, above: true, level: 60.0, act: Act::Tell, lots: 1.0 },
        Rule { on: true, metric: Metric::MakerPnl, above: false, level: -1000.0, act: Act::StopQuoting, lots: 1.0 },
        Rule { on: false, metric: Metric::Shortfall, above: true, level: 120.0, act: Act::Pause, lots: 1.0 },
    ]
}

pub struct Alerts {
    pub only: bool,
}

pub fn value(m: Metric, v: f64) -> String {
    let (a, b, step) = m.unit();
    let dp = if step >= 1.0 { 0 } else if step >= 0.1 { 1 } else { 2 };
    format!("{}{a}{}{b}", if v < 0.0 { "−" } else { "" }, num(v.abs(), dp))
}

pub fn show(ui: &mut Ui, w: &mut World, s: &mut Alerts) {
    CentralPanel::no_frame().show(ui, |ui| {
        wide(ui, |ui| {
            let on = w.eng.rules.iter().filter(|r| r.on).count();
            // The simulator and recorded days race through the half hour that the models need. Live prices can't.
            let waits: Vec<_> = w.eng.rules.iter().filter(|r| r.on && w.src.live()).filter_map(|r| w.eng.waits(r)).collect();
            let late = waits.iter().filter(|x| **x == MODELS).count();
            ui.label(head(match on - waits.len() {
                // After a lost connection the last prices stay on the screen.
                _ if on > 0 && w.src.live() && w.link != Link::Live => "No alert is watching the market. Its prices have stopped.".to_string(),
                0 if !waits.is_empty() => "No alert is watching the market yet.".into(),
                0 => "No alerts are on.".into(),
                1 => "One alert is watching the market.".into(),
                n => format!("{n} alerts are watching the market."),
            }, 22.0));
            ui.label(dim("Each one fires once when its limit is crossed. It can fire again after the value has been back inside for a minute."));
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
            rules(ui, w);
            ui.add_space(6.0);
            rule(ui);
            journal(ui, w, s);
        })
    });
}

fn rules(ui: &mut Ui, w: &mut World) {
    let (mut change, mut drop) = (None, None);
    for (i, was) in w.eng.rules.clone().into_iter().enumerate() {
        let r = &mut was.clone();
        ui.push_id(i, |ui| {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::hover());
            ui.painter().rect_filled(row, 6.0, PANEL);
            let (now, known) = (w.eng.metric(r.metric), w.eng.known(&was));
            ui.scope_builder(UiBuilder::new().max_rect(row.shrink2(vec2(14.0, 5.0))).layout(Layout::left_to_right(Align::Center)), |ui| {
                ui.checkbox(&mut r.on, "When").on_hover_text("Turn this alert on or off");
                let old = r.metric;
                ComboBox::from_id_salt("metric").width(200.0).selected_text(r.metric.name()).show_ui(ui, |ui| {
                    for m in Metric::ALL {
                        ui.selectable_value(&mut r.metric, m, m.name());
                    }
                });
                if r.metric != old {
                    r.level = if w.eng.known(r) { (w.eng.metric(r.metric) / r.metric.unit().2).round() * r.metric.unit().2 } else { 0.0 };
                }
                choose(ui, &mut r.above, &[(true, "goes above"), (false, "falls below")]);
                let m = r.metric;
                draft(ui, vec2(96.0, 30.0), "level", &mut r.level, |v| DragValue::new(v).speed(m.unit().2).custom_formatter(move |v, _| value(m, v)).custom_parser(|s| {
                    s.replace([',', '$', ' ', '%', '¢'], "").replace("shares", "").replace('−', "-").parse().ok()
                }))
                .on_hover_text("Drag, or click to type");
                ui.label(dim("then"));
                ComboBox::from_id_salt("act").width(160.0).height(260.0).selected_text(r.act.name()).show_ui(ui, |ui| {
                    for a in Act::ALL {
                        ui.selectable_value(&mut r.act, a, a.name());
                    }
                });
                if r.act.trades() && r.act != Act::Close {
                    let (a, options) = (r.act, w.orders.with.options);
                    draft(ui, vec2(96.0, 30.0), "lots", &mut r.lots, |v| DragValue::new(v).speed(0.05).range(1.0..=100.0).custom_formatter(move |v, _| amount(a, options, v.round())).custom_parser(move |s| {
                        let n: f64 = s.chars().filter(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse().ok()?;
                        Some((if options { n } else { n / 100.0 }).round().max(1.0))
                    }))
                    .on_hover_text("Drag, or click to type. The Orders page decides where it goes");
                    r.lots = r.lots.round();
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Remove").clicked() {
                        drop = Some(i);
                    }
                    let waits = w.eng.waits(&was).filter(|_| was.on && w.src.live()).map(|x| format!("Waits for {x}"));
                    if known {
                        let hit = r.on && if r.above { now > r.level } else { now < r.level };
                        let whose = if r.metric == Metric::YourPnl && w.eng.account.is_some() { " in the paper account" } else { "" };
                        let more = match (&waits, hit, r.act.trades()) {
                            (_, true, true) if w.eng.spent(i) => ", past the limit. It waits for the next time".into(),
                            (Some(x), _, _) => format!("{}. {x}", if hit { ", past the limit" } else { "" }),
                            (_, true, _) => ", past the limit".into(),
                            (_, false, true) if !r.on => ". Off until you tick it".into(),
                            _ => String::new(),
                        };
                        ui.add(Label::new(RichText::new(format!("Now {}{whose}{more}", value(r.metric, now))).color(if hit { INK } else { DIM })).truncate());
                    } else if let Some(x) = waits {
                        ui.add(Label::new(dim(x)).truncate());
                    }
                });
            });
        });
        if *r != was {
            change = Some((i, *r));
        }
    }
    if let Some((i, r)) = change {
        w.eng.change_rule(i, r);
    }
    if let Some(i) = drop {
        w.eng.remove_rule(i);
    }
    ui.add_space(2.0);
    if ui.add_enabled(w.eng.rules.len() < 8, Button::new("Add an alert")).clicked() {
        w.eng.add_rule(Rule { on: true, metric: Metric::Position, above: true, level: 600.0, act: Act::Tell, lots: 1.0 });
    }
}

fn journal(ui: &mut Ui, w: &World, s: &mut Alerts) {
    ui.horizontal(|ui| {
        ui.label(head("What happened", 17.0));
        ui.add_space(8.0);
        choose(ui, &mut s.only, &[(false, "Everything"), (true, "Alerts only")]);
    });
    ui.add_space(2.0);
    let rows: Vec<_> = w.eng.log.iter().rev().filter(|n| !s.only || n.alert.is_some()).collect();
    if rows.is_empty() {
        ui.label(dim(if s.only { "No alert has fired yet." } else { "Nothing yet. Trades you make, regime changes and alerts appear here." }));
    }
    ScrollArea::vertical().id_salt("log").auto_shrink([false; 2]).show_rows(ui, 24.0, rows.len(), |ui, range| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for n in &rows[range] {
            let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 24.0), Sense::hover());
            resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{} {}: {}", clock(w.clock0 + n.t), n.who, n.text)));
            let p = ui.painter();
            let y = r.center().y;
            p.text(pos2(r.left(), y), Align2::LEFT_CENTER, clock(w.clock0 + n.t), body(14.0), DIM);
            p.text(pos2(r.left() + 80.0, y), Align2::LEFT_CENTER, n.who, strong(14.0), if n.alert.is_some() { RED } else { INK });
            p.text(pos2(r.left() + 150.0, y), Align2::LEFT_CENTER, &n.text, body(14.0), INK);
        }
    });
}
