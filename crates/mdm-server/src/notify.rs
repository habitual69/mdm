//! Desktop notifications through what each system ships with.
//!
//! Titles come from web pages. They are only ever handed over as data
//! (environment variables or separate arguments), never as part of a script.

use std::process::{Command, Stdio};

pub fn send_system_notification(title: &str, body: &str) {
    let mut cmd = command(&clean(title), &clean(body));
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    std::thread::spawn(move || {
        if let Err(e) = cmd.status() {
            tracing::debug!("notification not shown: {e}");
        }
    });
}

/// Control characters are illegal in toast XML and useless elsewhere.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || *c == '\n').take(500).collect()
}

#[cfg(windows)]
const BUILD_TOAST: &str = "\
    $ErrorActionPreference = 'Stop'; \
    [Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
    [Windows.Data.Xml.Dom.XmlDocument, Windows.Data.Xml.Dom.XmlDocument, ContentType = WindowsRuntime] | Out-Null; \
    $xml = [Windows.Data.Xml.Dom.XmlDocument]::new(); \
    $xml.LoadXml('<toast><visual><binding template=''ToastGeneric''><text/><text/></binding></visual></toast>'); \
    $text = $xml.GetElementsByTagName('text'); \
    $text.Item(0).AppendChild($xml.CreateTextNode($env:MDM_TITLE)) | Out-Null; \
    $text.Item(1).AppendChild($xml.CreateTextNode($env:MDM_BODY)) | Out-Null; \
    if ($env:MDM_ICON) { \
        $img = $xml.CreateElement('image'); \
        $img.SetAttribute('placement', 'appLogoOverride'); \
        $img.SetAttribute('src', $env:MDM_ICON); \
        $xml.GetElementsByTagName('binding').Item(0).AppendChild($img) | Out-Null; \
    }; ";

#[cfg(windows)]
const SHOW_TOAST: &str = "\
    $toast = [Windows.UI.Notifications.ToastNotification]::new($xml); \
    [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('mDm Media Download Manager').Show($toast);";

#[cfg(windows)]
fn powershell(script: &str, title: &str, body: &str) -> Command {
    use std::os::windows::process::CommandExt;
    // Full path: never a powershell.exe from the current directory or PATH.
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    let exe = std::path::Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    let mut cmd = Command::new(exe);
    cmd.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", script])
        .env("MDM_TITLE", title)
        .env("MDM_BODY", body)
        .env("MDM_ICON", icon().map(|p| p.display().to_string()).unwrap_or_default())
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

#[cfg(windows)]
fn icon() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    [
        dir.join("app-icon.ico"),
        dir.join("resources").join("app-icon.ico"),
        dir.join("icon.png"),
        mdm_core::data_dir().join("app-icon.ico"),
    ]
    .into_iter()
    .find(|p| p.is_file())
}

#[cfg(windows)]
fn command(title: &str, body: &str) -> Command {
    powershell(&format!("{BUILD_TOAST}{SHOW_TOAST}"), title, body)
}

#[cfg(target_os = "macos")]
fn command(title: &str, body: &str) -> Command {
    let mut cmd = Command::new("/usr/bin/osascript");
    cmd.args([
        "-e",
        "on run argv",
        "-e",
        "display notification (item 2 of argv) with title (item 1 of argv)",
        "-e",
        "end run",
        title,
        body,
    ]);
    cmd
}

#[cfg(not(any(windows, target_os = "macos")))]
fn command(title: &str, body: &str) -> Command {
    let mut cmd = Command::new("notify-send");
    cmd.arg("--app-name=mDm");
    let icon = mdm_core::data_dir().join("icons/hicolor/128x128/apps/mdm-app.png");
    if icon.is_file() {
        cmd.arg("--icon").arg(icon);
    }
    // The body is markup for most notification servers.
    let body = body.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    cmd.args(["--", title, &body]);
    cmd
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// Builds the real toast (without showing it) from a title that used to
    /// run as PowerShell.
    #[test]
    fn titles_are_text_not_script() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("pwned.txt");
        let title = format!(
            "$(New-Item '{0}') `$x \"@; New-Item '{0}'; @\" <b>&amp;'\"",
            marker.display()
        );
        let script = format!(
            "{BUILD_TOAST} [Console]::OutputEncoding = [Text.Encoding]::UTF8; \
             [Console]::Write($xml.GetElementsByTagName('text').Item(0).InnerText)"
        );
        let out = powershell(&script, &clean(&title), "body").output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(String::from_utf8_lossy(&out.stdout), title);
        assert!(!marker.exists(), "the title was executed");
    }

    #[test]
    fn control_characters_are_dropped() {
        assert_eq!(clean("a\u{0}b\u{1b}[31m\nc"), "ab[31m\nc");
    }
}
