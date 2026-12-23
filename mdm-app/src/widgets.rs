//! The controls of the app. All rows of controls share `theme::CONTROL` as
//! height, every control shows keyboard focus and has an accessible name.

use std::ops::RangeInclusive;
use std::sync::Arc;

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, Galley, Id, Label,
    Layout, Margin, Mesh, Popup, PopupCloseBehavior, Pos2, Rect, Response, RichText, Sense, Shape,
    Stroke, StrokeKind, TextEdit, Ui, UiBuilder, Vec2, WidgetInfo, Role, pos2, vec2,
    text::{LayoutJob, TextFormat, TextWrapping},
};

use crate::anim;
use crate::icons::{self, Icon};
use crate::theme::{self, CARD_RADIUS, CONTROL, Pal, RADIUS, regular, semibold};

// --- text --------------------------------------------------------------------

/// Text cut off with "…" after `rows` rows of `width`.
pub fn galley(ui: &Ui, text: &str, font: FontId, color: Color32, width: f32, rows: usize) -> Arc<Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), TextFormat::simple(font, color));
    job.break_on_newline = rows > 1;
    job.wrap = TextWrapping {
        max_width: width.max(0.0),
        max_rows: rows,
        break_anywhere: rows == 1,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

/// One line of text, vertically centred on `left_center`; returns its width.
pub fn text_at(ui: &Ui, left_center: Pos2, text: &str, font: FontId, color: Color32, width: f32) -> f32 {
    let g = galley(ui, text, font, color, width, 1);
    let size = g.size();
    ui.painter().galley(pos2(left_center.x, left_center.y - size.y / 2.0), g, color);
    size.x
}

pub fn label(ui: &mut Ui, text: impl Into<String>, font: FontId, color: Color32) -> Response {
    ui.add(Label::new(RichText::new(text).font(font).color(color)).wrap())
}

pub fn note(ui: &mut Ui, text: impl Into<String>) -> Response {
    let p = Pal::of(ui.ctx());
    label(ui, text, regular(12.0), p.muted)
}

// --- helpers -----------------------------------------------------------------

fn focus_ring(ui: &Ui, resp: &Response, radius: u8) {
    if resp.has_focus() {
        let p = Pal::of(ui.ctx());
        let r = resp.rect.expand(2.0);
        ui.painter().rect_stroke(r, radius.saturating_add(2), Stroke::new(1.5, p.accent_text), StrokeKind::Outside);
    }
}

fn named(resp: &Response, kind: Role, enabled: bool, name: &str) {
    resp.widget_info(|| WidgetInfo::labeled(kind, enabled, name));
}

/// Soft light behind the mascot.
pub fn glow(ui: &Ui, center: Pos2, radius: f32, color: Color32) {
    let mut mesh = Mesh::default();
    mesh.colored_vertex(center, color);
    const N: u32 = 48;
    // Two rings approximate a smooth falloff.
    for (r, c) in [(radius * 0.55, color.gamma_multiply(0.35)), (radius, Color32::TRANSPARENT)] {
        for i in 0..N {
            let a = std::f32::consts::TAU * i as f32 / N as f32;
            mesh.colored_vertex(center + r * Vec2::angled(a), c);
        }
    }
    for i in 0..N {
        let j = (i + 1) % N;
        mesh.add_triangle(0, 1 + i, 1 + j);
        mesh.add_triangle(1 + i, 1 + N + i, 1 + N + j);
        mesh.add_triangle(1 + i, 1 + N + j, 1 + j);
    }
    ui.painter().add(mesh);
}

// --- buttons -----------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Primary,
    Secondary,
    Ghost,
}

pub struct Btn<'a> {
    text: &'a str,
    icon: Option<Icon>,
    kind: Kind,
    enabled: bool,
    width: Option<f32>,
    height: f32,
    busy: bool,
}

