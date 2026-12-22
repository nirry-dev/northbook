//! What a trade costs at IBKR Canada, and whether the API would take it.

use super::plot::*;
use super::theme::*;
use crate::fmt::*;
use crate::orders::Limits;
use crate::rules::*;
use eframe::egui::*;

pub struct Costs {
    pub qty: f64,
    pub price: f64,
    pub fees: Fees,
    pub fx: Fx,
    pub round: bool,
    pub taker: bool,
    pub order: Ticket,
}

impl Default for Costs {
    fn default() -> Self {
        Costs {
            qty: 100.0, price: 100.0, fees: Fees::TIERED, fx: Fx::Spot, round: true, taker: true,
            order: Ticket { symbol: "SPY".into(), venue: 2, usd: true, paper: true, profile: 0, sell: false, qty: 5.0, limit: 715.0, held: 0.0 },
        }
    }
}

impl Costs {
    /// Commission, venue fee, regulatory and clearing fees, currency conversion.
    fn parts(&self, n: f64, f: Fees) -> [f64; 4] {
        let mut t = f.parts(n, self.price, false, self.taker);
        if self.round {
            let s = f.parts(n, self.price, true, self.taker);
            t = std::array::from_fn(|i| t[i] + s[i]);
        }
        let fx = self.fx.cost(n * self.price) * if self.round { 2.0 } else { 1.0 };
        [t[0], t[1], t[2], fx]
    }
}

pub fn number(ui: &mut Ui, name: &str, v: &mut f64, prefix: &str, dp: usize, speed: f64, range: std::ops::RangeInclusive<f64>) {
    labelled(ui, name, |ui| ui.add_sized([110.0, 30.0], field(v, prefix, dp, speed, range)));
}

/// Like `number`, for one that the app acts on.
pub fn limit(ui: &mut Ui, name: &str, v: &mut f64, prefix: &str, speed: f64, range: std::ops::RangeInclusive<f64>) {
    labelled(ui, name, |ui| draft(ui, vec2(110.0, 30.0), name, v, |v| field(v, prefix, 0, speed, range)));
}

pub fn field<'a>(v: &'a mut f64, prefix: &str, dp: usize, speed: f64, range: std::ops::RangeInclusive<f64>) -> DragValue<'a> {
    DragValue::new(v).speed(speed).range(range).prefix(prefix).custom_formatter(move |v, _| num(v, dp)).custom_parser(|s| s.replace([',', '$', ' '], "").parse().ok())
}

fn labelled(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui) -> Response) {
    ui.horizontal(|ui| {
        let l = ui.label(name);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| add(ui).on_hover_text("Drag, or click to type").labelled_by(l.id));
    });
}

pub fn show(ui: &mut Ui, s: &mut Costs, own: &Limits) {
    rail(ui, "costs-rail", |ui| {
        ui.label(head("Your trade", 17.0));
        ui.label(small("A US-listed stock or fund, bought from an IBKR Canada account. All figures in US dollars."));
        ui.add_space(4.0);
        number(ui, "Shares", &mut s.qty, "", 0, 5.0, 1.0..=100_000.0);
        number(ui, "Price", &mut s.price, "$", 2, 0.5, 0.01..=1_000_000.0);
        s.qty = s.qty.round();
        ui.checkbox(&mut s.round, "Include selling it again");
        ui.checkbox(&mut s.taker, "Trades at the market").on_hover_text("Takes a waiting order. On tiered pricing the venue's fee is passed on to you");
        rule(ui);
        ui.label("Pricing plan");
        choose(ui, &mut s.fees.tiered, &[(true, "Tiered"), (false, "Fixed")]);
        ui.add_space(4.0);
        ui.label("Paying from Canadian dollars");
        for f in Fx::ALL {
            ui.radio_value(&mut s.fx, f, f.name());
        }
        rule(ui);
        ui.label(small("IBKR Canada's published prices as of December 2026. The venue fee is assumed at $0.003 a share; it varies by exchange. Taxes are not included."));
    });
    CentralPanel::no_frame().show(ui, |ui| {
        ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            wide(ui, |ui| {
                bill(ui, s);
                ui.add_space(10.0);
                curve(ui, s);
                ui.add_space(4.0);
                rule(ui);
                ui.add_space(4.0);
                check(ui, &mut s.order, own);
            });
            follow(ui);
        });
    });
}

