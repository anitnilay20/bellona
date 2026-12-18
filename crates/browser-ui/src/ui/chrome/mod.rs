//! The browser chrome around the page, one module each. Every module adds a
//! `render_*` method to [`BrowserWindow`](super::browser::BrowserWindow).

mod bookmarks_bar;
mod find_bar;
mod link_preview;
mod progress_bar;
mod tab_strip;
mod toolbar;

/// Shortens `s` to `max` characters with an ellipsis.
pub(crate) fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        format!(
            "{}…",
            s.chars().take(max.saturating_sub(1)).collect::<String>()
        )
    }
}