impl<'a> Btn<'a> {
    fn new(text: &'a str, kind: Kind) -> Self {
        Btn { text, icon: None, kind, enabled: true, width: None, height: CONTROL, busy: false }
    }
    pub fn primary(text: &'a str) -> Self {
        Btn::new(text, Kind::Primary)
    }
    pub fn secondary(text: &'a str) -> Self {
        Btn::new(text, Kind::Secondary)
    }
    pub fn ghost(text: &'a str) -> Self {
        Btn::new(text, Kind::Ghost)
    }
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    pub fn width(mut self, w: f32) -> Self {
        self.width = Some(w);
        self
    }
    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }
    pub fn busy(mut self, busy: bool) -> Self {
        self.busy = busy;
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let p = Pal::of(ui.ctx());
        let enabled = self.enabled && !self.busy;
        let font = semibold(if self.height > 40.0 { 14.5 } else { 13.0 });
        let max = self.width.unwrap_or(f32::INFINITY);
        let icon_w = if self.icon.is_some() { 16.0 + if self.text.is_empty() { 0.0 } else { 7.0 } } else { 0.0 };
        let pad = if self.text.is_empty() { 9.0 } else { 14.0 };
        let probe = galley(ui, self.text, font.clone(), p.text, max - 2.0 * pad - icon_w, 1);
        let content = icon_w + probe.size().x;
        let size = vec2(self.width.unwrap_or(content + 2.0 * pad), self.height);
        let sense = if enabled { Sense::click() } else { Sense::hover() };
        let (rect, resp) = ui.allocate_exact_size(size, sense);
        named(&resp, Role::Button, enabled, self.text);
        if !ui.is_rect_visible(rect) {
            return resp;
        }
        let hot = ui.ctx().animate_bool(resp.id, enabled && (resp.hovered() || resp.has_focus()));
        let down = resp.is_pointer_button_down_on();
        let kind = if self.enabled { self.kind } else { Kind::Secondary };
        let (fill, line, ink) = match kind {
            Kind::Primary => (theme::mix(p.accent, if p.dark { Color32::WHITE } else { Color32::BLACK }, 0.10 * hot), None, p.on_accent),
            Kind::Secondary => (theme::mix(p.raised, p.hover, hot), Some(p.line), p.text),
            Kind::Ghost => (p.hover.gamma_multiply(hot), None, theme::mix(p.muted, p.text, hot)),
        };
        let fade = if enabled { 1.0 } else { 0.45 };
        let rect = if down { rect.shrink(0.5) } else { rect };
        let painter = ui.painter();
        painter.rect_filled(rect, RADIUS, fill.gamma_multiply(fade));
        if let Some(line) = line {
            painter.rect_stroke(rect, RADIUS, Stroke::new(1.0, line), StrokeKind::Inside);
        }
        let ink = ink.gamma_multiply(fade);
        let mut x = rect.center().x - content / 2.0;
        if self.busy {
            let c = pos2(x + 8.0, rect.center().y);
            let at = if self.icon.is_some() { c } else { pos2(rect.left() + 14.0, c.y) };
            spinner(ui, at, 6.0, ink);
        } else if let Some(icon) = self.icon {
            icons::paint(ui, icon, pos2(x + 8.0, rect.center().y), 16.0, ink);
        }
        x += icon_w;
        text_at(ui, pos2(x, rect.center().y), self.text, font, ink, max - 2.0 * pad - icon_w);
        focus_ring(ui, &resp, RADIUS);
        if enabled { resp.on_hover_cursor(CursorIcon::PointingHand) } else { resp }
    }
}

pub fn spinner(ui: &Ui, center: Pos2, radius: f32, color: Color32) {
    let t = ui.input(|i| i.time) as f32 * 5.0;
    let points = (0..=20).map(|i| center + radius * Vec2::angled(t + i as f32 / 20.0 * 4.4)).collect();
    ui.painter().add(Shape::line(points, Stroke::new(2.0, color)));
    ui.ctx().request_repaint();
}

/// Square button with only a picture; its name is shown as tooltip.
pub fn icon_btn(ui: &mut Ui, icon: Icon, name: &str) -> Response {
    let (rect, _) = ui.allocate_exact_size(vec2(30.0, 30.0), Sense::hover());
    icon_btn_at(ui, rect, ui.scope_id().with((name, rect.min.x as i32, "icon")), icon, name, false)
}

pub fn icon_btn_at(ui: &Ui, rect: Rect, id: Id, icon: Icon, name: &str, danger: bool) -> Response {
    let p = Pal::of(ui.ctx());
    let resp = ui.interact(rect, id, Sense::click());
    named(&resp, Role::Button, true, name);
    let hot = ui.ctx().animate_bool(id, resp.hovered() || resp.has_focus());
    let (bg, ink) = if danger { (p.tint(p.bad), p.bad) } else { (p.hover, p.text) };
    ui.painter().rect_filled(rect, RADIUS, bg.gamma_multiply(hot));
    icons::paint(ui, icon, rect.center(), 17.0, theme::mix(p.muted, ink, hot));
    focus_ring(ui, &resp, RADIUS);
    resp.on_hover_cursor(CursorIcon::PointingHand).on_hover_text(name)
}

