//! The window: top bar, six pages, the alert banner and saved settings.

pub mod alerts;
pub mod costs;
pub mod desk;
pub mod execution;
pub mod ideas;
pub mod orders;
pub mod plot;
pub mod real;
pub mod theme;
pub mod tiles;

use crate::engine::{Maker, Rule};
use crate::feed::{self, Source, World};
use crate::lab::Lab;
use crate::orders::{Limits, Orders, Route, State, With};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use theme::*;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum Tab {
    Desk,
    Ideas,
    Execution,
    Costs,
    Alerts,
    Orders,
    Real,
}

pub const TABS: [(Tab, &str, Key); 7] = [(Tab::Desk, "Desk", Key::Num1), (Tab::Ideas, "Ideas", Key::Num2), (Tab::Execution, "Execution", Key::Num3), (Tab::Costs, "Costs", Key::Num4), (Tab::Alerts, "Alerts", Key::Num5), (Tab::Orders, "Orders", Key::Num6), (Tab::Real, "Real data", Key::Num7)];

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub maker: Maker,
    pub rules: Vec<Rule>,
    pub speed: f64,
    pub port: u16,
    pub tab: Tab,
    pub route: Route,
    pub with: With,
    pub limits: Limits,
    /// US dollars for a daily idea.
    pub capital: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { maker: Maker::default(), rules: alerts::defaults(), speed: 10.0, port: 4002, tab: Tab::Desk, route: Route::Tell, with: With::default(), limits: Limits::default(), capital: 5_000.0 }
    }
}

impl Settings {
    pub fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Northbook").join("settings.json"))
    }
    /// Saved settings, with anything out of range put back inside it.
    pub fn load(path: Option<&PathBuf>) -> Settings {
        let mut s: Settings = path.and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let m = &mut s.maker;
        m.gamma = m.gamma.clamp(0.001, 0.1);
        m.lots = m.lots.round().clamp(1.0, 10.0);
        m.budget = m.budget.clamp(50.0, 2000.0);
        s.rules.truncate(8);
        s.rules.retain(|r| r.level.is_finite());
        s.rules.iter_mut().for_each(|r| r.lots = if r.lots.is_finite() { r.lots.round().clamp(1.0, 100.0) } else { 1.0 });
        (s.with, s.limits) = (s.with.tidy(), s.limits.tidy());
        s.capital = if s.capital.is_finite() { s.capital.clamp(500.0, 250_000.0) } else { 5_000.0 };
        if ![1.0, 10.0, 60.0, 300.0].contains(&s.speed) {
            s.speed = 10.0;
        }
        if ![4002, 7497].contains(&s.port) {
            s.port = 4002;
        }
        s
    }
    fn save(&self, path: &PathBuf) {
        if let Some(d) = path.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::write(path, serde_json::to_vec_pretty(self).unwrap_or_default());
    }
}

pub struct App {
    pub world: Arc<Mutex<World>>,
    pub lab: Arc<Lab>,
    pub tab: Tab,
    port: u16,
    saved: Settings,
    path: Option<PathBuf>,
    save_at: Option<Instant>,
    pub desk: desk::Desk,
    pub ideas: ideas::Ideas,
    pub exec: execution::Execution,
    pub costs: costs::Costs,
    pub alerts: alerts::Alerts,
    pub orders: orders::Page,
    /// The user is closing the window with orders still open.
    leaving: bool,
    left: bool,
    /// The newest alert the user has dismissed.
    seen: u64,
    told: u64,
}

