//! Colours, fonts and egui style. Everything on screen takes its look from here.

use std::collections::BTreeMap;
use std::sync::Arc;

use eframe::egui::{
    self, Color32, Context, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Margin,
    Shadow, Stroke, Theme, ThemePreference, Vec2, vec2,
};

pub const DEFAULT_ACCENT: Color32 = Color32::from_rgb(0xe8, 0x93, 0x4a);

pub const RADIUS: u8 = 8;
pub const CARD_RADIUS: u8 = 12;
/// Height of buttons, inputs and selects, so that a row of them lines up.
pub const CONTROL: f32 = 34.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pal {
    pub dark: bool,
    /// Window frame, sidebar and cards.
    pub bg: Color32,
    /// Page background.
    pub panel: Color32,
    /// Raised controls.
    pub raised: Color32,
    pub hover: Color32,
    pub line: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub bad: Color32,
    /// Fills; exactly the colour the user picked.
    pub accent: Color32,
    /// The accent as text or thin line, adjusted until it is readable.
    pub accent_text: Color32,
    /// Text on top of `accent`.
    pub on_accent: Color32,
}

impl Pal {
    pub fn new(theme: Theme, accent: Color32) -> Pal {
        let c = Color32::from_rgb;
        let base = match theme {
            Theme::Dark => Pal {
                dark: true,
                bg: c(0x0c, 0x0e, 0x12),
                panel: c(0x14, 0x18, 0x1f),
                raised: c(0x1b, 0x20, 0x2a),
                hover: c(0x24, 0x2b, 0x37),
                line: c(0x26, 0x2d, 0x39),
                text: c(0xe8, 0xeb, 0xf1),
                muted: c(0x98, 0xa2, 0xb3),
                ok: c(0x3e, 0xcf, 0x8e),
                warn: c(0xe8, 0xb8, 0x4b),
                bad: c(0xff, 0x6b, 0x6b),
                accent,
                accent_text: accent,
                on_accent: Color32::BLACK,
            },
            Theme::Light => Pal {
                dark: false,
                bg: c(0xf4, 0xf6, 0xf9),
                panel: c(0xff, 0xff, 0xff),
                raised: c(0xff, 0xff, 0xff),
                hover: c(0xe8, 0xed, 0xf3),
                line: c(0xdb, 0xe1, 0xea),
                text: c(0x0f, 0x17, 0x2a),
                muted: c(0x56, 0x63, 0x77),
                ok: c(0x10, 0xb9, 0x81),
                warn: c(0xd9, 0x77, 0x06),
                bad: c(0xdc, 0x26, 0x26),
                accent,
                accent_text: accent,
                on_accent: Color32::BLACK,
            },
        };
        let dark_ink = c(0x14, 0x18, 0x20);
        // The background with the least contrast that text is put on.
        let worst = if base.dark { base.raised } else { base.bg };
        Pal {
            ok: readable(base.ok, worst),
            warn: readable(base.warn, worst),
            bad: readable(base.bad, worst),
            accent_text: readable(accent, worst),
            on_accent: if contrast(dark_ink, accent) >= contrast(Color32::WHITE, accent) {
                dark_ink
            } else {
                Color32::WHITE
            },
            ..base
        }
    }

    pub fn of(ctx: &Context) -> Pal {
        let accent = ctx.data(|d| d.get_temp::<Color32>(accent_id())).unwrap_or(DEFAULT_ACCENT);
        Pal::new(ctx.theme(), accent)
    }

    /// `color` as a faint background.
    pub fn tint(&self, color: Color32) -> Color32 {
        mix(self.bg, color, if self.dark { 0.16 } else { 0.12 })
    }
}

fn accent_id() -> Id {
    Id::unique("mdm-accent")
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let ch = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
    Color32::from_rgb(ch(a.r(), b.r()), ch(a.g(), b.g()), ch(a.b(), b.b()))
}

fn luminance(c: Color32) -> f32 {
    let lin = |v: u8| {
        let v = f32::from(v) / 255.0;
        if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c.r()) + 0.7152 * lin(c.g()) + 0.0722 * lin(c.b())
}

/// WCAG contrast ratio, 1..=21.
pub fn contrast(a: Color32, b: Color32) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// `color`, moved towards black or white until text in it is readable on `bg`.
fn readable(color: Color32, bg: Color32) -> Color32 {
    let towards = if luminance(bg) > 0.4 { Color32::BLACK } else { Color32::WHITE };
    (0..=20)
        .map(|i| mix(color, towards, i as f32 / 20.0))
        .find(|c| contrast(*c, bg) >= 4.5)
        .unwrap_or(towards)
}

