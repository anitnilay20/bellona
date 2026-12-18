//! Address bar suggestions: inline completion in the field, the dropdown under it,
//! its keyboard navigation and fetching search-engine suggestions. Ranking lives in
//! `browser_core::suggest`.

use std::time::Duration;

use browser_core::suggest::{self, Completion, OpenTab, Suggestion, SuggestionKind};
use gpui_kit::component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::browser::BrowserWindow;
use crate::{actions::*, state::AppState};

/// Wait this long after the last keystroke before asking the search engine.
const REMOTE_DEBOUNCE: Duration = Duration::from_millis(150);

#[derive(Default)]
pub struct OmniboxState {
    pub suggestions: Vec<Suggestion>,
    pub selected: usize,
    /// Engine suggestions and the text they were fetched for.
    remote: (String, Vec<String>),
    /// Lets the newest keystroke's fetch win.
    seq: u64,
    /// What the user typed, without the inline completion.
    typed: String,
    /// The completion shown (selected) after `typed` in the field.
    completion: Option<Completion>,
}

impl BrowserWindow {
    /// Recomputes suggestions for the address text and starts an engine fetch.
    pub(super) fn update_suggestions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (text, cursor, nothing_selected) = {
            let input = self.address.read(cx);
            (
                input.value().to_string(),
                input.cursor(),
                input.selected_range().is_empty(),
            )
        };
        let typing = self.address.focus_handle(cx).is_focused(window)
            && !text.trim().is_empty()
            && text != self.active_tab().url;
        if !typing {
            self.clear_suggestions(cx);
            return;
        }

        // Complete only when characters were added at the end: never after a delete,
        // so Backspace removes the completion instead of bringing it back.
        let grew = text.len() > self.omnibox.typed.len()
            && text
                .to_lowercase()
                .starts_with(&self.omnibox.typed.to_lowercase())
            && cursor == text.len()
            && nothing_selected;
        self.omnibox.typed = text.clone();
        self.omnibox.completion = None;
        if grew {
            let completion = {
                let tabs = self.open_tabs_for_suggestions();
                suggest::inline_completion(&text, &AppState::get(cx).library, &tabs)
            };
            if let Some(completion) = completion {
                let full = completion.display(&text);
                let typed_len = text.len();
                self.address.update(cx, |input, cx| {
                    input.set_value(full.clone(), window, cx);
                    input.set_selected_range(typed_len..full.len(), cx);
                });
                self.omnibox.completion = Some(completion);
            }
        }
        self.refresh_suggestion_list(&text, cx);