impl App {
    /// `path` is where settings are kept; tests pass none. `live` starts the background thread.
    pub fn new(ctx: &Context, path: Option<PathBuf>, seed: u32, live: bool) -> App {
        install(ctx);
        let s = Settings::load(path.as_ref());
        let mut w = World::new(seed, Maker { on: true, ..s.maker }, s.rules.clone());
        w.speed = s.speed;
        let dir = path.as_ref().and_then(|p| p.parent()).map(|d| d.to_path_buf());
        w.orders = Orders::new(s.route, s.limits, dir.as_ref().map(|d| d.join("orders.jsonl")));
        w.orders.with = s.with;
        let world = Arc::new(Mutex::new(w));
        if live {
            let c = ctx.clone();
            feed::spawn(world.clone(), move || c.request_repaint_after(Duration::from_millis(25)));
        }
        let lab = Arc::new(Lab::load(dir.as_ref().map(|d| d.join("returns.bin")).as_deref()));
        App {
            world, ideas: ideas::Ideas::new(&lab), orders: orders::Page::new(dir, s.capital), lab, tab: s.tab, port: s.port, leaving: false, left: false, saved: s, path, save_at: None, desk: Default::default(), exec: Default::default(), costs: Default::default(),
            alerts: alerts::Alerts { only: false }, seen: 0, told: 0,
        }
    }

    fn keys(&mut self, ctx: &Context, w: &mut World) {
        if ctx.egui_wants_keyboard_input() || self.desk.connect {
            return;
        }
        ctx.input_mut(|i| {
            for (t, _, k) in TABS {
                if i.consume_key(Modifiers::CTRL, k) {
                    self.tab = t;
                }
            }
            if self.tab != Tab::Desk || !w.eng.ready() {
                return;
            }
            if i.key_pressed(Key::Escape) {
                self.desk.pick = None;
            }
            if !w.src.live() && !w.over && i.consume_key(Modifiers::NONE, Key::Space) {
                w.play = !w.play;
            }
            for (k, s) in [(Key::B, 1.0), (Key::S, -1.0)] {
                if !w.over && !w.waiting() && i.consume_key(Modifiers::NONE, k) {
                    w.order(s * self.desk.lots);
                }
            }
        });
    }

