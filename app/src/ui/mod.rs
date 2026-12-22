//! The window: top bar, seven pages, what needs an answer on every page, and saved settings.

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

use crate::engine::{Act, Arm, Maker, Rule, Ticker};
use crate::feed::{self, Link, Source, World};
use crate::fmt;
use crate::lab::Lab;
use crate::orders::{Limits, Orders, Route, State, Until, With};
use eframe::egui::*;
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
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

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub maker: Maker,
    pub rules: Vec<Rule>,
    /// Which of them have fired on live prices and not been back inside their limit since.
    pub fired: Vec<bool>,
    pub speed: f64,
    pub port: u16,
    pub tab: Tab,
    pub route: Route,
    /// The route that closing a position kept when the loss limit stopped everything else.
    pub spared: Option<Route>,
    pub with: With,
    pub limits: Limits,
    /// US dollars for a daily idea.
    pub capital: f64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { maker: Maker::default(), rules: alerts::defaults(), fired: vec![], speed: 10.0, port: 4002, tab: Tab::Desk, route: Route::Tell, spared: None, with: With::default(), limits: Limits::default(), capital: 5_000.0 }
    }
}

impl Settings {
    pub fn path() -> Option<PathBuf> {
        Some(PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Northbook").join("settings.json"))
    }

    /// Saved settings with anything out of range put back inside it, and what to tell the user when some of them were lost.
    pub fn load(path: Option<&PathBuf>) -> (Settings, Option<String>) {
        let one = |k: &String, v: &serde_json::Value| serde_json::from_value::<Settings>(serde_json::json!({ k: v })).is_ok();
        let (mut s, lost) = match path.map(|p| (p, std::fs::read(p))) {
            Some((p, Ok(b))) => match serde_json::from_slice::<serde_json::Map<_, _>>(&b) {
                Ok(m) if m.iter().all(|(k, v)| one(k, v)) => (serde_json::from_value(m.into()).unwrap_or_default(), None),
                m => {
                    let kept = std::fs::copy(p, p.with_file_name("settings.old.json")).is_ok();
                    // What can be read is kept.
                    let mut m = m.unwrap_or_default();
                    m.retain(|k, v| one(k, v));
                    (serde_json::from_value(m.into()).unwrap_or_default(), Some(format!("Some of your settings could not be read and are back to how Northbook came. Look over your alerts and limits{}", if kept { ". The old file is kept as settings.old.json" } else { "" })))
                }
            },
            Some((_, Err(e))) if e.kind() != std::io::ErrorKind::NotFound => (Settings::default(), Some(format!("Your settings could not be opened, so your alerts and limits are as Northbook came: {e}"))),
            _ => (Settings::default(), None),
        };
        let or = |v: f64, d: f64, lo: f64, hi: f64| if v.is_finite() { v.clamp(lo, hi) } else { d };
        let (m, d) = (&mut s.maker, Maker::default());
        m.gamma = or(m.gamma, d.gamma, 0.001, 0.1);
        m.lots = or(m.lots.round(), d.lots, 1.0, 10.0);
        m.budget = or(m.budget, d.budget, 50.0, 2000.0);
        s.fired.resize(s.rules.len(), false);
        let mut fired = s.fired.iter().zip(&s.rules).filter(|(_, r)| r.level.is_finite()).map(|(f, _)| *f).collect::<Vec<_>>();
        s.rules.retain(|r| r.level.is_finite());
        s.rules.truncate(alerts::MOST);
        fired.truncate(alerts::MOST);
        s.fired = fired;
        for r in &mut s.rules {
            r.lots = or((100.0 * r.lots).round() / 100.0, 1.0, 0.01, 100.0);
            // Before alerts belonged to a stock, one that trades was set for whatever was on.
            r.on &= !r.act.trades() || r.home != Ticker::ANY;
        }
        (s.with, s.limits) = (s.with.tidy(), s.limits.tidy());
        s.capital = or(s.capital, 5_000.0, 500.0, 250_000.0);
        if ![1.0, 10.0, 60.0, 300.0].contains(&s.speed) {
            s.speed = 10.0;
        }
        if ![4002, 7497].contains(&s.port) {
            s.port = 4002;
        }
        (s, lost)
    }

    /// Written beside the old file first, so that a full disk or a power cut can't leave half a file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        path.parent().map_or(Ok(()), std::fs::create_dir_all)?;
        let new = path.with_extension("new");
        let mut f = std::fs::File::create(&new)?;
        f.write_all(&serde_json::to_vec_pretty(self)?)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(new, path)
    }
}

