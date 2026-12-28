//! Links clicked anywhere in Bellona open in its own browser panel. The app sets where
//! (`set_opener`); every view hands links to [`open`]. Web links (`http`, `https`) go to
//! the panel; anything else (`mailto:`, system settings) to the system. Sign-in pages go
//! to the system's browser too: sign-in providers check the browser and turn embedded
//! ones away, and the user's own browser already holds their sign-ins.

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
    (lower.starts_with("https://") || lower.starts_with("http://")) && !is_sign_in_page(&lower)
}

/// Whether `url` is a sign-in or authorization page (OAuth, device codes, logins), on a
/// host other than this computer.
pub fn is_sign_in_page(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let Some(rest) = lower.split_once("://").map(|(_, r)| r) else {
        return false;
    };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h);
    let host = host.split(':').next().unwrap_or(host);
    if matches!(host, "localhost" | "127.0.0.1" | "[::1]") || host.ends_with(".localhost") {
        return false;
    }
    let first = host.split('.').next().unwrap_or("");
    if matches!(
        first,
        "login" | "auth" | "accounts" | "signin" | "sso" | "oauth"
    ) {
        return true;
    }
    let path = path.split(['?', '#']).next().unwrap_or("");
    path.split('/').any(|seg| {
        matches!(
            seg,
            "oauth" | "oauth2" | "authorize" | "login" | "signin" | "sign-in" | "sso" | "device"
        )
    })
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
        assert!(in_app("https://github.com/acme/shop/pull/12"));
        assert!(in_app(" HTTP://localhost:3000 "));
        assert!(!in_app("mailto:someone@example.com"));
        assert!(!in_app(
            "x-apple.systempreferences:com.apple.preference.security"
        ));
        assert!(!in_app("file:///tmp/a.html"));
    }

    #[test]
    fn sign_in_pages_open_in_the_system_browser() {
        for url in [
            "https://github.com/login/device",
            "https://login.example.com/oauth/authorize?code=true&state=x1",
            "https://example.com/oauth/authorize?client_id=a",
            "https://accounts.example.com/o/x",
            "https://auth.example.com/",
            "https://example.com/sso",
        ] {
            assert!(is_sign_in_page(url), "{url}");
            assert!(!in_app(url), "{url}");
        }
        for url in [
            "https://example.com/docs/login-flow",
            "https://github.com/acme/shop",
            "http://localhost:3000/login",
            "http://127.0.0.1:8080/oauth/callback",
            "https://example.com/blog?next=/login",
        ] {
            assert!(!is_sign_in_page(url), "{url}");
        }
    }
}