    fn bar(&mut self, ui: &mut Ui, w: &mut World) {
        Panel::top("bar").exact_size(50.0).resizable(false).show_separator_line(false).frame(Frame::new().fill(BG).inner_margin(Margin::symmetric(22, 0))).show(ui, |ui| {
            let r = ui.max_rect().expand2(vec2(22.0, 0.0));
            ui.painter().hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, LINE));
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(head("Northbook", 19.0));
                ui.add_space(18.0);
                ui.spacing_mut().item_spacing.x = 2.0;
                for (k, (t, name, _)) in TABS.iter().enumerate() {
                    let on = self.tab == *t;
                    let g = ui.painter().layout_no_wrap(name.to_string(), if on { strong(14.5) } else { body(14.5) }, INK);
                    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 26.0, 49.0), Sense::click());
                    resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, on, *name));
                    let c = if on || resp.hovered() { INK } else { DIM };
                    let size = g.size();
                    ui.painter().galley_with_override_text_color(r.center() - size / 2.0, g, c);
                    if on {
                        ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() + 13.0, r.bottom() - 2.0), pos2(r.right() - 13.0, r.bottom() + 1.0)), 0.0, TEAL);
                    }
                    if resp.has_focus() {
                        ui.painter().rect_stroke(r.shrink2(vec2(4.0, 10.0)), 5.0, Stroke::new(1.5, INK), StrokeKind::Inside);
                    }
                    if resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(format!("Ctrl+{}", k + 1)).clicked() {
                        self.tab = *t;
                    }
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 14.0;
                    let on = w.eng.maker.on;
                    let b = Button::new(RichText::new(if on { "Stop quoting" } else { "Start quoting" }).font(strong(14.5))).stroke(Stroke::new(1.5, if on { RED } else { TEAL }));
                    if ui.add(b).on_hover_text(if on { "Pull both of the market maker's quotes now" } else { "Let the market maker quote again" }).clicked() {
                        w.eng.maker.on = !on;
                        w.eng.say("You", if on { "Stopped the market maker's quotes" } else { "Started the market maker's quotes" }.into());
                    }
                    let s = match &w.src {
                        Source::Sim if w.over => "Simulated market, closed".to_string(),
                        Source::Sim => "Simulated market".into(),
                        Source::Tape { symbol, day } => format!("{symbol}, recorded {}", crate::fmt::date(day)),
                        Source::Ib { stand_in: true, .. } if w.silence().is_none() => "Stand-in gateway, simulated prices".into(),
                        Source::Ib { symbol, .. } if w.link == feed::Link::Live => match w.silence() {
                            None => format!("{symbol} live from IBKR"),
                            Some(s) => format!("{symbol} from IBKR, last price {} ago", if s < 120 { format!("{s} s") } else { format!("{} minutes", s / 60) }),
                        },
                        Source::Ib { symbol, .. } => format!("{symbol}, IBKR connection lost"),
                    };
                    ui.label(dim(s));
                });
            });
        });
    }

    /// The latest alert, with ways to react to it.
    fn banner(&mut self, ui: &mut Ui, w: &mut World) {
        let Some(n) = w.eng.log.iter().rev().find(|n| n.alert.is_some()).cloned() else { return };
        let id = n.alert.unwrap();
        if id > self.told {
            self.told = id;
            if !ui.input(|i| i.focused) {
                ui.ctx().send_viewport_cmd(ViewportCommand::RequestUserAttention(UserAttentionType::Informational));
            }
        }
        if id <= self.seen {
            return;
        }
        Panel::top("banner").resizable(false).show_separator_line(false).frame(Frame::new().fill(BANNER).inner_margin(Margin::symmetric(22, 8))).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Alert").font(strong(14.5)));
                ui.label(crate::fmt::clock(w.clock0 + n.t));
                ui.label(&n.text);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Dismiss").clicked() {
                        self.seen = id;
                    }
                    if w.eng.maker.on && ui.button("Stop the maker").clicked() {
                        w.eng.maker.on = false;
                        w.eng.say("You", "Stopped the market maker's quotes".into());
                        self.seen = id;
                    }
                    if !w.src.live() && !w.over {
                        if w.play {
                            if ui.button("Pause the market").clicked() {
                                w.play = false;
                            }
                        } else if ui.button("Resume the market").clicked() {
                            w.play = true;
                            self.seen = id;
                        }
                    }
                    if self.tab != Tab::Desk && ui.button("Go to the desk").clicked() {
                        self.tab = Tab::Desk;
                    }
                });
            });
        });
    }

    /// Orders waiting for a yes, and anything about the paper account that needs seeing, on every page.
    fn ask(&mut self, ui: &mut Ui, w: &mut World) {
        let o = &mut w.orders;
        let strip = |id: &str, ui: &mut Ui, fill: Color32, f: &mut dyn FnMut(&mut Ui)| {
            Panel::top(id.to_owned()).resizable(false).show_separator_line(false).frame(Frame::new().fill(fill).inner_margin(Margin::symmetric(22, 8))).show(ui, |ui| ui.horizontal(|ui| f(ui)));
        };
        if let Some(a) = o.alarm() {
            strip("alarm", ui, BANNER, &mut |ui| {
                ui.label(RichText::new("Orders").font(strong(14.5)));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui.button("Dismiss").clicked() {
                        o.alarms.clear();
                    }
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(Label::new(&a).truncate()));
                });
            });
        }
        if self.tab == Tab::Orders {
            return;
        }
        let mut go = false;
        let Some(q) = o.list.iter().rev().find(|q| q.state == State::Waiting && q.basket.is_none()).cloned() else { return };
        strip("ask", ui, RAISE, &mut |ui| {
            ui.label(RichText::new("Send this order?").font(strong(14.5)));
            ui.label(orders::sentence(&q));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                orders::answer(ui, o, &q.key, ("bar", 0));
                go |= ui.button("Details").clicked();
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.add(Label::new(dim(&q.why)).truncate()));
            });
        });
        if go {
            self.tab = Tab::Orders;
        }
    }

    /// Orders outlive this window, and a position on its way out needs it, so ask before leaving either behind.
    fn leave(&mut self, ctx: &Context, w: &mut World) {
        let (n, out) = (w.orders.open(), w.orders.closing().join(" and "));
        if ctx.input(|i| i.viewport().close_requested()) && (n > 0 || !out.is_empty()) && !self.left {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.leaving = true;
        }
        if !self.leaving {
            return;
        }
        let m = Modal::new(Id::unique("leave")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.label(head(match n { 0 => format!("{out} is still being sold"), 1 => "One order is still open".into(), n => format!("{n} orders are still open") }, 20.0));
            ui.add_space(4.0);
            if n > 0 {
                ui.label(dim("They stay open in the paper account after Northbook closes, and it checks on them the next time you connect."));
            }
            if !out.is_empty() {
                ui.label(dim(format!("Northbook can't go on selling {out} once it is closed.")));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if n > 0 && primary(ui, "Cancel them first").clicked() {
                    w.orders.stop("Cancelling your open orders. Close the window again once they are gone");
                    self.leaving = false;
                }
                if ui.button(if n > 0 { "Leave them open" } else { "Close anyway" }).clicked() {
                    (self.left, self.leaving) = (true, false);
                    ctx.send_viewport_cmd(ViewportCommand::Close);
                }
                if ui.button("Stay").clicked() {
                    self.leaving = false;
                }
            });
        });
        if m.should_close() {
            self.leaving = false;
        }
    }

    fn settings(&self, w: &World) -> Settings {
        Settings { maker: w.eng.maker, rules: w.eng.rules.clone(), speed: w.speed, port: self.port, tab: self.tab, route: w.orders.route, with: w.orders.with, limits: w.orders.limits, capital: self.orders.capital }
    }

    fn remember(&mut self, ctx: &Context, w: &World) {
        let Some(path) = &self.path else { return };
        let now = self.settings(w);
        if now == self.saved {
            self.save_at = None;
        } else {
            let at = *self.save_at.get_or_insert(Instant::now() + Duration::from_secs(1));
            if Instant::now() >= at {
                now.save(path);
                (self.saved, self.save_at) = (now, None);
            } else {
                ctx.request_repaint_after(Duration::from_millis(1100));
            }
        }
    }
}

