pub mod about;
pub mod downloads;
pub mod home;
pub mod settings;

use eframe::egui::{Align, Layout, Ui, vec2};

use crate::theme::{CONTROL, Pal, bold, regular};
use crate::widgets as w;

/// Space around the content of a page.
pub fn margin(ui: &Ui) -> f32 {
    if ui.max_rect().width() < 620.0 { 14.0 } else { 24.0 }
}

/// Title on the left and controls on the right, all on one line.
pub fn header(ui: &mut Ui, title: &str, sub: &str, controls: impl FnOnce(&mut Ui)) {
    let p = Pal::of(ui.ctx());
    ui.allocate_ui_with_layout(vec2(ui.available_width(), CONTROL), Layout::right_to_left(Align::Center), |ui| {
        controls(ui);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            let r = ui.max_rect();
            let used = w::text_at(ui, r.left_center(), title, bold(20.0), p.text, r.width());
            if !sub.is_empty() && r.width() - used > 120.0 {
                w::text_at(ui, r.left_center() + vec2(used + 12.0, 2.0), sub, regular(12.5), p.muted, r.width() - used - 16.0);
            }
        });
    });
}
