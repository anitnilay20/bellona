//! The bridge between wry's native web view and the GPUI app.
//!
//! wry calls back on the UI thread with plain closures. Each callback turns into a
//! [`PageEvent`] tagged with its tab id and is sent down one channel, which the browser
//! window drains on its own task. Nothing here draws UI.

use std::{
    path::PathBuf,
    sync::{Arc, RwLock},
};

use browser_core::passkeys::WebAuthnError;
use futures::channel::mpsc;
use gpui_kit::*;
use gpui_webview::WebView;
use wry::{NewWindowResponse, PageLoadEvent};

pub mod agent;
pub mod content_blocker;
pub mod cookies;

const PAGE_SCRIPT: &str = include_str!("scripts/page.js");
const PASSKEY_SCRIPT: &str = include_str!("scripts/passkeys.js");

pub type TabId = usize;

/// A tab id unique across all windows (agents name tabs by it).
pub fn next_tab_id() -> TabId {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}
pub type EventSender = mpsc::UnboundedSender<(TabId, PageEvent)>;
pub type EventReceiver = mpsc::UnboundedReceiver<(TabId, PageEvent)>;

pub fn channel() -> (EventSender, EventReceiver) {
    mpsc::unbounded()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PasskeyOp {
    Create,
    Get,
}

#[derive(Debug)]
pub enum PasskeyMessage {
    Request {
        id: u64,
        op: PasskeyOp,
        options: serde_json::Value,
        /// URL of the frame that posted the message, as reported by the engine.
        frame_url: String,
        /// `location.origin` as the page script saw it.
        claimed_origin: String,
    },
    Cancel {
        id: u64,
    },
}

/// Something that happened in a page.
#[derive(Debug)]
pub enum PageEvent {
    LoadStarted(String),
    LoadFinished(String),
    Title(String),
    UrlChanged(String),
    Hover(Option<String>),
    /// A browser shortcut pressed while the page had keyboard focus (`KeyboardEvent.code`).
    Shortcut(String),
    OpenInNewTab(String),
    DownloadStarted(PathBuf),
    DownloadFinished(Option<PathBuf>, bool),
    Passkey(PasskeyMessage),
}

/// The download folder, shared with every web view so a settings change applies at once.
pub type SharedDownloadDir = Arc<RwLock<PathBuf>>;

pub struct WebViewConfig {
    pub url: String,
    pub developer_tools: bool,
    pub swipe_navigation: bool,
    /// Route WebAuthn to the built-in passkey authenticator.
    pub builtin_passkeys: bool,
    pub zoom: f64,
    pub download_dir: SharedDownloadDir,
}

pub fn create_webview(
    tab_id: TabId,
    config: WebViewConfig,
    events: &EventSender,
    window: &mut Window,
    cx: &mut App,
) -> Entity<WebView> {
    let tx = events.clone();
    let send = move |event: PageEvent| {
        let _ = tx.unbounded_send((tab_id, event));
    };
    let token = browser_core::passkeys::random_token();

    let mut builder = wry::WebViewBuilder::new();
    // An empty URL creates the view without loading anything (the caller loads later).
    if !config.url.is_empty() {
        builder = builder.with_url(&config.url);
    }
    let builder = builder
        .with_devtools(config.developer_tools)
        .with_back_forward_navigation_gestures(config.swipe_navigation)
        .with_initialization_script(PAGE_SCRIPT);
    #[cfg(target_os = "macos")]
    let mut builder = builder.with_user_agent(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.2 Safari/605.1.15",
    );
    if config.builtin_passkeys {
        let token_js = serde_json::to_string(&token).unwrap();
        builder = builder.with_initialization_script(format!("{PASSKEY_SCRIPT}({token_js});"));
    }

    let builder = builder
        .with_on_page_load_handler({
            let send = send.clone();
            move |event, url| match event {
                PageLoadEvent::Started => send(PageEvent::LoadStarted(url)),
                PageLoadEvent::Finished => send(PageEvent::LoadFinished(url)),
            }
        })
        .with_document_title_changed_handler({
            let send = send.clone();
            move |title| send(PageEvent::Title(title))
        })
        .with_new_window_req_handler({
            let send = send.clone();
            move |url, _features| {
                send(PageEvent::OpenInNewTab(url));
                NewWindowResponse::Deny
            }
        })
        .with_ipc_handler({
            let send = send.clone();
            let passkeys = config.builtin_passkeys;
            move |request| {
                let frame_url = request.uri().to_string();
                if let Some(event) =
                    parse_ipc(request.body(), &frame_url, passkeys.then_some(&token))
                {
                    send(event);
                }
            }
        })
        .with_download_started_handler({
            let send = send.clone();
            let dir = config.download_dir.clone();
            move |url, path| {
                let dir = dir
                    .read()
                    .map(|d| d.clone())
                    .unwrap_or_else(|_| std::env::temp_dir());
                let target = browser_core::downloads::target_path(&dir, &url, path);
                *path = target.clone();
                send(PageEvent::DownloadStarted(target));
                true
            }
        })
        .with_download_completed_handler({
            let send = send.clone();
            move |_url, path, ok| send(PageEvent::DownloadFinished(path, ok))
        });

    let zoom = config.zoom;
    cx.new(|cx| {
        let webview = WebView::build(builder, window, cx).expect("failed to create WebView");
        if (zoom - 1.0).abs() > f64::EPSILON {
            let _ = webview.set_zoom(zoom);
        }
        webview
    })
}

/// Decodes a message posted by our page scripts. Passkey messages must carry `token`.
fn parse_ipc(body: &str, frame_url: &str, token: Option<&String>) -> Option<PageEvent> {
    let msg: serde_json::Value = serde_json::from_str(body).ok()?;
    let text = |k: &str| msg.get(k).and_then(|v| v.as_str()).map(str::to_string);
    match msg.get("t")?.as_str()? {
        "hover" => Some(PageEvent::Hover(text("v"))),
        "url" => text("v").map(PageEvent::UrlChanged),
        "key" => text("v").map(PageEvent::Shortcut),
        kind @ ("webauthn" | "webauthn-cancel") => {
            // Only our own script, injected into the main frame, knows the token.
            let expected = token?;
            if text("token").as_ref() != Some(expected) {
                return None;
            }
            let id = msg.get("id")?.as_u64()?;
            if kind == "webauthn-cancel" {
                return Some(PageEvent::Passkey(PasskeyMessage::Cancel { id }));
            }
            let op = match msg.get("op")?.as_str()? {
                "create" => PasskeyOp::Create,
                "get" => PasskeyOp::Get,
                _ => return None,
            };
            Some(PageEvent::Passkey(PasskeyMessage::Request {
                id,
                op,
                options: msg.get("options").cloned().unwrap_or_default(),
                frame_url: frame_url.to_string(),
                claimed_origin: text("origin").unwrap_or_default(),
            }))
        }
        _ => None,
    }
}

/// Resolves or rejects the page's pending `navigator.credentials` promise.
pub fn settle_passkey(
    webview: &WebView,
    id: u64,
    result: Result<serde_json::Value, WebAuthnError>,
) {
    let (ok, err) = match result {
        Ok(value) => (value, serde_json::Value::Null),
        Err(e) => (
            serde_json::Value::Null,
            serde_json::json!({ "name": e.name, "message": e.message }),
        ),
    };
    let js = format!("window.__gpuiPasskeys && window.__gpuiPasskeys.settle({id}, {ok}, {err});");
    if let Err(e) = webview.evaluate_script(&js) {
        eprintln!("failed to deliver passkey result: {e}");
    }
}

/// Gives the native web view rounded corners using Core Animation's continuous
/// corner curve (Apple's squircle), so the page matches the island it sits in.
#[cfg(target_os = "macos")]
pub fn round_corners(webview: &wry::WebView, radius: f64) {
    use objc2::{msg_send, runtime::AnyObject};
    use objc2_foundation::NSString;
    use wry::WebViewExtMacOS as _;

    let view = webview.webview();
    unsafe {
        let _: () = msg_send![&*view, setWantsLayer: true];
        let layer: *mut AnyObject = msg_send![&*view, layer];
        if let Some(layer) = layer.as_ref() {
            let _: () = msg_send![layer, setCornerRadius: radius];
            let _: () = msg_send![layer, setMasksToBounds: true];
            // kCACornerCurveContinuous
            let curve = NSString::from_str("continuous");
            let _: () = msg_send![layer, setCornerCurve: &*curve];
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn round_corners(_webview: &wry::WebView, _radius: f64) {}

/// WebKit's estimate of how much of the current load is done (0–1).
#[cfg(target_os = "macos")]
pub fn load_progress(webview: &wry::WebView) -> Option<f32> {
    use objc2::msg_send;
    use wry::WebViewExtMacOS as _;

    let view = webview.webview();
    let progress: f64 = unsafe { msg_send![&*view, estimatedProgress] };
    Some(progress as f32)
}

#[cfg(not(target_os = "macos"))]
pub fn load_progress(_webview: &wry::WebView) -> Option<f32> {
    None
}

#[cfg(test)]
mod tests {
    use super::{PageEvent, PasskeyMessage, PasskeyOp, parse_ipc};

    #[::core::prelude::v1::test]
    fn passkey_messages_need_the_token() {
        let token = "secret".to_string();
        let msg = r#"{"t":"webauthn","token":"secret","id":3,"op":"get","origin":"https://a.test","options":{}}"#;
        assert!(matches!(
            parse_ipc(msg, "https://a.test/", Some(&token)),
            Some(PageEvent::Passkey(PasskeyMessage::Request {
                id: 3,
                op: PasskeyOp::Get,
                ..
            }))
        ));
        let forged = msg.replace("secret", "guess");
        assert!(parse_ipc(&forged, "https://a.test/", Some(&token)).is_none());
        // Passkeys disabled for this web view: never accepted.
        assert!(parse_ipc(msg, "https://a.test/", None).is_none());
        assert!(matches!(
            parse_ipc(r#"{"t":"key","v":"KeyT"}"#, "", None),
            Some(PageEvent::Shortcut(k)) if k == "KeyT"
        ));
    }
}