impl eframe::App for App {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let world = self.world.clone();
        let mut w = feed::take(&world);
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(ctx.content_rect(), 0.0, BG);
        self.keys(&ctx, &mut w);
        self.bar(ui, &mut w);
        self.banner(ui, &mut w);
        self.ask(ui, &mut w);
        match self.tab {
            Tab::Desk => desk::show(ui, &mut w, &mut self.desk, &mut self.port),
            Tab::Ideas => ideas::show(ui, &self.lab, &mut self.ideas),
            Tab::Execution => execution::show(ui, &self.lab, &mut self.exec),
            Tab::Costs => costs::show(ui, &mut self.costs),
            Tab::Alerts => alerts::show(ui, &mut w, &mut self.alerts),
            Tab::Real => real::show(ui, &self.lab),
            Tab::Orders => {
                if let Some(t) = orders::show(ui, &mut w, &mut self.orders, self.port, &self.lab.real.waiting) {
                    self.tab = t;
                }
            }
        }
        self.leave(&ctx, &mut w);
        self.remember(&ctx, &w);
        let (prices, paper) = (w.wish.take(), w.orders.wish.take());
        drop(w);
        let wake = |c: Context| move || c.request_repaint_after(Duration::from_millis(40));
        if let Some((port, symbol)) = prices {
            feed::connect(world.clone(), port, symbol, wake(ctx.clone()));
        }
        if let Some(port) = paper {
            crate::broker::connect(world.clone(), port, wake(ctx));
        }
    }

    fn on_exit(&mut self) {
        let mut w = feed::take(&self.world);
        w.disconnect();
        if let Some(p) = &self.path {
            self.settings(&w).save(p);
        }
    }
}
