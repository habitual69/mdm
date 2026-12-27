//! mDm desktop app. Runs the same server as the CLI daemon, so the browser
//! extension and the CLI work with it, and shows it in a native window with a
//! tray icon and a floating speed widget.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod again;
mod anim;
mod app;
mod backend;
mod floating;
mod fmt;
mod icons;
mod job_window;
mod pages;
mod playlist;
mod sound;
mod system;
#[cfg(test)]
mod tests;
mod theme;
mod thumbs;
mod tray;
mod update;
mod widgets;

use std::sync::{Arc, Mutex};
use std::sync::mpsc;
use std::time::Duration;

use eframe::egui::{self, IconData, ViewportBuilder, ViewportCommand};
use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
use eframe::wgpu;
use tokio::runtime::Runtime;
use tokio::sync::broadcast;
use tokio::sync::broadcast::error::RecvError;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::app::App;
use crate::backend::{Backend, Live, Msg, Outbox};
use crate::system::Listen;
use crate::tray::Tray;

/// The running server; quitting waits until it has stopped all downloads.
struct Server {
    rt: Runtime,
    shutdown: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl Server {
    fn stop(&mut self) {
        self.shutdown.cancel();
        if let Some(task) = self.task.take() {
            let _ = self.rt.block_on(async { tokio::time::timeout(Duration::from_secs(15), task).await });
        }
    }
}

struct Shell {
    app: App,
    tray: Option<Tray>,
    server: Server,
    /// To be installed when everything has ended.
    after: Arc<Mutex<Option<update::Prepared>>>,
    closing: bool,
    cloaked: bool,
}

impl eframe::App for Shell {
    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.app.tick(ctx);
        if self.cloaked && self.app.visible {
            self.cloaked = false;
            system::cloak(frame, false);
        }
        if let Some(on) = self.app.autostart.take() {
            system::apply_autostart(on);
        }
        if let Some(tray) = &mut self.tray {
            tray.update(&self.app.totals, &self.app.jobs);
        }
        // Closing the window only hides it; downloads go on in the tray.
        if ctx.input(|i| i.viewport().close_requested()) && !self.app.quit {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            if self.tray.is_some() {
                self.app.hide();
            } else {
                self.app.quit = true;
            }
        }
        for cmd in self.app.take_commands() {
            ctx.send_viewport_cmd(cmd);
        }
        if std::mem::take(&mut self.app.turn_off) {
            self.app.quit = true;
            system::turn_off();
        }
        if self.app.quit && !std::mem::replace(&mut self.closing, true) {
            self.app.widget_open = false;
            self.app.windows.wins.clear();
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.app.visible {
            self.app.ui(ui);
        } else {
            self.app.apply_look(ui.ctx());
        }
        self.app.floating(ui.ctx());
        self.app.job_windows(ui.ctx());
        for cmd in self.app.take_commands() {
            ui.ctx().send_viewport_cmd(cmd);
        }
    }

    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        // The widget's corners are see-through; the main window paints itself.
        [0.0; 4]
    }

    fn on_exit(&mut self) {
        self.tray = None;
        self.server.stop();
        *self.after.lock().unwrap_or_else(|e| e.into_inner()) = self.app.update.prepared.take();
    }
}

