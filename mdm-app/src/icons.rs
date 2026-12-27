//! Line icons, drawn on a 24×24 grid with one stroke width.

use eframe::egui::{Color32, Image, Pos2, Rect, Ui, vec2};

macro_rules! icons {
    ($($name:ident = $body:literal;)*) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Icon { $($name),* }

        impl Icon {
            #[cfg(test)]
            pub const ALL: &[Icon] = &[$(Icon::$name),*];

            fn svg(self) -> (&'static str, &'static str) {
                match self {
                    $(Icon::$name => (
                        concat!("bytes://mdm/", stringify!($name), ".svg"),
                        concat!(
                            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#fff" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round">"##,
                            $body, "</svg>"
                        ),
                    )),*
                }
            }
        }
    };
}

icons! {
    Home = r##"<path d="M3.5 10.5 12 3.5l8.5 7M6 9v11h12V9"/>"##;
    Download = r##"<path d="M12 4v10m-4.5-4 4.5 4.5L16.5 10M5 19.5h14"/>"##;
    Next = r##"<path d="M5 4.5h14M12 20V8.5m-5 5 5-5 5 5"/>"##;
    Grip = r##"<g fill="#fff" stroke="none"><circle cx="9" cy="5" r="1.7"/><circle cx="15" cy="5" r="1.7"/><circle cx="9" cy="12" r="1.7"/><circle cx="15" cy="12" r="1.7"/><circle cx="9" cy="19" r="1.7"/><circle cx="15" cy="19" r="1.7"/></g>"##;
    Down = r##"<path d="M12 5v14m-6-6 6 6 6-6"/>"##;
    Up = r##"<path d="M12 19V5m-6 6 6-6 6 6"/>"##;
    Video = r##"<rect x="3.5" y="5" width="17" height="14" rx="3"/><path d="M10.5 9.2 14.8 12l-4.3 2.8z" fill="#fff" stroke="none"/>"##;
    Audio = r##"<path d="M4.5 14a7.5 7.5 0 0 1 15 0"/><rect x="3.5" y="13.5" width="4.4" height="6.5" rx="2.2"/><rect x="16.1" y="13.5" width="4.4" height="6.5" rx="2.2"/>"##;
    Archive = r##"<rect x="3.5" y="4" width="17" height="5" rx="1.5"/><path d="M5 9v9.5A1.5 1.5 0 0 0 6.5 20h11a1.5 1.5 0 0 0 1.5-1.5V9M10 13h4"/>"##;
    Document = r##"<path d="M6 3.5h7.5L19 9v11.5H6zM13.5 3.7V9H19M9 13h6M9 16.5h4"/>"##;
    File = r##"<path d="M6 3.5h7.5L19 9v11.5H6zM13.5 3.7V9H19"/>"##;
    Image = r##"<rect x="3.5" y="4.5" width="17" height="15" rx="2.5"/><circle cx="8.6" cy="9.2" r="1.5"/><path d="M4.5 16.8 9 12.6l3.2 3 2.6-2.5 4.7 4.4"/>"##;
    Magnet = r##"<path d="M4.5 4v8a7.5 7.5 0 0 0 15 0V4h-5v8a2.5 2.5 0 0 1-5 0V4zM4.5 8.5h5M14.5 8.5h5"/>"##;
    Misc = r##"<circle cx="6" cy="12" r="1.3"/><circle cx="12" cy="12" r="1.3"/><circle cx="18" cy="12" r="1.3"/>"##;
    Sidebar = r##"<rect x="3.5" y="4.5" width="17" height="15" rx="3"/><path d="M9.5 4.5v15"/>"##;
    Settings = r##"<path d="M4 7h9m4 0h3M4 17h3m4 0h9M4 12h2m4 0h10"/><circle cx="15" cy="7" r="2"/><circle cx="8" cy="12" r="2"/><circle cx="9" cy="17" r="2"/>"##;
    Widget = r##"<rect x="3" y="3.5" width="18" height="17" rx="3.5"/><path d="M7 15.5l3-4 4 3 3.5-5"/>"##;
    Info = r##"<circle cx="12" cy="12" r="9"/><path d="M12 8v.01M12 11.5v5"/>"##;
    ChevronRight = r##"<path d="M9.5 5.5 16 12l-6.5 6.5"/>"##;
    ChevronDown = r##"<path d="M6 9.5l6 6 6-6"/>"##;
    Folder = r##"<path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8.5a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z"/>"##;
    Plus = r##"<path d="M12 5v14M5 12h14"/>"##;
    Minus = r##"<path d="M5 12h14"/>"##;
    Play = r##"<path d="M8 5.5v13l10.5-6.5z" fill="#fff"/>"##;
    Pause = r##"<path d="M8.5 5.5v13M15.5 5.5v13" stroke-width="2.4"/>"##;
    Retry = r##"<path d="M4.5 12a7.5 7.5 0 1 0 2.3-5.4L4.5 9M4.5 4.5V9H9"/>"##;
    Trash = r##"<path d="M4.5 6.5h15M9.5 6.5V4h5v2.5M6.5 6.5l.8 13.5h9.4l.8-13.5M10 10.5v5.5M14 10.5v5.5"/>"##;
    Tray = r##"<path d="M12 3.5v9.5m-4-4 4 4 4-4M4 14.5v3.5A2.5 2.5 0 0 0 6.5 20.5h11a2.5 2.5 0 0 0 2.5-2.5v-3.5"/>"##;
    Window = r##"<rect x="3.5" y="4.5" width="17" height="15" rx="3"/><path d="M3.5 9h17M7.5 14.5h9"/>"##;
    Power = r##"<path d="M12 3.5v8M7.2 6.2a7.5 7.5 0 1 0 9.6 0"/>"##;
    Copy = r##"<rect x="8.5" y="8.5" width="12" height="12" rx="2.5"/><path d="M15.5 8.5V6A2.5 2.5 0 0 0 13 3.5H6A2.5 2.5 0 0 0 3.5 6v7A2.5 2.5 0 0 0 6 15.5h2.5"/>"##;
    External = r##"<path d="M18 13.5V18a2.5 2.5 0 0 1-2.5 2.5H6A2.5 2.5 0 0 1 3.5 18V8.5A2.5 2.5 0 0 1 6 6h4.5M14.5 3.5h6v6M10.5 13.5l10-10"/>"##;
    Close = r##"<path d="M6 6l12 12M18 6 6 18"/>"##;
    Maximize = r##"<rect x="5.5" y="5.5" width="13" height="13" rx="2"/>"##;
    Restore = r##"<rect x="4.5" y="8" width="11.5" height="11.5" rx="2"/><path d="M8.5 8V6.5a2 2 0 0 1 2-2h7a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H16"/>"##;
    Search = r##"<circle cx="10.5" cy="10.5" r="6.5"/><path d="M15.5 15.5 20.5 20.5"/>"##;
    Check = r##"<path d="M20 6.5 9.5 17 4 11.5" stroke-width="2.3"/>"##;
    Alert = r##"<circle cx="12" cy="12" r="9"/><path d="M12 7.5V13M12 16.3v.01"/>"##;
    Sun = r##"<circle cx="12" cy="12" r="4"/><path d="M12 2.5v2m0 15v2M5.3 5.3l1.4 1.4m10.6 10.6 1.4 1.4M2.5 12h2m15 0h2M6.7 17.3l-1.4 1.4M18.7 5.3l-1.4 1.4"/>"##;
    Moon = r##"<path d="M20 14.5A8.5 8.5 0 0 1 9.5 4 8.5 8.5 0 1 0 20 14.5z"/>"##;
    Monitor = r##"<rect x="2.5" y="4" width="19" height="13" rx="2"/><path d="M8.5 20.5h7M12 17v3.5"/>"##;
    Palette = r##"<path d="M12 3.5a8.5 8.5 0 1 0 0 17c1.3 0 2-.9 2-1.9 0-1.3-1-1.6-1-2.7 0-1 .8-1.7 1.8-1.7h2.2a3.5 3.5 0 0 0 3.5-3.5c0-4-3.8-7.2-8.5-7.2z"/><circle cx="8" cy="11" r=".7"/><circle cx="11" cy="7.5" r=".7"/><circle cx="15.5" cy="8.5" r=".7"/>"##;
    Puzzle = r##"<path d="M9.5 5.5a2 2 0 0 1 4 0H18a1 1 0 0 1 1 1v4a2 2 0 0 1 0 4V19a1 1 0 0 1-1 1h-4.5a2 2 0 0 0-4 0H5a1 1 0 0 1-1-1v-4.5a2 2 0 0 0 0-4v-4a1 1 0 0 1 1-1z"/>"##;
    Network = r##"<circle cx="12" cy="12" r="8.5"/><path d="M3.5 12h17M12 3.5c2.5 2.4 3.7 5.2 3.7 8.5s-1.2 6.1-3.7 8.5c-2.5-2.4-3.7-5.2-3.7-8.5S9.5 5.9 12 3.5z"/>"##;
    Bolt = r##"<path d="M13 3 4.5 13.5h7L10.5 21 19.5 10.5h-7z"/>"##;
    List = r##"<path d="M4 6.5h16M4 12h16M4 17.5h9"/>"##;
    Clipboard = r##"<rect x="5" y="5" width="14" height="15.5" rx="2.5"/><path d="M9 5V3.5h6V5M9 11h6M9 15h4"/>"##;
    Code = r##"<path d="M8.5 7 3.5 12l5 5M15.5 7l5 5-5 5"/>"##;
    User = r##"<circle cx="12" cy="8" r="4"/><path d="M4.5 20.5a7.5 7.5 0 0 1 15 0"/>"##;
    Muted = r##"<rect x="3" y="6" width="12" height="12" rx="2.5"/><path d="M15 10.5l5.5-3v9l-5.5-3"/>"##;
    Spark = r##"<path d="M12 3.5l2 6.5 6.5 2-6.5 2-2 6.5-2-6.5-6.5-2 6.5-2z"/>"##;
}

