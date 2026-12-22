//! The ten models: a strip of small charts, and one large interactive view for each.

use super::desk::*;
use super::plot::*;
use super::theme::*;
use crate::engine::{Engine, PARENT, likeliest};
use crate::feed::World;
use crate::fmt::*;
use crate::lab::Tile;
use crate::math::{mean, span_of};
use eframe::egui::*;

pub struct Model {
    pub name: &'static str,
    pub job: &'static str,
    formula: &'static str,
    how: &'static str,
}

pub const MODELS: [Model; 10] = [
    Model { name: "Monte Carlo", job: "Bad half hour", formula: "ES = E[ L | L ≥ VaR ]", how: "Draws 4,000 possible half hours from the GARCH model and this market's own shocks, then averages the worst 2.5%." },
    Model { name: "GARCH", job: "Volatility", formula: "σ²ₜ₊₁ = ω + α ε²ₜ + β σ²ₜ", how: "Volatility comes in bursts. Each move raises the forecast, which then decays back to normal." },
    Model { name: "Hidden Markov", job: "Market state", formula: "P(sₜ | x₁…xₜ)", how: "Guesses which of three hidden states the market is in from how much it moved each minute." },
    Model { name: "Hawkes", job: "Trade bursts", formula: "λ(t) = μ + Σ α e^(−β(t − tᵢ))", how: "Trades trigger more trades. Fits how strongly buys and sells set off each other, and how fast that fades." },
    Model { name: "Bayes", job: "Is the edge real?", formula: "p(μ | data) = p(data | μ) p(μ) / p(data)", how: "Starts out doubting the maker has any edge and updates with every fill, measured ten seconds later." },
    Model { name: "Kalman", job: "Fair value", formula: "x̂ₜ = x̂ₜ₋₁ + K (yₜ − x̂ₜ₋₁)", how: "Trades bounce between bid and ask. The filter tries to separate that bounce from real moves in value." },
    Model { name: "Kyle", job: "Price impact", formula: "Δp = λ (buys − sells)", how: "Measures how far the price moves for each share bought or sold in a hurry." },
    Model { name: "Order flow", job: "Book pressure", formula: "Δp = β · OFI + ε", how: "Adds up orders joining and leaving the best bid and ask. It explains the present far better than it predicts." },
    Model { name: "Avellaneda-Stoikov", job: "Where to quote", formula: "r = s − q γ σ² (T − t)", how: "Moves both quotes away from the position it already holds, so it tends back to zero shares." },
    Model { name: "Almgren-Chriss", job: "How to sell big", formula: "xₖ = X sinh κ(T − tₖ) / sinh κT", how: "Selling fast moves the price, selling slowly risks a fall. The plan balances the two." },
];

/// Headline figure for a tile.
fn figure(e: &Engine, i: usize) -> String {
    let c = |v: f64, d: usize| format!("{}¢", num(v, d));
    match i {
        0 => format!("lose {}", usd(e.tail.as_ref().unwrap().es, 0)),
        1 => format!("±{}", c(e.var.sqrt(), 1)),
        2 => STATES[likeliest(&e.state)].into(),
        3 => e.hawkes.as_ref().map_or("no fit yet".into(), |h| format!("{} echoes", pct(h.branching().min(1.0), 0))),
        4 => {
            let p = e.edge.p_positive();
            if p < 0.01 { "under 1%".into() } else { pct(p, 0) }
        }
        5 => price(e.x, 2),
        6 => c(10.0 * e.kyle.b, 1),
        7 => pct(e.ofi.r2, 0),
        8 => c(e.quotes.r - e.mid(), 1),
        _ => format!("{} left", num(100.0 * e.sale.as_ref().map_or(0.0, |s| s.x - s.sold), 0)),
    }
}