/// What to say of a crash since Northbook was last opened. The file is renamed, so that it is said once.
fn crashed(dir: &Path) -> Option<String> {
    let f = dir.join("crash.txt");
    let at = std::fs::metadata(&f).ok()?.modified().ok()?;
    let _ = std::fs::rename(&f, dir.join("crash.old.txt"));
    let at = at.duration_since(SystemTime::UNIX_EPOCH).ok()?.as_secs() as i64;
    Some(format!("Northbook, or a part of it, stopped on {} at {}. If you had orders open, look in TWS. What happened is in crash.old.txt, beside your settings", orders::day_of(at), orders::clock_of(at)))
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
    pub real: real::Page,
    /// The user is closing the window with something still going on.
    leaving: bool,
    left: bool,
    /// The newest alert the user has dismissed.
    seen: u64,
    /// The alert, the waiting order and the number of warnings that the taskbar has flashed for.
    told: (u64, String, u64),
    /// This program's file as it was at the start, and when that was last looked at.
    exe: Option<(PathBuf, SystemTime)>,
    looked: Instant,
}

impl App {
    /// `path` is where settings are kept; tests pass none. `live` starts the background thread.
    pub fn new(ctx: &Context, path: Option<PathBuf>, seed: u32, live: bool) -> App {
        install(ctx);
        let (s, lost) = Settings::load(path.as_ref());
        let mut w = World::new(seed, Maker { on: true, ..s.maker }, s.rules.clone());
        w.speed = s.speed;
        w.kept = s.rules.iter().zip(&s.fired).filter(|(r, f)| **f && r.home != Ticker::ANY).map(|(r, _)| (*r, Arm::Spent(60))).collect();
        let dir = path.as_ref().and_then(|p| p.parent()).map(|d| d.to_path_buf());
        w.orders = Orders::new(s.route, s.limits, dir.as_ref().map(|d| d.join("orders.jsonl")));
        w.orders.with = s.with;
        w.orders.spare(s.spared);
        for t in [lost, dir.as_deref().and_then(crashed)].into_iter().flatten() {
            w.orders.warn(t, Until::Read);
        }
        let world = Arc::new(Mutex::new(w));
        if live {
            let c = ctx.clone();
            feed::spawn(world.clone(), move || c.request_repaint_after(Duration::from_millis(25)));
        }
        let lab = Arc::new(Lab::load(dir.as_ref().map(|d| d.join("returns.bin")).as_deref()));
        let exe = std::env::current_exe().ok().filter(|_| live).and_then(|f| Some((f.clone(), f.metadata().ok()?.modified().ok()?)));
        App {
            world, ideas: ideas::Ideas::new(&lab), orders: orders::Page::new(dir, s.capital), lab, tab: s.tab, port: s.port, leaving: false, left: false, saved: s, path, save_at: None, desk: Default::default(), exec: Default::default(), costs: Default::default(),
            alerts: alerts::Alerts { only: false }, real: Default::default(), seen: 0, told: Default::default(), exe, looked: Instant::now(),
        }
    }