// --- small marks ---------------------------------------------------------------

/// Rounded tag at `left_center`; returns its width.
pub fn tag_at(ui: &Ui, left_center: Pos2, text: &str, ink: Color32, fill: Color32) -> f32 {
    let g = galley(ui, text, semibold(11.5), ink, 220.0, 1);
    let size = vec2(g.size().x + 14.0, 20.0);
    let rect = Rect::from_min_size(pos2(left_center.x, left_center.y - 10.0), size);
    ui.painter().rect_filled(rect, 6, fill);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
    size.x
}

pub fn tag(ui: &mut Ui, text: &str, ink: Color32, fill: Color32) -> Response {
    let w = galley(ui, text, semibold(11.5), ink, 220.0, 1).size().x + 14.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    tag_at(ui, rect.left_center(), text, ink, fill);
    named(&resp, Role::Label, true, text);
    resp
}

/// Number in a circle or capsule, centred on `center`.
pub fn count_at(ui: &Ui, center: Pos2, n: usize, ink: Color32, fill: Color32) {
    let text = if n > 99 { "99+".to_string() } else { n.to_string() };
    let g = galley(ui, &text, semibold(11.0), ink, 60.0, 1);
    let rect = Rect::from_center_size(center, vec2((g.size().x + 10.0).max(18.0), 18.0));
    ui.painter().rect_filled(rect, 9, fill);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, ink);
}

pub fn progress(ui: &Ui, rect: Rect, frac: f32, color: Color32) {
    let p = Pal::of(ui.ctx());
    let r = CornerRadius::same((rect.height() / 2.0).ceil() as u8);
    ui.painter().rect_filled(rect, r, theme::mix(p.bg, p.muted, 0.22));
    let frac = if frac.is_finite() { frac.clamp(0.0, 1.0) } else { 0.0 };
    if frac > 0.0 {
        let w = (rect.width() * frac).max(rect.height());
        ui.painter().rect_filled(Rect::from_min_size(rect.min, vec2(w, rect.height())), r, color);
    }
}

// --- containers ----------------------------------------------------------------

pub fn card<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let p = Pal::of(ui.ctx());
    Frame::new()
        .fill(p.bg)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(CARD_RADIUS)
        .inner_margin(Margin::same(16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add(ui)
        })
        .inner
}

pub fn dialog_frame(p: &Pal) -> Frame {
    Frame::new()
        .fill(p.bg)
        .stroke(Stroke::new(1.0, p.line))
        .corner_radius(14)
        .shadow(theme::shadow(p, 40, 12))
        .inner_margin(20)
}

pub fn card_title(ui: &mut Ui, icon: Icon, title: &str, sub: &str) {
    let p = Pal::of(ui.ctx());
    ui.horizontal_top(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(32.0, 32.0), Sense::hover());
        ui.painter().rect_filled(rect, RADIUS, p.tint(p.accent));
        icons::paint(ui, icon, rect.center(), 18.0, p.accent_text);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            label(ui, title, semibold(15.0), p.text);
            note(ui, sub);
        });
    });
}

pub fn separator(ui: &mut Ui) {
    let p = Pal::of(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0, p.line);
}

/// Label and explanation on the left, the control on the right; under each
/// other when the window is narrow.
pub fn row<R>(ui: &mut Ui, title: &str, help: &str, control_w: f32, control: impl FnOnce(&mut Ui) -> R) -> R {
    let p = Pal::of(ui.ctx());
    let words = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        label(ui, title, regular(13.5), p.text);
        if !help.is_empty() {
            note(ui, help);
        }
    };
    let full = ui.available_width();
    let out = if full < control_w + 200.0 && control_w > 60.0 {
        ui.vertical(|ui| {
            words(ui);
            ui.add_space(6.0);
            control(ui)
        })
        .inner
    } else {
        let top = ui.cursor().min;
        let text_w = full - control_w - 24.0;
        let mut left = ui.new_child(
            UiBuilder::new()
                .max_rect(Rect::from_min_size(top, vec2(text_w, f32::INFINITY)))
                .layout(Layout::top_down(Align::Min)),
        );
        if help.is_empty() {
            left.add_space((CONTROL - 18.0) / 2.0);
        }
        words(&mut left);
        let h = left.min_rect().height().max(CONTROL);
        let area = Rect::from_min_size(pos2(top.x + full - control_w, top.y), vec2(control_w, h));
        let mut right = ui.new_child(UiBuilder::new().max_rect(area).layout(Layout::right_to_left(Align::Center)));
        let out = control(&mut right);
        ui.allocate_rect(Rect::from_min_size(top, vec2(full, h)), Sense::hover());
        out
    };
    ui.add_space(8.0);
    out
}