fn bill(ui: &mut Ui, s: &Costs) {
    let v = s.qty * s.price;
    let t = s.parts(s.qty, s.fees);
    let sum: f64 = t.iter().sum();
    let what = if s.round { "Buying and selling" } else { "Buying" };
    ui.label(head(format!("{what} {} worth costs {}, or {}.", usd(v, 0), usd(sum, 2), pct(sum / v, 3)), 22.0));
    let each = num(100.0 * sum / s.qty, 2);
    ui.label(dim(if s.round { format!("The price has to move {each}¢ a share, plus the gap between bid and ask, before you gain.") } else { format!("That is {each}¢ a share. The gap between bid and ask comes on top, and so does selling again.") }));
    ui.add_space(8.0);
    let names = ["Commission", "Venue fee", "Regulatory and clearing fees", "Currency conversion"];
    let top = t.iter().copied().fold(0.01, f64::max);
    let w = ui.available_width();
    for (n, c) in names.iter().zip(t) {
        let (r, resp) = ui.allocate_exact_size(vec2(w, 26.0), Sense::hover());
        resp.widget_info(|| WidgetInfo::labeled(Role::Label, true, format!("{n}: {}", usd(c, 2))));
        let p = ui.painter();
        let y = r.center().y;
        p.text(pos2(r.left(), y), Align2::LEFT_CENTER, n, body(14.5), INK);
        p.text(pos2(r.left() + 290.0, y), Align2::RIGHT_CENTER, usd(c, 2), body(14.5), INK);
        let len = (c / top) as f32 * (w - 330.0);
        if len > 0.5 {
            p.rect_filled(Rect::from_min_size(pos2(r.left() + 310.0, y - 6.0), vec2(len, 12.0)), CornerRadius { nw: 0, sw: 0, ne: 4, se: 4 }, INDIGO);
        }
    }
}

/// Cost against trade size for both plans, on a log scale.
fn curve(ui: &mut Ui, s: &mut Costs) {
    let (lo, hi) = (0.0, 5.0);
    let f = |x: f64, tiered: bool| {
        let n = 10f64.powf(x);
        1e4 * s.parts(n, Fees { tiered, ..s.fees }).iter().sum::<f64>() / (n * s.price)
    };
    let k = 160;
    let xs = |i: usize| lo + (hi - lo) * i as f64 / k as f64;
    let c: [Vec<f64>; 2] = [true, false].map(|t| (0..=k).map(|i| f(xs(i), t)).collect());
    let top = quantile95(&c).max(1.0) * 1.1;
    let g = plot(ui, vec2(ui.available_width(), 230.0), [58.0, 88.0, 28.0, 26.0], (lo, hi), (0.0, top), "Cost by number of shares for tiered and fixed pricing");
    g.p.text(g.resp.rect.left_top(), Align2::LEFT_TOP, "Cost as a share of the trade, by size. Click to set the number of shares", strong(13.5), INK);
    g.grid_y(4, |v, s| pct(v / 1e4, places(s / 100.0)));
    g.grid_x(&[0.0, 1.0, 2.0, 3.0, 4.0, 5.0], |v| if v == 0.0 { "1 share".into() } else { num(10f64.powf(v), 0) });
    for (t, name, col) in [(1, "Fixed", INDIGO), (0, "Tiered", TEAL)] {
        g.line((0..=k).map(|i| (xs(i), c[t][i])), col, 2.0);
        let (y, z) = (g.sy(c[t][k]), g.sy(c[1 - t][k]));
        let y = if (y - z).abs() < 16.0 { y + if y > z || (y == z && t == 0) { 8.0 } else { -8.0 } } else { y };
        g.p.hline(g.r.right() + 8.0..=g.r.right() + 20.0, y, Stroke::new(3.0, col));
        g.p.text(pos2(g.r.right() + 26.0, y), Align2::LEFT_CENTER, name, body(13.0), INK);
    }
    let x = s.qty.log10().clamp(lo, hi);
    let y = f(x, s.fees.tiered);
    g.vline(x, fade(INK, 0.4));
    // Small trades run off the top. Say where, and how high.
    if let Some(k) = c.iter().filter_map(|c| c.iter().position(|v| *v <= top)).max().filter(|k| *k > 0) {
        g.tag(xs(k), top, vec2(14.0, 2.0), Align2::LEFT_TOP, format!("Under about {} shares it costs over {}", num(10f64.powf(xs(k)).ceil(), 0), pct(top / 1e4, 1)), DIM);
    }
    g.dot(x, y.min(top), 5.0, INK);
    let r = g.resp.interact(Sense::click_and_drag());
    if let Some(q) = g.hover() {
        let q = q.clamp(lo, hi);
        g.tip(q, &[row(&format!("{} shares", num(10f64.powf(q).round(), 0)), "".into(), Color32::TRANSPARENT), row("Tiered", pct(f(q, true) / 1e4, 3), TEAL), row("Fixed", pct(f(q, false) / 1e4, 3), INDIGO)]);
        if r.clicked() || r.dragged() {
            s.qty = 10f64.powf(q).round();
        }
    }
}

