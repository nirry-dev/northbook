//! The 31 daily ideas, judged by rules the user can change.

use super::plot::*;
use super::theme::*;
use crate::fmt::*;
use crate::lab::*;
use eframe::egui::*;

#[derive(Clone, Copy, PartialEq)]
enum Col {
    Name,
    Sharpe,
    Luck,
    Double,
    Verdict,
}

pub struct Ideas {
    pub judge: Judge,
    settled: Judge,
    pub tried: u32,
    pub sel: usize,
    sort: (Col, bool),
    verdict: Option<(Judge, Verdict)>,
    official: Verdict,
    curves: Option<((usize, Judge), Vec<(usize, f64)>, Vec<(usize, f64)>)>,
}

impl Ideas {
    pub fn new(l: &Lab) -> Self {
        let j = l.official();
        let sel = l.ideas.iter().position(|i| i.official.vault.is_some()).unwrap_or(0);
        Ideas { judge: j, settled: j, tried: 0, sel, sort: (Col::Sharpe, true), verdict: None, official: l.judge(&j), curves: None }
    }
}

fn year(l: &Lab, t: usize) -> f64 {
    let d = &l.dates[t.min(l.dates.len() - 1)];
    d[..4].parse::<f64>().unwrap() + (d[5..7].parse::<f64>().unwrap() - 1.0) / 12.0 + d[8..10].parse::<f64>().unwrap() / 365.0
}

pub fn show(ui: &mut Ui, l: &Lab, s: &mut Ideas) {
    if s.verdict.as_ref().is_none_or(|v| v.0 != s.judge) {
        s.verdict = Some((s.judge, l.judge(&s.judge)));
    }
    if s.judge != s.settled && !ui.input(|i| i.pointer.any_down()) {
        s.settled = s.judge;
        if s.judge != l.official() {
            s.tried += 1;
        }
    }
    let v = s.verdict.as_ref().unwrap().1.clone();
    rail(ui, "ideas-rail", |ui| controls(ui, l, s, &v));
    CentralPanel::no_frame().show(ui, |ui| {
        wide(ui, |ui| {
            let n = v.rows.iter().filter(|r| r.pass).count();
            let own = s.judge != l.official();
            ui.label(head(
                match (own, n) {
                    (false, _) => l.finding(),
                    (true, 0) => "No idea passes your rules.".into(),
                    (true, 1) => "One of 31 ideas passes your rules.".into(),
                    (true, n) => format!("{n} of 31 ideas pass your rules."),
                },
                22.0,
            ));
            ui.label(dim("Each dot is one idea on 22 US-listed funds, after costs. The bars show the best of 31 worthless ideas in simulated markets, so a dot has to clear them to mean anything."));
            strip(ui, l, s, &v);
            ui.add_space(4.0);
            let h = ui.available_height();
            ui.horizontal_top(|ui| {
                let left = (ui.available_width() * 0.6).max(520.0);
                ui.allocate_ui_with_layout(vec2(left, h), Layout::top_down(Align::Min), |ui| table(ui, l, s, &v));
                ui.add_space(14.0);
                ui.allocate_ui_with_layout(vec2(ui.available_width(), h), Layout::top_down(Align::Min), |ui| {
                    ScrollArea::vertical().id_salt("detail").auto_shrink([false; 2]).show(ui, |ui| detail(ui, l, s, &v));
                });
            });
        })
    });
}

