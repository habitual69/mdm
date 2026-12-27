//! The small speed display that stays on top of all windows.

use std::collections::VecDeque;

use eframe::egui::{
    self, Color32, Context, CornerRadius, CursorIcon, Id, Mesh, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Theme, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId, WidgetInfo,
    Role, pos2, vec2,
};

use crate::app::{App, Speed, Totals};
use crate::fmt;
use crate::icons::{self, Icon};
use crate::theme::{self, Pal, regular, semibold};
use crate::widgets as w;

const TITLE: &str = "mDm Speed Widget";

/// Name and size of a design from `mdm_core::WIDGET_SHAPES`; anything else is a pill.
pub fn look(shape: &str) -> (&'static str, Vec2) {
    match shape {
        "card" => ("Card", vec2(228.0, 96.0)),
        "minimalistic" => ("Minimal", vec2(150.0, 32.0)),
        "graph" => ("Graph", vec2(250.0, 52.0)),
        "dashboard" => ("Dashboard", vec2(264.0, 148.0)),
        "ring" => ("Ring", vec2(96.0, 96.0)),
        "gauge" => ("Gauge", vec2(136.0, 98.0)),
        "tower" => ("Tower", vec2(76.0, 156.0)),
        _ => ("Pill", vec2(262.0, 36.0)),
    }
}

pub fn size(shape: &str) -> Vec2 {
    look(shape).1
}

pub fn radius(shape: &str) -> f32 {
    match shape {
        "card" | "graph" => 14.0,
        "dashboard" | "gauge" => 16.0,
        "tower" => 20.0,
        _ => size(shape).y / 2.0,
    }
}

/// Where the button to hide the widget appears.
fn close_at(shape: &str, r: Rect) -> Pos2 {
    match shape {
        "card" | "dashboard" | "gauge" => pos2(r.right() - 17.0, r.top() + 18.0),
        "ring" => pos2(r.center().x, r.bottom() - 21.0),
        "tower" => pos2(r.center().x, r.top() + 20.0),
        _ => pos2(r.right() - 17.0, r.center().y),
    }
}

/// The place for another shape: the corner nearest to the edge of the screen
/// stays where it is, so that a larger shape does not reach over that edge.
fn reshaped(old: Rect, size: Vec2, monitor: Vec2) -> Pos2 {
    let x = if old.center().x > monitor.x / 2.0 { old.right() - size.x } else { old.left() };
    let y = if old.center().y > monitor.y / 2.0 { old.bottom() - size.y } else { old.top() };
    pos2(x, y)
}

/// It lies on the desktop, not on the app, so it is dark in every theme.
fn pal(ui: &Ui) -> Pal {
    Pal { bg: Color32::from_rgb(0x14, 0x18, 0x20), ..Pal::new(Theme::Dark, Pal::of(ui.ctx()).accent) }
}

/// The upper end of the curves for these speeds.
fn scale<'a>(values: impl Iterator<Item = &'a f32>) -> f32 {
    values.copied().fold(128.0 * 1024.0, f32::max) * 1.1
}

/// The speed of the last minute as a line over a fading area.
pub fn curve(ui: &Ui, plot: Rect, values: &VecDeque<f32>, top: f32, color: Color32) {
    let points: Vec<Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = egui::remap(i as f32, 0.0..=(Speed::LEN - 1) as f32, plot.x_range());
            pos2(x, egui::lerp(plot.bottom()..=plot.top(), v / top))
        })
        .collect();
    let mut area = Mesh::default();
    for (i, p) in points.iter().enumerate() {
        let high = (plot.bottom() - p.y) / plot.height();
        area.colored_vertex(*p, color.gamma_multiply(0.42 * high));
        area.colored_vertex(pos2(p.x, plot.bottom()), Color32::TRANSPARENT);
        if i > 0 {
            let n = 2 * i as u32;
            area.add_triangle(n - 2, n - 1, n);
            area.add_triangle(n - 1, n, n + 1);
        }
    }
    ui.painter().add(area);
    ui.painter().add(Shape::line(points, Stroke::new(1.6, color)));
}

/// Part of a circle with round ends. Angles are in turns, clockwise from the top.
fn arc(ui: &Ui, center: Pos2, radius: f32, width: f32, from: f32, turns: f32, color: Color32) {
    let at = |t: f32| center + radius * Vec2::angled((from + t - 0.25) * std::f32::consts::TAU);
    let steps = (turns * 96.0).ceil().max(1.0);
    let points = (0..=steps as usize).map(|i| at(turns * i as f32 / steps)).collect();
    ui.painter().add(Shape::line(points, Stroke::new(width, color)));
    for end in [at(0.0), at(turns)] {
        ui.painter().circle_filled(end, width / 2.0, color);
    }
}