// --- inputs ----------------------------------------------------------------------

pub fn toggle(ui: &mut Ui, on: &mut bool, name: &str) -> Response {
    let (rect, mut resp) = ui.allocate_exact_size(vec2(40.0, 22.0), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, *on, name));
    let p = Pal::of(ui.ctx());
    let t = anim::switch(ui.ctx(), resp.id, *on);
    let hot = ui.ctx().animate_bool(resp.id.with("hot"), resp.hovered());
    // The knob gets longer under the finger, towards the side it will go to.
    let press = anim::switch(ui.ctx(), resp.id.with("press"), resp.is_pointer_button_down_on());
    let off = theme::mix(p.bg, p.muted, 0.4 + 0.12 * hot);
    ui.painter().rect_filled(rect, 11, theme::mix(off, p.accent, t));
    let long = 16.0 + 5.0 * press;
    let left = egui::lerp(rect.left() + 3.0..=rect.right() - 3.0 - long, t);
    let knob = Rect::from_min_size(pos2(left, rect.top() + 3.0), vec2(long, 16.0));
    ui.painter().rect_filled(knob, 8, theme::mix(Color32::WHITE, p.on_accent, t));
    focus_ring(ui, &resp, 11);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// `None` is "some of them".
pub fn checkbox_at(ui: &Ui, center: Pos2, id: Id, state: Option<bool>, name: &str) -> Response {
    let p = Pal::of(ui.ctx());
    let rect = Rect::from_center_size(center, vec2(18.0, 18.0));
    let resp = ui.interact(rect.expand(4.0), id, Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, state == Some(true), name));
    let t = anim::switch(ui.ctx(), id, state != Some(false));
    if t < 1.0 {
        ui.painter().rect_filled(rect, 5, p.raised);
        ui.painter().rect_stroke(rect, 5, Stroke::new(1.5, theme::mix(p.line, p.muted, 0.6)), StrokeKind::Inside);
    }
    if t > 0.0 {
        // The filling grows from the middle.
        ui.painter().rect_filled(rect.shrink(6.0 * (1.0 - t)), 5, p.accent.gamma_multiply(t));
        let icon = if state.is_some() { Icon::Check } else { Icon::Minus };
        icons::paint(ui, icon, center, 14.0, p.on_accent.gamma_multiply(t));
    }
    focus_ring(ui, &resp, 6);
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Single-line text field, optionally with an icon in front.
pub fn input(ui: &mut Ui, id: Id, text: &mut String, hint: &str, name: &str, width: f32, icon: Option<Icon>) -> Response {
    let p = Pal::of(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(width, CONTROL), Sense::hover());
    let focused = ui.memory(|m| m.has_focus(id));
    let line = if focused { Stroke::new(1.5, p.accent_text) } else { Stroke::new(1.0, p.line) };
    ui.painter().rect(rect, RADIUS, p.raised, line, StrokeKind::Inside);
    let mut inner = rect.shrink2(vec2(10.0, 2.0));
    if let Some(icon) = icon {
        icons::paint(ui, icon, pos2(inner.left() + 7.0, rect.center().y), 15.0, p.muted);
        inner.min.x += 22.0;
    }
    bare_input(ui, inner, id, text, hint, name, 13.5)
}