fn controls(ui: &mut Ui, l: &Lab, s: &mut Ideas, v: &Verdict) {
    let j = &mut s.judge;
    ui.horizontal(|ui| {
        ui.label(head("Your rules", 17.0));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add_enabled(*j != l.official(), Button::new("Reset")).on_hover_text("Back to the lab's registered rules").clicked() {
                *j = l.official();
            }
        });
    });
    ui.label(small("The lab registered these rules, then changed the luck test after its first results. Change them and see which verdicts hold."));
    ui.add_space(4.0);
    if l.daily {
        knob(ui, "Trading costs", format!("{}×", num(j.costs, 2)), "1× is IBKR Canada's price list plus half the bid-ask gap", Slider::new(&mut j.costs, 0.0..=3.0).step_by(0.05));
        ui.label("Market exposure removed by");
        choose(ui, &mut j.hedge, &Hedge::ALL.map(|h| (h, h.name())));
        ui.add_enabled_ui(j.hedge != Hedge::None, |ui| {
            knob(ui, "Yearly cost of that hedge", pct(j.carry, 1), "The lab charged nothing for holding the hedge. A real one costs borrowing or fund fees", Slider::new(&mut j.carry, 0.0..=0.03).step_by(0.001));
        });
        rule(ui);
    }
    knob(ui, "Must beat luck by", pct(j.luck, 0), "Share of worthless-idea searches whose best result this one has to beat", Slider::new(&mut j.luck, 0.5..=0.99).step_by(0.01));
    ui.label("Market states it must work in");
    choose(ui, &mut j.regimes, &[(0, "0"), (1, "1"), (2, "2"), (3, "3")]);
    ui.add_space(4.0);
    knob(ui, "Overfitting risk allowed", pct(j.pbo, 0), "How often the best idea in one half of the data may land in the bottom half of the other", Slider::new(&mut j.pbo, 0.05..=1.0).step_by(0.05));
    if l.daily {
        ui.checkbox(&mut j.winners_only, "Measure it among winners only").on_hover_text("Leaves out ideas that lose money, which are easy to beat");
    }
    let c = if v.pbo > j.pbo { RED } else { INK };
    pair(ui, &format!("Risk now, {} ideas", v.pbo_of), pct(v.pbo, 0), c);
    let y = |t: usize| l.dates[t.min(l.dates.len() - 1)][..4].to_string();
    let (mut a, mut b) = (j.from, j.to);
    if l.daily {
        rule(ui);
        knob(ui, "Research starts", y(a), "Drop early years", Slider::new(&mut a, l.start..=l.split - 756).step_by(21.0));
        knob(ui, "Research ends", y(b - 1), "Drop late years. The held-back years after 2021 cannot be added", Slider::new(&mut b, l.start + 756..=l.split).step_by(21.0));
    }
    if a != j.from {
        b = b.max(a + 756);
    } else if b != j.to {
        a = a.min(b - 756);
    }
    // The slider steps by a month; its far end is the split itself.
    (j.from, j.to) = (a, if l.split - b < 21 { l.split } else { b });
    // Land exactly on round values, so going away and back is the same as never leaving.
    for (v, n) in [(&mut j.costs, 20.0), (&mut j.carry, 1000.0), (&mut j.luck, 100.0), (&mut j.pbo, 20.0)] {
        *v = (*v * n).round() / n;
    }
    if s.tried > 0 {
        rule(ui);
        ui.label(format!("Settings tried: {}", s.tried));
        ui.label(small("Try enough settings and something passes by chance. A pass here is a question for new data, not a finding."));
    }
    if j.costs != 1.0 || j.hedge != Hedge::Trailing || j.carry > 0.0 || a != l.start || j.to != l.split {
        ui.label(small("The luck bar was measured with the original costs, hedge and years, so it is approximate here."));
    }
    if !l.daily {
        rule(ui);
        ui.label(small("Costs, the hedge and the years can be changed too, once each day's returns are on this computer. The prices behind them may not be passed on, so you make your own: see \"Daily returns for the Ideas page\" in the README."));
    }
}

