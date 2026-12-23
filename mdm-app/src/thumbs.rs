//! Preview pictures of videos, loaded once each and shown when they arrive.

use std::collections::HashMap;

use eframe::egui::{
    Color32, ColorImage, Context, CornerRadius, Rect, TextureHandle, TextureOptions, Ui, pos2,
    epaint::RectShape,
};

use crate::backend::Backend;
use crate::icons::{self, Icon};
use crate::theme::Pal;

enum Thumb {
    Loading,
    Ready(TextureHandle),
    Missing,
}

/// About 100 MB at most; old ones are fetched again when they are needed.
const KEEP: usize = 400;

#[derive(Default)]
pub struct Thumbs(HashMap<String, Thumb>);

impl Thumbs {
    pub fn arrived(&mut self, ctx: &Context, url: String, image: Option<ColorImage>) {
        let thumb = match image {
            Some(img) => Thumb::Ready(ctx.load_texture(url.as_str(), img, TextureOptions::LINEAR)),
            None => Thumb::Missing,
        };
        self.0.insert(url, thumb);
    }

    /// The picture cropped to `rect`, or `icon` in its place.
    pub fn paint(&mut self, ui: &Ui, backend: &Backend, url: Option<&str>, rect: Rect, icon: Icon) {
        let p = Pal::of(ui.ctx());
        let radius = CornerRadius::same(8);
        if let Some(url) = url {
            if !self.0.contains_key(url) {
                if self.0.len() >= KEEP {
                    self.0.clear();
                }
                self.0.insert(url.to_string(), Thumb::Loading);
                backend.picture(url.to_string());
            }
            if let Some(Thumb::Ready(tex)) = self.0.get(url) {
                let shape = RectShape::filled(rect, radius, Color32::WHITE);
                ui.painter().add(shape.with_texture(tex.id(), cover(tex.resolution_vec2().x / tex.resolution_vec2().y, rect)));
                return;
            }
        }
        ui.painter().rect_filled(rect, radius, p.raised);
        icons::paint(ui, icon, rect.center(), 24.0, p.accent_text);
    }
}

/// Part of a picture (as 0..1) that fills `rect` without distortion.
fn cover(image_ratio: f32, rect: Rect) -> Rect {
    let ratio = rect.width() / rect.height();
    let (w, h) = if image_ratio > ratio { (ratio / image_ratio, 1.0) } else { (1.0, image_ratio / ratio) };
    Rect::from_min_max(pos2((1.0 - w) / 2.0, (1.0 - h) / 2.0), pos2((1.0 + w) / 2.0, (1.0 + h) / 2.0))
}

pub fn url_for(job_url: &str) -> Option<String> {
    crate::fmt::youtube_id(job_url).map(|id| format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::vec2;

    #[test]
    fn pictures_are_cropped_not_stretched() {
        let square = Rect::from_min_size(pos2(0.0, 0.0), vec2(50.0, 50.0));
        let uv = cover(16.0 / 9.0, square);
        assert!((uv.width() - 9.0 / 16.0).abs() < 1e-5 && uv.height() == 1.0);
        assert!((uv.center().x - 0.5).abs() < 1e-5);
    }
}