/// The text field alone; the caller draws what surrounds it.
pub fn bare_input(ui: &mut Ui, rect: Rect, id: Id, text: &mut String, hint: &str, name: &str, size: f32) -> Response {
    let p = Pal::of(ui.ctx());
    let edit = TextEdit::singleline(text)
        .id(id)
        .frame(Frame::NONE)
        .margin(Margin::ZERO)
        .font(regular(size))
        .text_color(p.text)
        .hint_text(RichText::new(hint).font(regular(size)).color(p.muted))
        .desired_width(rect.width())
        .align(Align2::LEFT_CENTER)
        .min_size(rect.size());
    // In a child, so that the caller's layout goes on after its own frame.
    let mut child = ui.new_child(UiBuilder::new().max_rect(rect));
    child.add(edit).accessible_name(name)
}

/// Number with − and +; typing works too.
pub fn stepper(ui: &mut Ui, id: Id, value: &mut u32, range: RangeInclusive<u32>, step: u32, name: &str) -> bool {
    let p = Pal::of(ui.ctx());
    let before = *value;
    let (rect, _) = ui.allocate_exact_size(vec2(128.0, CONTROL), Sense::hover());
    let text_id = id.with("text");
    let focused = ui.memory(|m| m.has_focus(text_id));
    let line = if focused { Stroke::new(1.5, p.accent_text) } else { Stroke::new(1.0, p.line) };
    ui.painter().rect(rect, RADIUS, p.raised, line, StrokeKind::Inside);

    // What is being typed lives until the field is left, so "" and "1" on the
    // way to "10" do not get in the way.
    let mut text = if focused {
        ui.data(|d| d.get_temp::<String>(text_id)).unwrap_or_else(|| value.to_string())
    } else {
        value.to_string()
    };
    let field = rect.shrink2(vec2(34.0, 2.0));
    let mut child = ui.new_child(UiBuilder::new().max_rect(field));
    let resp = child.add(
        TextEdit::singleline(&mut text)
            .id(text_id)
            .frame(Frame::NONE)
            .margin(Margin::ZERO)
            .font(semibold(13.5))
            .align(Align2::CENTER_CENTER)
            .char_limit(6)
            .desired_width(field.width())
            .min_size(field.size()),
    );
    let resp = resp.accessible_name(name);
    if resp.changed() {
        text.retain(|c| c.is_ascii_digit());
        if let Ok(n) = text.parse::<u32>()
            && range.contains(&n)
        {
            *value = n;
        }
    }
    if resp.lost_focus()
        && let Ok(n) = text.parse::<u32>()
    {
        *value = n.clamp(*range.start(), *range.end());
    }
    ui.data_mut(|d| d.insert_temp(text_id, text));

    for (icon, left, word) in [(Icon::Minus, true, "Less"), (Icon::Plus, false, "More")] {
        let x = if left { rect.left() + 2.0 } else { rect.right() - 32.0 };
        let r = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(30.0, CONTROL - 4.0));
        let can = if left { *value > *range.start() } else { *value < *range.end() };
        let resp = ui.interact(r, id.with(word), if can { Sense::click() } else { Sense::hover() });
        named(&resp, Role::Button, can, &format!("{word}: {name}"));
        let hot = ui.ctx().animate_bool(resp.id, can && (resp.hovered() || resp.has_focus()));
        ui.painter().rect_filled(r, 6, p.hover.gamma_multiply(hot));
        icons::paint(ui, icon, r.center(), 14.0, if can { p.text } else { p.muted.gamma_multiply(0.45) });
        if resp.clicked() {
            *value = if left { value.saturating_sub(step) } else { value.saturating_add(step) };
            *value = (*value).clamp(*range.start(), *range.end());
        }
    }
    *value != before
}

