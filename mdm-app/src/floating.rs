//! The small speed display that stays on top of all windows.

use eframe::egui::{
    self, Color32, Context, CornerRadius, CursorIcon, Id, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Theme, Ui, Vec2, ViewportBuilder, ViewportCommand, ViewportId, WidgetInfo,
    Role, pos2, vec2,
};

use crate::app::{App, Speed, Totals};
use crate::fmt;
use crate::icons::{self, Icon};
use crate::theme::{self, Pal, regular, semibold};
use crate::widgets as w;

const TITLE: &str = "mDm Speed Widget";

pub const SHAPES: [&str; 3] = ["pill", "card", "minimalistic"];

pub fn size(shape: &str) -> Vec2 {
    match shape {
        "card" => vec2(228.0, 96.0),
        "minimalistic" => vec2(150.0, 32.0),
        _ => vec2(262.0, 36.0),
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

pub fn paint(ui: &Ui, r: Rect, shape: &str, t: &Totals, speed: &Speed) {
    let p = pal(ui);
    let radius = if shape == "card" { 14 } else { (r.height() / 2.0) as u8 };
    let line = Stroke::new(1.0, Color32::from_white_alpha(36));
    ui.painter().rect(r, CornerRadius::same(radius), p.bg, line, StrokeKind::Inside);
    let busy = t.running > 0;
    let down = fmt::speed(t.down);
    let pct = if busy { fmt::pct(t.progress) } else { "Idle".into() };
    let ink = if busy { p.text } else { p.muted };
    let y = r.center().y;
    let arrow = |x: f32, y: f32, icon: Icon, color: Color32| icons::paint(ui, icon, pos2(x, y), 13.0, color);
    let end = |right: f32, y: f32, text: &str, color: Color32| {
        let g = w::galley(ui, text, semibold(12.0), color, 80.0, 1);
        ui.painter().galley(pos2(right - g.size().x, y - g.size().y / 2.0), g, color);
    };
    match shape {
        "minimalistic" => {
            arrow(r.left() + 17.0, y, Icon::Down, p.accent_text);
            w::text_at(ui, pos2(r.left() + 27.0, y), &down, semibold(12.0), ink, 74.0);
            end(r.right() - 13.0, y, &pct, p.muted);
        }
        "card" => {
            icons::mascot(ui, r.min + vec2(20.0, 18.0), 17.0);
            w::text_at(ui, r.min + vec2(34.0, 18.0), "mDm", semibold(12.5), p.text, 60.0);
            let state = if busy { format!("{} · {pct}", fmt::count(t.running, "download", "downloads")) } else { pct };
            end(r.right() - 14.0, r.top() + 18.0, &state, p.muted);
            let plot = Rect::from_min_max(pos2(r.left() + 13.0, r.top() + 32.0), pos2(r.right() - 13.0, r.top() + 62.0));
            let top = speed.down.iter().copied().fold(128.0 * 1024.0, f32::max) * 1.1;
            let points: Vec<Pos2> = speed.down.iter().enumerate().map(|(i, v)| {
                let x = egui::remap(i as f32, 0.0..=(Speed::LEN - 1) as f32, plot.x_range());
                pos2(x, egui::lerp(plot.bottom()..=plot.top(), v / top))
            }).collect();
            ui.painter().hline(plot.x_range(), plot.bottom(), Stroke::new(1.0, p.line));
            ui.painter().add(Shape::line(points, Stroke::new(1.6, p.accent_text)));
            let y = r.bottom() - 18.0;
            arrow(r.left() + 19.0, y, Icon::Down, p.accent_text);
            w::text_at(ui, pos2(r.left() + 29.0, y), &down, semibold(12.5), ink, 84.0);
            arrow(r.center().x + 13.0, y, Icon::Up, p.ok);
            w::text_at(ui, pos2(r.center().x + 23.0, y), &fmt::speed(t.up), semibold(12.5), ink, 84.0);
        }
        _ => {
            icons::mascot(ui, pos2(r.left() + 19.0, y), 18.0);
            arrow(r.left() + 40.0, y, Icon::Down, p.accent_text);
            w::text_at(ui, pos2(r.left() + 49.0, y), &down, semibold(12.0), ink, 74.0);
            arrow(r.left() + 129.0, y, Icon::Up, p.ok);
            w::text_at(ui, pos2(r.left() + 138.0, y), &fmt::speed(t.up), regular(12.0), p.muted, 74.0);
            end(r.right() - 15.0, y, &pct, if busy { p.text } else { p.muted });
        }
    }
    if shape != "card" && busy {
        // Progress along the lower edge, inside the round ends.
        let bar = Rect::from_min_max(pos2(r.left() + 18.0, r.bottom() - 4.5), pos2(r.right() - 18.0, r.bottom() - 2.5));
        w::progress(ui, bar, t.progress / 100.0, p.accent);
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
                let side = 22.0;
                let y = if shape == "card" { full.top() + 18.0 } else { full.center().y };
                let r = Rect::from_center_size(pos2(full.right() - 17.0, y), vec2(side, side));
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
}
