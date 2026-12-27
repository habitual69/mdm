//! What mDm is, where it comes from and what it is made of.

use eframe::egui::{
    CursorIcon, Id, Layout, OpenUrl, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, UiBuilder,
    WidgetInfo, Role, pos2, vec2,
};

use crate::app::App;
use crate::icons::{self, Icon};
use crate::theme::{self, Pal, bold, regular, semibold};
use crate::widgets as w;

impl App {
    pub fn about_page(&mut self, ui: &mut Ui) {
        let p = Pal::of(ui.ctx());
        let area = ui.max_rect();
        let m = super::margin(ui);
        let width = (area.width() - 2.0 * m).min(860.0);
        let left = area.left() + (area.width() - width) / 2.0;
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            let column = Rect::from_min_size(pos2(left, ui.cursor().top()), vec2(width, f32::INFINITY));
            ui.scope_builder(UiBuilder::new().max_rect(column).layout(Layout::top_down(eframe::egui::Align::Min)), |ui| {
                ui.set_width(width);
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.add_space(20.0);
                let (r, _) = ui.allocate_exact_size(vec2(width, 76.0), Sense::hover());
                let c = r.left_center() + vec2(38.0, 0.0);
                w::glow(ui, c, 80.0, p.accent.gamma_multiply(0.16));
                icons::mascot(ui, c, 68.0);
                let x = r.left() + 92.0;
                let used = w::text_at(ui, pos2(x, r.top() + 24.0), "mDm", bold(26.0), p.text, 200.0);
                w::tag_at(ui, pos2(x + used + 12.0, r.top() + 26.0), concat!("v", env!("CARGO_PKG_VERSION")), p.accent_text, p.tint(p.accent));
                w::text_at(ui, pos2(x, r.top() + 53.0), "Media Download Manager", regular(14.0), p.muted, width - 92.0);
                ui.add_space(4.0);

                self.update_card(ui);

                w::card(ui, |ui| {
                    w::label(
                        ui,
                        "mDm downloads files, videos and torrents. It is open source and works together with aria2, yt-dlp and FFmpeg.",
                        regular(14.0),
                        p.text,
                    );
                    ui.add_space(4.0);
                    let features = [
                        (Icon::Bolt, "Several connections", "Large files arrive in up to 16 parts at once."),
                        (Icon::Video, "Video and audio", "From YouTube, Reddit, TikTok and 1,000+ other sites, with playlists."),
                        (Icon::Puzzle, "Browser extension", "Hands videos and downloads from web pages to mDm."),
                        (Icon::Magnet, "Torrents", "Magnet links and .torrent files, with a choice of the files inside."),
                    ];
                    let two = ui.available_width() > 560.0;
                    let cell = if two { (ui.available_width() - 16.0) / 2.0 } else { ui.available_width() };
                    for pair in features.chunks(if two { 2 } else { 1 }) {
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 16.0;
                            for (icon, title, text) in pair {
                                ui.allocate_ui(vec2(cell, 44.0), |ui| {
                                    ui.set_width(cell);
                                    w::card_title(ui, *icon, title, text);
                                });
                            }
                        });
                    }
                });

                w::card(ui, |ui| {
                    w::label(ui, "Links", semibold(15.0), p.text);
                    for (icon, title, url) in [
                        (Icon::User, "Developer", "https://github.com/habitual69"),
                        (Icon::Code, "Source code", "https://github.com/habitual69/mdm"),
                        (Icon::Alert, "Report a problem", "https://github.com/habitual69/mdm/issues"),
                    ] {
                        link(ui, &p, icon, title, url);
                    }
                });

                w::card(ui, |ui| {
                    w::label(ui, "Inside", semibold(15.0), p.text);
                    let version = |name: &str| {
                        match self.settings.engines.get(name) {
                            None => "Checking…".into(),
                            Some(e) => e.version.clone().unwrap_or_else(|| "not found".into()),
                        }
                    };
                    let rows = [
                        ("Program", "Rust, egui".to_string()),
                        ("aria2", version("aria2c")),
                        ("yt-dlp", version("yt-dlp")),
                        ("FFmpeg", version("ffmpeg")),
                        ("Local address", self.cfg.client_addr()),
                        ("Settings file", mdm_core::config_path().display().to_string()),
                    ];
                    for (name, value) in rows {
                        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 20.0), Sense::hover());
                        w::text_at(ui, r.left_center(), name, regular(13.0), p.muted, 120.0);
                        let resp = ui.interact(r, Id::unique(("spec", name)), Sense::hover());
                        w::text_at(ui, r.left_center() + vec2(126.0, 0.0), &value, regular(13.0), p.text, r.width() - 126.0);
                        resp.on_hover_text(value);
                    }
                });
                ui.add_space(20.0);
            });
        });
    }
}

fn link(ui: &mut Ui, p: &Pal, icon: Icon, title: &str, url: &str) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
    resp.widget_info(|| WidgetInfo::labeled(Role::Link, true, title));
    let hot = ui.ctx().animate_bool(resp.id, resp.hovered() || resp.has_focus());
    ui.painter().rect(r, theme::RADIUS, theme::mix(p.raised, p.hover, hot), Stroke::new(1.0, p.line), StrokeKind::Inside);
    icons::paint(ui, icon, r.left_center() + vec2(22.0, 0.0), 18.0, p.accent_text);
    let used = w::text_at(ui, r.left_center() + vec2(42.0, 0.0), title, semibold(13.5), p.text, 200.0);
    let shown = url.trim_start_matches("https://");
    w::text_at(ui, r.left_center() + vec2(54.0 + used, 0.5), shown, regular(12.5), p.muted, r.width() - used - 90.0);
    icons::paint(ui, Icon::External, r.right_center() - vec2(20.0, 0.0), 15.0, p.muted);
    if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        ui.ctx().open_url(OpenUrl::new_tab(url));
    }
}