/// Drop-down list. `options` are (value, label).
pub fn select(ui: &mut Ui, id: Id, value: &mut String, options: &[(&str, &str)], width: f32, name: &str) -> bool {
    let p = Pal::of(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(width, CONTROL), Sense::hover());
    let resp = ui.interact(rect, id, Sense::click());
    // A value from the configuration file that is not in the list stays visible.
    let current = options.iter().find(|(v, _)| v == value).map_or(value.as_str(), |(_, l)| *l).to_string();
    resp.widget_info(|| {
        let mut info = WidgetInfo::labeled(Role::ComboBox, true, name);
        info.current_text_value = Some(current.clone());
        info
    });
    let hot = ui.ctx().animate_bool(id, resp.hovered());
    let open = anim::switch(ui.ctx(), id.with("open"), Popup::is_id_open(ui.ctx(), Popup::default_response_id(&resp)));
    let line = theme::mix(p.line, p.accent_text, open);
    ui.painter().rect(rect, RADIUS, theme::mix(p.raised, p.hover, hot), Stroke::new(1.0, line), StrokeKind::Inside);
    text_at(ui, rect.left_center() + vec2(12.0, 0.0), &current, regular(13.0), p.text, width - 42.0);
    icons::paint_turned(ui, Icon::ChevronDown, rect.right_center() - vec2(17.0, 0.0), 15.0, p.muted, 2.0 * open);
    focus_ring(ui, &resp, RADIUS);

    let mut changed = false;
    Popup::menu(&resp)
        .close_behavior(PopupCloseBehavior::CloseOnClick)
        .width(width - 12.0)
        .gap(4.0)
        .show(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                for (v, text) in options {
                    let on = v == value;
                    let (r, resp) = ui.allocate_exact_size(vec2(width - 12.0, 30.0), Sense::click());
                    resp.widget_info(|| WidgetInfo::selected(Role::ListBoxOption, true, on, *text));
                    if resp.hovered() || resp.has_focus() {
                        ui.painter().rect_filled(r, 6, p.hover);
                    }
                    let ink = if on { p.accent_text } else { p.text };
                    text_at(ui, r.left_center() + vec2(10.0, 0.0), text, regular(13.0), ink, r.width() - 38.0);
                    if on {
                        icons::paint(ui, Icon::Check, r.right_center() - vec2(14.0, 0.0), 14.0, p.accent_text);
                    }
                    if resp.clicked() {
                        *value = (*v).to_string();
                        changed = !on;
                    }
                }
            });
        });
    let _ = resp.on_hover_cursor(CursorIcon::PointingHand);
    changed
}

pub struct Tab<'a> {
    pub text: &'a str,
    pub icon: Option<Icon>,
    pub count: Option<usize>,
}

/// Connected buttons of which one is on. Labels disappear, icons stay, when
/// there is no room. Returns the clicked index.
pub fn segments(ui: &mut Ui, salt: &str, tabs: &[Tab], on: usize, fill_width: bool) -> Option<usize> {
    let p = Pal::of(ui.ctx());
    let font = semibold(13.0);
    let need: Vec<f32> = tabs
        .iter()
        .map(|t| {
            let text = galley(ui, t.text, font.clone(), p.text, 400.0, 1).size().x;
            24.0 + text + if t.icon.is_some() { 22.0 } else { 0.0 } + if t.count.is_some() { 28.0 } else { 0.0 }
        })
        .collect();
    let gaps = 6.0 + 2.0 * (tabs.len() as f32 - 1.0);
    let total = need.iter().sum::<f32>() + gaps;
    let avail = ui.available_width();
    let short = total > avail && tabs.iter().all(|t| t.icon.is_some());
    let width = if fill_width || short { avail } else { total.min(avail) };
    let scale = (width - gaps) / (total - gaps);
    let (rect, _) = ui.allocate_exact_size(vec2(width, CONTROL + 4.0), Sense::hover());
    ui.painter().rect(rect, 10, p.raised, Stroke::new(1.0, p.line), StrokeKind::Inside);

    // One mark that glides to the chosen tab.
    let widths: Vec<f32> =
        need.iter().map(|n| if short { (width - gaps) / tabs.len() as f32 } else { n * scale }).collect();
    let at = 3.0 + widths.iter().take(on).map(|w| w + 2.0).sum::<f32>();
    let id = ui.scope_id().with((salt, "mark"));
    let at = anim::glide(ui.ctx(), id, at, anim::QUICK);
    let long = anim::glide(ui.ctx(), id.with("width"), widths.get(on).copied().unwrap_or(0.0), anim::QUICK);
    let mark = Rect::from_min_size(rect.min + vec2(at, 3.0), vec2(long, rect.height() - 6.0));
    let fill = if p.dark { p.bg } else { theme::mix(p.raised, p.accent, 0.10) };
    ui.painter().rect(mark, 7, fill, Stroke::new(1.0, p.line), StrokeKind::Inside);

    let mut clicked = None;
    let mut x = rect.left() + 3.0;
    for (i, (tab, need)) in tabs.iter().zip(&need).enumerate() {
        let w = widths[i];
        let r = Rect::from_min_size(pos2(x, rect.top() + 3.0), vec2(w, rect.height() - 6.0));
        x += w + 2.0;
        let resp = ui.interact(r, ui.scope_id().with((salt, i)), Sense::click());
        resp.widget_info(|| WidgetInfo::selected(Role::Tab, true, i == on, tab.text));
        let hot = ui.ctx().animate_bool(resp.id, i == on || resp.hovered() || resp.has_focus());
        let chosen = anim::switch(ui.ctx(), resp.id, i == on);
        let ink = theme::mix(p.muted, p.text, hot);
        let content = if short { 16.0 } else { need - 24.0 };
        let mut cx = r.center().x - content / 2.0;
        if let Some(icon) = tab.icon {
            let c = theme::mix(ink, p.accent_text, chosen);
            icons::paint(ui, icon, pos2(cx + 8.0, r.center().y), 16.0, c);
            cx += 22.0;
        }
        if !short {
            cx += text_at(ui, pos2(cx, r.center().y), tab.text, font.clone(), ink, r.right() - cx - 4.0);
            if let Some(n) = tab.count {
                let (c, bg) = (theme::mix(p.muted, p.on_accent, chosen), theme::mix(p.hover, p.accent, chosen));
                count_at(ui, pos2(cx + 17.0, r.center().y), n, c, bg);
            }
        }
        focus_ring(ui, &resp, 7);
        if resp.clicked() {
            clicked = Some(i);
        }
        let resp = resp.on_hover_cursor(CursorIcon::PointingHand);
        if short {
            resp.on_hover_text(tab.text);
        }
    }
    clicked
}

