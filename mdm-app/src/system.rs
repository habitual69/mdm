//! What concerns the computer rather than the window: the API port and the
//! start at login.

use std::time::Duration;

pub enum Listen {
    On(tokio::net::TcpListener),
    /// mDm is already open: it was asked to show its window.
    AlreadyRunning,
}

/// Get the API port. Whoever holds it is asked politely, never killed.
pub async fn listen(addr: &str, client_addr: &str) -> std::io::Result<Listen> {
    let taken = match mdm_server::bind(addr).await {
        Ok(l) => return Ok(Listen::On(l)),
        Err(e) => e,
    };
    let http = mdm_server::local_client(Duration::from_secs(5));
    if mdm_server::is_mdm(&http, client_addr).await
        && let Ok(token) = mdm_core::load_or_create_token(&mdm_core::token_path())
    {
        let post = async |path: &str| {
            let req = http.post(format!("http://{client_addr}{path}")).bearer_auth(&token);
            req.send().await.is_ok_and(|r| r.status().is_success())
        };
        if post("/api/window/show").await {
            return Ok(Listen::AlreadyRunning);
        }
        // A headless daemon (`mdm add` starts one): take over from it.
        if post("/api/shutdown").await {
            for _ in 0..100 {
                if let Ok(l) = mdm_server::bind(addr).await {
                    return Ok(Listen::On(l));
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        }
    }
    eprintln!("mdm: {addr} is in use ({taken}); using another port");
    mdm_server::send_system_notification(
        "mDm is running on another port",
        &format!("Another program uses {addr}, so the browser extension cannot reach mDm."),
    );
    mdm_server::bind("127.0.0.1:0").await.map(Listen::On)
}

/// With the program that the system uses for such files.
pub fn open_file(path: &std::path::Path) -> std::io::Result<()> {
    if !path.exists() {
        return Err(std::io::Error::other("It is not there any more."));
    }
    let opener = if cfg!(windows) { "explorer.exe" } else if cfg!(target_os = "macos") { "open" } else { "xdg-open" };
    // explorer.exe only understands backslashes.
    let path = if cfg!(windows) { path.to_string_lossy().replace('/', "\\").into() } else { path.to_path_buf() };
    std::process::Command::new(opener).arg(path).spawn().map(drop)
}

/// Programs with unsaved work can still say no.
pub fn turn_off() {
    let (program, args): (&str, &[&str]) = if cfg!(windows) {
        ("shutdown.exe", &["/s", "/t", "0"])
    } else if cfg!(target_os = "macos") {
        ("osascript", &["-e", "tell application \"System Events\" to shut down"])
    } else {
        ("systemctl", &["poweroff"])
    };
    if let Err(e) = std::process::Command::new(program).args(args).spawn() {
        tracing::error!("the computer does not turn off: {e}");
    }
}

/// eframe shows the window for a moment before it can be hidden again. Keeps it
/// off the screen meanwhile, when mDm starts in the tray.
#[cfg(windows)]
pub fn cloak(window: &impl eframe::wgpu::rwh::HasWindowHandle, on: bool) {
    use eframe::wgpu::rwh::RawWindowHandle;
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
    let Ok(handle) = window.window_handle() else { return };
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { return };
    let value = i32::from(on);
    // SAFETY: the handle belongs to our live window; the attribute is a BOOL.
    unsafe { DwmSetWindowAttribute(handle.hwnd.get() as _, DWMWA_CLOAK as u32, (&raw const value).cast(), 4) };
}

#[cfg(not(windows))]
pub fn cloak<T>(_window: &T, _on: bool) {}

/// Takes the invisible title bar, border and shadow off the speed widget, whose
/// own shape is round: Windows would draw them around its rectangle. It also
/// gets no button in the taskbar. False while the window is not there.
#[cfg(windows)]
pub fn plain_window(title: &str) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DwmSetWindowAttribute,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::Shell::SetWindowSubclass;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GWL_EXSTYLE, GWL_STYLE, GetWindowLongW, GetWindowThreadProcessId, SW_HIDE,
        SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SetWindowLongW, SetWindowPos, ShowWindow,
    };
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut hwnd = std::ptr::null_mut();
    loop {
        // SAFETY: `title` ends with 0 and outlives the call; null means "any".
        hwnd = unsafe { FindWindowExW(std::ptr::null_mut(), hwnd, std::ptr::null(), title.as_ptr()) };
        if hwnd.is_null() {
            return false;
        }
        let mut owner = 0;
        // SAFETY: writes one u32; a window that is gone leaves it 0.
        unsafe { GetWindowThreadProcessId(hwnd, &raw mut owner) };
        // SAFETY: no arguments.
        if owner == unsafe { GetCurrentProcessId() } {
            break;
        }
    }
    // Windows 10 refuses these two, and does not need them.
    for (attribute, value) in [
        (DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND as u32),
        (DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE),
    ] {
        // SAFETY: each attribute is a 4-byte number, and the window is ours.
        unsafe { DwmSetWindowAttribute(hwnd, attribute as u32, (&raw const value).cast(), 4) };
    }
    let keep = SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED;
    // SAFETY: the window is ours and belongs to this thread; `frameless` has the
    // required signature, needs no data and lives as long as the program.
    unsafe {
        if SetWindowSubclass(hwnd, Some(frameless), 1, 0) == 0 {
            return false;
        }
        // The taskbar only looks at the style when a window appears.
        ShowWindow(hwnd, SW_HIDE);
        // `frameless` corrects both on their way in.
        for index in [GWL_STYLE, GWL_EXSTYLE] {
            SetWindowLongW(hwnd, index, GetWindowLongW(hwnd, index));
        }
        SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 0, 0, keep);
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    true
}