pub fn paint(ui: &Ui, icon: Icon, center: Pos2, size: f32, color: Color32) {
    let (uri, svg) = icon.svg();
    let rect = Rect::from_center_size(center, vec2(size, size));
    Image::from_bytes(uri, svg.as_bytes()).tint(color).paint_at(ui, rect);
}

/// `turn` is in quarters of a circle, clockwise.
pub fn paint_turned(ui: &Ui, icon: Icon, center: Pos2, size: f32, color: Color32, turn: f32) {
    let (uri, svg) = icon.svg();
    let rect = Rect::from_center_size(center, vec2(size, size));
    Image::from_bytes(uri, svg.as_bytes())
        .tint(color)
        .rotate(turn * std::f32::consts::FRAC_PI_2, vec2(0.5, 0.5))
        .paint_at(ui, rect);
}

const MASCOT: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="16 18 88 88"><defs><radialGradient id="g" cx=".5" cy=".5" r=".75"><stop offset="0" stop-color="#f2a95c"/><stop offset="1" stop-color="#c96a2e"/></radialGradient></defs><circle cx="60" cy="62" r="44" fill="url(#g)"/><g fill="#141820"><circle cx="46" cy="44" r="6.5"/><circle cx="74" cy="44" r="6.5"/><rect x="54.5" y="70" width="11" height="16" rx="5.5"/><path d="M42 80h36L60 97z"/></g><g fill="#fff"><circle cx="48" cy="42" r="2"/><circle cx="76" cy="42" r="2"/></g><path d="M47 57q13 9 26 0" stroke="#141820" stroke-width="4.5" stroke-linecap="round" fill="none"/></svg>"##;

pub fn mascot(ui: &Ui, center: Pos2, size: f32) {
    Image::from_bytes("bytes://mdm/mascot.svg", MASCOT.as_bytes())
        .paint_at(ui, Rect::from_center_size(center, vec2(size, size)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{Context, SizeHint, load::ImagePoll};

    #[test]
    fn every_icon_is_a_valid_picture() {
        let ctx = Context::default();
        egui_extras::install_image_loaders(&ctx);
        for icon in Icon::ALL {
            let (uri, svg) = icon.svg();
            ctx.include_bytes(uri, svg.as_bytes());
            let img = match ctx.try_load_image(uri, SizeHint::Size { width: 48, height: 48, maintain_aspect_ratio: true }) {
                Ok(ImagePoll::Ready { image }) => image,
                other => panic!("{icon:?}: {:?}", other.map(|_| "pending")),
            };
            let ink = img.pixels().iter().filter(|p| p.a() > 128).count();
            assert!(ink > 25, "{icon:?} is empty");
        }
    }
}