        let settings = AppState::settings(cx);
        let engine = settings.search_engine;
        self.omnibox.seq += 1;
        let seq = self.omnibox.seq;
        if !settings.search_suggestions || !suggest::may_fetch_remote(&text, engine) {
            return;
        }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REMOTE_DEBOUNCE).await;
            let current = this
                .read_with(cx, |this, _| this.omnibox.seq == seq)
                .unwrap_or(false);
            if !current {
                return;
            }
            let query = text.clone();
            let fetched = cx
                .background_spawn(async move { suggest::fetch_remote(engine, &query) })
                .await;
            let Ok(results) = fetched else { return };
            let _ = this.update(cx, |this, cx| {
                if this.omnibox.seq == seq && !this.omnibox.suggestions.is_empty() {
                    this.omnibox.remote = (text.clone(), results);
                    this.refresh_suggestion_list(&text, cx);
                }
            });
        })
        .detach();
    }

    fn refresh_suggestion_list(&mut self, text: &str, cx: &mut Context<Self>) {
        // Keep showing the previous engine results while the next fetch is in flight,
        // as long as they still fit what's typed.
        let (query, results) = &self.omnibox.remote;
        let lower = text.to_lowercase();
        let remote: Vec<String> = if !query.is_empty() && text.starts_with(query.as_str()) {
            results
                .iter()
                .filter(|r| query == text || r.to_lowercase().starts_with(&lower))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        let tabs = self.open_tabs_for_suggestions();
        let state = AppState::get(cx);
        let mut list = suggest::suggest(
            text,
            state.settings.search_engine,
            &state.library,
            &tabs,
            &remote,
        );
        // The page you're on isn't a useful suggestion.
        let current = self.active_tab().url.clone();
        list.retain(|s| {
            s.kind == SuggestionKind::Search
                || s.kind == SuggestionKind::Navigate
                || s.url != current
        });
        if let Some(completion) = &self.omnibox.completion {
            suggest::apply_completion(&mut list, completion, &self.omnibox.typed);
        }
        self.omnibox.suggestions = list;
        self.omnibox.selected = 0;
        cx.notify();
    }

    /// Other tabs in this window, for "Switch to tab" and completion.
    fn open_tabs_for_suggestions(&self) -> Vec<OpenTab<'_>> {
        self.tabs
            .iter()
            .enumerate()
            .filter(|(ix, t)| *ix != self.active && t.webview().is_some())
            .map(|(_, t)| OpenTab {
                id: t.id,
                title: &t.title,
                url: &t.url,
            })
            .collect()
    }

    pub(super) fn clear_suggestions(&mut self, cx: &mut Context<Self>) {
        self.omnibox.typed.clear();
        self.omnibox.completion = None;
        if !self.omnibox.suggestions.is_empty() {
            self.omnibox.suggestions.clear();
            cx.notify();
        }
        self.omnibox.seq += 1;
    }

    /// Hides the list shortly after the address field loses focus, so a click on a
    /// suggestion still lands.
    pub(super) fn clear_suggestions_soon(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            let _ = this.update(cx, |this, cx| this.clear_suggestions(cx));
        })
        .detach();
    }

    /// Goes to the selected suggestion. Returns false when there is none.
    pub(super) fn accept_suggestion(
        &mut self,
        ix: Option<usize>,
        new_tab: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let ix = ix.unwrap_or(self.omnibox.selected);
        let Some(suggestion) = self.omnibox.suggestions.get(ix).cloned() else {
            return false;
        };
        self.clear_suggestions(cx);
        match suggestion.kind {
            SuggestionKind::OpenTab(id) if !new_tab => {
                if let Some(tab_ix) = self.tab_ix(id) {
                    self.activate(tab_ix, window, cx);
                    self.sync_address(window, cx);
                }
            }
            _ if new_tab => self.open_url_in_new_tab(suggestion.url, true, window, cx),
            _ => self.navigate(&suggestion.url, window, cx),
        }
        true
    }

    pub(super) fn suggestion_down(
        &mut self,
        _: &SuggestionDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.omnibox.suggestions.len();
        if len > 0 {
            self.omnibox.selected = (self.omnibox.selected + 1) % len;
            cx.notify();
        }
    }

    pub(super) fn suggestion_up(
        &mut self,
        _: &SuggestionUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let len = self.omnibox.suggestions.len();
        if len > 0 {
            self.omnibox.selected = (self.omnibox.selected + len - 1) % len;
            cx.notify();
        }
    }

    /// Escape: removes the inline completion and closes the list; if both are already
    /// gone, puts the page's URL back.
    pub(super) fn dismiss_suggestions(
        &mut self,
        _: &DismissSuggestions,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.omnibox.completion.is_some() {
            let typed = self.omnibox.typed.clone();
            self.address
                .update(cx, |input, cx| input.set_value(typed, window, cx));
            self.clear_suggestions(cx);
        } else if self.omnibox.suggestions.is_empty() {
            self.sync_address(window, cx);
            self.address
                .update(cx, |input, cx| input.select_all(window, cx));
        } else {
            self.clear_suggestions(cx);
        }
    }

    pub(in crate::ui) fn render_suggestions(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let engine = AppState::settings(cx).search_engine.label();
        v_flex()
            .absolute()
            .top_full()
            .left_0()
            .right_0()
            .mt_1()
            .py_1()
            .bg(theme.popover)
            .text_color(theme.popover_foreground)
            .border_1()
            .border_color(theme.border)
            .rounded(theme.radius)
            .shadow_lg()
            .occlude()
            .children(self.omnibox.suggestions.iter().enumerate().map(|(ix, s)| {
                let selected = ix == self.omnibox.selected;
                let (icon, hint): (AnyElement, String) = match s.kind {
                    SuggestionKind::Search => (
                        IconName::Search.into_any_element(),
                        format!("Search {engine}"),
                    ),
                    SuggestionKind::Navigate => {
                        (IconName::Globe.into_any_element(), "Go to site".into())
                    }
                    SuggestionKind::History => (
                        gpui_kit::assets::IconName::Clock.into_any_element(),
                        String::new(),
                    ),
                    SuggestionKind::Bookmark => (IconName::Star.into_any_element(), String::new()),
                    SuggestionKind::OpenTab(_) => (
                        gpui_kit::assets::IconName::AppWindow.into_any_element(),
                        "Switch to tab".into(),
                    ),
                };
                let detail = s.detail();
                // Pages without a title (or titled with their own URL) show the URL once.
                let untitled =
                    s.title.trim().is_empty() || suggest::short_url(s.title.trim()) == detail;
                let title = if untitled {
                    detail.clone()
                } else {
                    s.title.clone()
                };
                let detail = if untitled { String::new() } else { detail };
                h_flex()
                    .id(("suggestion", ix))
                    .mx_1()
                    .px_2()
                    .py_1()
                    .gap_2()
                    .items_center()
                    .rounded(theme.radius)
                    .text_sm()
                    .when(selected, |el| {
                        el.bg(theme.accent).text_color(theme.accent_foreground)
                    })
                    .when(!selected, |el| el.hover(|el| el.bg(theme.muted)))
                    .child(
                        div()
                            .size_4()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(icon),
                    )
                    .child(div().flex_shrink(1.).min_w_0().truncate().child(title))
                    .when(!detail.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(format!("— {detail}")),
                        )
                    })
                    .when(detail.is_empty(), |el| el.child(div().flex_1()))
                    .when(!hint.is_empty(), |el| {
                        el.child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(hint),
                        )
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let new_tab = ev.modifiers.secondary(cx);
                            this.accept_suggestion(Some(ix), new_tab, window, cx);
                        }),
                    )
            }))
    }
}