pub fn paint(ui: &Ui, r: Rect, shape: &str, t: &Totals, speed: &Speed) {
    let p = pal(ui);
    let line = Stroke::new(1.0, Color32::from_white_alpha(36));
    ui.painter().rect(r, CornerRadius::same(radius(shape) as u8), p.bg, line, StrokeKind::Inside);
    let busy = t.running > 0;
    let (down, up) = (fmt::speed(t.down), fmt::speed(t.up));
    let part = if busy && t.progress.is_finite() { (t.progress / 100.0).clamp(0.0, 1.0) } else { 0.0 };
    let pct = if busy { fmt::pct(t.progress) } else { "Idle".into() };
    let state = if busy { format!("{} · {pct}", fmt::count(t.running, "download", "downloads")) } else { pct.clone() };
    let ink = if busy { p.text } else { p.muted };
    let track = theme::mix(p.bg, p.muted, 0.22);
    let (mid, y) = (r.center().x, r.center().y);
    let arrow = |x: f32, y: f32, icon: Icon, color: Color32| icons::paint(ui, icon, pos2(x, y), 13.0, color);
    let end = |right: f32, y: f32, text: &str, color: Color32, width: f32| {
        let g = w::galley(ui, text, semibold(12.0), color, width, 1);
        ui.painter().galley(pos2(right - g.size().x, y - g.size().y / 2.0), g, color);
    };
    let middle = |y: f32, text: &str, size: f32, color: Color32| {
        let g = w::galley(ui, text, semibold(size), color, r.width(), 1);
        ui.painter().galley(pos2(mid - g.size().x / 2.0, y - g.size().y / 2.0), g, color);
    };
    // The unit below its number, with the arrow before it.
    let unit = |y: f32, text: &str, icon: Icon, color: Color32| {
        let g = w::galley(ui, text, regular(10.5), p.muted, r.width(), 1);
        let left = mid - (g.size().x + 12.0) / 2.0;
        icons::paint(ui, icon, pos2(left + 4.5, y), 11.0, color);
        ui.painter().galley(pos2(left + 12.0, y - g.size().y / 2.0), g, p.muted);
    };
    let progress = |r: Rect| {
        ui.painter().rect_filled(r, 3, track);
        if part > 0.0 {
            let done = vec2((r.width() * part).max(r.height()), r.height());
            ui.painter().rect_filled(Rect::from_min_size(r.min, done), 3, p.accent);
        }
    };
    let (down_n, down_unit) = down.split_once(' ').unwrap_or((&down, ""));
    let (up_n, up_unit) = up.split_once(' ').unwrap_or((&up, ""));
    match shape {
        "minimalistic" => {
            arrow(r.left() + 17.0, y, Icon::Down, p.accent_text);
            w::text_at(ui, pos2(r.left() + 27.0, y), &down, semibold(12.0), ink, 74.0);
            end(r.right() - 13.0, y, &pct, p.muted, 40.0);
        }
        "card" => {
            icons::mascot(ui, r.min + vec2(20.0, 18.0), 17.0);
            w::text_at(ui, r.min + vec2(34.0, 18.0), "mDm", semibold(12.5), p.text, 60.0);
            end(r.right() - 14.0, r.top() + 18.0, &state, p.muted, 146.0);
            let plot = Rect::from_min_max(pos2(r.left() + 13.0, r.top() + 32.0), pos2(r.right() - 13.0, r.top() + 62.0));
            ui.painter().hline(plot.x_range(), plot.bottom(), Stroke::new(1.0, p.line));
            curve(ui, plot, &speed.down, scale(speed.down.iter()), p.accent_text);
            let y = r.bottom() - 18.0;
            arrow(r.left() + 19.0, y, Icon::Down, p.accent_text);
            w::text_at(ui, pos2(r.left() + 29.0, y), &down, semibold(12.5), ink, 84.0);
            arrow(mid + 13.0, y, Icon::Up, p.ok);
            w::text_at(ui, pos2(mid + 23.0, y), &up, semibold(12.5), ink, 84.0);
        }
        "graph" => {
            arrow(r.left() + 19.0, y - 9.0, Icon::Down, p.accent_text);
            w::text_at(ui, pos2(r.left() + 30.0, y - 9.0), &down, semibold(14.0), ink, 82.0);
            arrow(r.left() + 19.0, y + 10.0, Icon::Up, p.ok);
            w::text_at(ui, pos2(r.left() + 30.0, y + 10.0), &up, regular(12.0), p.muted, 82.0);
            let plot = Rect::from_min_max(pos2(r.left() + 116.0, r.top() + 9.0), pos2(r.right() - 54.0, r.bottom() - 9.0));
            curve(ui, plot, &speed.down, scale(speed.down.iter()), p.accent_text);
            end(r.right() - 14.0, y, &pct, ink, 40.0);
        }
        "dashboard" => {
            icons::mascot(ui, r.min + vec2(23.0, 20.0), 19.0);
            w::text_at(ui, r.min + vec2(39.0, 20.0), "mDm", semibold(13.0), p.text, 60.0);
            end(r.right() - 16.0, r.top() + 20.0, &state, p.muted, 170.0);
            let y = r.top() + 52.0;
            arrow(r.left() + 22.0, y, Icon::Down, p.accent_text);
            let wide = w::text_at(ui, pos2(r.left() + 34.0, y), down_n, semibold(24.0), ink, 90.0);
            w::text_at(ui, pos2(r.left() + 39.0 + wide, y + 4.0), down_unit, regular(12.0), p.muted, 40.0);
            end(r.right() - 16.0, y + 4.0, &up, ink, 76.0);
            let wide = w::galley(ui, &up, semibold(12.0), ink, 76.0, 1).size().x;
            arrow(r.right() - 26.0 - wide, y + 4.0, Icon::Up, p.ok);
            let plot = Rect::from_min_max(pos2(r.left() + 16.0, r.top() + 74.0), pos2(r.right() - 16.0, r.top() + 118.0));
            ui.painter().hline(plot.x_range(), plot.bottom(), Stroke::new(1.0, p.line));
            let top = scale(speed.down.iter().chain(&speed.up));
            curve(ui, plot, &speed.up, top, p.ok);
            curve(ui, plot, &speed.down, top, p.accent_text);
            let bar = Rect::from_min_max(pos2(r.left() + 16.0, r.bottom() - 18.0), pos2(r.right() - 16.0, r.bottom() - 13.0));
            progress(bar);
        }
        "ring" => {
            let out = r.width() / 2.0 - 7.5;
            ui.painter().circle_stroke(r.center(), out, Stroke::new(5.0, track));
            if part > 0.0 {
                arc(ui, r.center(), out, 5.0, 0.0, part, p.accent);
            }
            middle(y - 19.0, &pct, 11.0, p.muted);
            middle(y - 1.0, down_n, 19.0, ink);
            unit(y + 16.0, down_unit, Icon::Down, p.accent_text);
        }
        "gauge" => {
            // Against the best of the last minute, as no line has a known limit.
            let best = speed.down.iter().copied().fold(t.down as f32, f32::max);
            let share = if best > 0.0 { t.down as f32 / best } else { 0.0 };
            let center = pos2(mid, r.top() + 64.0);
            arc(ui, center, 48.0, 7.0, -0.25, 0.5, track);
            if share > 0.0 {
                arc(ui, center, 48.0, 7.0, -0.25, 0.5 * share, p.accent);
            }
            middle(r.top() + 42.0, down_n, 20.0, ink);
            unit(r.top() + 60.0, down_unit, Icon::Down, p.accent_text);
            let y = r.bottom() - 15.0;
            w::text_at(ui, pos2(r.left() + 14.0, y), &pct, semibold(12.0), p.muted, 40.0);
            end(r.right() - 13.0, y, &up, p.muted, 74.0);
            let wide = w::galley(ui, &up, semibold(12.0), ink, 74.0, 1).size().x;
            arrow(r.right() - 21.0 - wide, y, Icon::Up, p.ok);
        }
        "tower" => {
            icons::mascot(ui, pos2(mid, r.top() + 20.0), 20.0);
            middle(r.top() + 45.0, down_n, 16.0, ink);
            unit(r.top() + 61.0, down_unit, Icon::Down, p.accent_text);
            middle(r.top() + 85.0, up_n, 13.0, p.muted);
            unit(r.top() + 100.0, up_unit, Icon::Up, p.ok);
            let bar = Rect::from_center_size(pos2(mid, r.bottom() - 36.0), vec2(48.0, 4.0));
            progress(bar);
            middle(r.bottom() - 19.0, &pct, 12.0, ink);
        }
        _ => {
            icons::mascot(ui, pos2(r.left() + 19.0, y), 18.0);
            arrow(r.left() + 40.0, y, Icon::Down, p.accent_text);
            w::text_at(ui, pos2(r.left() + 49.0, y), &down, semibold(12.0), ink, 74.0);
            arrow(r.left() + 129.0, y, Icon::Up, p.ok);
            w::text_at(ui, pos2(r.left() + 138.0, y), &up, regular(12.0), p.muted, 74.0);
            end(r.right() - 15.0, y, &pct, ink, 40.0);
        }
    }
    if busy && matches!(look(shape).0, "Pill" | "Minimal") {
        // Progress along the lower edge, inside the round ends.
        let bar = Rect::from_min_max(pos2(r.left() + 18.0, r.bottom() - 4.5), pos2(r.right() - 18.0, r.bottom() - 2.5));
        progress(bar);
    }
}