/// Answers for the speed widget before winit does. winit gives every window
/// without decorations a shadow, for which it moves the content down by one
/// pixel, and Windows fills the row above it with a white line.
#[cfg(windows)]
unsafe extern "system" fn frameless(
    hwnd: windows_sys::Win32::Foundation::HWND,
    msg: u32,
    wparam: usize,
    lparam: isize,
    id: usize,
    _data: usize,
) -> isize {
    use windows_sys::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GWL_STYLE, STYLESTRUCT, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCDESTROY, WM_NCPAINT,
        WM_STYLECHANGING, WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_EX_APPWINDOW, WS_EX_TOOLWINDOW,
        WS_EX_WINDOWEDGE, WS_POPUP, WS_VISIBLE,
    };
    let mut lparam = lparam;
    match msg {
        // The content takes the whole window, and there is no frame to paint.
        WM_NCCALCSIZE | WM_NCPAINT => return 0,
        // "Do not paint the title bar"; winit still learns about the focus.
        WM_NCACTIVATE => lparam = -1,
        // winit writes its own styles whenever something about the window changes.
        WM_STYLECHANGING => {
            // SAFETY: with this message, `lparam` points to a STYLESTRUCT that may be changed.
            let style = unsafe { &mut *(lparam as *mut STYLESTRUCT) };
            // The index is a negative number of 32 bits.
            match wparam as i32 {
                GWL_STYLE => style.styleNew = (style.styleNew & WS_VISIBLE) | WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                GWL_EXSTYLE => style.styleNew = (style.styleNew & !(WS_EX_APPWINDOW | WS_EX_WINDOWEDGE)) | WS_EX_TOOLWINDOW,
                _ => {}
            }
        }
        // SAFETY: takes off what `plain_window` put on, from the same thread.
        WM_NCDESTROY => unsafe {
            RemoveWindowSubclass(hwnd, Some(frameless), id);
        },
        _ => {}
    }
    // SAFETY: passes on the message that this procedure was called with.
    unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
}

#[cfg(not(windows))]
pub fn plain_window(_title: &str) -> bool {
    true
}

/// Whether the system setting for animations is on.
#[cfg(windows)]
pub fn wants_motion() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SystemParametersInfoW};
    let mut on: i32 = 1;
    // SAFETY: this query writes one BOOL.
    let ok = unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok == 0 || on != 0
}

#[cfg(not(windows))]
pub fn wants_motion() -> bool {
    true
}

/// Executable used in the login autostart entry. For AppImages, `current_exe`
/// points at the temporary mount, so prefer the real AppImage file.
pub fn launch_executable() -> std::path::PathBuf {
    if let Some(appimage) = std::env::var_os("APPIMAGE")
        && !appimage.is_empty() {
            return std::path::PathBuf::from(appimage);
        }
    std::env::current_exe().unwrap_or_else(|_| std::path::PathBuf::from("mdm"))
}

#[cfg(target_os = "linux")]
fn linux_autostart_entry(exe: &std::path::Path) -> String {
    let quoted = exe
        .display()
        .to_string()
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%");
    format!(
        "[Desktop Entry]\n\
         Type=Application\n\
         Name=mDm\n\
         Comment=mDm Media Download Manager\n\
         Exec=\"{quoted}\" --silent\n\
         Icon=mdm\n\
         Terminal=false\n\
         Categories=Network;FileTransfer;\n\
         X-GNOME-Autostart-enabled=true\n"
    )
}

#[cfg(target_os = "linux")]
pub fn apply_autostart(enabled: bool) {
    use std::fs;

    let Some(config_dir) = dirs::config_dir() else {
        eprintln!("mdm: cannot resolve config dir for autostart");
        return;
    };
    let autostart_dir = config_dir.join("autostart");
    let entry = autostart_dir.join("mdm.desktop");

    if !enabled {
        match fs::remove_file(&entry) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("mdm: failed to remove autostart entry: {e}"),
        }
        return;
    }

    if let Err(e) = fs::create_dir_all(&autostart_dir) {
        eprintln!("mdm: failed to create autostart directory: {e}");
        return;
    }

    let contents = linux_autostart_entry(&launch_executable());
    if let Err(e) = fs::write(&entry, contents) {
        eprintln!("mdm: failed to write autostart entry: {e}");
    }
}

#[cfg(target_os = "windows")]
pub fn apply_autostart(enabled: bool) {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const VALUE: &str = "mDm";

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let key = match hkcu.create_subkey(RUN_KEY) {
        Ok((key, _)) => key,
        Err(e) => {
            eprintln!("mdm: cannot open autostart registry key: {e}");
            return;
        }
    };

    if enabled {
        let exe = launch_executable();
        let command = format!("\"{}\" --silent", exe.display());
        if let Err(e) = key.set_value(VALUE, &command) {
            eprintln!("mdm: failed to write autostart registry value: {e}");
        }
    } else {
        match key.delete_value(VALUE) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => eprintln!("mdm: failed to remove autostart registry value: {e}"),
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub fn apply_autostart(_enabled: bool) {}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::linux_autostart_entry;

    #[test]
    fn autostart_entry_quotes_exec_path() {
        let entry = linux_autostart_entry(std::path::Path::new("/opt/My Apps/mdm"));
        assert!(entry.contains("Exec=\"/opt/My Apps/mdm\" --silent"));
        assert!(entry.contains("X-GNOME-Autostart-enabled=true"));
        assert!(entry.contains("Type=Application"));
    }

    #[test]
    fn autostart_entry_escapes_percent() {
        let entry = linux_autostart_entry(std::path::Path::new("/opt/100%/mdm"));
        assert!(entry.contains("Exec=\"/opt/100%%/mdm\" --silent"));
    }
}