/// Every idea against the range of luck.
fn strip(ui: &mut Ui, l: &Lab, s: &mut Ideas, v: &Verdict) {
    let sr: Vec<f64> = v.rows.iter().map(|r| r.sharpe).collect();
    let (lo, hi) = span(sr.iter().chain(&l.bar), 0.04);
    let (lo, hi) = (lo.max(-4.0).min(-1.0), hi.max(1.2));
    let g = plot(ui, vec2(ui.available_width(), 168.0), [10.0, 10.0, 20.0, 40.0], (lo, hi), (0.0, 1.0), "Sharpe ratio of each idea against the best of 31 worthless ideas");
    let n = 60;
    let step = (hi - lo) / n as f64;
    let mut h = vec![0.0f64; n];
    for b in &l.bar {
        let k = ((b - lo) / step) as usize;
        if k < n {
            h[k] += 1.0;
        }
    }
    let top = h.iter().copied().fold(1.0, f64::max);
    for (k, c) in h.iter().enumerate().filter(|q| *q.1 > 0.0) {
        let x = lo + k as f64 * step;
        g.bar(x + 0.06 * step, x + 0.94 * step, 0.0, 0.8 * c / top, EDGE);
    }
    g.p.hline(g.r.x_range(), g.r.bottom(), Stroke::new(1.0, EDGE));
    let t = ticks(lo, hi, 10);
    g.grid_x(&t, |v| num(v, places(gap(&t)).max(1)));
    g.p.text(pos2(g.r.right(), g.r.bottom() + 22.0), Align2::RIGHT_TOP, "Sharpe ratio over the research years", body(13.0), DIM);
    let right = v.bar < lo + 0.6 * (hi - lo);
    g.c.vline(g.sx(v.bar), g.r.y_range(), Stroke::new(1.5, TEAL));
    g.text(v.bar, 1.0, vec2(if right { 6.0 } else { -6.0 }, -18.0), if right { Align2::LEFT_TOP } else { Align2::RIGHT_TOP }, format!("Your luck bar, {}", num(v.bar, 2)), INK);
    // Dots stack upward where they would overlap.
    let mut order: Vec<usize> = (0..sr.len()).collect();
    order.sort_by(|a, b| sr[*a].total_cmp(&sr[*b]));
    let mut at = vec![Pos2::ZERO; sr.len()];
    let mut put: Vec<Pos2> = vec![];
    for i in order {
        let mut q = pos2(g.sx(sr[i].clamp(lo, hi)), g.r.bottom() - 9.0);
        while put.iter().any(|p| p.distance(q) < 13.0) {
            q.y -= 6.5;
        }
        put.push(q);
        at[i] = q;
    }
    let ptr = g.resp.hover_pos();
    let near = ptr.and_then(|p| (0..at.len()).map(|i| (at[i].distance(p), i)).filter(|q| q.0 < 13.0).min_by(|a, b| a.0.total_cmp(&b.0))).map(|q| q.1);
    for (i, q) in at.iter().enumerate() {
        // A ring for one that fails and a full dot for one that passes, so colour is not all that tells them apart.
        g.p.circle(*q, 6.0, if v.rows[i].pass { TEAL } else { BG }, Stroke::new(1.5, BG));
        if !v.rows[i].pass {
            g.p.circle_stroke(*q, 4.2, Stroke::new(2.0, INDIGO));
        }
        if i == s.sel || near == Some(i) {
            g.p.circle_stroke(*q, 8.0, Stroke::new(1.8, INK));
        }
    }
    let resp = g.resp.interact(Sense::click());
    if let Some(i) = near {
        let r = &v.rows[i];
        g.readout(at[i].x, &[row(&l.ideas[i].name, "".into(), Color32::TRANSPARENT), row("Sharpe ratio", num(r.sharpe, 2), Color32::TRANSPARENT), row("Beats luck", pct(r.luck, 0), Color32::TRANSPARENT), row("Your rules", r.why().into(), Color32::TRANSPARENT)]);
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            s.sel = i;
        }
    }
}

