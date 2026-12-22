//! A small chart surface drawn with egui's painter: scales, axes, marks and a hover readout.

use super::theme::*;
use eframe::egui::{self, *};

pub struct Plot {
    pub p: Painter,
    /// The same painter clipped to the plot area.
    pub c: Painter,
    pub r: Rect,
    pub x: (f64, f64),
    pub y: (f64, f64),
    pub resp: Response,
}

/// Padding around the plot area: left, right, top, bottom.
pub type Pad = [f32; 4];
pub const AXES: Pad = [52.0, 14.0, 8.0, 24.0];
pub const BARE: Pad = [0.0, 0.0, 2.0, 2.0];

pub fn plot(ui: &mut Ui, size: Vec2, pad: Pad, x: (f64, f64), y: (f64, f64), name: &str) -> Plot {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Image, true, name));
    on(ui.painter(), rect, resp, pad, x, y)
}

pub fn on(p: &Painter, rect: Rect, resp: Response, pad: Pad, x: (f64, f64), y: (f64, f64)) -> Plot {
    let r = Rect::from_min_max(rect.min + vec2(pad[0], pad[2]), rect.max - vec2(pad[1], pad[3]));
    let fix = |a: (f64, f64)| if !(a.1 - a.0).is_finite() || a.1 <= a.0 { (a.0.min(0.0), a.0.min(0.0) + 1.0) } else { a };
    Plot { p: p.clone(), c: p.with_clip_rect(r.expand(1.5).intersect(p.clip_rect())), r, x: fix(x), y: fix(y), resp }
}

/// Smallest and largest finite values, widened by `pad` of the span.
pub fn span<'a>(v: impl IntoIterator<Item = &'a f64>, pad: f64) -> (f64, f64) {
    let (a, b) = v.into_iter().filter(|v| v.is_finite()).fold((f64::INFINITY, f64::NEG_INFINITY), |s, v| (s.0.min(*v), s.1.max(*v)));
    if a > b {
        return (0.0, 1.0);
    }
    let d = (b - a).max(1e-9) * pad;
    (a - d, b + d)
}

/// Round axis values covering the range, about `n` of them.
pub fn ticks(a: f64, b: f64, n: usize) -> Vec<f64> {
    let raw = (b - a) / n.max(1) as f64;
    let m = 10f64.powf(raw.log10().floor());
    let s = [1.0, 2.0, 5.0, 10.0].iter().map(|k| k * m).find(|s| *s >= raw * 0.999).unwrap_or(10.0 * m);
    let mut v = (a / s).ceil() * s;
    let mut out = vec![];
    while v <= b + 1e-9 * s && out.len() < 50 {
        out.push(if v.abs() < 1e-9 * s { 0.0 } else { v });
        v += s;
    }
    out
}

/// Decimals it takes to write steps of this size.
pub fn places(step: f64) -> usize {
    (0..6).find(|d| { let v = step * 10f64.powi(*d); v > 0.5 && (v - v.round()).abs() < 1e-6 * v }).unwrap_or(0) as usize
}

/// The distance between axis values.
pub fn gap(t: &[f64]) -> f64 {
    if t.len() > 1 { t[1] - t[0] } else { 1.0 }
}

/// A range no narrower than `least`, or noise would fill the whole chart.
pub fn at_least((a, b): (f64, f64), least: f64) -> (f64, f64) {
    let more = (0.5 * (least - (b - a))).max(0.0);
    (a - more, b + more)
}

impl Plot {
    pub fn sx(&self, v: f64) -> f32 {
        self.r.left() + ((v - self.x.0) / (self.x.1 - self.x.0)) as f32 * self.r.width()
    }
    pub fn sy(&self, v: f64) -> f32 {
        self.r.bottom() - ((v - self.y.0) / (self.y.1 - self.y.0)) as f32 * self.r.height()
    }
    pub fn at(&self, x: f64, y: f64) -> Pos2 {
        pos2(self.sx(x), self.sy(y))
    }
    /// The data x under the pointer.
    pub fn hover(&self) -> Option<f64> {
        let p = self.resp.hover_pos()?;
        self.r.expand(3.0).contains(p).then(|| self.x.0 + ((p.x - self.r.left()) / self.r.width()) as f64 * (self.x.1 - self.x.0))
    }

