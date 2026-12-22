//! Plan the sale of a large position and see how it does on many simulated days.

use super::plot::*;
use super::theme::*;
use crate::exec::*;
use crate::fmt::*;
use crate::lab::Lab;
use crate::math::{quantile, sorted};
use eframe::egui::*;
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Receiver;

const HUE: [Color32; 3] = [RED, INDIGO, TEAL];

pub struct Execution {
    pub plan: Plan,
    job: Option<(Plan, Arc<Job>, Receiver<(Plan, [Outcome; 3])>)>,
    pub past: Vec<(Plan, [Outcome; 3])>,
}

impl Default for Execution {
    fn default() -> Self {
        Execution { plan: Plan { lots: 600.0, minutes: 20.0, urgency: 2.0, shock: false, runs: 300 }, job: None, past: vec![] }
    }
}

impl Execution {
    fn start(&mut self, ctx: &Context, l: &Lab) {
        if let Some(j) = &self.job {
            j.1.stop.store(true, Relaxed);
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let job = Arc::new(Job::default());
        let c = ctx.clone();
        run(self.plan, l.exec.sigma, l.exec.eta, job.clone(), tx, move || c.request_repaint());
        self.job = Some((self.plan, job, rx));
    }

    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    fn poll(&mut self) {
        if let Some(r) = self.job.as_ref().and_then(|j| j.2.try_recv().ok()) {
            self.past.push(r);
            if self.past.len() > 6 {
                self.past.remove(0);
            }
            self.job = None;
        }
    }
}

fn describe(p: &Plan) -> String {
    format!("{} shares, {} min, urgency {}{}", num(100.0 * p.lots, 0), num(p.minutes, 0), num(p.urgency, 1), if p.shock { ", shock" } else { "" })
}

pub fn show(ui: &mut Ui, l: &Lab, s: &mut Execution) {
    s.poll();
    let done = s.past.last().map(|r| r.0);
    let current = s.job.as_ref().map(|j| j.0).or(done);
    // React to a change as soon as the pointer lets go.
    if current != Some(s.plan) && !ui.input(|i| i.pointer.any_down()) {
        s.start(ui.ctx(), l);
    }
    rail(ui, "exec-rail", |ui| controls(ui, s));
    CentralPanel::no_frame().show(ui, |ui| {
        wide(ui, |ui| {
            let Some((p, r)) = s.past.last().cloned() else {
                ui.label(head("Selling on simulated days", 22.0));
                return schedule_chart(ui, l, &s.plan, 230.0);
            };
            let best = (0..3).min_by(|a, b| r[*a].mean.total_cmp(&r[*b].mean)).unwrap();
            let safe = (0..3).min_by(|a, b| r[*a].worst.total_cmp(&r[*b].worst)).unwrap();
            let close = (r[1].mean - r[2].mean).abs() < 2.0 * r[1].se.hypot(r[2].se);
            let title = if best != 0 && close {
                let bad = if (r[1].worst - r[2].worst).abs() < 0.5 { String::new() } else { format!(" {} had the smaller bad days.", NAMES[safe]) };
                format!("Even slices and your plan cost about the same.{bad}")
            } else {
                format!("{} costs least on average: {}.", NAMES[best], usd(r[best].mean, 0))
            };
            ui.label(head(title, 22.0));
            let stale = p != s.plan;
            ui.label(dim(format!("{} simulated days, the same days for all three. {}{}", num(p.runs as f64, 0), describe(&p), if stale { ". Updating" } else { "" })));
            ui.add_space(6.0);
            let free = ui.available_height() - 24.0 - if s.past.len() < 2 { 22.0 } else { 26.0 + 26.0 * s.past.len().min(4) as f32 };
            schedule_chart(ui, l, &s.plan, (0.46 * free).clamp(170.0, 420.0));
            ui.add_space(8.0);
            spread(ui, &p, &r, (0.54 * free).clamp(200.0, 460.0));
            ui.add_space(8.0);
            history(ui, s);
        })
    });
}

fn controls(ui: &mut Ui, s: &mut Execution) {
    ui.horizontal(|ui| {
        ui.label(head("Your sale", 17.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let d = Execution::default().plan;
            if ui.add_enabled(s.plan != d, Button::new("Reset")).on_hover_text("Back to the sale the lab tested").clicked() {
                s.plan = d;
            }
        });
    });
    ui.label(small("Sell a large position in the simulated stock. Results update when you let go of a slider."));
    ui.add_space(4.0);
    let p = &mut s.plan;
    let mut sh = 100.0 * p.lots;
    knob(ui, "Shares to sell", num(sh, 0), "The best bid usually shows about 2,000 shares", Slider::new(&mut sh, 2000.0..=150_000.0).step_by(2000.0));
    p.lots = (sh / 100.0).round();
    knob(ui, "Time allowed", format!("{} minutes", num(p.minutes, 0)), "The sale starts five minutes into the day", Slider::new(&mut p.minutes, 5.0..=60.0).step_by(1.0));
    knob(ui, "Urgency of your plan", match p.urgency { v if v < 0.05 => "0, even slices".into(), v => num(v, 1) }, "Almgren-Chriss risk aversion. Higher sells more at the start", Slider::new(&mut p.urgency, 0.0..=8.0).step_by(0.1));
    // A sale of five minutes is over when the shock would come.
    let room = p.minutes > 5.0;
    p.shock &= room;
    ui.add_enabled(room, Checkbox::new(&mut p.shock, "Liquidity shock at minute 5 of the sale")).on_hover_text("80% of resting orders leave for five minutes, fair value drops 25¢ and sellers rush in").on_disabled_hover_text("A sale this short is over before the shock comes");
    ui.add_space(4.0);
    ui.label("Simulated days");
    choose(ui, &mut p.runs, &[(100, "100"), (300, "300"), (1000, "1,000")]);
    ui.add_space(8.0);
    if let Some((q, j, _)) = &s.job {
        let f = j.done.load(Relaxed) as f32 / q.runs as f32;
        ui.add(ProgressBar::new(f).desired_height(6.0).fill(TEAL));
        ui.label(small(format!("{} of {} days", num(j.done.load(Relaxed) as f64, 0), num(q.runs as f64, 0))));
    }
    rule(ui);
    ui.label(small("Costs are measured against the price when the sale began, before commissions. The simulator is a model: real impact can be larger and last longer."));
}

/// Shares left over time. Follows the sliders while they move.
fn schedule_chart(ui: &mut Ui, l: &Lab, p: &Plan, h: f32) {
    let c = p.schedule(l.exec.sigma, l.exec.eta);
    let total = 100.0 * p.lots;
    let g = plot(ui, vec2(ui.available_width(), h), [66.0, 14.0, 26.0, 24.0], (0.0, p.minutes), (0.0, total * 1.04), "Shares left to sell over time");
    let top = g.resp.rect.left_top();
    g.p.text(top, Align2::LEFT_TOP, "Shares left to sell", strong(13.5), INK);
    g.p.text(pos2(g.r.right(), top.y), Align2::RIGHT_TOP, format!("The formula expects your plan to cost {} give or take {}", usd(c.cost, 0), usd(c.sd, 0)), body(13.0), DIM);
    g.grid_y(4, |v, _| num(v, 0));
    let every = [1.0, 2.0, 5.0, 10.0].into_iter().find(|s| p.minutes / s <= 8.0).unwrap_or(10.0);
    g.grid_x(&(0..=(p.minutes / every) as usize).map(|k| k as f64 * every).collect::<Vec<_>>(), |v| format!("{} min", num(v, 0)));
    if p.shock {
        let (a, b) = (g.sx(5.0), g.sx(10f64.min(p.minutes)));
        g.c.rect_filled(Rect::from_x_y_ranges(a..=b.max(a), g.r.y_range()), 0.0, fade(RED, 0.16));
        g.p.text(pos2(a + 6.0, g.r.top() + 2.0), Align2::LEFT_TOP, "Shock", body(13.0), INK);
    }
    let step = p.minutes / 40.0;
    // Each slice is sold at the start of its step.
    let even = |k: usize| total * (1.0 - (k + 1) as f64 / 40.0);
    let draw = |left: &dyn Fn(usize) -> f64, c, w| g.steps(std::iter::once((0.0, total)).chain((0..40).map(|k| (k as f64 * step, left(k)))).chain([(p.minutes, 0.0)]), c, w);
    draw(&even, INDIGO, 1.6);
    draw(&|k| 100.0 * c.hold[k + 1], TEAL, 2.2);
    let k = 14;
    let (y1, y2) = (100.0 * c.hold[k + 1], even(k));
    if (0..40).all(|k| (100.0 * c.hold[k + 1] - even(k)).abs() < 1e-3 * total) {
        g.tag(k as f64 * step, y2, vec2(8.0, -4.0), Align2::LEFT_BOTTOM, "Even slices, and your plan is the same", INK);
    } else if (g.sy(y1) - g.sy(y2)).abs() > 24.0 {
        g.tag(k as f64 * step, y1, vec2(-8.0, 6.0), Align2::RIGHT_TOP, "Your plan", INK);
        g.tag(k as f64 * step, y2, vec2(8.0, -4.0), Align2::LEFT_BOTTOM, "Even slices", INK);
    } else {
        g.tag(k as f64 * step, y2, vec2(8.0, -4.0), Align2::LEFT_BOTTOM, "Even slices, and your plan just below", INK);
    }
    if let Some(x) = g.hover() {
        let k = ((x / step) as usize).min(39);
        g.tip(k as f64 * step, &[
            row(&format!("Minute {}", num(k as f64 * step, 1)), "".into(), Color32::TRANSPARENT),
            row("Your plan sells", num(100.0 * c.slices[k], 0), TEAL),
            row("Even slices sells", num(total / 40.0, 0), INDIGO),
            row("Your plan has left", num(100.0 * c.hold[k + 1], 0), TEAL),
        ]);
    }
}

/// Cost on every simulated day, one row per method.
fn spread(ui: &mut Ui, p: &Plan, r: &[Outcome; 3], h: f32) {
    let all = sorted(&r.iter().flat_map(|q| q.all.iter().copied()).collect::<Vec<_>>());
    let (lo, hi) = (quantile(&all, 0.002).min(0.0), quantile(&all, 0.998));
    let pad = 0.04 * (hi - lo);
    let g = plot(ui, vec2(ui.available_width(), h), [104.0, 178.0, 26.0, 24.0], (lo - pad, hi + pad), (0.0, 3.0), "Cost of each method on every simulated day");
    let top = g.resp.rect.left_top();
    let t = g.p.text(top, Align2::LEFT_TOP, "Cost on each day", strong(13.5), INK);
    g.p.text(pos2(t.right() + 12.0, top.y + 0.5), Align2::LEFT_TOP, "Tall line: average. Short line: average of the worst 2.5%", body(13.0), DIM);
    g.p.text(pos2(g.r.right() + 82.0, top.y), Align2::RIGHT_TOP, "Average", body(13.0), DIM);
    g.p.text(pos2(g.r.right() + 174.0, top.y), Align2::RIGHT_TOP, "Worst 2.5%", body(13.0), DIM);
    let t = ticks(g.x.0, g.x.1, 7);
    g.grid_x(&t, |v| usd(v, places(gap(&t))));
    for v in &t {
        g.vline(*v, fade(LINE, 0.75));
    }
    g.vline(0.0, EDGE);
    let n = 90;
    let w = (g.x.1 - g.x.0) / n as f64;
    let bins: Vec<Vec<f64>> = r.iter().map(|q| {
        let mut h = vec![0.0; n];
        for v in &q.all {
            let k = (v - g.x.0) / w;
            if k >= 0.0 && (k as usize) < n {
                h[k as usize] += 1.0;
            }
        }
        h
    }).collect();
    let most = bins.iter().flatten().copied().fold(1.0, f64::max);
    for k in 0..3 {
        let base = 2.0 - k as f64 + 0.08;
        for (b, v) in bins[k].iter().enumerate().filter(|q| *q.1 > 0.0) {
            let x = g.x.0 + b as f64 * w;
            g.bar(x + 0.08 * w, x + 0.92 * w, base, base + 0.8 * v / most, fade(HUE[k], 0.85));
        }
        g.c.hline(g.r.x_range(), g.sy(base), Stroke::new(1.0, LINE));
        let x = g.sx(r[k].mean);
        g.c.line_segment([pos2(x, g.sy(base)), pos2(x, g.sy(base + 0.86))], Stroke::new(2.0, INK));
        let x = g.sx(r[k].worst);
        g.c.line_segment([pos2(x, g.sy(base)), pos2(x, g.sy(base + 0.3))], Stroke::new(2.0, INK));
        let y = g.sy(base + 0.32);
        g.p.text(pos2(g.r.left() - 10.0, y), Align2::RIGHT_CENTER, NAMES[k], body(14.0), INK);
        g.p.text(pos2(g.r.right() + 82.0, y), Align2::RIGHT_CENTER, usd(r[k].mean, 0), strong(14.5), INK);
        g.p.text(pos2(g.r.right() + 82.0, y + 16.0), Align2::RIGHT_CENTER, format!("± {}", num(r[k].se, 0)), body(13.0), DIM);
        g.p.text(pos2(g.r.right() + 174.0, y), Align2::RIGHT_CENTER, usd(r[k].worst, 0), strong(14.5), INK);
    }
    if let Some(q) = g.resp.hover_pos().filter(|q| g.r.contains(*q)) {
        let k = (3.0 * (q.y - g.r.top()) / g.r.height()).clamp(0.0, 2.0) as usize;
        let x = g.hover().unwrap();
        let above = r[k].all.iter().filter(|v| **v > x).count() as f64 / r[k].all.len() as f64;
        g.tip(x, &[row(NAMES[k], "".into(), Color32::TRANSPARENT), row(&format!("Days costing over {}", usd(x, 0)), pct(above, 0), HUE[k]), row("Average a share", format!("{}¢", num(r[k].mean / p.lots, 2)), HUE[k])]);
    }
}

fn history(ui: &mut Ui, s: &mut Execution) {
    if s.past.len() < 2 {
        ui.label(small("Change the sale and earlier results stay here to compare."));
        return;
    }
    ui.label(RichText::new("Your plan in recent runs").font(strong(13.5)));
    let mut back = None;
    ScrollArea::vertical().id_salt("runs").auto_shrink([false, true]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 1.0;
        for (k, (p, r)) in s.past.iter().enumerate().rev() {
            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width() - 10.0, 25.0), Sense::click());
            resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Go back to {}", describe(p))));
            let c = ui.painter();
            if resp.hovered() || resp.has_focus() {
                c.rect_filled(rect, 5.0, RAISE);
            }
            if resp.has_focus() {
                c.rect_stroke(rect, 5.0, Stroke::new(1.5, INK), StrokeKind::Inside);
            }
            let y = rect.center().y;
            c.text(pos2(rect.left() + 8.0, y), Align2::LEFT_CENTER, describe(p), body(14.0), if k + 1 == s.past.len() { INK } else { DIM });
            c.text(pos2(rect.right() - 200.0, y), Align2::RIGHT_CENTER, format!("average {}", usd(r[2].mean, 0)), body(14.0), INK);
            c.text(pos2(rect.right() - 8.0, y), Align2::RIGHT_CENTER, format!("worst 2.5% {}", usd(r[2].worst, 0)), body(14.0), INK);
            if resp.on_hover_text("Go back to this sale").on_hover_cursor(CursorIcon::PointingHand).clicked() {
                back = Some(*p);
            }
        }
        follow(ui);
    });
    if let Some(p) = back {
        s.plan = p;
    }
}