fn table(ui: &mut Ui, l: &Lab, s: &mut Ideas, v: &Verdict) {
    let w = ui.available_width() - 12.0;
    // A narrow window has no room for the costs column.
    let slim = w < 540.0;
    let at: [f32; 5] = if slim { [0.0, 0.475, 0.62, f32::NAN, 0.655] } else { [0.0, 0.445, 0.565, 0.695, 0.725] };
    let cols = [
        (Col::Name, "Idea", ""),
        (Col::Sharpe, "Sharpe", "Yearly return divided by how much it swings. 0 is no gain, 1 is good"),
        (Col::Luck, "Beats luck", "How often it beats the best of 31 worthless ideas"),
        (Col::Double, "At 2× costs", "The Sharpe ratio if every trade cost twice as much"),
        (Col::Verdict, "Your rules", "The first of your rules it fails, if any"),
    ];
    let (rect, _) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
    for (k, (c, name, hint)) in cols.iter().enumerate().filter(|q| at[q.0].is_finite()) {
        let right = (1..=3).contains(&k);
        let g = ui.painter().layout_no_wrap(name.to_string(), body(13.0), if s.sort.0 == *c { INK } else { DIM });
        let x = rect.left() + 8.0 + at[k] * (w - 8.0);
        let r = Rect::from_min_size(pos2(if right { x - g.size().x } else { x }, rect.top() + 3.0), g.size());
        let resp = ui.interact(r.expand2(vec2(5.0, 4.0)), ui.scope_id().with(("sort", k)), Sense::click());
        resp.widget_info(|| WidgetInfo::labeled(Role::Button, true, format!("Sort by {name}")));
        ui.painter().galley(r.min, g, DIM);
        if s.sort.0 == *c {
            let (y, d) = (r.center().y, if s.sort.1 { 1.0 } else { -1.0 });
            let q = pos2(r.right() + 8.0, y);
            ui.painter().add(Shape::convex_polygon(vec![q + vec2(-3.5, -2.0 * d), q + vec2(3.5, -2.0 * d), q + vec2(0.0, 3.0 * d)], INK, Stroke::NONE));
        }
        focus(ui, &resp);
        let resp = if hint.is_empty() { resp } else { resp.on_hover_text(*hint) };
        if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
            s.sort = (*c, if s.sort.0 == *c { !s.sort.1 } else { *c != Col::Name });
        }
    }
    let mut order: Vec<usize> = (0..v.rows.len()).collect();
    let val = |i: usize| {
        let r = &v.rows[i];
        match s.sort.0 {
            Col::Sharpe | Col::Name => r.sharpe,
            Col::Luck => r.luck,
            Col::Double => r.double,
            Col::Verdict => r.ok.iter().filter(|v| **v).count() as f64 + if r.pass { 10.0 } else { 0.0 } + if r.sharpe > 0.0 { 0.5 } else { 0.0 },
        }
    };
    if s.sort.0 == Col::Name {
        order.sort_by(|a, b| l.ideas[*a].name.cmp(&l.ideas[*b].name));
    } else {
        order.sort_by(|a, b| val(*a).total_cmp(&val(*b)).then(b.cmp(a)));
    }
    if s.sort.1 {
        order.reverse();
    }
    ScrollArea::vertical().id_salt("ideas").auto_shrink([false; 2]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        for i in order {
            let (r, resp) = ui.allocate_exact_size(vec2(w, 27.0), Sense::click());
            if !ui.is_rect_visible(r) {
                continue;
            }
            let (d, q) = (&l.ideas[i], &v.rows[i]);
            resp.widget_info(|| WidgetInfo::selected(Role::ListItem, true, s.sel == i, format!("{}, Sharpe {}, {}", d.claim, num(q.sharpe, 2), q.why())));
            let p = ui.painter();
            if s.sel == i || resp.hovered() || resp.has_focus() {
                p.rect_filled(r, 5.0, if s.sel == i { RAISE } else { PANEL });
            }
            if resp.has_focus() {
                p.rect_stroke(r, 5.0, Stroke::new(1.5, INK), StrokeKind::Inside);
            }
            let y = r.center().y;
            let x = |k: usize| r.left() + 8.0 + at[k] * (w - 8.0);
            let mut job = text::LayoutJob::simple_singleline(d.name.clone(), body(14.0), INK);
            job.wrap = text::TextWrapping::truncate_at_width(x(1) - x(0) - 40.0);
            let g = p.layout_job(job);
            p.galley(pos2(x(0), y - g.size().y / 2.0), g, INK);
            for (k, t, c) in [(1, num(q.sharpe, 2), tone(q.sharpe)), (2, pct(q.luck, 0), INK), (3, num(q.double, 2), tone(q.double))] {
                if at[k].is_finite() {
                    p.text(pos2(x(k), y), Align2::RIGHT_CENTER, t, body(14.0), c);
                }
            }
            let c = pos2(x(4) + 5.0, y);
            if q.pass { p.circle_filled(c, 4.0, TEAL) } else { p.circle_stroke(c, 3.5, Stroke::new(1.5, DIM)) };
            p.text(pos2(x(4) + 16.0, y), Align2::LEFT_CENTER, q.why(), body(14.0), if q.pass { INK } else { DIM });
            if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
                s.sel = i;
            }
        }
        paged(ui);
        follow(ui);
    });
}