fn fail(text: &str) -> ! {
    eprintln!("mdm: {text}");
    // Without a console nobody would see the line above.
    rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("mDm cannot start").set_description(text).show();
    std::process::exit(1);
}

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "mdm=info,mdm_app=info".into()))
        .init();

    let rt = Runtime::new().unwrap_or_else(|e| fail(&format!("Cannot start the background threads: {e}")));
    let cfg = mdm_core::load_config().unwrap_or_else(|e| fail(&format!("Cannot load the settings: {e}")));
    let listener = match rt.block_on(system::listen(&cfg.api_addr, &cfg.client_addr())) {
        Ok(Listen::On(listener)) => listener,
        Ok(Listen::AlreadyRunning) => return,
        Err(e) => fail(&format!("Cannot open a local port: {e}")),
    };
    let mut addr = listener.local_addr().unwrap_or_else(|e| fail(&format!("Cannot open a local port: {e}")));
    if addr.ip().is_unspecified() {
        addr.set_ip(std::net::Ipv4Addr::LOCALHOST.into());
    }
    let token = mdm_core::load_or_create_token(&mdm_core::token_path())
        .unwrap_or_else(|e| fail(&format!("Cannot create the access key: {e}")));
    // Keeps the login entry in step with the setting. It starts mDm with
    // --silent, so that only the tray icon appears.
    update::clean_up();
    let silent = std::env::args().any(|arg| arg == "--silent");
    system::apply_autostart(cfg.autostart);
    // The queue starts its tasks right away, so it needs the runtime.
    let queue = rt
        .block_on(async { mdm_server::build_queue(cfg.clone()) })
        .unwrap_or_else(|e| fail(&format!("Cannot open the download list: {e}")));

    let options = eframe::NativeOptions {
        viewport: ViewportBuilder::default()
            .with_title(app::TITLE)
            .with_app_id("mdm")
            .with_icon(window_icon())
            .with_decorations(false)
            // For the sake of the speed widget: all windows share this setting.
            .with_transparent(true)
            .with_inner_size(theme::WINDOW_SIZE)
            .with_min_inner_size(theme::WINDOW_MIN)
            .with_active(!silent),
        centered: true,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: graphics(),
        ..Default::default()
    };
    let after = Arc::new(Mutex::new(None));
    let shell_after = after.clone();
    let result = eframe::run_native(
        app::TITLE,
        options,
        Box::new(move |cc| {
            anim::set_enabled(system::wants_motion());
            theme::install(&cc.egui_ctx);
            let (tx, inbox) = mpsc::channel();
            let out = Outbox::new(tx, cc.egui_ctx.clone());
            let (window_tx, window_rx) = broadcast::channel(32);
            rt.spawn(forward_window_actions(window_rx, out.clone()));
            rt.spawn(watch_config(queue.clone(), cc.egui_ctx.clone()));
            let shutdown = CancellationToken::new();
            let task = rt.spawn({
                let (queue, shutdown, out) = (queue.clone(), shutdown.clone(), out.clone());
                async move {
                    if let Err(e) = mdm_server::serve(queue, listener, Some(window_tx), shutdown).await {
                        tracing::error!("server: {e}");
                    }
                    out.send(Msg::ServerStopped);
                }
            });
            let live = Live { rt: rt.handle().clone(), queue, base: format!("http://{addr}"), token };
            let backend = Backend::new(out.clone(), live);
            let tray = Tray::new(out).inspect_err(|e| tracing::warn!("no tray icon: {e}")).ok();
            let mut app = App::new(backend, inbox, cfg);
            app.remember_sidebar_in(mdm_core::data_dir().join("sidebar-closed"));
            app.icon = window_icon();
            app.update.seen_file = Some(mdm_core::data_dir().join("update-seen"));
            // Without a tray icon there would be no way to open the window.
            let cloaked = silent && tray.is_some();
            if cloaked {
                system::cloak(cc, true);
                app.hide();
            }
            Ok(Box::new(Shell { app, tray, server: Server { rt, shutdown, task: Some(task) }, after: shell_after, closing: false, cloaked }))
        }),
    );
    if let Err(e) = result {
        fail(&format!("Cannot open the window: {e}"));
    }
    let update = after.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(Err(e)) = update.map(update::Prepared::install) {
        let text = format!("{e}\n\nmDm opens again as it was.");
        rfd::MessageDialog::new().set_level(rfd::MessageLevel::Error).set_title("The update was not installed").set_description(text).show();
        let _ = std::process::Command::new(system::launch_executable()).spawn();
    }
}

