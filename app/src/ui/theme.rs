//! Colours, type and the few shared controls.
//!
//! The colours are Nirry's: surfaces, text and teal from nirry.net, indigo and the red and amber of
//! warnings from the Nirry Mac app.

use eframe::egui::{self, *};
use std::sync::Arc;

pub const BG: Color32 = Color32::from_rgb(0x07, 0x09, 0x0d);
pub const PANEL: Color32 = Color32::from_rgb(0x10, 0x17, 0x21);
pub const RAISE: Color32 = Color32::from_rgb(0x18, 0x23, 0x30);
pub const LINE: Color32 = Color32::from_rgb(0x26, 0x30, 0x3c);
pub const EDGE: Color32 = Color32::from_rgb(0x42, 0x54, 0x65);
pub const INK: Color32 = Color32::from_rgb(0xeb, 0xf0, 0xf6);
pub const DIM: Color32 = Color32::from_rgb(0xac, 0xb8, 0xc7);
/// Yours: anything the user set, picked or did.
pub const TEAL: Color32 = Color32::from_rgb(0x44, 0xe3, 0xcf);
/// Model estimates and buying.
pub const INDIGO: Color32 = Color32::from_rgb(0x8b, 0x8f, 0xf8);
/// Selling, losses and stress.
pub const RED: Color32 = Color32::from_rgb(0xf8, 0x71, 0x71);
/// Behind an alert.
pub const BANNER: Color32 = Color32::from_rgb(0x4a, 0x1f, 0x26);
/// Text on teal.
pub const DARK: Color32 = Color32::from_rgb(0x04, 0x18, 0x13);
/// Calm, active, stress.
pub const REGIME: [Color32; 3] = [Color32::from_rgb(0x1f, 0x6f, 0x6b), Color32::from_rgb(0xb9, 0x77, 0x0e), RED];

pub const RAIL: f32 = 316.0;

pub fn strong(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("strong".into()))
}
pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn formula(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("formula".into()))
}

pub fn fade(c: Color32, a: f32) -> Color32 {
    c.gamma_multiply(a)
}

pub fn install(ctx: &Context) {
    let mut f = FontDefinitions::default();
    let base = f.families[&FontFamily::Proportional].clone();
    let dir = std::env::var("WINDIR").unwrap_or("C:\\Windows".into()) + "\\Fonts\\";
    let mut add = |name: &str, files: &[&str], coords: &[([u8; 4], f32)]| {
        let mut order = base.clone();
        if let Some(b) = files.iter().find_map(|p| std::fs::read(format!("{dir}{p}")).ok()) {
            let mut d = FontData::from_owned(b);
            d.tweak.coords = epaint::text::VariationCoords::new(coords.iter().copied());
            f.font_data.insert(name.into(), Arc::new(d));
            order.insert(0, name.into());
        }
        order
    };
    let normal = add("body", &["SegUIVar.ttf", "segoeui.ttf"], &[(*b"wght", 400.0), (*b"opsz", 12.0)]);
    let bold = add("strong", &["SegUIVar.ttf", "segoeuib.ttf"], &[(*b"wght", 620.0), (*b"opsz", 18.0)]);
    let math = add("formula", &["cambriai.ttf"], &[]);
    f.families.insert(FontFamily::Proportional, normal);
    f.families.insert(FontFamily::Name("strong".into()), bold);
    f.families.insert(FontFamily::Name("formula".into()), math);
    ctx.set_fonts(f);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(style);
}

