//! Icon in the notification area with the current speed.

use crate::app::{TITLE, Totals};
use crate::backend::{Msg, Outbox, TrayCmd};
use crate::fmt;

/// (tooltip, first line of the menu)
fn texts(t: &Totals) -> (String, String) {
    if t.running == 0 {
        return (format!("{TITLE} (idle)"), "mDm: idle".into());
    }
    let speed = format!("↓ {}  ↑ {}", fmt::speed(t.down), fmt::speed(t.up));
    (
        format!("mDm: {speed} ({} active, {})", t.running, fmt::pct(t.progress)),
        format!("{speed}  ({} downloading)", t.running),
    )
}

fn icon() -> image::RgbaImage {
    // Part of the program; `icon_is_usable` checks it.
    image::load_from_memory(include_bytes!("../icons/128x128.png")).map(|i| i.into_rgba8()).unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::sync::Arc;

    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Tray {
        icon: TrayIcon,
        status: MenuItem,
        shown: (String, String),
    }

    impl Tray {
        /// On the main thread, once the event loop runs.
        pub fn new(out: Outbox) -> Result<Tray, String> {
            let text = |e: &dyn std::fmt::Display| e.to_string();
            let img = icon();
            let (w, h) = img.dimensions();
            let status = MenuItem::with_id("status", "mDm: idle", false, None);
            let menu = Menu::with_items(&[
                &status,
                &MenuItem::with_id("open", "Open mDm", true, None),
                &MenuItem::with_id("widget", "Speed widget", true, None),
                &MenuItem::with_id("quit", "Quit", true, None),
            ])
            .map_err(|e| text(&e))?;
            let clicks = out.clone();
            TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    clicks.send(Msg::Tray(TrayCmd::Toggle));
                }
            }));
            MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
                let cmd = match e.id().as_ref() {
                    "open" => TrayCmd::Open,
                    "widget" => TrayCmd::Widget,
                    "quit" => TrayCmd::Quit,
                    _ => return,
                };
                out.send(Msg::Tray(cmd));
            })));
            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_tooltip(TITLE)
                .with_icon(Icon::from_rgba(img.into_raw(), w, h).map_err(|e| text(&e))?)
                .build()
                .map_err(|e| text(&e))?;
            Ok(Tray { icon, status, shown: Default::default() })
        }

        pub fn update(&mut self, t: &Totals) {
            let new = texts(t);
            if new != self.shown {
                let _ = self.icon.set_tooltip(Some(&new.0));
                self.status.set_text(&new.1);
                self.shown = new;
            }
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::StandardItem;
    use ksni::{Icon, MenuItem, ToolTip};

    struct Item {
        out: Outbox,
        icon: Icon,
        texts: (String, String),
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "mdm".into()
        }
        fn title(&self) -> String {
            "mDm".into()
        }
        fn icon_pixmap(&self) -> Vec<Icon> {
            vec![self.icon.clone()]
        }
        fn tool_tip(&self) -> ToolTip {
            ToolTip { title: self.texts.0.clone(), ..Default::default() }
        }
        fn activate(&mut self, _x: i32, _y: i32) {
            self.out.send(Msg::Tray(TrayCmd::Toggle));
        }
        fn menu(&self) -> Vec<MenuItem<Self>> {
            let item = |label: &str, cmd: TrayCmd| -> MenuItem<Self> {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |t: &mut Self| t.out.send(Msg::Tray(cmd))),
                    ..Default::default()
                }
                .into()
            };
            vec![
                StandardItem { label: self.texts.1.clone(), enabled: false, ..Default::default() }.into(),
                item("Open mDm", TrayCmd::Open),
                item("Speed widget", TrayCmd::Widget),
                item("Quit", TrayCmd::Quit),
            ]
        }
    }

    pub struct Tray {
        handle: Handle<Item>,
        shown: (String, String),
    }

    impl Tray {
        pub fn new(out: Outbox) -> Result<Tray, String> {
            let img = icon();
            let (width, height) = (img.width() as i32, img.height() as i32);
            let mut data = img.into_raw();
            // The protocol wants ARGB.
            data.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.rotate_right(1));
            let shown = texts(&Totals::default());
            let item = Item { out, icon: Icon { width, height, data }, texts: shown.clone() };
            let handle = item.spawn().map_err(|e| e.to_string())?;
            Ok(Tray { handle, shown })
        }

        pub fn update(&mut self, t: &Totals) {
            let new = texts(t);
            if new != self.shown {
                self.shown = new.clone();
                self.handle.update(move |item| item.texts = new);
            }
        }
    }
}

pub use platform::Tray;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_is_usable() {
        assert_eq!(icon().dimensions(), (128, 128));
    }

    #[test]
    fn status_line() {
        assert_eq!(texts(&Totals::default()).1, "mDm: idle");
        let t = Totals { running: 2, down: 2048, up: 0, progress: 41.7 };
        assert_eq!(texts(&t), ("mDm: ↓ 2.0 KB/s  ↑ 0 B/s (2 active, 41%)".into(), "↓ 2.0 KB/s  ↑ 0 B/s  (2 downloading)".into()));
    }
}
