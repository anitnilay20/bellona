//! Links clicked anywhere in Bellona open in its own browser panel. The app sets where
//! (`set_opener`); every view hands links to [`open`]. Web links (`http`, `https`) go to
//! the panel; anything else (`mailto:`, system settings) to the system.

use std::rc::Rc;

use gpui_kit::{App, Global};

type Opener = Rc<dyn Fn(String, &mut App) -> bool>;

struct LinkOpener(Opener);

impl Global for LinkOpener {}

/// Where web links open: `open` shows them (in the app's browser panel) and says whether
/// it could.
pub fn set_opener(open: impl Fn(String, &mut App) -> bool + 'static, cx: &mut App) {
    cx.set_global(LinkOpener(Rc::new(open)));
}

/// Whether `url` opens in Bellona's browser rather than the system's.
pub fn in_app(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Opens `url`: a web link in Bellona's browser panel, anything else (or with no panel)
/// as the system does. Safe to call from a click inside a window: it opens once the click
/// is handled.
pub fn open(url: &str, cx: &mut App) {
    let url = url.trim().to_string();
    if url.is_empty() {
        return;
    }
    let opener = cx.try_global::<LinkOpener>().map(|o| o.0.clone());
    match opener {
        Some(open) if in_app(&url) => cx.defer(move |cx| {
            if !open(url.clone(), cx) {
                cx.open_url(&url);
            }
        }),
        _ => cx.open_url(&url),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_links_open_in_the_app_and_others_in_the_system() {
        assert!(in_app("https://github.com/login/device"));
        assert!(in_app(" HTTP://localhost:3000 "));
        assert!(!in_app("mailto:someone@example.com"));
        assert!(!in_app(
            "x-apple.systempreferences:com.apple.preference.security"
        ));
        assert!(!in_app("file:///tmp/a.html"));
    }
}
