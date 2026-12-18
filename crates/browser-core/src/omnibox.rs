//! Turns what the user typed in the address bar into a URL to load.

use crate::settings::SearchEngine;

/// Resolves address-bar text to a URL: full URLs pass through, bare hosts get a scheme,
/// anything else becomes a search with `engine`.
pub fn resolve(input: &str, engine: SearchEngine) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }

    // Already has a scheme.
    if text.contains("://")
        || ["about:", "data:", "file:", "mailto:", "javascript:"]
            .iter()
            .any(|p| text.starts_with(p))
    {
        return Some(text.to_string());
    }

    if !text.contains(char::is_whitespace) && looks_like_host(text) {
        let host = text.split(['/', '?', '#']).next().unwrap_or(text);
        let local = host.starts_with("localhost")
            || host.starts_with("127.")
            || host.starts_with("0.0.0.0")
            || host.starts_with("[::1]")
            || host.ends_with(".localhost")
            || host.ends_with(".test");
        let scheme = if local { "http" } else { "https" };
        return Some(format!("{scheme}://{text}"));
    }

    let query: String = url::form_urlencoded::byte_serialize(text.as_bytes()).collect();
    Some(format!("{}{query}", engine.query_url()))
}

fn looks_like_host(text: &str) -> bool {
    let host = text.split(['/', '?', '#']).next().unwrap_or(text);
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.chars().all(|c| c.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    name == "localhost"
        || name.starts_with('[')
        || (name.contains('.')
            && !name.starts_with('.')
            && !name.ends_with('.')
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '.'))
}

/// Whether the URL's origin is a secure context (https, or http on a loopback host).
pub fn is_secure(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|u| match u.scheme() {
        "https" | "about" | "data" | "file" => true,
        "http" => matches!(u.host_str(), Some(h) if h == "localhost" || h.ends_with(".localhost") || h == "127.0.0.1" || h == "[::1]"),
        _ => false,
    })
}

/// A short label for a tab that has no title yet.
pub fn display_host(url: &str) -> String {
    url::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_string())
        })
        .unwrap_or_else(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolve(s: &str) -> Option<String> {
        super::resolve(s, SearchEngine::DuckDuckGo)
    }

    #[test]
    fn resolves_inputs() {
        assert_eq!(resolve("example.com").unwrap(), "https://example.com");
        assert_eq!(
            resolve("localhost:3000/a").unwrap(),
            "http://localhost:3000/a"
        );
        assert_eq!(resolve("https://x.y/z").unwrap(), "https://x.y/z");
        assert_eq!(
            resolve("rust gpui").unwrap(),
            "https://duckduckgo.com/?q=rust+gpui"
        );
        assert_eq!(resolve("hello").unwrap(), "https://duckduckgo.com/?q=hello");
        assert!(resolve("   ").is_none());
        assert_eq!(
            super::resolve("a b", SearchEngine::Google).unwrap(),
            "https://www.google.com/search?q=a+b"
        );
        assert!(is_secure("https://a.com") && is_secure("http://localhost:3000"));
        assert!(!is_secure("http://a.com"));
    }
}