pub fn strip(ui: &mut Ui, w: &World, d: &mut Desk, real: &[Tile], height: f32) {
    let gap = 10.0;
    let size = vec2((ui.available_width() - 4.0 * gap) / 5.0, (height - gap) / 2.0);
    ui.spacing_mut().item_spacing = vec2(gap, gap);
    for r in 0..2 {
        ui.horizontal(|ui| {
            for i in 5 * r..5 * r + 5 {
                tile(ui, w, d, &real[i], i, size);
            }
        });
    }
}

fn tile(ui: &mut Ui, w: &World, d: &mut Desk, real: &Tile, i: usize, size: Vec2) {
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let (m, on) = (&MODELS[i], d.pick == Some(i));
    resp.widget_info(|| WidgetInfo::selected(Role::Button, true, on, format!("{} ({}): {}", m.job, m.name, figure(&w.eng, i))));
    let hot = resp.hovered() || resp.has_focus();
    let p = ui.painter();
    p.rect(rect, 6.0, if on || hot { RAISE } else { PANEL }, if on { Stroke::new(1.5, TEAL) } else if resp.has_focus() { Stroke::new(1.5, INK) } else { Stroke::NONE }, StrokeKind::Inside);
    // What it is for, then its name and its figure. In a narrow window the figure stays and the name goes.
    p.text(rect.min + vec2(11.0, 8.0), Align2::LEFT_TOP, m.job, strong(13.5), INK);
    let (g, name) = (p.layout_no_wrap(figure(&w.eng, i), strong(14.5), INK), p.layout_no_wrap(m.name.into(), body(13.0), DIM));
    let gw = g.size().x;
    if name.size().x + gw + 30.0 < size.x {
        p.galley(rect.min + vec2(11.0, 27.0), name, DIM);
    }
    p.galley(rect.min + vec2(size.x - 11.0 - gw, 25.0), g, INK);
    let area = Rect::from_min_max(rect.min + vec2(11.0, 48.0), rect.max - vec2(11.0, 9.0));
    draw(p, area, resp.clone(), &w.eng, w.clock0, i, true);
    if cursor(resp).on_hover_text(format!("{}\nReal data: {}. {}", if on { "Back to the market chart" } else { "Open" }, real.verdict.name().to_lowercase(), real.text)).clicked() {
        d.pick = if on { None } else { Some(i) };
    }
}

/// The large view of one model.
pub fn open(ui: &mut Ui, w: &World, d: &mut Desk, real: &Tile, i: usize) {
    let m = &MODELS[i];
    let e = &w.eng;
    ui.horizontal(|ui| {
        ui.label(head(m.job, 22.0));
        ui.label(dim(m.name));
        ui.label(RichText::new(m.formula).font(formula(17.0)).color(TEAL));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.button("Back to the market").on_hover_text("Esc").clicked() {
                d.pick = None;
            }
        });
    });
    ui.label(RichText::new(says(e, i)).size(15.5));
    ui.label(small(m.how));
    ui.horizontal_top(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(98.0, 18.0), Sense::hover());
        super::real::verdict(ui.painter(), pos2(r.left() + 5.0, r.center().y), real.verdict);
        ui.add(Label::new(small(&real.text)).wrap());
    });
    ui.add_space(6.0);
    let size = vec2(ui.available_width(), ui.available_height().max(150.0));
    let (rect, resp) = ui.allocate_exact_size(size, Sense::hover());
    resp.widget_info(|| WidgetInfo::labeled(Role::Image, true, says(e, i)));
    draw(ui.painter(), rect, resp, e, w.clock0, i, false);
}

/// Student-t density.
fn dens(x: f64, m: f64, s: f64, nu: f64) -> f64 {
    (1.0 + ((x - m) / s).powi(2) / nu).powf(-0.5 * (nu + 1.0))
}

/// Split a rectangle side by side.
fn split(r: Rect, f: f32) -> (Rect, Rect) {
    let x = r.left() + f * r.width();
    (Rect::from_x_y_ranges(r.left()..=x - 14.0, r.y_range()), Rect::from_x_y_ranges(x + 14.0..=r.right(), r.y_range()))
}

