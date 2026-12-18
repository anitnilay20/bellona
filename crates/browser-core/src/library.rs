//! Bookmarks and browsing history, persisted as `library.json`.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::paths;

const MAX_HISTORY: usize = 1000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    pub title: String,
    pub url: String,
    /// Bookmark folder path ("Work / Docs"). Empty means the bookmarks bar.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub folder: String,
}

impl Entry {
    pub fn new(title: impl Into<String>, url: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            url: url.into(),
            folder: String::new(),
        }
    }

    /// The title, or the host when the page had none.
    pub fn label(&self) -> String {
        if self.title.trim().is_empty() {
            crate::omnibox::display_host(&self.url)
        } else {
            self.title.clone()
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Library {
    pub bookmarks: Vec<Entry>,
    /// Most recent first.
    pub history: Vec<Entry>,
    #[serde(skip)]
    path: Option<PathBuf>,
}

impl Library {
    pub fn load() -> Self {
        let path = paths::data_file("library.json");
        let mut library: Library = paths::load_json(&path);
        library.path = Some(path);
        library
    }

    /// A library that is never written to disk, for tests.
    pub fn in_memory() -> Self {
        Self::default()
    }

    fn save(&self) {
        if let Some(path) = &self.path
            && let Err(err) = paths::save_json(path, self)
        {
            eprintln!("failed to save library: {err}");
        }
    }

    pub fn is_bookmarked(&self, url: &str) -> bool {
        self.bookmarks.iter().any(|b| b.url == url)
    }

    /// Returns whether the page is bookmarked after the toggle.
    pub fn toggle_bookmark(&mut self, title: &str, url: &str) -> bool {
        let added = if let Some(ix) = self.bookmarks.iter().position(|b| b.url == url) {
            self.bookmarks.remove(ix);
            false
        } else {
            self.bookmarks.push(Entry::new(title, url));
            true
        };
        self.save();
        added
    }

    pub fn remove_bookmark(&mut self, url: &str) {
        self.bookmarks.retain(|b| b.url != url);
        self.save();
    }

    pub fn record_visit(&mut self, title: &str, url: &str) {
        if url.is_empty() || url.starts_with("about:") {
            return;
        }
        let title = if title.is_empty() {
            // Keep a title we learned earlier for the same URL.
            self.history
                .iter()
                .find(|e| e.url == url)
                .map(|e| e.title.clone())
                .unwrap_or_default()
        } else {
            title.to_string()
        };
        self.history.retain(|e| e.url != url);
        self.history.insert(0, Entry::new(title, url));
        self.history.truncate(MAX_HISTORY);
        self.save();
    }

    /// Updates the title of the history entry for `url`.
    pub fn update_title(&mut self, url: &str, title: &str) {
        if let Some(entry) = self.history.iter_mut().find(|e| e.url == url)
            && entry.title != title
        {
            entry.title = title.to_string();
            self.save();
        }
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
        self.save();
    }

    /// Bookmarks shown in the bookmarks bar (not in a folder).
    pub fn bar_bookmarks(&self) -> impl Iterator<Item = &Entry> {
        self.bookmarks.iter().filter(|b| b.folder.is_empty())
    }

    /// Adds bookmarks whose URL isn't bookmarked yet. Returns how many were added.
    pub fn import_bookmarks(&mut self, entries: impl IntoIterator<Item = Entry>) -> usize {
        let mut seen: std::collections::HashSet<String> =
            self.bookmarks.iter().map(|b| b.url.clone()).collect();
        let before = self.bookmarks.len();
        for entry in entries {
            if seen.insert(entry.url.clone()) {
                self.bookmarks.push(entry);
            }
        }
        let added = self.bookmarks.len() - before;
        if added > 0 {
            self.save();
        }
        added
    }

    /// Merges imported history (most recent first) after the existing entries, skipping
    /// URLs already present. Returns how many were added.
    pub fn import_history(&mut self, entries: impl IntoIterator<Item = Entry>) -> usize {
        let mut seen: std::collections::HashSet<String> =
            self.history.iter().map(|e| e.url.clone()).collect();
        let before = self.history.len();
        for entry in entries {
            if self.history.len() >= MAX_HISTORY {
                break;
            }
            if seen.insert(entry.url.clone()) {
                self.history.push(Entry {
                    folder: String::new(),
                    ..entry
                });
            }
        }
        let added = self.history.len() - before;
        if added > 0 {
            self.save();
        }
        added
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_dedupes_and_keeps_titles() {
        let mut lib = Library::in_memory();
        lib.record_visit("A", "https://a.test/");
        lib.record_visit("B", "https://b.test/");
        lib.record_visit("", "https://a.test/");
        assert_eq!(lib.history.len(), 2);
        assert_eq!(lib.history[0].title, "A");
        assert!(lib.toggle_bookmark("A", "https://a.test/"));
        assert!(!lib.toggle_bookmark("A", "https://a.test/"));
    }

    #[test]
    fn imports_merge_without_duplicates() {
        let mut lib = Library::in_memory();
        lib.toggle_bookmark("A", "https://a.test/");
        lib.record_visit("A", "https://a.test/");
        let mut work = Entry::new("W", "https://w.test/");
        work.folder = "Work".into();
        let added =
            lib.import_bookmarks([Entry::new("A again", "https://a.test/"), work.clone(), work]);
        assert_eq!(added, 1);
        assert_eq!(lib.bar_bookmarks().count(), 1);
        let added = lib.import_history([
            Entry::new("A", "https://a.test/"),
            Entry::new("B", "https://b.test/"),
        ]);
        assert_eq!(added, 1);
        assert_eq!(lib.history[0].url, "https://a.test/");
        assert_eq!(lib.history[1].url, "https://b.test/");
    }
}
