//! Recently closed tabs, for "Reopen Closed Tab" (⌘⇧T). Kept in memory for the session.

use std::collections::VecDeque;

const MAX_CLOSED: usize = 25;

#[derive(Clone, Debug, PartialEq)]
pub struct ClosedTab {
    pub url: String,
    pub title: String,
    /// Where the tab was in its window's tab strip.
    pub index: usize,
}

impl ClosedTab {
    pub fn label(&self) -> String {
        if self.title.trim().is_empty() {
            crate::omnibox::display_host(&self.url)
        } else {
            self.title.clone()
        }
    }
}

#[derive(Default)]
pub struct ClosedTabs {
    /// Most recently closed first.
    entries: VecDeque<ClosedTab>,
}

impl ClosedTabs {
    /// Remembers a closed tab. Blank tabs aren't worth reopening.
    pub fn push(&mut self, tab: ClosedTab) {
        if tab.url.is_empty() || tab.url == "about:blank" {
            return;
        }
        self.entries.push_front(tab);
        self.entries.truncate(MAX_CLOSED);
    }

    /// Takes the most recently closed tab.
    pub fn pop(&mut self) -> Option<ClosedTab> {
        self.entries.pop_front()
    }

    /// Takes the entry at `ix` of [`ClosedTabs::recent`].
    pub fn take(&mut self, ix: usize) -> Option<ClosedTab> {
        self.entries.remove(ix)
    }

    /// Most recently closed first.
    pub fn recent(&self) -> impl Iterator<Item = &ClosedTab> {
        self.entries.iter()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tab(url: &str, index: usize) -> ClosedTab {
        ClosedTab {
            url: url.into(),
            title: String::new(),
            index,
        }
    }

    #[test]
    fn reopens_in_reverse_order() {
        let mut closed = ClosedTabs::default();
        closed.push(tab("https://a.test/", 0));
        closed.push(tab("", 1));
        closed.push(tab("https://b.test/", 2));
        assert_eq!(closed.pop(), Some(tab("https://b.test/", 2)));
        assert_eq!(closed.pop(), Some(tab("https://a.test/", 0)));
        assert_eq!(closed.pop(), None);
    }

    #[test]
    fn take_by_position_and_cap() {
        let mut closed = ClosedTabs::default();
        for i in 0..30 {
            closed.push(tab(&format!("https://{i}.test/"), i));
        }
        assert_eq!(closed.recent().count(), MAX_CLOSED);
        assert_eq!(closed.take(1).unwrap().url, "https://28.test/");
        assert_eq!(closed.pop().unwrap().url, "https://29.test/");
        assert_eq!(closed.recent().next().unwrap().label(), "27.test");
    }
}