fn key(p: &Painter, at: Pos2, items: &[(&str, Color32)]) {
    let mut x = at.x;
    for (s, c) in items {
        // A name that starts with a dot belongs to dots on the chart.
        let dot = s.strip_prefix("• ");
        if dot.is_some() {
            p.circle_filled(pos2(x + 9.0, at.y + 8.5), 3.5, *c);
        } else {
            p.hline(x..=x + 13.0, at.y + 8.0, Stroke::new(3.0, *c));
        }
        x = p.text(pos2(x + 19.0, at.y), Align2::LEFT_TOP, dot.unwrap_or(s), body(13.0), INK).right() + 18.0;
    }
}

fn draw(p: &Painter, rect: Rect, resp: Response, e: &Engine, c0: f64, i: usize, mini: bool) {
    let pad = if mini { BARE } else { [58.0, 14.0, 24.0, 24.0] };
    let mk = |r: Rect, x: (f64, f64), y: (f64, f64)| on(p, r, resp.clone(), pad, x, y);
    let times = |g: &Plot| if !mini { g.grid_x(&time_ticks(c0, g.x.0, g.x.1, 8.0), time_label(c0, g.x.0, g.x.1)) };
    let cents = |v: f64| format!("{}¢", num(v, if v.fract().abs() > 1e-9 { 1 } else { 0 }));
    let fine = |v: f64, s: f64| format!("{}¢", num(v, places(s)));
    let lw = if mini { 1.4 } else { 2.0 };
    match i {
        0 => {
            let t = e.tail.as_ref().unwrap();
            let y = (t.lo, t.hi);
            let (a, b) = if mini { (rect, rect) } else { split(rect, 0.7) };
            let g = mk(a, (0.0, 30.0), y);
            if !mini {
                g.grid_y(6, |v, s| usd(v, places(s)));
                g.grid_x(&[0.0, 5.0, 10.0, 15.0, 20.0, 25.0, 30.0], |v| format!("{v} min"));
            }
            let xs = |k: usize| 2.5 * k as f64;
            g.band((0..=12).map(|k| if k == 0 { (0.0, 0.0, 0.0) } else { (xs(k), t.q[0][k - 1], t.q[2][k - 1]) }), fade(INDIGO, 0.2));
            for q in &t.paths {
                g.line((0..=12).map(|k| (xs(k), if k == 0 { 0.0 } else { q[k - 1] })), fade(DIM, if mini { 0.35 } else { 0.5 }), 1.0);
            }
            g.hline(0.0, EDGE);
            g.dash([(0.0, -t.es), (30.0, -t.es)], RED, 1.5);
            if !mini {
                g.text(0.0, -t.es, vec2(8.0, 4.0), Align2::LEFT_TOP, usd(-t.es, 0), INK);
                key(p, a.left_top() + vec2(58.0, 0.0), &[("95% of paths", INDIGO), ("24 sample paths", DIM), ("Average of the worst 2.5%", RED)]);
                if let Some(x) = g.hover() {
                    let k = ((x / 2.5).round() as usize).clamp(1, 12);
                    g.tip(xs(k), &[row(&format!("After {} min", num(xs(k), 1)), "".into(), Color32::TRANSPARENT), row("Best 2.5% above", usd(t.q[2][k - 1], 0), INDIGO), row("Middle path", usd(t.q[1][k - 1], 0), DIM), row("Worst 2.5% below", usd(t.q[0][k - 1], 0), INDIGO)]);
                }
                let top = t.hist.iter().copied().fold(1.0, f64::max);
                let h = on(p, b, resp, [8.0, 8.0, 24.0, 24.0], (0.0, top), y);
                let s = (t.hi - t.lo) / 41.0;
                for (k, v) in t.hist.iter().enumerate() {
                    let lo = t.lo + k as f64 * s;
                    h.bar(0.0, *v, lo + 0.08 * s, lo + 0.92 * s, if lo + s <= -t.var { RED } else { fade(INDIGO, 0.75) });
                }
                h.p.text(b.left_top() + vec2(8.0, 0.0), Align2::LEFT_TOP, "Result after 30 minutes, 4,000 paths", body(13.0), INK);
                let foot = |s: String| h.p.layout_no_wrap(s, body(13.0), DIM);
                let mut g = foot(format!("The average of the worst 2.5% is known to about {}", usd(t.se, 1)));
                if g.size().x > h.r.width() {
                    g = foot(format!("Average of the worst: {} ± {}", usd(t.es, 0), num(t.se, 1)));
                }
                h.p.galley(h.r.left_bottom() + vec2(0.0, 5.0), g, DIM);
            }
        }
        1 => {
            let n = e.bars.len().min(if mini { 80 } else { 160 });
            let (r, s) = (&e.bars[e.bars.len() - n..], &e.sig[e.sig.len() - n..]);
            let g0 = e.garch.as_ref().unwrap();
            let ahead = if mini { 0 } else { 40 };
            let f: Vec<f64> = g0.forecast(e.var, ahead + 1).iter().map(|v| v.sqrt()).collect();
            let m = r.iter().map(|v| v.abs()).chain(s.iter().chain(&f).map(|v| 2.0 * v)).fold(1.0, f64::max) * 1.05;
            let last = (e.now / 30 * 30) as f64;
            let xs = |k: usize| last - 30.0 * (n - 1 - k) as f64;
            let g = mk(rect, (xs(0) - 15.0, last + 30.0 * ahead as f64 + 15.0), (-m, m));
            if !mini {
                g.grid_y(6, fine);
            }
            g.band((0..n).map(|k| (xs(k), -2.0 * s[k], 2.0 * s[k])), fade(INDIGO, 0.22));
            for k in 0..n {
                g.bar(xs(k) - 10.0, xs(k) + 10.0, 0.0, r[k], if r[k].abs() > 2.0 * s[k] { RED } else { DIM });
            }
            if ahead > 0 {
                g.dash((0..=ahead).map(|k| (last + 30.0 * (k + 1) as f64, 2.0 * f[k])), INDIGO, 1.6);
                g.dash((0..=ahead).map(|k| (last + 30.0 * (k + 1) as f64, -2.0 * f[k])), INDIGO, 1.6);
                key(p, rect.left_top() + vec2(58.0, 0.0), &[("30-second moves", DIM), ("Moves outside the band", RED), ("Band of two standard deviations, then the forecast", INDIGO)]);
                times(&g);
                if let Some(x) = g.hover() {
                    let k = ((x - xs(0)) / 30.0).round().max(0.0) as usize;
                    if k < n {
                        g.tip(xs(k), &[row(&clock(c0 + xs(k)), "".into(), Color32::TRANSPARENT), row("Move", format!("{}¢", signed(r[k], 1)), DIM), row("Expected size", format!("±{}", cents((10.0 * s[k]).round() / 10.0)), INDIGO)]);
                    } else {
                        let j = (k - n).min(ahead);
                        g.tip(last + 30.0 * (j + 1) as f64, &[row(&format!("{} min ahead", num(0.5 * (j + 1) as f64, 1)), "".into(), Color32::TRANSPARENT), row("Expected size", format!("±{}", cents((10.0 * f[j]).round() / 10.0)), INDIGO)]);
                    }
                }
            }
        }
        2 => {
            let n = e.reg.len().min(if mini { 45 } else { 120 });
            let r = &e.reg[e.reg.len() - n..];
            let last = (e.now / 60 * 60) as f64;
            let xs = |k: usize| last - 60.0 * (n - 1 - k) as f64;
            let g = mk(rect, (xs(0), last), (0.0, 1.0));
            let mut lo = vec![0.0; n];
            for s in 0..3 {
                let hi: Vec<f64> = (0..n).map(|k| lo[k] + r[k][s]).collect();
                g.band((0..n).map(|k| (xs(k), lo[k], hi[k])), REGIME[s]);
                if s < 2 {
                    g.line((0..n).map(|k| (xs(k), hi[k])), if mini { PANEL } else { BG }, 1.5);
                }
                lo = hi;
            }
            if !mini {
                g.grid_y(4, |v, _| pct(v, 0));
                times(&g);
                key(p, rect.left_top() + vec2(58.0, 0.0), &[("Calm", REGIME[0]), ("Active", REGIME[1]), ("Stress", REGIME[2])]);
                if let Some(x) = g.hover() {
                    let k = (((x - xs(0)) / 60.0).round().max(0.0) as usize).min(n - 1);
                    g.tip(xs(k), &[row(&hour(c0 + xs(k)), "".into(), Color32::TRANSPARENT), row("Stress", pct(r[k][2], 0), REGIME[2]), row("Active", pct(r[k][1], 0), REGIME[1]), row("Calm", pct(r[k][0], 0), REGIME[0])]);
                }
            }
        }
        3 => {
            let n = e.h.lb.len().min(if mini { 120 } else { 300 });
            let (b, s) = (e.h.lb.tail(n), e.h.ls.tail(n));
            let x0 = (e.now + 1 - n) as f64;
            let top = b.iter().chain(&s).copied().fold(0.5, f64::max) * 1.08;
            let g = mk(rect, (x0, e.now as f64), (-top, top));
            if !mini {
                g.grid_y(6, |v, s| num(v.abs(), places(s)));
                times(&g);
                for (t, m) in e.trades.iter().rev().take_while(|q| q.0 >= x0) {
                    let y = g.sy(0.0);
                    g.c.vline(g.sx(*t), if *m == 0 { y - 7.0..=y } else { y..=y + 7.0 }, Stroke::new(1.0, INK));
                }
                key(p, rect.left_top() + vec2(58.0, 0.0), &[("Buy orders a second", INDIGO), ("Sell orders a second", RED), ("Each trade", INK)]);
            }
            g.band((0..n).map(|k| (x0 + k as f64, 0.0, b[k])), fade(INDIGO, 0.3));
            g.band((0..n).map(|k| (x0 + k as f64, -s[k], 0.0)), fade(RED, 0.3));
            g.line((0..n).map(|k| (x0 + k as f64, b[k])), INDIGO, lw - 0.4);
            g.line((0..n).map(|k| (x0 + k as f64, -s[k])), RED, lw - 0.4);
            g.hline(0.0, EDGE);
            if let (false, Some(x)) = (mini, g.hover()) {
                let k = ((x - x0).round().max(0.0) as usize).min(n - 1);
                g.tip(x0 + k as f64, &[row(&clock(c0 + x0 + k as f64), "".into(), Color32::TRANSPARENT), row("Buys", format!("{} a second", num(b[k], 2)), INDIGO), row("Sells", format!("{} a second", num(s[k], 2)), RED)]);
            }
        }
        4 => {
            let (a, b) = (&e.raw, &e.edge);
            let (sa, sb) = (a.scale(), b.scale());
            let lo = (b.m - 5.0 * sb).min(a.m - 5.0 * sa).min(-0.02);
            let hi = (a.m + 5.0 * sa).max(b.m + 5.0 * sb).max(0.02);
            let g = mk(rect, (lo, hi), (0.0, if mini { 1.12 } else { 1.24 }));
            let k = if mini { 90 } else { 260 };
            let xs = |j: usize| lo + (hi - lo) * j as f64 / k as f64;
            for (q, s, c) in [(a, sa, INDIGO), (b, sb, RED)] {
                g.band((0..=k).map(|j| (xs(j), 0.0, dens(xs(j), q.m, s, 2.0 * q.a))), fade(c, 0.25));
                g.line((0..=k).map(|j| (xs(j), dens(xs(j), q.m, s, 2.0 * q.a))), c, lw);
            }
            g.vline(0.0, INK);
            if !mini {
                let t = ticks(lo, hi, 8);
                g.grid_x(&t, |v| format!("{}¢", signed(v, places(gap(&t)))));
                key(p, rect.left_top() + vec2(58.0, 0.0), &[("Before fees", INDIGO), ("After fees", RED)]);
                p.text(pos2(g.r.right(), rect.top()), Align2::RIGHT_TOP, "Average earned a share on each fill", body(13.0), DIM);
                g.text(0.0, 1.14, vec2(6.0, 0.0), Align2::LEFT_CENTER, "No edge", INK);
                if let Some(x) = g.hover() {
                    let p = |q: &crate::models::Edge, s: f64| pct(crate::math::t_sf((x - q.m) / s, 2.0 * q.a), 1);
                    g.tip(x, &[row(&format!("Chance it is above {}¢", signed(x, 2)), "".into(), Color32::TRANSPARENT), row("Before fees", p(a, sa), INDIGO), row("After fees", p(b, sb), RED)]);
                }
            }
        }
        5 => {
            let n = e.h.level.len().min(if mini { 90 } else { 240 });
            let (l, b, px) = (e.h.level.tail(n), e.h.band.tail(n), e.h.px.tail(n));
            let x0 = (e.now + 1 - n) as f64;
            let xs = |k: usize| x0 + k as f64;
            let g = mk(rect, (x0, e.now as f64), at_least(span(l.iter().chain(&px), 0.12), 3.0));
            if !mini {
                g.grid_y(5, dollars);
                times(&g);
                key(p, rect.left_top() + vec2(58.0, 0.0), &[("Last trade in each second", INK), ("Fair value and its 95% range", INDIGO)]);
            }
            g.band((0..n).map(|k| (xs(k), l[k] - b[k], l[k] + b[k])), fade(INDIGO, 0.22));
            for k in 0..n {
                if px[k].is_finite() {
                    g.dot(xs(k), px[k], if mini { 1.1 } else { 2.4 }, INK);
                }
            }
            g.line((0..n).map(|k| (xs(k), l[k])), INDIGO, lw);
            if let (false, Some(x)) = (mini, g.hover()) {
                let k = ((x - x0).round().max(0.0) as usize).min(n - 1);
                g.tip(xs(k), &[row(&clock(c0 + xs(k)), "".into(), Color32::TRANSPARENT), row("Fair value", format!("{} ± {}¢", price(l[k], 3), num(b[k], 1)), INDIGO), row("Last trade", if px[k].is_finite() { price(px[k], 2) } else { "none".into() }, INK)]);
            }
        }
        6 => scatter(&mk(rect, wide_of(&e.kyle_xy[0], mini), wide_of(&e.kyle_xy[1], mini)), &e.kyle_xy[0], &e.kyle_xy[1], e.kyle.b, mini, "Price move in ten seconds, by shares bought less shares sold", true),
        7 => {
            let [x, y] = &e.ofi_xy;
            if mini {
                return scatter(&mk(rect, wide_of(x, true), wide_of(y, true)), x, y, e.ofi.b, true, "", true);
            }
            let (a, b) = split(rect, 0.5);
            let g = mk(a, wide_of(x, false), wide_of(y, false));
            scatter(&g, x, y, e.ofi.b, false, &format!("Price move in the same ten seconds: {} explained", pct(e.ofi.r2, 0)), true);
            let g = mk(b, g.x, g.y);
            scatter(&g, &x[..x.len() - 1], &y[1..], e.ofi_next.b, false, &format!("Price move in the next ten seconds: {} explained", pct(e.ofi_next.r2.max(0.0), 1)), false);
        }
        8 => {
            let n = e.h.mid.len().min(if mini { 120 } else { 300 });
            let x0 = (e.now + 1 - n) as f64;
            let xs = |k: usize| x0 + k as f64;
            let (mid, r, bid, ask, q) = (e.h.mid.tail(n), e.h.r.tail(n), e.h.bid.tail(n), e.h.ask.tail(n), e.h.q.tail(n));
            let cut = if mini { 1.0 } else { 1.0 - (78.0 / rect.height()).clamp(0.28, 0.5) };
            let top = Rect::from_min_max(rect.min, pos2(rect.right(), rect.top() + cut * rect.height()));
            let g = on(p, top, resp.clone(), if mini { BARE } else { [58.0, 14.0, 24.0, 6.0] }, (x0, e.now as f64), at_least(span(mid.iter().chain(&bid).chain(&ask).chain(&r), 0.06), 4.0));
            if !mini {
                g.grid_y(5, dollars);
            }
            g.line((0..n).map(|k| (xs(k), mid[k])), fade(INK, 0.75), lw - 0.5);
            g.line((0..n).map(|k| (xs(k), r[k])), INDIGO, lw - 0.3);
            for v in [&bid, &ask] {
                g.steps((0..n).map(|k| (xs(k), v[k])), TEAL, lw - 0.5);
            }
            if mini {
                return;
            }
            for f in e.mine.fills.iter().rev().take_while(|f| f.t >= x0) {
                g.dot(f.t, f.px, 3.6, BG);
                g.dot(f.t, f.px, 2.6, if f.side > 0.0 { INDIGO } else { RED });
            }
            key(p, rect.left_top() + vec2(58.0, 0.0), &[("Mid price", INK), ("Its own price for the stock", INDIGO), ("Its bid and ask", TEAL), ("• It bought", INDIGO), ("• It sold", RED)]);
            let low = Rect::from_min_max(pos2(rect.left(), top.bottom()), rect.max);
            let m = q.iter().map(|v| v.abs()).fold(3.0, f64::max) * 1.15;
            let h = on(p, low, resp, [58.0, 14.0, 4.0, 24.0], (x0, e.now as f64), (-m, m));
            h.grid_y(4, |v, _| num(100.0 * v, 0));
            h.steps((0..n).map(|k| (xs(k), q[k])), TEAL, 1.6);
            h.hline(0.0, EDGE);
            h.tag(h.x.0, h.y.1, vec2(6.0, 0.0), Align2::LEFT_TOP, "Shares held", DIM);
            times(&h);
            if let Some(x) = g.hover().or(h.hover()) {
                let k = ((x - x0).round().max(0.0) as usize).min(n - 1);
                h.vline(xs(k), fade(INK, 0.35));
                g.tip(xs(k), &[row(&clock(c0 + xs(k)), "".into(), Color32::TRANSPARENT), row("Mid", price(mid[k], 3), INK), row("Its own price", price(r[k], 3), INDIGO), row("Bid / ask", format!("{} / {}", num(bid[k] / 100.0, 2), num(ask[k] / 100.0, 2)), TEAL), row("Holding", format!("{} shares", num(100.0 * q[k], 0)), TEAL)]);
            }
        }
        _ => {
            let s = e.sale.as_ref().unwrap();
            let g = mk(rect, (0.0, PARENT / 60.0), (0.0, 105.0 * s.x));
            let step = s.plan.step / 60.0;
            if !mini {
                g.grid_y(5, |v, _| num(v, 0));
                g.grid_x(&[0.0, 4.0, 8.0, 12.0, 16.0, 20.0], |v| format!("{v} min"));
                key(p, rect.left_top() + vec2(58.0, 0.0), &[("Shares left in the plan", DIM), ("So far", TEAL), ("Even pace", EDGE)]);
            }
            g.dash([(0.0, 100.0 * s.x), (PARENT / 60.0, 0.0)], EDGE, 1.2);
            // Each slice is sold at the start of its step.
            let left = |n: usize| std::iter::once((0.0, 100.0 * s.x)).chain((0..n).map(|k| (k as f64 * step, 100.0 * s.plan.hold[k + 1]))).collect::<Vec<_>>();
            g.steps(left(40).into_iter().chain([(PARENT / 60.0, 0.0)]), DIM, lw);
            let done = s.done.min(40);
            let so_far = left(done).into_iter().chain((done > 0).then(|| ((e.now as f64 - s.t0) / 60.0, 100.0 * s.plan.hold[done]))).collect::<Vec<_>>();
            if let Some(q) = so_far.last().copied().filter(|_| done > 0) {
                g.steps(so_far, TEAL, lw + 0.8);
                g.dot(q.0, q.1, if mini { 2.5 } else { 4.5 }, TEAL);
            }
            if !mini {
                let c = sale_cost(e);
                p.text(pos2(g.r.right(), rect.top()), Align2::RIGHT_TOP, format!("Cost so far {}. Expected in total {} ± {}", usd(c, 0), usd(s.expect, 0), usd(s.plan.sd, 0)), body(13.0), INK);
                if let Some(x) = g.hover() {
                    let k = ((x / step).max(0.0) as usize).min(39);
                    g.tip(k as f64 * step, &[row(&format!("Minute {}", num(k as f64 * step, 1)), "".into(), Color32::TRANSPARENT), row("The plan sells", num(100.0 * s.plan.slices[k], 0), TEAL), row("Then left", num(100.0 * s.plan.hold[k + 1], 0), DIM)]);
                }
            }
        }
    }
}