    /// Lines across at round values. `f` writes a value, and gets the step between them to know how finely.
    pub fn grid_y(&self, n: usize, f: impl Fn(f64, f64) -> String) {
        let t = ticks(self.y.0, self.y.1, n);
        let mut last = f32::INFINITY;
        for v in &t {
            let y = self.sy(*v);
            self.p.hline(self.r.x_range(), y, Stroke::new(1.0, fade(LINE, 0.75)));
            // In a low chart not every line has room for its value.
            if last - y < 13.0 {
                continue;
            }
            last = y;
            self.p.text(pos2(self.r.left() - 8.0, y), Align2::RIGHT_CENTER, f(*v, gap(&t)), body(13.0), DIM);
        }
    }
    pub fn grid_x(&self, at: &[f64], f: impl Fn(f64) -> String) {
        let mut last = f32::NEG_INFINITY;
        for v in at {
            let x = self.sx(*v);
            let g = self.p.layout_no_wrap(f(*v), body(13.0), DIM);
            let w = g.size().x / 2.0;
            let left = (x - w).clamp(self.r.left() - 4.0, (self.r.right() - 2.0 * w + 6.0).max(self.r.left()));
            if left < last + 10.0 {
                continue;
            }
            last = left + 2.0 * w;
            self.p.galley(pos2(left, self.r.bottom() + 5.0), g, DIM);
        }
    }
    pub fn hline(&self, y: f64, c: Color32) {
        self.c.hline(self.r.x_range(), self.sy(y), Stroke::new(1.0, c));
    }
    pub fn vline(&self, x: f64, c: Color32) {
        self.c.vline(self.sx(x), self.r.y_range(), Stroke::new(1.0, c));
    }

    /// A line through the points; non-finite values break it.
    pub fn line(&self, pts: impl IntoIterator<Item = (f64, f64)>, c: Color32, w: f32) {
        let mut run: Vec<Pos2> = vec![];
        let flush = |run: &mut Vec<Pos2>| {
            if run.len() > 1 {
                self.c.add(Shape::line(std::mem::take(run), Stroke::new(w, c)));
            }
            run.clear();
        };
        for (x, y) in pts {
            if !y.is_finite() {
                flush(&mut run);
                continue;
            }
            let q = self.at(x, y);
            // Many points can share a pixel column; keep the shape, drop exact repeats.
            if run.last().is_none_or(|l| (l.x - q.x).abs() + (l.y - q.y).abs() > 0.3) {
                run.push(q);
            }
        }
        flush(&mut run);
    }

    /// A step line, for quotes and positions that hold until changed.
    pub fn steps(&self, pts: impl IntoIterator<Item = (f64, f64)>, c: Color32, w: f32) {
        let mut last = f64::NAN;
        let v: Vec<_> = pts
            .into_iter()
            .flat_map(|(x, y)| {
                let a = [(x, if y.is_finite() { last } else { f64::NAN }), (x, y)];
                last = y;
                a
            })
            .collect();
        // A break followed by a value would start with NaN; `line` handles both.
        self.line(v, c, w);
    }

    pub fn dash(&self, pts: impl IntoIterator<Item = (f64, f64)>, c: Color32, w: f32) {
        let v: Vec<Pos2> = pts.into_iter().filter(|q| q.1.is_finite()).map(|(x, y)| self.at(x, y)).collect();
        self.c.extend(Shape::dashed_line(&v, Stroke::new(w, c), 5.0, 4.0));
    }

    /// The area between two curves.
    pub fn band(&self, pts: impl IntoIterator<Item = (f64, f64, f64)>, c: Color32) {
        let mut m = Mesh::default();
        for (x, lo, hi) in pts {
            if !(lo.is_finite() && hi.is_finite()) {
                continue;
            }
            let i = m.vertices.len() as u32;
            m.colored_vertex(self.at(x, lo), c);
            m.colored_vertex(self.at(x, hi), c);
            if i > 1 {
                m.add_triangle(i - 2, i - 1, i);
                m.add_triangle(i - 1, i, i + 1);
            }
        }
        self.c.add(Shape::mesh(m));
    }

    pub fn bar(&self, x0: f64, x1: f64, y0: f64, y1: f64, c: Color32) {
        let r = Rect::from_two_pos(self.at(x0, y0), self.at(x1, y1));
        self.c.rect_filled(r, 1.0, c);
    }
    pub fn dot(&self, x: f64, y: f64, r: f32, c: Color32) {
        self.c.circle_filled(self.at(x, y), r, c);
    }
    pub fn text(&self, x: f64, y: f64, off: Vec2, a: Align2, s: impl ToString, c: Color32) -> Rect {
        self.p.text(self.at(x, y) + off, a, s, body(13.0), c)
    }

    /// The same on a patch of background, for a name that stands where lines pass.
    pub fn tag(&self, x: f64, y: f64, off: Vec2, a: Align2, s: impl ToString, c: Color32) {
        let g = self.p.layout_no_wrap(s.to_string(), body(13.0), c);
        let r = a.anchor_size(self.at(x, y) + off, g.size());
        self.p.rect_filled(r.expand2(vec2(4.0, 0.0)), 2.0, BG);
        self.p.galley(r.min, g, c);
    }

