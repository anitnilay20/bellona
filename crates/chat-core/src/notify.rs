//! Telling the user something while the window is in the background: a system
//! notification, and a badge on the Dock icon (macOS).
//!
//! The app hands notifications to its own notification center with [`set_sink`], so a
//! click brings the app forward. Without one: on macOS the Dock icon bounces (posting
//! through `osascript` would make a click open Script Editor), and on Linux they go
//! through `notify-send`. Set `GPUI_CHAT_NOTIFY_LOG` to a file path to write them there
//! instead (for tests).

#[cfg(not(target_os = "macos"))]
use std::process::{Command, Stdio};
use std::sync::OnceLock;

type Sink = Box<dyn Fn(&str, &str) + Send + Sync>;

static SINK: OnceLock<Sink> = OnceLock::new();

/// Sends notifications (title, body) to `sink` from now on: the app's own notification
/// center. Only the first call counts.
pub fn set_sink(sink: impl Fn(&str, &str) + Send + Sync + 'static) {
    let _ = SINK.set(Box::new(sink));
}

/// Shows a system notification (failures are ignored).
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
    if let Some(sink) = SINK.get() {
        sink(title, body);
        return;
    }
    #[cfg(target_os = "macos")]
    {
        request_attention();
    }
    #[cfg(not(target_os = "macos"))]
    {
        let (title, body) = (title.to_string(), body.to_string());
        std::thread::spawn(move || {
            let _ = Command::new("notify-send")
                .args([&title, &body])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        });
    }
}

/// Bounces the Dock icon once. Call on the main thread; does nothing elsewhere.
#[cfg(target_os = "macos")]
fn request_attention() {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSApplication, NSRequestUserAttentionType};
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    NSApplication::sharedApplication(mtm)
        .requestUserAttention(NSRequestUserAttentionType::InformationalRequest);
}

/// Shows `png` as the app's Dock icon (for a run outside an app bundle, whose icon comes
/// from the bundle). Call on the main thread; does nothing elsewhere or on other systems.
pub fn set_app_icon(png: &[u8]) {
    #[cfg(target_os = "macos")]
    {
        use objc2::{AllocAnyThread as _, MainThreadMarker};
        use objc2_app_kit::{NSApplication, NSImage};
        use objc2_foundation::NSData;
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        let data = NSData::with_bytes(png);
        let Some(image) = NSImage::initWithData(NSImage::alloc(), &data) else {
            return;
        };
        // SAFETY: on the main thread, with an image AppKit made from the data.
        unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
    }
    #[cfg(not(target_os = "macos"))]
    let _ = png;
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