/// Axis range for a scatter: symmetric about zero, wide enough for nearly all points.
fn wide_of(v: &[f64], _mini: bool) -> (f64, f64) {
    let m = span_of(v).max(1.0) * 1.08;
    (-m, m)
}

fn scatter(g: &Plot, x: &[f64], y: &[f64], b: f64, mini: bool, title: &str, labels: bool) {
    if !mini {
        g.grid_y(5, |v, s| if labels { format!("{}¢", num(v, places(s))) } else { String::new() });
        let t = ticks(g.x.0, g.x.1, 5);
        g.grid_x(&t, |v| num(100.0 * v, places(100.0 * gap(&t))));
        g.p.text(g.r.right_bottom() - vec2(4.0, 3.0), Align2::RIGHT_BOTTOM, "Shares, net", body(13.0), DIM);
        g.p.text(g.r.left_top() - vec2(0.0, 24.0), Align2::LEFT_TOP, title, body(13.0), INK);
    }
    g.hline(0.0, EDGE);
    g.vline(0.0, EDGE);
    for (a, c) in x.iter().zip(y) {
        g.dot(*a, *c, if mini { 1.4 } else { 3.2 }, fade(DIM, 0.8));
    }
    let (mx, my) = (mean(x), mean(y));
    g.line([g.x.0, g.x.1].map(|v| (v, my + b * (v - mx))), INDIGO, if mini { 1.6 } else { 2.2 });
    if let (false, Some(p)) = (mini, g.resp.hover_pos()) {
        let near = x.iter().zip(y).map(|(a, c)| (g.at(*a, *c).distance(p), *a, *c)).min_by(|a, b| a.0.total_cmp(&b.0));
        if let Some((d, a, c)) = near
            && d < 16.0
        {
            g.c.circle_stroke(g.at(a, c), 5.5, Stroke::new(1.5, INK));
            g.readout(g.sx(a), &[row("Shares, net", signed(100.0 * a, 0), DIM), row("Price move", format!("{}¢", signed(c, 1)), DIM), row("Line says", format!("{}¢", signed(my + b * (a - mx), 1)), INDIGO)]);
        }
    }
}