impl App {
    /// Shows the widget as a window of its own; call it in the main window's pass.
    pub fn floating(&mut self, ctx: &Context) {
        if !self.widget_open {
            self.widget_plain = false;
            self.widget_rect = None;
            return;
        }
        let shape = self.cfg.widget_shape.clone();
        let size = size(&shape);
        let mut builder = ViewportBuilder::default()
            .with_title(TITLE)
            .with_decorations(false)
            .with_transparent(true)
            .with_has_shadow(false)
            .with_always_on_top()
            .with_taskbar(false)
            .with_resizable(false)
            .with_inner_size(size);
        // Where it was closed; the first time in the lower right corner.
        let monitor = ctx.input(|i| i.viewport().monitor_size);
        if let (Some(old), Some(monitor)) = (self.widget_rect, monitor)
            && old.size() != size
        {
            self.widget_start = Some(reshaped(old, size, monitor));
        }
        let start = self.widget_start.or_else(|| monitor.map(|m| pos2(m.x - size.x - 24.0, m.y - size.y - 72.0)));
        if let Some(pos) = start {
            self.widget_start = Some(pos);
            builder = builder.with_position(pos);
        }
        let (mut close, mut open, mut at) = (false, false, None);
        ctx.show_viewport_immediate(ViewportId::from_hash_of("speed-widget"), builder, |ui, _| {
            let ctx = ui.ctx().clone();
            let full = ui.max_rect();
            paint(ui, full, &shape, &self.totals, &self.speed);
            let resp = ui.interact(full, Id::unique("widget-drag"), Sense::click_and_drag());
            resp.widget_info(|| WidgetInfo::labeled(Role::Window, true, "Speed widget"));
            if resp.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
            open = resp.double_clicked();
            at = ctx.input(|i| i.viewport().outer_rect.map(|r| r.min));
            close = ctx.input(|i| i.viewport().close_requested());
            if ui.rect_contains_pointer(full) {
                let p = pal(ui);
                let r = Rect::from_center_size(close_at(&shape, full), vec2(22.0, 22.0));
                // Covers the text that is normally there.
                ui.painter().rect_filled(r.expand2(vec2(1.0, 0.0)), 11, theme::mix(p.bg, p.muted, 0.25));
                let x = ui.interact(r, Id::unique("widget-close"), Sense::click());
                x.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Hide the speed widget"));
                icons::paint(ui, Icon::Close, r.center(), 12.0, if x.hovered() { p.text } else { p.muted });
                close |= x.on_hover_cursor(CursorIcon::PointingHand).clicked();
            }
        });
        if !self.widget_plain {
            self.widget_plain = crate::system::plain_window(TITLE);
        }
        self.widget_rect = at.map(|min| Rect::from_min_size(min, size));
        if close {
            self.widget_open = false;
            self.widget_start = at.or(self.widget_start);
            ctx.request_repaint();
        }
        if open {
            self.show();
            ctx.request_repaint();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_shape_stays_on_the_screen() {
        let monitor = vec2(1920.0, 1080.0);
        let card = Rect::from_min_size(pos2(1668.0, 912.0), size("card"));
        let pill = Rect::from_min_size(reshaped(card, size("pill"), monitor), size("pill"));
        assert_eq!(pill.max, card.max);
        let corner = Rect::from_min_size(pos2(4.0, 4.0), size("minimalistic"));
        assert_eq!(reshaped(corner, size("card"), monitor), corner.min);
    }

    #[test]
    fn every_design_has_its_own_look() {
        let names: std::collections::HashSet<_> = mdm_core::WIDGET_SHAPES.iter().map(|s| look(s).0).collect();
        assert_eq!(names.len(), mdm_core::WIDGET_SHAPES.len());
        for shape in mdm_core::WIDGET_SHAPES {
            let r = Rect::from_min_size(Pos2::ZERO, size(shape));
            let button = Rect::from_center_size(close_at(shape, r), vec2(22.0, 22.0));
            assert!(r.contains_rect(button), "{shape}");
            assert!(radius(shape) <= r.width().min(r.height()) / 2.0, "{shape}");
        }
    }
}
