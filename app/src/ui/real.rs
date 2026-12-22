//! What held up when the lab's claims met real data.

use super::plot::*;
use super::theme::*;
use crate::lab::*;
use eframe::egui::*;

#[derive(Default)]
pub struct Page {
    /// Show only claims with this answer.
    pub only: Option<Proof>,
}

pub fn show(ui: &mut Ui, l: &Lab, s: &mut Page) {
    CentralPanel::no_frame().show(ui, |ui| {
        wide(ui, |ui| {
            let n = |v: Proof| l.real.sections.iter().flat_map(|s| &s.rows).filter(|r| r.verdict == v).count();
            let [holds, no, open] = Proof::ALL.map(n);
            ui.label(head(format!("{holds} of {} claims hold on real data.", holds + no + open), 22.0));
            ui.add(Label::new(&l.real.answer).wrap());
            ui.label(dim(format!("{no} claims are false and {open} are not settled. One holds only if it held in every recording, with less than one chance in a thousand of luck in each.")));
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                let names = [(None, format!("All {}", holds + no + open)), (Some(Proof::Holds), format!("Hold {holds}")), (Some(Proof::False), format!("False {no}")), (Some(Proof::Open), format!("Not settled {open}"))];
                choose(ui, &mut s.only, &names.iter().map(|(v, n)| (*v, n.as_str())).collect::<Vec<_>>());
                ui.add_space(10.0);
                ui.label(small("In the charts each line is one recording: its result, and the range luck allows. The upright line is what it had to clear. Every row has its own scale."));
            });
            ui.add_space(4.0);
            ScrollArea::vertical().id_salt(("real", s.only.map(|v| v as usize))).auto_shrink([false; 2]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for q in &l.real.sections {
                    let rows: Vec<_> = q.rows.iter().filter(|r| s.only.is_none_or(|v| v == r.verdict)).collect();
                    if rows.is_empty() {
                        continue;
                    }
                    ui.label(head(&q.title, 17.0));
                    ui.add_space(2.0);
                    ui.label(small(format!("{}.", q.data)));
                    ui.add_space(6.0);
                    for r in rows {
                        claim(ui, r);
                    }
                    ui.add_space(22.0);
                }
                paged(ui);
                follow(ui);
            });
        })
    });
}

fn ink(v: Proof) -> Color32 {
    [TEAL, RED, DIM][v as usize]
}

/// A verdict as a shape and a word, so it reads without colour.
pub fn verdict(p: &Painter, at: Pos2, v: Proof) -> Rect {
    match v {
        Proof::Holds => _ = p.circle_filled(at, 4.0, TEAL),
        Proof::False => {
            for d in [1.0, -1.0] {
                p.line_segment([at + vec2(-3.5, -3.5 * d), at + vec2(3.5, 3.5 * d)], Stroke::new(2.0, RED));
            }
        }
        Proof::Open => _ = p.circle_stroke(at, 3.5, Stroke::new(1.5, DIM)),
    }
    p.text(at + vec2(11.0, 0.0), Align2::LEFT_CENTER, v.name(), body(14.0), if v == Proof::Open { DIM } else { INK })
}

fn claim(ui: &mut Ui, r: &Claim) {
    const STEP: f32 = 11.0;
    let w = ui.available_width() - 14.0;
    let (left, middle, chart, end) = (w * 0.37, w * 0.33, w * 0.15, 96.0);
    let gap = (w - left - middle - chart - end) / 3.0;
    let p = ui.painter();
    let a = p.layout(r.claim.clone(), body(14.0), INK, left);
    let b = p.layout(r.result.clone(), body(14.0), DIM, middle);
    let lines = STEP * r.seen.len() as f32;
    let h = a.size().y.max(b.size().y).max(lines) + 14.0;
    let (q, resp) = ui.allocate_exact_size(vec2(w, h), Sense::focusable_noninteractive());
    let reached = resp.has_focus();
    let each: String = r.seen.iter().map(|s| format!(" {}: {}, {} to {}.", s.name, r.show(s.mean), r.show(s.low), r.show(s.high))).collect();
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{}. {}. {}.{each}", r.claim, r.result, r.verdict.name())));
    if !ui.is_rect_visible(q) {
        return;
    }
    let p = ui.painter();
    p.hline(q.x_range(), q.top(), Stroke::new(1.0, LINE));
    if reached {
        p.rect_stroke(q, 5.0, Stroke::new(1.5, INK), StrokeKind::Outside);
    }
    let y = q.top() + 7.0;
    p.galley(pos2(q.left(), y), a, INK);
    p.galley(pos2(q.left() + left + gap, y), b, DIM);
    verdict(p, pos2(q.right() - end + 6.0, y + 9.0), r.verdict);
    if r.seen.is_empty() {
        return;
    }
    let area = Rect::from_min_size(pos2(q.left() + left + middle + 2.0 * gap, y + 2.0), vec2(chart, lines.max(14.0)));
    let x = span(r.seen.iter().flat_map(|s| [&s.low, &s.high]).chain(&r.marks), 0.05);
    let g = on(p, area, resp, BARE, x, (0.0, 1.0));
    for m in &r.marks {
        g.p.vline(g.sx(*m), area.y_range(), Stroke::new(1.0, EDGE));
    }
    for (k, s) in r.seen.iter().enumerate() {
        let y = area.top() + 5.0 + STEP * k as f32;
        g.p.hline(g.sx(s.low)..=g.sx(s.high), y, Stroke::new(2.0, fade(ink(s.verdict), 0.8)));
        g.p.circle(pos2(g.sx(s.mean), y), 3.5, ink(s.verdict), Stroke::new(1.5, BG));
    }
    if reached || g.resp.hover_pos().is_some_and(|q| area.expand(6.0).contains(q)) {
        let rows: Vec<_> = r.seen.iter().map(|s| row(&s.name, format!("{}, {} to {}", r.show(s.mean), r.show(s.low), r.show(s.high)), ink(s.verdict))).collect();
        g.readout(area.right(), &rows);
    }
}