fn quantile95(c: &[Vec<f64>; 2]) -> f64 {
    // Tiny trades cost several percent; let them run off the top so the useful range is readable.
    crate::math::quantile(&crate::math::sorted(&c.concat()), 0.72)
}

fn check(ui: &mut Ui, o: &mut Ticket, own: &Limits) {
    let mut list = o.checks();
    let v = o.qty * o.limit;
    let leaving = o.sell && o.held >= o.qty;
    list.push(Check {
        ok: leaving || v <= own.order,
        what: "Your limit for one order",
        why: if leaving { "Getting out of a position has none".into() } else { format!("{} {} your {} from the Orders page", usd(v, 0), if v <= own.order { "of" } else { "is over" }, usd(own.order, 0)) },
    });
    let bad = list.iter().filter(|c| !c.ok).count();
    ui.label(head(if bad == 0 { "This order would pass every check." } else if bad == 1 { "One check would stop this order." } else { "Several checks would stop this order." }, 20.0));
    ui.label(dim("The app's own guard and your limit for one order, tried on an order you describe. Nothing is sent."));
    ui.add_space(6.0);
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(330.0);
            ui.horizontal(|ui| {
                let l = ui.label("Symbol");
                ui.add(TextEdit::singleline(&mut o.symbol).desired_width(80.0).char_limit(8)).labelled_by(l.id);
                o.symbol = o.symbol.to_uppercase();
                let c = ComboBox::from_id_salt("venue").width(140.0).selected_text(VENUES[o.venue].0).show_ui(ui, |ui| {
                    for (i, v) in VENUES.iter().enumerate() {
                        if ui.selectable_value(&mut o.venue, i, v.0).clicked() {
                            o.usd = !v.2;
                        }
                    }
                });
                named(&c.response, "Exchange".into(), VENUES[o.venue].0);
            });
            choose(ui, &mut o.sell, &[(false, "Buy"), (true, "Sell")]);
            number(ui, "Shares", &mut o.qty, "", 0, 1.0, 0.0..=100_000.0);
            o.qty = o.qty.round();
            number(ui, "Limit price", &mut o.limit, "$", 2, 0.5, 0.0..=5000.0);
            if o.sell {
                number(ui, "Shares already held", &mut o.held, "", 0, 1.0, 0.0..=100_000.0);
                o.held = o.held.round();
            }
            ui.horizontal(|ui| {
                ui.label("Account");
                let c = ComboBox::from_id_salt("profile").width(90.0).selected_text(PROFILES[o.profile]).show_ui(ui, |ui| {
                    for (i, v) in PROFILES.iter().enumerate() {
                        ui.selectable_value(&mut o.profile, i, *v);
                    }
                });
                named(&c.response, "Kind of account".into(), PROFILES[o.profile]);
                choose(ui, &mut o.paper, &[(true, "Paper"), (false, "Live")]);
            });
        });
        ui.add_space(26.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 9.0;
            for c in &list {
                ui.horizontal_top(|ui| {
                    let (r, _) = ui.allocate_exact_size(vec2(18.0, 20.0), Sense::hover());
                    mark(ui.painter(), r.center(), c.ok);
                    let (r, _) = ui.allocate_exact_size(vec2(178.0, 20.0), Sense::hover());
                    ui.painter().text(r.left_center(), Align2::LEFT_CENTER, c.what, strong(14.5), INK);
                    ui.add(Label::new(RichText::new(&c.why).color(if c.ok { DIM } else { INK })).wrap());
                });
            }
        });
    });
}

/// A tick or a cross, drawn so it reads without colour.
fn mark(p: &Painter, c: Pos2, ok: bool) {
    let s = Stroke::new(2.2, if ok { TEAL } else { RED });
    if ok {
        p.line_segment([c + vec2(-5.0, 0.5), c + vec2(-1.5, 4.0)], s);
        p.line_segment([c + vec2(-1.5, 4.0), c + vec2(5.5, -4.0)], s);
    } else {
        p.line_segment([c + vec2(-4.5, -4.5), c + vec2(4.5, 4.5)], s);
        p.line_segment([c + vec2(-4.5, 4.5), c + vec2(4.5, -4.5)], s);
    }
}