fn style(s: &mut Style) {
    use TextStyle::*;
    s.text_styles = [(Small, body(13.0)), (Body, body(14.5)), (Button, body(14.5)), (Heading, strong(22.0)), (Monospace, body(14.0))].into();
    s.interaction.selectable_labels = false;
    s.interaction.tooltip_delay = 0.35;
    let p = &mut s.spacing;
    p.item_spacing = vec2(8.0, 7.0);
    p.button_padding = vec2(12.0, 6.0);
    p.interact_size = vec2(36.0, 30.0);
    p.slider_width = RAIL - 34.0;
    p.slider_rail_height = 4.0;
    p.icon_width = 18.0;
    p.icon_width_inner = 10.0;
    p.icon_spacing = 8.0;
    p.combo_width = 60.0;
    p.tooltip_width = 320.0;
    p.window_margin = Margin::same(18);
    p.menu_margin = Margin::same(8);
    p.scroll = style::ScrollStyle::solid();
    p.scroll.bar_width = 8.0;
    let v = &mut s.visuals;
    v.dark_mode = true;
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0, EDGE);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow { offset: [0, 10], blur: 36, spread: 0, color: Color32::from_black_alpha(140) };
    v.popup_shadow = Shadow { offset: [0, 4], blur: 14, spread: 0, color: Color32::from_black_alpha(110) };
    v.extreme_bg_color = BG;
    v.faint_bg_color = RAISE;
    v.weak_text_color = Some(DIM);
    v.selection.bg_fill = TEAL;
    v.selection.stroke = Stroke::new(1.5, DARK);
    v.text_cursor.stroke = Stroke::new(2.0, TEAL);
    v.slider_trailing_fill = true;
    let w = &mut v.widgets;
    let set = |x: &mut style::WidgetVisuals, fill: Color32, edge: Color32, ink: Color32, width: f32| {
        x.bg_fill = fill;
        x.weak_bg_fill = fill;
        x.bg_stroke = Stroke::new(width, edge);
        x.fg_stroke = Stroke::new(1.5, ink);
        x.corner_radius = CornerRadius::same(6);
        x.expansion = 0.0;
    };
    set(&mut w.noninteractive, PANEL, LINE, INK, 1.0);
    set(&mut w.inactive, RAISE, LINE, INK, 1.0);
    // An empty tick box and the rail of a slider have no edge of their own.
    w.inactive.bg_fill = EDGE;
    set(&mut w.hovered, RAISE, DIM, INK, 1.0);
    set(&mut w.active, LINE, TEAL, INK, 1.0);
    set(&mut w.open, RAISE, DIM, INK, 1.0);
}

pub fn dim(s: impl Into<String>) -> RichText {
    RichText::new(s).color(DIM)
}
pub fn small(s: impl Into<String>) -> RichText {
    RichText::new(s).font(body(13.0)).color(DIM)
}
pub fn head(s: impl Into<String>, size: f32) -> RichText {
    RichText::new(s).font(strong(size)).color(INK)
}

/// A question or a form in front of everything else.
pub fn modal<R>(ctx: &Context, id: &str, width: f32, f: impl FnOnce(&mut Ui) -> R) -> ModalResponse<R> {
    Modal::new(Id::unique(id)).frame(Frame::popup(&ctx.global_style()).inner_margin(20)).show(ctx, |ui| {
        ui.set_width(width);
        f(ui)
    })
}

/// The one filled button on a view.
pub fn primary(ui: &mut Ui, text: &str) -> Response {
    ui.scope(|ui| {
        let w = &mut ui.visuals_mut().widgets;
        for (x, fill) in [(&mut w.inactive, TEAL), (&mut w.hovered, Color32::from_rgb(0x9c, 0xff, 0xf2)), (&mut w.active, Color32::from_rgb(0x2f, 0xc4, 0xb2))] {
            x.weak_bg_fill = fill;
            x.bg_stroke = Stroke::NONE;
            x.fg_stroke.color = DARK;
        }
        ui.add(Button::new(RichText::new(text).font(strong(14.5)).color(DARK)))
    })
    .inner
}

/// A low button that sits in a line of text.
pub fn slight(text: &str) -> Button<'_> {
    Button::new(text).small().min_size(vec2(0.0, 23.0))
}

/// A row of mutually exclusive choices. True when one was clicked, even the one that is on.
pub fn choose<T: PartialEq + Copy>(ui: &mut Ui, now: &mut T, items: &[(T, &str)]) -> bool {
    let mut hit = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        ui.spacing_mut().button_padding.x = 10.0;
        for (v, name) in items {
            let on = *now == *v;
            let text = RichText::new(*name).color(if on { DARK } else { INK });
            let r = ui.add(Button::selectable(on, text).frame_when_inactive(true));
            focus(ui, &r);
            if r.clicked() {
                *now = *v;
                hit = true;
            }
        }
    });
    hit
}

/// A light outline around what the keyboard is on, for a control whose own colours would hide it.
pub fn focus(ui: &Ui, r: &Response) {
    if r.has_focus() {
        ui.painter().rect_stroke(r.rect, 6.0, Stroke::new(1.5, INK), StrokeKind::Outside);
    }
}

/// Bring the control that just got the keyboard's focus into view. Call it last inside a list that scrolls.
pub fn follow(ui: &mut Ui) {
    let key = ui.scope_id().with("focus");
    let now = ui.memory(|m| m.focused());
    if ui.data(|d| d.get_temp::<Option<Id>>(key)).flatten() == now {
        return;
    }
    ui.data_mut(|d| d.insert_temp(key, now));
    if let Some(r) = now.and_then(|id| ui.ctx().read_response(id)) && r.layer_id == ui.layer_id() && ui.min_rect().contains(r.rect.center()) && !ui.clip_rect().contains_rect(r.rect) {
        ui.scroll_to_rect(r.rect.expand(10.0), None);
    }
}

