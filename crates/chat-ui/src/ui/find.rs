//! Searching the conversation (⌘F): a bar over the transcript, the matching rows
//! marked, Enter and ⇧Enter (or ⌘G, ⌘⇧G) to step through them.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, Sizable as _, h_flex};
use gpui_kit::*;

use super::chat_view::ChatView;
use crate::actions::FIND_CONTEXT;
use crate::chat_core::transcript::Entry;

/// The search bar's state.
pub(crate) struct FindState {
    pub input: Entity<InputState>,
    /// Rows that match, in order.
    pub matches: Vec<usize>,
    /// The match shown (an index into `matches`).
    pub current: usize,
}

/// The searchable text of a row: what was said, and a tool call's input and output.
pub(crate) fn entry_text(entry: &Entry) -> String {
    match entry {
        Entry::User { text, .. }
        | Entry::Text { text, .. }
        | Entry::Thinking { text, .. }
        | Entry::Notice { text, .. } => text.clone(),
        Entry::Tool(tool) => {
            let mut s = format!("{} {}", tool.name, tool.input);
            if let Some(out) = &tool.output {
                s.push(' ');
                s.push_str(&out.text);
            }
            for child in &tool.children {
                s.push(' ');
                s.push_str(&entry_text(child));
            }
            s
        }
        Entry::TurnEnd(_) => String::new(),
    }
}

/// Rows whose text contains `query`, ignoring case.
pub(crate) fn find_rows(entries: &[Entry], query: &str) -> Vec<usize> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    entries
        .iter()
        .enumerate()
        .filter(|(_, e)| entry_text(e).to_lowercase().contains(&query))
        .map(|(i, _)| i)
        .collect()
}

impl ChatView {
    /// Opens the search bar (or selects what's in it).
    pub fn open_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(find) = &self.find {
            find.input.update(cx, |i, cx| {
                i.focus(window, cx);
                i.select_all(window, cx);
            });
            return;
        }
        let input =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search this conversation"));
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
            if let InputEvent::Change = event {
                this.update_find(cx);
            }
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.find = Some(FindState {
            input,
            matches: Vec::new(),
            current: 0,
        });
        cx.notify();
    }

    pub fn close_find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.find.take().is_some() {
            self.remeasure_all(cx);
            self.focus_composer(window, cx);
        }
    }

    /// Searches again (the query or the transcript changed), keeping the shown match
    /// where it can.
    pub(crate) fn update_find(&mut self, cx: &mut Context<Self>) {
        let Some(find) = &self.find else { return };
        let query = find.input.read(cx).value().to_string();
        let old = find.matches.get(find.current).copied();
        let matches = find_rows(self.transcript.entries(), &query);
        let current = old
            .and_then(|o| matches.iter().position(|&m| m >= o))
            .unwrap_or(matches.len().saturating_sub(1));
        if let Some(find) = &mut self.find {
            find.matches = matches;
            find.current = current;
        }
        self.remeasure_all(cx);
        self.show_match(cx);
    }

    /// The next (or previous) match, wrapping around.
    pub fn find_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(find) = &mut self.find else { return };
        let n = find.matches.len();
        if n == 0 {
            return;
        }
        find.current = if forward {
            (find.current + 1) % n
        } else {
            (find.current + n - 1) % n
        };
        self.remeasure_all(cx);
        self.show_match(cx);
    }

    fn show_match(&mut self, cx: &mut Context<Self>) {
        if let Some(ix) = self
            .find
            .as_ref()
            .and_then(|f| f.matches.get(f.current).copied())
        {
            self.scroller.update(cx, |s, cx| {
                s.scroll_to_item(ix, cx);
            });
        }
        cx.notify();
    }

    fn remeasure_all(&mut self, cx: &mut Context<Self>) {
        let count = self.transcript.entries().len();
        self.scroller.update(cx, |s, cx| {
            s.remeasure_items(0..count, cx);
        });
    }

    /// How row `ix` is marked: `Some(true)` for the shown match, `Some(false)` for others.
    pub(crate) fn find_mark(&self, ix: usize) -> Option<bool> {
        let find = self.find.as_ref()?;
        find.matches
            .binary_search(&ix)
            .ok()
            .map(|i| i == find.current)
    }

    pub(crate) fn render_find_bar(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let find = self.find.as_ref()?;
        let theme = cx.theme().clone();
        let n = find.matches.len();
        let has_query = !find.input.read(cx).value().trim().is_empty();
        let count = match (has_query, n) {
            (false, _) => String::new(),
            (true, 0) => "No matches".to_string(),
            (true, n) => format!("{} of {n}", find.current + 1),
        };
        Some(
            h_flex()
                .key_context(FIND_CONTEXT)
                .w_full()
                .justify_center()
                .px_4()
                .py_1p5()
                .border_b_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .w_full()
                        .max_w(px(760.))
                        .gap_1()
                        .child(
                            div().flex_1().child(
                                Input::new(&find.input).field_sm().small().prefix(
                                    div()
                                        .size_3p5()
                                        .text_color(theme.muted_foreground)
                                        .child(Lucide::Search),
                                ),
                            ),
                        )
                        .child(
                            div()
                                .w(px(76.))
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(count),
                        )
                        .child(
                            Button::new("find-prev")
                                .icon_sm()
                                .dim()
                                .ghost()
                                .icon(Lucide::ChevronUp)
                                .tooltip("Previous (⇧Enter)")
                                .disabled(n == 0)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.find_step(false, cx))),
                        )
                        .child(
                            Button::new("find-next")
                                .icon_sm()
                                .dim()
                                .ghost()
                                .icon(Lucide::ChevronDown)
                                .tooltip("Next (Enter)")
                                .disabled(n == 0)
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| this.find_step(true, cx))),
                        )
                        .child(
                            bellona_components::IconButton::new(
                                "find-close",
                                IconName::Close,
                                "Close (Esc)",
                            )
                            .icon_size(px(14.))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.close_find(window, cx)),
                            ),
                        ),
                )
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::find_rows;
    use crate::chat_core::transcript::{Entry, NoticeKind};

    #[test]
    fn finds_rows() {
        let entries = vec![
            Entry::User {
                text: "Fix the parser".into(),
                images: 0,
                uuid: None,
            },
            Entry::Text {
                text: "The PARSER is fixed.".into(),
                streaming: false,
            },
            Entry::Notice {
                kind: NoticeKind::Info,
                text: "done".into(),
            },
        ];
        assert_eq!(find_rows(&entries, "parser"), vec![0, 1]);
        assert_eq!(find_rows(&entries, "  "), Vec::<usize>::new());
    }
}