fn detail(ui: &mut Ui, l: &Lab, s: &mut Ideas, v: &Verdict) {
    let (i, j) = (s.sel, s.judge);
    let (d, r, o) = (&l.ideas[i], &v.rows[i], &s.official.rows[i]);
    if s.curves.as_ref().is_none_or(|c| c.0 != (i, j)) {
        s.curves = Some(((i, j), l.curve(i, &j), l.curve(i, &l.official())));
    }
    let (_, mine, reg) = s.curves.as_ref().unwrap();
    ui.label(head(&d.claim, 17.0));
    ui.label(small(format!("{}. {}", d.family, d.model)));
    ui.add_space(2.0);
    let own = j != l.official();
    if l.daily {
        let xs = |t: usize| year(l, t);
        let y = span(mine.iter().map(|q| &q.1).chain(if own { reg.iter() } else { [].iter() }.map(|q| &q.1)), 0.08);
        let h = (ui.available_height() - 198.0).clamp(120.0, 330.0);
        let end = if d.official.vault.is_some() { l.dates.len() - 1 } else { l.split };
        let g = plot(ui, vec2(ui.available_width(), h), [46.0, 6.0, 22.0, 24.0], (xs(l.start), xs(end)), y, &format!("Growth of {}", d.claim));
        g.grid_y(4, |v, s| pct(v, places(100.0 * s)));
        g.grid_x(&ticks(g.x.0, g.x.1, 6), |v| num(v, 0).replace(',', ""));
        g.hline(0.0, EDGE);
        if j.from > l.start {
            g.c.rect_filled(Rect::from_x_y_ranges(g.r.left()..=g.sx(xs(j.from)), g.r.y_range()), 0.0, fade(BG, 0.6));
        }
        if own {
            g.line(reg.iter().map(|q| (xs(q.0), q.1)), DIM, 1.4);
        }
        g.line(mine.iter().filter(|q| q.0 <= l.split).map(|q| (xs(q.0), q.1)), TEAL, 1.8);
        g.line(mine.iter().filter(|q| q.0 + 5 >= l.split).map(|q| (xs(q.0), q.1)), RED, 1.8);
        let mut names = vec![("Your rules", TEAL)];
        if own {
            names.push(("As registered", DIM));
        }
        if d.official.vault.is_some() {
            g.vline(xs(l.split), DIM);
            names.push(("Held back", RED));
        }
        let mut x = g.resp.rect.left();
        for (n, c) in names {
            g.p.hline(x..=x + 12.0, g.resp.rect.top() + 9.0, Stroke::new(3.0, c));
            x = g.p.text(pos2(x + 17.0, g.resp.rect.top()), Align2::LEFT_TOP, n, body(13.0), INK).right() + 11.0;
        }
        if let Some(q) = g.hover() {
            let near = |c: &Vec<(usize, f64)>| c.iter().copied().min_by(|a, b| (xs(a.0) - q).abs().total_cmp(&(xs(b.0) - q).abs())).unwrap();
            let (a, b) = (near(mine), near(reg));
            let mut rows = vec![row(&l.dates[a.0], "".into(), Color32::TRANSPARENT), row("Your rules", pct(a.1, 1), TEAL)];
            if own {
                rows.push(row("As registered", pct(b.1, 1), DIM));
            }
            g.tip(xs(a.0), &rows);
        }
        ui.label(small("Running total of returns, scaled to 10% yearly volatility."));
    } else {
        ui.label(small("Its growth over time needs each day's returns, which are not on this computer."));
    }
    ui.add_space(4.0);
    pair(ui, "Your verdict", r.why().into(), if r.pass { TEAL } else { INK });
    pair(ui, "Registered verdict", d.official_words().into(), INK);
    pair(ui, "Works in", format!("{} of 3 market states", r.regimes), INK);
    pair(ui, "Costs a year", pct(r.cost_year, 1), INK);
    if let Some(q) = l.real.ideas.get(&d.id) {
        let [a, b] = &l.real.years;
        pair(ui, &format!("Sharpe, {a} to {b}"), format!("{}, {}", num(q.sharpe, 2), q.verdict.name().to_lowercase()), INK);
        if q.breakeven > 0.0 {
            pair(ui, "Nothing left then if a trade cost", pct(q.breakeven / 100.0, 2), INK);
        }
    }
    if let Some(q) = &d.official.vault {
        pair(ui, "Sharpe, held-back years", num(q.sharpe, 2), INK);
    } else if r.pass && !o.pass {
        ui.label(small("It failed the registered rules, so its held-back years were never opened and are not in this app."));
    }
}