/// A labelled slider with its value on the right of the label.
pub fn knob(ui: &mut Ui, name: &str, value: String, hint: &str, slider: Slider<'_>) -> Response {
    let l = line(ui, 21.0, |ui| {
        let l = ui.label(name);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.label(RichText::new(value).font(strong(14.5))));
        l
    });
    let (gap, tall) = (ui.spacing().item_spacing.y, ui.spacing().interact_size.y);
    ui.spacing_mut().item_spacing.y = 0.0;
    ui.spacing_mut().interact_size.y = 19.0;
    let r = ui.add(slider.show_value(false).handle_shape(style::HandleShape::Circle)).labelled_by(l.inner.id);
    let r = if hint.is_empty() { r } else { l.response.on_hover_text(hint); r.on_hover_text(hint) };
    ui.spacing_mut().item_spacing.y = gap;
    ui.spacing_mut().interact_size.y = tall;
    r
}

/// A row of a given height, for text that needs no room to be clicked.
pub fn line<R>(ui: &mut Ui, h: f32, f: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), h), Layout::left_to_right(Align::Center), f)
}

/// A number something acts on, so it changes only once the user is done with it: on Enter, on leaving the field or on
/// letting go of the mouse. Half a number typed, or one passed on the way while dragging, does nothing.
pub fn draft(ui: &mut Ui, size: Vec2, name: &str, v: &mut f64, field: impl FnOnce(&mut f64) -> DragValue<'_>) -> Response {
    let id = ui.scope_id().with(name);
    let mut n = ui.data(|d| d.get_temp(id)).unwrap_or(*v);
    let r = ui.add_sized(size, field(&mut n).update_while_editing(false));
    if r.dragged() {
        ui.data_mut(|d| d.insert_temp(id, n));
    } else {
        ui.data_mut(|d| d.remove::<f64>(id));
        *v = n;
    }
    r
}

/// Give a drop-down list a name of its own, for people who can't see what is beside it.
pub fn named(r: &Response, name: String, value: &str) {
    r.widget_info(|| WidgetInfo { current_text_value: Some(value.into()), ..WidgetInfo::labeled(Role::ComboBox, true, &name) });
}

/// Page Up, Page Down, Home and End move through the list this is called in.
pub fn paged(ui: &mut Ui) {
    let page = ui.clip_rect().height() - 24.0;
    let by = ui.input(|i| [(Key::PageDown, -page), (Key::PageUp, page), (Key::End, -1e6), (Key::Home, 1e6)].iter().filter(|k| i.key_pressed(k.0)).map(|k| k.1).sum::<f32>());
    if by != 0.0 && !ui.ctx().egui_wants_keyboard_input() {
        ui.scroll_with_delta(vec2(0.0, by));
    }
}

/// Two columns of text: a dim name and a value on the right, or under it where both don't fit.
pub fn pair(ui: &mut Ui, name: &str, value: String, color: Color32) {
    let long = |ui: &Ui, s: &str| ui.painter().layout_no_wrap(s.into(), body(14.5), INK).size().x;
    let fits = long(ui, name) + long(ui, &value) + 12.0 <= ui.available_width();
    let put = |ui: &mut Ui| _ = ui.with_layout(Layout::right_to_left(Align::Center), |ui| ui.add(Label::new(RichText::new(value).color(color)).truncate()));
    if fits {
        line(ui, 17.0, |ui| {
            ui.label(dim(name));
            put(ui);
        });
    } else {
        line(ui, 17.0, |ui| ui.add(Label::new(dim(name)).truncate()));
        line(ui, 17.0, put);
    }
}

pub fn rule(ui: &mut Ui) {
    ui.add_space(8.0);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, LINE));
    ui.add_space(8.0);
}

/// Coloured by sign; the sign itself is in the text.
pub fn tone(v: f64) -> Color32 {
    if v < 0.0 { RED } else { INK }
}

pub fn wide<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    Frame::new().inner_margin(Margin { left: 22, right: 18, top: 16, bottom: 14 }).show(ui, f).inner
}

/// The control column on the side of a view. Its right margin leaves room for the scroll bar: a column wider than it
/// says it is pushes the view beside it under itself.
pub fn rail<R>(ui: &mut Ui, id: &str, f: impl FnOnce(&mut Ui) -> R) -> R {
    let frame = Frame::new().fill(PANEL).inner_margin(Margin { left: 17, right: 5, top: 16, bottom: 12 });
    Panel::right(id.to_owned())
        .exact_size(RAIL)
        .resizable(false)
        .show_separator_line(false)
        .frame(frame)
        .show(ui, |ui| ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            ui.set_width(RAIL - 34.0);
            let r = f(ui);
            follow(ui);
            r
        }).inner)
        .inner
}