    fn keys(&mut self, ctx: &Context, w: &mut World) {
        if ctx.egui_wants_keyboard_input() || self.desk.connect || self.leaving {
            return;
        }
        // A key held down counts once, or it would go on trading.
        let struck = |i: &mut InputState, k: Key| {
            let new = i.events.iter().any(|e| matches!(e, Event::Key { key, pressed: true, repeat: false, .. } if *key == k));
            i.consume_key(Modifiers::NONE, k) && new
        };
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
            if !w.src.live() && !w.over && struck(i, Key::Space) {
                w.play = !w.play;
            }
            for (k, s) in [(Key::B, 1.0), (Key::S, -1.0)] {
                if struck(i, k) && w.tradable() {
                    w.order(s * self.desk.lots);
                }
            }
        });
    }

    /// Where the prices come from and how they are.
    pub fn status(w: &World) -> String {
        match &w.src {
            Source::Sim if w.over => "Simulated market, day over".into(),
            Source::Sim => "Simulated market".into(),
            Source::Tape { symbol, day } => format!("{symbol}, recorded {}", fmt::date(day)),
            Source::Ib { symbol, .. } if w.link != Link::Live => format!("{symbol}, {}", if w.again.is_some() || matches!(w.link, Link::Busy(_)) { "connecting again" } else { "IBKR connection lost" }),
            Source::Ib { symbol, .. } if w.shut => format!("{symbol}, market closed"),
            Source::Ib { symbol, stand_in } => match w.silence() {
                None if *stand_in => "Stand-in gateway, simulated prices".into(),
                None => format!("{symbol} live from IBKR"),
                Some(s) => format!("{symbol}, last price {} ago", if s < 120 { format!("{s} s") } else { format!("{} minutes", s / 60) }),
            },
        }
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
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let stop = |text: &str, c: Color32| Button::new(RichText::new(text).font(strong(14.5))).stroke(Stroke::new(1.5, c));
                    let on = w.eng.maker.on;
                    if ui.add(stop(if on { "Stop the maker" } else { "Start the maker" }, if on { RED } else { TEAL })).on_hover_text(if on { "Pull both of the market maker's quotes now. It only practises, so nothing at IBKR changes" } else { "Let the market maker quote again" }).clicked() {
                        w.eng.maker.on = !on;
                        w.eng.say("You", if on { "Stopped the maker" } else { "Started the maker" }.into());
                    }
                    if (w.trades() || w.orders.open() > 0 || !w.orders.closing().is_empty()) && ui.add(stop("Stop all orders", RED)).on_hover_text(orders::STOP).clicked() {
                        w.orders.stop(orders::STOPPED);
                    }
                    let s = App::status(w);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.add(Label::new(dim(&s)).truncate()));
                });
            });
        });
    }

    /// The alerts that fired and were not dismissed, the newest in full, with ways to react.
    fn banner(&mut self, ui: &mut Ui, w: &mut World) {
        let new = || w.eng.log.iter().rev().filter_map(|n| n.alert.filter(|a| a.id > self.seen).map(|a| (n, a)));
        let Some((n, a)) = new().next().map(|(n, a)| (n.clone(), a)) else { return };
        let (more, loud) = (new().count() - 1, new().any(|(_, a)| a.act != Act::Tell));
        strip(ui, "banner", if loud { BANNER } else { RAISE }, |ui| {
            if ui.button("Dismiss").clicked() {
                self.seen = a.id;
            }
            if w.eng.maker.on && ui.button("Stop the maker").clicked() {
                w.eng.maker.on = false;
                w.eng.say("You", "Stopped the maker".into());
                self.seen = a.id;
            }
            if !w.src.live() && !w.over {
                if w.play {
                    if ui.button("Pause the market").clicked() {
                        w.play = false;
                    }
                } else if ui.button("Resume the market").clicked() {
                    w.play = true;
                    self.seen = a.id;
                }
            }
            if a.act.trades() {
                if self.tab != Tab::Orders && ui.button("See the order").clicked() {
                    self.tab = Tab::Orders;
                }
            } else if self.tab != Tab::Desk && ui.button("Go to the desk").clicked() {
                self.tab = Tab::Desk;
            }
            if more > 0 && ui.button(format!("and {more} more")).on_hover_text("The Alerts page lists them all").clicked() {
                self.tab = Tab::Alerts;
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new("Alert").font(strong(14.5)));
                ui.label(fmt::clock(w.clock0 + n.t));
                ui.add(Label::new(&n.text).truncate());
            });
        });
    }

    /// Anything the user has to know about, and orders waiting for a yes, on every page.
    fn ask(&mut self, ui: &mut Ui, w: &mut World) {
        let o = &mut w.orders;
        let (n, mut read) = (o.alarms.len(), None);
        let shown = if n > 4 { 3 } else { n };
        for i in (n - shown..n).rev() {
            strip(ui, ("warning", i), BANNER, |ui| {
                if ui.button("Dismiss").clicked() {
                    read = Some(i);
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.label(RichText::new("Warning").font(strong(14.5)));
                    ui.add(Label::new(&o.alarms[i].0).wrap());
                });
            });
        }
        if n > shown {
            strip(ui, "warnings", BANNER, |ui| {
                if ui.button("Dismiss all").clicked() {
                    o.alarms.clear();
                    read = None;
                }
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| ui.label(format!("and {} more warnings", n - shown)));
            });
        }
        if let Some(i) = read {
            o.alarms.remove(i);
        }
        if self.tab == Tab::Orders {
            return;
        }
        let all = o.list.iter().filter(|q| q.state == State::Waiting && q.basket.is_none()).count();
        let Some(q) = o.list.iter().rev().find(|q| q.state == State::Waiting && q.basket.is_none()).cloned() else { return };
        strip(ui, "ask", RAISE, |ui| {
            orders::answer(ui, o, &q.key, ("bar", 0));
            if ui.button(if all > 1 { format!("and {} more", all - 1) } else { "Details".into() }).clicked() {
                self.tab = Tab::Orders;
            }
            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                ui.label(RichText::new("Send this order?").font(strong(14.5)));
                ui.label(orders::sentence(&q));
                ui.label(dim(orders::stakes(&q)));
                ui.add(Label::new(dim(&q.why)).truncate());
            });
        });
    }

    /// Flash in the taskbar for what comes up while the window is not in front.
    fn flash(&mut self, ctx: &Context, w: &World) {
        let alert = w.eng.log.iter().rev().find_map(|n| n.alert).map_or(0, |a| a.id);
        let ask = w.orders.list.iter().rev().find(|q| q.state == State::Waiting && q.basket.is_none()).map_or(String::new(), |q| q.key.clone());
        let urgent = w.orders.warned > self.told.2 || !ask.is_empty() && ask != self.told.1;
        let news = urgent || alert > self.told.0;
        self.told = (alert.max(self.told.0), ask, w.orders.warned);
        let front = ctx.input(|i| i.viewport().focused.unwrap_or(i.focused) && i.viewport().minimized != Some(true));
        if news && !front {
            ctx.send_viewport_cmd(ViewportCommand::RequestUserAttention(if urgent { UserAttentionType::Critical } else { UserAttentionType::Informational }));
        }
    }

    /// Orders outlive this window, but a position on its way out and alerts that trade need it. So ask before leaving them.
    fn closing(&mut self, ctx: &Context, w: &World) {
        let busy = w.orders.open() > 0 || !w.orders.closing().is_empty() || w.trades();
        if busy && !self.left && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            // The question can't be seen in a window that is minimised.
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            self.leaving = true;
        }
    }

    fn leave(&mut self, ctx: &Context, w: &mut World) {
        if !self.leaving {
            return;
        }
        let held = w.orders.list.iter().filter(|o| o.state == State::Held).count();
        let (n, out, alerts) = (w.orders.open() - held, w.orders.closing().join(" and "), w.trades());
        let m = modal(ctx, "leave", 420.0, |ui| {
            ui.label(head(match (n, held) {
                (1, _) => "One order is still open".into(),
                (2.., _) => format!("{n} orders are still open"),
                _ if !out.is_empty() => format!("{out} is still being sold"),
                (_, 1) => "One order is still in TWS, not sent".into(),
                (_, 2..) => format!("{held} orders are still in TWS, not sent"),
                _ if alerts => "Your alerts stop when Northbook closes".into(),
                _ => "Nothing is open any more".into(),
            }, 20.0));
            ui.add_space(4.0);
            let mut say = |s: String| ui.label(dim(s));
            if n > 0 {
                say(format!("{} in the paper account after Northbook closes, and it checks the next time you connect.", if n == 1 { "It stays open" } else { "They stay open" }));
            }
            if held > 0 {
                say("What is in TWS unsent stays there until the day ends, and can still be sent by hand.".into());
            }
            if !out.is_empty() {
                say(format!("Northbook can't go on selling {out} once it is closed."));
            }
            if alerts {
                say("Alerts only work while Northbook is open. Nothing will be bought or sold for you until you open it again.".into());
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if n + held > 0 && primary(ui, if n + held == 1 { "Cancel it first" } else { "Cancel them first" }).clicked() {
                    // Next time things are as the user had them.
                    let keep = w.orders.keep.unwrap_or(w.orders.route);
                    w.orders.stop("Cancelling your open orders. Signals are only written down now. Close the window again once the orders are gone");
                    w.orders.keep = Some(keep);
                    self.leaving = false;
                }
                if ui.button(match n + held { 0 => "Close anyway", 1 => "Leave it open", _ => "Leave them open" }).clicked() {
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
        let o = &w.orders;
        Settings { maker: w.eng.maker, rules: w.eng.rules.clone(), fired: w.fired(), speed: w.speed, port: self.port, tab: self.tab, route: o.keep.unwrap_or(o.route), spared: o.spared(), with: o.with, limits: o.limits, capital: self.orders.capital }
    }

    fn remember(&mut self, ctx: &Context, w: &mut World) {
        let Some(path) = &self.path else { return };
        let now = self.settings(w);
        if now == self.saved {
            self.save_at = None;
        } else {
            let at = *self.save_at.get_or_insert(Instant::now() + Duration::from_secs(1));
            if Instant::now() >= at {
                if let Err(e) = now.save(path) {
                    w.orders.warn(format!("Northbook can't save your settings, so they are lost when it closes: {e}"), Until::Read);
                }
                (self.saved, self.save_at) = (now, None);
            } else {
                ctx.request_repaint_after(Duration::from_millis(1100));
            }
        }
    }

    /// Say so when a newer version was installed while this one is open.
    fn replaced(&mut self, w: &mut World) {
        if self.looked.elapsed() < Duration::from_secs(10) {
            return;
        }
        self.looked = Instant::now();
        if self.exe.as_ref().is_some_and(|(f, at)| f.metadata().and_then(|m| m.modified()).is_ok_and(|t| t != *at)) {
            self.exe = None;
            w.orders.warn("A newer Northbook is installed. Close this window and open Northbook again to use it", Until::Read);
        }
    }
}

/// A row across the window. `f` adds from the right.
fn strip(ui: &mut Ui, id: impl std::hash::Hash + std::fmt::Debug, fill: Color32, f: impl FnOnce(&mut Ui)) {
    Panel::top(Id::unique(("strip", id))).resizable(false).show_separator_line(false).frame(Frame::new().fill(fill).inner_margin(Margin::symmetric(22, 6))).show(ui, |ui| {
        ui.allocate_ui_with_layout(vec2(ui.available_width(), 30.0), Layout::right_to_left(Align::Center), f);
    });
}

impl eframe::App for App {
    fn clear_color(&self, _: &Visuals) -> [f32; 4] {
        BG.to_normalized_gamma_f32()
    }

    /// Also runs while the window is minimised, when nothing is drawn.
    fn logic(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        let world = self.world.clone();
        let mut w = feed::take(&world);
        self.replaced(&mut w);
        self.flash(ctx, &w);
        self.closing(ctx, &w);
        self.remember(ctx, &mut w);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let world = self.world.clone();
        let mut w = feed::take(&world);
        let ctx = ui.ctx().clone();
        ui.painter().rect_filled(ctx.content_rect(), 0.0, BG);
        self.keys(&ctx, &mut w);
        self.bar(ui, &mut w);
        self.ask(ui, &mut w);
        self.banner(ui, &mut w);
        match self.tab {
            Tab::Desk => desk::show(ui, &mut w, &mut self.desk, &mut self.port, &self.lab.real),
            Tab::Ideas => ideas::show(ui, &self.lab, &mut self.ideas),
            Tab::Execution => execution::show(ui, &self.lab, &mut self.exec),
            Tab::Costs => costs::show(ui, &mut self.costs, &w.orders.limits),
            Tab::Alerts => alerts::show(ui, &mut w, &mut self.alerts),
            Tab::Real => real::show(ui, &self.lab, &mut self.real),
            Tab::Orders => {
                if let Some(t) = orders::show(ui, &mut w, &mut self.orders, &mut self.port, &self.lab.real) {
                    // It sends the user to the Desk for live prices.
                    (self.tab, self.desk.connect) = (t, t == Tab::Desk);
                }
            }
        }
        self.leave(&ctx, &mut w);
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
        self.orders.quit();
        let mut w = feed::take(&self.world);
        // The alerts' places are known only while live prices are on.
        let now = self.settings(&w);
        w.disconnect();
        if let Some(p) = &self.path {
            let _ = now.save(p);
        }
    }
}