/// Header with a part that folds out below it.
pub fn fold(ui: &mut Ui, title: &str, open: &mut bool, body: impl FnOnce(&mut Ui)) {
    let p = Pal::of(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    resp.widget_info(|| WidgetInfo::selected(Role::DisclosureTriangle, true, *open, title));
    let id = resp.id;
    let ink = theme::mix(p.muted, p.text, ui.ctx().animate_bool(id, resp.hovered() || resp.has_focus()));
    let t = anim::glide(ui.ctx(), id, f32::from(u8::from(*open)), anim::SOFT).clamp(0.0, 1.0);
    icons::paint_turned(ui, Icon::ChevronRight, rect.left_center() + vec2(8.0, 0.0), 14.0, ink, t);
    text_at(ui, rect.left_center() + vec2(22.0, 0.0), title, semibold(13.0), ink, rect.width() - 24.0);
    focus_ring(ui, &resp, 6);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        *open = !*open;
    }
    if t == 0.0 {
        return;
    }
    // The part is as high as it was when last drawn, times how far it is open.
    let height = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0);
    let top = ui.cursor().min;
    let width = ui.available_width();
    let mut child = ui.new_child(
        UiBuilder::new()
            .id_salt((title, "fold"))
            .max_rect(Rect::from_min_size(top, vec2(width, f32::INFINITY)))
            .layout(Layout::top_down(Align::Min)),
    );
    let shown = Rect::from_min_size(top, vec2(width, height * t));
    if t < 1.0 {
        // Focus rings reach a little over the sides.
        child.set_clip_rect(shown.expand2(vec2(4.0, 0.0)).intersect(ui.clip_rect()));
        child.multiply_opacity(t);
    }
    child.set_width(width);
    body(&mut child);
    let now = child.min_rect().height();
    if now != height {
        ui.data_mut(|d| d.insert_temp(id, now));
        ui.ctx().request_repaint();
    }
    ui.allocate_rect(Rect::from_min_size(top, vec2(width, if t < 1.0 { height * t } else { now })), Sense::hover());
}

/// Centred picture and text for a list without entries.
pub fn empty(ui: &mut Ui, icon: Icon, title: &str, text: &str) {
    let p = Pal::of(ui.ctx());
    ui.add_space((ui.available_height() * 0.28).clamp(16.0, 120.0));
    ui.vertical_centered(|ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(56.0, 56.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 28.0, p.raised);
        icons::paint(ui, icon, rect.center(), 26.0, p.muted);
        ui.add_space(4.0);
        label(ui, title, semibold(15.0), p.text);
        label(ui, text, regular(13.0), p.muted);
    });
}

pub fn center_text(ui: &Ui, center: Pos2, text: &str, font: FontId, color: Color32) {
    ui.painter().text(center, Align2::CENTER_CENTER, text, font, color);
}
