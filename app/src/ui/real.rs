//! What held up when the lab's claims met real data.

use super::theme::*;
use crate::lab::*;
use eframe::egui::*;

pub fn show(ui: &mut Ui, l: &Lab) {
    CentralPanel::no_frame().show(ui, |ui| {
        wide(ui, |ui| {
            let all = l.real.sections.iter().flat_map(|s| &s.rows);
            let (n, ok) = (all.clone().count(), all.filter(|r| r.passed).count());
            ui.label(head(format!("{ok} of {n} claims held up on real data."), 22.0));
            ui.label(dim("Each claim and its pass mark were written down before the data was opened. The chart shows the 90% range of a result, and the upright line is zero."));
            ui.add_space(6.0);
            ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                for s in &l.real.sections {
                    ui.label(head(&s.title, 17.0));
                    ui.add_space(2.0);
                    ui.label(small(format!("{}.", s.data)));
                    ui.add_space(6.0);
                    for r in &s.rows {
                        row(ui, r);
                    }
                    ui.add_space(22.0);
                }
            });
        })
    });
}

fn row(ui: &mut Ui, r: &Claim) {
    let w = ui.available_width() - 14.0;
    let (claim, result, chart, end) = (w * 0.44, w * 0.32, w * 0.12, w * 0.10);
    let gap = (w - claim - result - chart - end) / 3.0;
    let p = ui.painter();
    let a = p.layout(r.claim.clone(), body(14.0), INK, claim);
    let b = p.layout(r.result.clone(), body(14.0), DIM, result);
    let h = a.size().y.max(b.size().y) + 14.0;
    let (q, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    let word = if r.passed { "Passed" } else { "Failed" };
    resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{}. {}. {word}", r.claim, r.result)));
    if !ui.is_rect_visible(q) {
        return;
    }
    let p = ui.painter();
    p.hline(q.x_range(), q.top(), Stroke::new(1.0, LINE));
    let y = q.top() + 7.0;
    p.galley(pos2(q.left(), y), a, INK);
    p.galley(pos2(q.left() + claim + gap, y), b, DIM);
    let mid = y + 9.0;
    if let Some([lo, mean, hi]) = r.range {
        let c = Rect::from_min_size(pos2(q.left() + claim + result + 2.0 * gap, y), vec2(chart, 18.0));
        let m = lo.abs().max(hi.abs()).max(1e-12) * 1.08;
        let x = |v: f64| c.center().x + (v / m) as f32 * c.width() / 2.0;
        p.vline(c.center().x, c.y_range(), Stroke::new(1.0, EDGE));
        p.hline(x(lo)..=x(hi), mid, Stroke::new(2.0, if r.passed { TEAL } else { DIM }));
        p.circle(pos2(x(mean), mid), 4.0, if r.passed { TEAL } else { DIM }, Stroke::new(2.0, BG));
    }
    let x = q.right() - end + 6.0;
    if r.passed {
        p.circle_filled(pos2(x, mid), 4.0, TEAL);
    } else {
        p.circle_stroke(pos2(x, mid), 3.5, Stroke::new(1.5, DIM));
    }
    p.text(pos2(x + 11.0, mid), Align2::LEFT_CENTER, word, body(14.0), if r.passed { INK } else { DIM });
}