async fn forward_window_actions(mut rx: broadcast::Receiver<mdm_server::WindowAction>, out: Outbox) {
    loop {
        match rx.recv().await {
            Ok(action) => out.send(Msg::Window(action)),
            Err(RecvError::Lagged(_)) => {}
            Err(RecvError::Closed) => return,
        }
    }
}

/// The settings can also be changed from a browser, while this window has no
/// reason to draw itself again.
async fn watch_config(queue: Arc<mdm_core::Queue>, ctx: egui::Context) {
    let read = || serde_json::to_string(&queue.config()).unwrap_or_default();
    let mut last = read();
    loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        let now = read();
        if now != last {
            last = now;
            ctx.request_repaint();
        }
    }
}

fn window_icon() -> Arc<IconData> {
    Arc::new(eframe::icon_data::from_png_bytes(include_bytes!("../icons/128x128@2x.png")).unwrap_or_default())
}

fn graphics() -> eframe::egui_wgpu::WgpuConfiguration {
    let mut new = WgpuSetupCreateNew::without_display_handle();
    // Drawing a few rectangles does not need the fast, hungry graphics card.
    new.power_preference = wgpu::PowerPreference::LowPower;
    // By default hundreds of megabytes are set aside, as for a game.
    let describe = new.device_descriptor.clone();
    new.device_descriptor = Arc::new(move |adapter| wgpu::DeviceDescriptor {
        memory_hints: wgpu::MemoryHints::MemoryUsage,
        ..describe(adapter)
    });
    if cfg!(windows) {
        new.instance_descriptor.backends = wgpu::Backends::DX12 | wgpu::Backends::VULKAN;
        // Transparent windows (the speed widget) need this kind of swap chain.
        new.instance_descriptor.backend_options.dx12.presentation_system = wgpu::Dx12SwapchainKind::DxgiFromVisual;
        new.native_adapter_selector = Some(Arc::new(|adapters, surface| {
            let usable = |a: &&wgpu::Adapter| surface.is_none_or(|s| a.is_surface_supported(s));
            let best = adapters.iter().filter(usable).min_by_key(|a| rank(&a.get_info()));
            best.cloned().ok_or_else(|| "no usable graphics driver".into())
        }));
    }
    eframe::egui_wgpu::WgpuConfiguration { wgpu_setup: WgpuSetup::CreateNew(new), ..Default::default() }
}

/// The adapter with the lowest rank draws. Integrated ones save power, and
/// DirectX is what Windows itself uses. But Intel's DirectX 12 driver leaves
/// coloured blocks in small pictures (seen with Iris Xe, 31.0.101.4502), which
/// its Vulkan driver does not.
fn rank(info: &wgpu::AdapterInfo) -> (u8, bool) {
    const INTEL: u32 = 0x8086;
    let kind = match info.device_type {
        wgpu::DeviceType::IntegratedGpu => 0,
        wgpu::DeviceType::DiscreteGpu => 1,
        wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => 2,
        wgpu::DeviceType::Cpu => 3,
    };
    let preferred = if info.vendor == INTEL { wgpu::Backend::Vulkan } else { wgpu::Backend::Dx12 };
    (kind, info.backend != preferred)
}

#[cfg(test)]
mod graphics_tests {
    use super::*;

    #[test]
    fn intel_draws_with_vulkan_and_others_with_directx() {
        let best = |vendor| {
            let info = |backend, device_type| wgpu::AdapterInfo { vendor, ..wgpu::AdapterInfo::new(device_type, backend) };
            let mut all = [
                info(wgpu::Backend::Dx12, wgpu::DeviceType::Cpu),
                info(wgpu::Backend::Dx12, wgpu::DeviceType::IntegratedGpu),
                info(wgpu::Backend::Vulkan, wgpu::DeviceType::IntegratedGpu),
            ];
            all.sort_by_key(rank);
            all[0].backend
        };
        assert_eq!(best(0x8086), wgpu::Backend::Vulkan);
        assert_eq!(best(0x1002), wgpu::Backend::Dx12);
    }
}