pub fn parse_hex(s: &str) -> Option<Color32> {
    let s = s.trim().strip_prefix('#')?;
    if s.len() != 6 || !s.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(s, 16).ok()?;
    Some(Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn to_hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

// --- fonts -------------------------------------------------------------------

pub fn regular(size: f32) -> FontId {
    FontId::new(size, FontFamily::Proportional)
}
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::new(size, FontFamily::Monospace)
}

/// The interface font of the system, by weight. egui's own fonts are the
/// fallback, and eframe loads further ones for scripts these lack.
fn font_files() -> [(&'static str, Vec<String>); 4] {
    let list = |files: &[&str]| files.iter().map(|f| (*f).to_string()).collect::<Vec<_>>();
    if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let f = |names: &[&str]| names.iter().map(|n| format!(r"{root}\Fonts\{n}")).collect();
        [
            ("ui", f(&["segoeui.ttf"])),
            ("ui-semibold", f(&["seguisb.ttf", "segoeuib.ttf"])),
            ("ui-bold", f(&["segoeuib.ttf"])),
            ("ui-mono", f(&["consola.ttf"])),
        ]
    } else if cfg!(target_os = "macos") {
        [
            ("ui", list(&["/System/Library/Fonts/SFNS.ttf"])),
            ("ui-semibold", list(&["/System/Library/Fonts/Supplemental/Arial Bold.ttf"])),
            ("ui-bold", list(&["/System/Library/Fonts/Supplemental/Arial Bold.ttf"])),
            ("ui-mono", list(&["/System/Library/Fonts/SFNSMono.ttf"])),
        ]
    } else {
        let f = |names: &[&str]| {
            let dirs = ["noto", "truetype/noto", "dejavu", "truetype/dejavu", "TTF", "google-noto"];
            names
                .iter()
                .flat_map(|n| dirs.iter().map(move |d| format!("/usr/share/fonts/{d}/{n}")))
                .collect()
        };
        [
            ("ui", f(&["NotoSans-Regular.ttf", "DejaVuSans.ttf"])),
            ("ui-semibold", f(&["NotoSans-SemiBold.ttf", "NotoSans-Bold.ttf", "DejaVuSans-Bold.ttf"])),
            ("ui-bold", f(&["NotoSans-Bold.ttf", "DejaVuSans-Bold.ttf"])),
            ("ui-mono", f(&["NotoSansMono-Regular.ttf", "DejaVuSansMono.ttf"])),
        ]
    }
}

fn fonts() -> FontDefinitions {
    let mut defs = FontDefinitions::default();
    let base = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut found: BTreeMap<&str, bool> = BTreeMap::new();
    for (name, files) in font_files() {
        let data = files.iter().find_map(|f| std::fs::read(f).ok());
        found.insert(name, data.is_some());
        if let Some(data) = data {
            defs.font_data.insert(name.into(), Arc::new(FontData::from_owned(data)));
        }
    }
    let mut family = |family: FontFamily, wanted: &[&str], rest: &[String]| {
        let own = wanted.iter().find(|n| found.get(*n) == Some(&true)).map(|n| (*n).to_string());
        defs.families.insert(family, own.into_iter().chain(rest.iter().cloned()).collect());
    };
    let mono = FontDefinitions::default().families.remove(&FontFamily::Monospace).unwrap_or_default();
    family(FontFamily::Proportional, &["ui"], &base);
    family(FontFamily::Name("semibold".into()), &["ui-semibold", "ui-bold", "ui"], &base);
    family(FontFamily::Name("bold".into()), &["ui-bold", "ui-semibold", "ui"], &base);
    family(FontFamily::Monospace, &["ui-mono"], &mono);
    defs
}

// --- style -------------------------------------------------------------------

/// Once, before the first frame.
pub fn install(ctx: &Context) {
    egui_extras::install_image_loaders(ctx);
    ctx.set_fonts(fonts());
}

/// Whenever the theme or the accent changes.
pub fn apply(ctx: &Context, theme: &str, accent: Color32) {
    ctx.data_mut(|d| d.insert_temp(accent_id(), accent));
    ctx.set_theme(match theme {
        "light" => ThemePreference::Light,
        "system" => ThemePreference::System,
        _ => ThemePreference::Dark,
    });
    for theme in [Theme::Dark, Theme::Light] {
        let p = Pal::new(theme, accent);
        ctx.style_mut_of(theme, |s| style(s, &p));
    }
}

fn style(s: &mut egui::Style, p: &Pal) {
    use egui::TextStyle as T;
    s.text_styles = [
        (T::Small, regular(12.0)),
        (T::Body, regular(13.5)),
        (T::Button, regular(13.5)),
        (T::Heading, bold(20.0)),
        (T::Monospace, mono(12.5)),
    ]
    .into();
    s.interaction.selectable_labels = false;
    s.interaction.tooltip_delay = 0.4;
    s.animation_time = if crate::anim::enabled() { 0.14 } else { 0.0 };

    let sp = &mut s.spacing;
    sp.item_spacing = vec2(8.0, 8.0);
    sp.button_padding = vec2(12.0, 6.0);
    sp.interact_size = vec2(32.0, 28.0);
    sp.menu_margin = Margin::same(6);
    sp.tooltip_width = 420.0;
    sp.scroll.floating = true;
    sp.scroll.floating_allocated_width = 0.0;
    sp.scroll.floating_width = 4.0;
    sp.scroll.bar_width = 8.0;
    sp.scroll.foreground_color = true;

    let v = &mut s.visuals;
    v.override_text_color = Some(p.text);
    v.weak_text_color = Some(p.muted);
    v.panel_fill = p.panel;
    v.window_fill = p.bg;
    v.window_stroke = Stroke::new(1.0, p.line);
    v.window_corner_radius = CornerRadius::same(CARD_RADIUS);
    v.menu_corner_radius = CornerRadius::same(10);
    v.extreme_bg_color = p.bg;
    v.faint_bg_color = p.raised;
    v.hyperlink_color = p.accent_text;
    v.selection.bg_fill = p.accent.gamma_multiply(0.35);
    v.selection.stroke = Stroke::new(1.0, p.accent_text);
    v.text_cursor.stroke = Stroke::new(1.5, p.accent_text);
    v.popup_shadow = shadow(p, 16, 6);
    v.window_shadow = shadow(p, 40, 12);
    for (w, fill, line) in [
        (&mut v.widgets.noninteractive, p.panel, p.line),
        (&mut v.widgets.inactive, p.raised, p.line),
        (&mut v.widgets.hovered, p.hover, mix(p.line, p.muted, 0.35)),
        (&mut v.widgets.active, p.hover, p.accent_text),
        (&mut v.widgets.open, p.hover, p.accent_text),
    ] {
        w.bg_fill = fill;
        w.weak_bg_fill = fill;
        w.bg_stroke = Stroke::new(1.0, line);
        w.fg_stroke = Stroke::new(1.0, p.text);
        w.corner_radius = CornerRadius::same(RADIUS);
        w.expansion = 0.0;
    }
    // Scroll handles use this colour.
    v.widgets.inactive.fg_stroke.color = p.muted;
}

pub fn shadow(p: &Pal, blur: u8, drop: i8) -> Shadow {
    Shadow {
        offset: [0, drop],
        blur,
        spread: 0,
        color: Color32::from_black_alpha(if p.dark { 130 } else { 38 }),
    }
}

pub const WINDOW_SIZE: Vec2 = vec2(1040.0, 700.0);
pub const WINDOW_MIN: Vec2 = vec2(480.0, 480.0);

#[cfg(test)]
mod tests {
    use super::*;

    /// Every selectable accent, in both themes: text stays readable.
    #[test]
    fn all_text_colours_have_enough_contrast() {
        let accents = crate::pages::settings::ACCENTS.iter().map(|(hex, _)| *hex);
        for hex in accents.chain(["#ffffff", "#000000", "#ffff00", "#0000ff"]) {
            for theme in [Theme::Dark, Theme::Light] {
                let p = Pal::new(theme, parse_hex(hex).unwrap());
                for bg in [p.bg, p.panel, p.raised] {
                    for (name, c) in [
                        ("text", p.text), ("muted", p.muted), ("ok", p.ok), ("warn", p.warn),
                        ("bad", p.bad), ("accent", p.accent_text),
                    ] {
                        let r = contrast(c, bg);
                        assert!(r >= 4.0, "{hex} {theme:?} {name}: {r:.2}");
                    }
                }
                assert!(contrast(p.on_accent, p.accent) >= 4.0, "{hex} button text");
            }
        }
    }

    #[test]
    fn hex_colours() {
        assert_eq!(parse_hex("#e8934a"), Some(DEFAULT_ACCENT));
        assert_eq!(to_hex(DEFAULT_ACCENT), "#e8934a");
        for bad in ["", "e8934a", "#fff", "#gggggg", "#ääx"] {
            assert_eq!(parse_hex(bad), None, "{bad}");
        }
    }
}
