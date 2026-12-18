//! Telling the user something while the window is in the background: a system
//! notification, and a badge on the Dock icon (macOS).
//!
//! Notifications go through `osascript` on macOS and `notify-send` on Linux, so the app
//! needs no bundle or entitlement. Set `GPUI_CHAT_NOTIFY_LOG` to a file path to write
//! them there instead (for tests).

use std::process::{Command, Stdio};

/// Shows a system notification (off the calling thread; failures are ignored).
pub fn notify(title: &str, body: &str) {
    if let Some(log) = std::env::var_os("GPUI_CHAT_NOTIFY_LOG").filter(|v| !v.is_empty()) {
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(f, "{}", serde_json::json!({ "title": title, "body": body }));
        }
        return;
    }
    let (title, body) = (title.to_string(), body.to_string());
    std::thread::spawn(move || {
        let mut command = if cfg!(target_os = "macos") {
            let mut c = Command::new("osascript");
            // Passed as arguments, so quotes in the text can't break the script.
            c.args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
                &title,
                &body,
            ]);
            c
        } else {
            let mut c = Command::new("notify-send");
            c.args([&title, &body]);
            c
        };
        let _ = command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

/// Sets (or, with `None`, clears) the badge on the app's Dock icon. Call on the main
/// thread; does nothing elsewhere or on other systems.
pub fn set_badge(label: Option<&str>) {
    if let Some(log) = std::env::var_os("GPUI_CHAT_NOTIFY_LOG").filter(|v| !v.is_empty()) {
        use std::io::Write as _;
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(f, "{}", serde_json::json!({ "badge": label }));
        }
    }
    #[cfg(target_os = "macos")]
    {
        use objc2::MainThreadMarker;
        use objc2_app_kit::NSApplication;
        use objc2_foundation::NSString;
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let app = NSApplication::sharedApplication(mtm);
        let tile = app.dockTile();
        let label = label.map(NSString::from_str);
        tile.setBadgeLabel(label.as_deref());
    }
    #[cfg(not(target_os = "macos"))]
    let _ = label;
}