    /// Crosshair and readout beside the pointer. The first row is the title.
    pub fn tip(&self, x: f64, rows: &[(String, String, Color32)]) {
        self.vline(x, fade(INK, 0.35));
        self.readout(self.sx(x), rows);
    }

    pub fn readout(&self, at: f32, rows: &[(String, String, Color32)]) {
        let p = self.p.ctx().layer_painter(LayerId::new(Order::Tooltip, Id::unique("plot-tip")));
        let cells: Vec<_> = rows.iter().map(|(a, b, _)| (p.layout_no_wrap(a.clone(), body(13.0), DIM), p.layout_no_wrap(b.clone(), strong(13.0), INK))).collect();
        let w1 = cells.iter().map(|c| c.0.size().x).fold(0.0, f32::max);
        let w2 = cells.iter().map(|c| c.1.size().x).fold(0.0, f32::max);
        let size = vec2(w1 + w2 + 46.0, 18.0 * rows.len() as f32 + 14.0);
        let y = (self.resp.hover_pos().map_or(self.r.top(), |q| q.y) - size.y - 14.0).max(p.ctx().content_rect().top() + 4.0);
        let x = if at + 14.0 + size.x < p.ctx().content_rect().right() - 4.0 { at + 14.0 } else { at - 14.0 - size.x };
        let r = Rect::from_min_size(pos2(x, y), size);
        p.rect(r, 6.0, RAISE, Stroke::new(1.0, EDGE), StrokeKind::Inside);
        for (i, ((a, b), row)) in cells.into_iter().zip(rows).enumerate() {
            let y = r.top() + 7.0 + 18.0 * i as f32;
            let bw = b.size().x;
            if row.2 != Color32::TRANSPARENT {
                p.hline(r.left() + 9.0..=r.left() + 19.0, y + 9.0, Stroke::new(3.0, row.2));
            }
            p.galley(pos2(r.left() + if row.2 == Color32::TRANSPARENT { 10.0 } else { 25.0 }, y), a, DIM);
            p.galley(pos2(r.right() - 10.0 - bw, y), b, INK);
        }
    }
}

/// Prices in cents along an axis, in dollars.
pub fn dollars(v: f64, step: f64) -> String {
    crate::fmt::usd(v / 100.0, places(step / 100.0).max(2))
}

/// A triangle for a trade of the user's: up for buying, down for selling. `k` is its size, 1 on a chart.
pub fn mark(p: &Painter, c: Pos2, buy: bool, k: f32) {
    let s = if buy { -k } else { k };
    let tri = vec![c + vec2(0.0, 7.0 * s), c + vec2(-6.0 * k, -5.0 * s), c + vec2(6.0 * k, -5.0 * s)];
    p.add(Shape::convex_polygon(tri, if buy { INDIGO } else { RED }, Stroke::new(2.0 * k, BG)));
}

/// Starts a name in a legend that belongs to those triangles.
pub const TRADES: &str = "▲▼ ";

pub fn row(a: &str, b: String, c: Color32) -> (String, String, Color32) {
    (a.into(), b, c)
}

/// Names for the lines on a chart. Clicking one hides or shows it.
pub fn legend(ui: &mut Ui, id: &str, items: &[(&str, Color32)]) -> Vec<bool> {
    let key = Id::unique(("legend", id));
    let mut off: u32 = ui.data(|d| d.get_temp(key)).unwrap_or(0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        for (i, (name, c)) in items.iter().enumerate() {
            let on = off >> i & 1 == 0;
            let trades = name.starts_with(TRADES);
            let name = name.trim_start_matches(TRADES);
            let g = ui.painter().layout_no_wrap(name.to_string(), body(13.0), if on { INK } else { DIM });
            let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 20.0, 24.0), Sense::click());
            resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, on, name));
            let y = r.center().y;
            if on && trades {
                mark(ui.painter(), pos2(r.left() + 3.0, y), true, 0.7);
                mark(ui.painter(), pos2(r.left() + 11.5, y), false, 0.7);
            } else if on {
                ui.painter().hline(r.left()..=r.left() + 13.0, y, Stroke::new(3.0, *c));
            } else {
                ui.painter().circle_stroke(pos2(r.left() + 6.5, y), 3.5, Stroke::new(1.5, EDGE));
            }
            let size = g.size();
            ui.painter().galley(pos2(r.left() + 20.0, y - size.y / 2.0), g, INK);
            if resp.hovered() || resp.has_focus() {
                ui.painter().hline(r.left() + 20.0..=r.right(), y + size.y / 2.0 + 1.0, Stroke::new(1.0, DIM));
            }
            if resp.on_hover_text(if on { "Hide" } else { "Show" }).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                off ^= 1 << i;
            }
        }
    });
    ui.data_mut(|d| d.insert_temp(key, off));
    (0..items.len()).map(|i| off >> i & 1 == 0).collect()
}
