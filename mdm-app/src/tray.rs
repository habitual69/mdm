//! Icon in the notification area with the current speed.

use mdm_core::{Job, JobState};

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

/// The downloads in the menu: id and text. A menu is no place for a long list.
fn entries(jobs: &[Job]) -> Vec<(String, String)> {
    let mut shown: Vec<&Job> = jobs.iter().filter(|j| matches!(j.state, JobState::Running | JobState::Paused)).collect();
    shown.sort_by_key(|j| j.state != JobState::Running);
    let text = |j: &Job| {
        // "&" marks a letter for the keyboard.
        let name = fmt::middle(&fmt::name(j), 42).replace('&', "&&");
        let paused = if j.state == JobState::Paused { "  (paused)" } else { "" };
        format!("{}  {name}{paused}", fmt::pct(j.progress))
    };
    shown.into_iter().take(12).map(|j| (j.id.clone(), text(j))).collect()
}

fn icon() -> image::RgbaImage {
    // Part of the program; `icon_is_usable` checks it.
    image::load_from_memory(include_bytes!("../icons/128x128.png")).map(|i| i.into_rgba8()).unwrap_or_default()
}

#[cfg(not(target_os = "linux"))]
mod platform {
    use std::sync::Arc;

    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, Submenu};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Tray {
        icon: TrayIcon,
        status: MenuItem,
        shown: (String, String),
        downloads: Submenu,
        items: Vec<(MenuItem, (String, String))>,
    }

    impl Tray {
        /// On the main thread, once the event loop runs.
        pub fn new(out: Outbox) -> Result<Tray, String> {
            let text = |e: &dyn std::fmt::Display| e.to_string();
            let img = icon();
            let (w, h) = img.dimensions();
            let status = MenuItem::with_id("status", "mDm: idle", false, None);
            let downloads = Submenu::with_id("downloads", "Downloads", false);
            let menu = Menu::with_items(&[
                &status,
                &downloads,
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
                    other => match other.strip_prefix("job:") {
                        Some(id) => TrayCmd::Job(id.to_string()),
                        None => return,
                    },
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
            Ok(Tray { icon, status, shown: Default::default(), downloads, items: Vec::new() })
        }

        pub fn update(&mut self, t: &Totals, jobs: &[Job]) {
            let new = texts(t);
            if new != self.shown {
                let _ = self.icon.set_tooltip(Some(&new.0));
                self.status.set_text(&new.1);
                self.shown = new;
            }
            let new = entries(jobs);
            if new.iter().map(|(id, _)| id).eq(self.items.iter().map(|(_, (id, _))| id)) {
                for ((item, old), new) in self.items.iter_mut().zip(new).filter(|((_, old), new)| old != new) {
                    item.set_text(&new.1);
                    *old = new;
                }
                return;
            }
            for (item, _) in self.items.drain(..) {
                let _ = self.downloads.remove(&item);
            }
            for (id, text) in new {
                let item = MenuItem::with_id(format!("job:{id}"), &text, true, None);
                if self.downloads.append(&item).is_ok() {
                    self.items.push((item, (id, text)));
                }
            }
            self.downloads.set_enabled(!self.items.is_empty());
        }
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use ksni::blocking::{Handle, TrayMethods};
    use ksni::menu::{StandardItem, SubMenu};
    use ksni::{Icon, MenuItem, ToolTip};

    struct Item {
        out: Outbox,
        icon: Icon,
        texts: (String, String),
        downloads: Vec<(String, String)>,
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
                    activate: Box::new(move |t: &mut Self| t.out.send(Msg::Tray(cmd.clone()))),
                    ..Default::default()
                }
                .into()
            };
            // "_" marks a letter for the keyboard here.
            let label = |text: &str| text.replace("&&", "&").replace('_', "__");
            let downloads: Vec<MenuItem<Self>> =
                self.downloads.iter().map(|(id, text)| item(&label(text), TrayCmd::Job(id.clone()))).collect();
            vec![
                StandardItem { label: self.texts.1.clone(), enabled: false, ..Default::default() }.into(),
                SubMenu { label: "Downloads".into(), enabled: !downloads.is_empty(), submenu: downloads, ..Default::default() }.into(),
                item("Open mDm", TrayCmd::Open),
                item("Speed widget", TrayCmd::Widget),
                item("Quit", TrayCmd::Quit),
            ]
        }
    }

    pub struct Tray {
        handle: Handle<Item>,
        shown: (String, String),
        downloads: Vec<(String, String)>,
    }

    impl Tray {
        pub fn new(out: Outbox) -> Result<Tray, String> {
            let img = icon();
            let (width, height) = (img.width() as i32, img.height() as i32);
            let mut data = img.into_raw();
            // The protocol wants ARGB.
            data.as_chunks_mut::<4>().0.iter_mut().for_each(|px| px.rotate_right(1));
            let shown = texts(&Totals::default());
            let item = Item { out, icon: Icon { width, height, data }, texts: shown.clone(), downloads: Vec::new() };
            let handle = item.spawn().map_err(|e| e.to_string())?;
            Ok(Tray { handle, shown, downloads: Vec::new() })
        }

        pub fn update(&mut self, t: &Totals, jobs: &[Job]) {
            let new = texts(t);
            let downloads = entries(jobs);
            if new != self.shown || downloads != self.downloads {
                (self.shown, self.downloads) = (new.clone(), downloads.clone());
                self.handle.update(move |item| (item.texts, item.downloads) = (new, downloads));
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
    fn unfinished_downloads_are_in_the_menu() {
        let job = |name: &str, state, progress| {
            let mut j = fmt::sample("https://e.com/a", mdm_core::JobKind::Direct, state);
            (j.title, j.progress) = (Some(name.into()), progress);
            j
        };
        let jobs = [job("a", JobState::Paused, 3.0), job("Q & A.zip", JobState::Running, 41.9), job("c", JobState::Done, 100.0)];
        let texts: Vec<String> = entries(&jobs).into_iter().map(|(_, t)| t).collect();
        assert_eq!(texts, ["41%  Q && A.zip", "3%  a  (paused)"]);
        assert_eq!(entries(&vec![jobs[0].clone(); 40]).len(), 12);
    }

    #[test]
    fn status_line() {
        assert_eq!(texts(&Totals::default()).1, "mDm: idle");
        let t = Totals { running: 2, down: 2048, up: 0, progress: 41.7 };
        assert_eq!(texts(&t), ("mDm: ↓ 2.0 KB/s  ↑ 0 B/s (2 active, 41%)".into(), "↓ 2.0 KB/s  ↑ 0 B/s  (2 downloading)".into()));
    }
}
