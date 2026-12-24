//! ⌘P: type part of a file's path, pick it with the arrow keys and Enter.

use bellona_components::DesignInput as _;
use bellona_components::Pressable;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::input::{Enter, Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::{ActiveTheme as _, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ide_core::project::fuzzy_filter;

/// Results shown at once.
const LIMIT: usize = 60;

#[derive(Clone, Debug, PartialEq)]
pub enum QuickOpenEvent {
    /// A path relative to the project root.
    Open(PathBuf),
    Dismiss,
}

pub struct QuickOpen {
    input: Entity<InputState>,
    files: Arc<Vec<String>>,
    matches: Vec<(usize, Vec<usize>)>,
    selected: usize,
    scroll: UniformListScrollHandle,
    _subscription: Subscription,
}

impl EventEmitter<QuickOpenEvent> for QuickOpen {}

impl QuickOpen {
    pub fn new(files: Arc<Vec<String>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Go to file…"));
        let subscription = cx.subscribe_in(
            &input,
            window,
            |this: &mut Self, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => this.filter(cx),
                InputEvent::PressEnter { .. } => this.confirm(cx),
                _ => {}
            },
        );
        input.update(cx, |input, cx| input.focus(window, cx));
        let mut this = Self {
            input,
            files,
            matches: Vec::new(),
            selected: 0,
            scroll: UniformListScrollHandle::new(),
            _subscription: subscription,
        };
        this.filter(cx);
        this
    }

    /// The file list arrived (or changed) while open.
    pub fn set_files(&mut self, files: Arc<Vec<String>>, cx: &mut Context<Self>) {
        self.files = files;
        self.filter(cx);
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        self.matches = fuzzy_filter(&query, &self.files, LIMIT);
        self.selected = 0;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn select(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let len = self.matches.len() as isize;
        self.selected = ((self.selected as isize + delta).rem_euclid(len)) as usize;
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Nearest);
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some((ix, _)) = self.matches.get(self.selected) {
            cx.emit(QuickOpenEvent::Open(PathBuf::from(&self.files[*ix])));
        }
    }
}

impl Render for QuickOpen {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let count = self.matches.len();
        let empty = if self.files.is_empty() {
            "Listing files…"
        } else {
            "No matching files"
        };
        v_flex()
            .key_context("QuickOpen")
            // Arrow keys and Enter go to the list, not the text field.
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| this.select(-1, cx)))
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| this.select(1, cx)))
            .capture_action(cx.listener(|this, _: &Enter, _, cx| this.confirm(cx)))
            .capture_action(cx.listener(|_, _: &Escape, _, cx| cx.emit(QuickOpenEvent::Dismiss)))
            .w(px(560.))
            .max_h(px(420.))
            .p_2()
            .gap_2()
            .rounded(px(12.))
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(QuickOpenEvent::Dismiss)))
            .child(Input::new(&self.input).field().cleanable(false))
            .child(if count == 0 {
                div()
                    .px_2()
                    .py_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(empty)
                    .into_any_element()
            } else {
                uniform_list(
                    "quick-open-results",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let theme = cx.theme();
                        let (accent, muted, active) =
                            (theme.primary, theme.muted_foreground, theme.list_active);
                        range
                            .map(|i| {
                                let (ix, positions) = &this.matches[i];
                                let path = &this.files[*ix];
                                let name_start = path.rfind('/').map(|p| p + 1).unwrap_or(0);
                                let highlight = HighlightStyle {
                                    color: Some(accent),
                                    font_weight: Some(FontWeight::BOLD),
                                    ..Default::default()
                                };
                                // Character indices → byte ranges, split into file name and folder.
                                let mut name_hl = Vec::new();
                                let mut dir_hl = Vec::new();
                                for (char_ix, (byte, ch)) in path.char_indices().enumerate() {
                                    if positions.contains(&char_ix) {
                                        let range = byte..byte + ch.len_utf8();
                                        if byte >= name_start {
                                            name_hl.push((
                                                range.start - name_start..range.end - name_start,
                                                highlight,
                                            ));
                                        } else {
                                            dir_hl.push((range, highlight));
                                        }
                                    }
                                }
                                let name = SharedString::from(path[name_start..].to_string());
                                let dir = SharedString::from(
                                    path[..name_start].trim_end_matches('/').to_string(),
                                );
                                h_flex()
                                    .id(("quick-open", i))
                                    .h(px(30.))
                                    .px_2()
                                    .gap_2()
                                    .items_center()
                                    .rounded(px(6.))
                                    .when(i == this.selected, |el| el.bg(active))
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .size_4()
                                            .text_color(muted)
                                            .child(IconName::File),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_sm()
                                            .child(StyledText::new(name).with_highlights(name_hl)),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(StyledText::new(dir).with_highlights(dir_hl)),
                                    )
                                    .pressable()
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.selected = i;
                                        this.confirm(cx);
                                    }))
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .h(px((count.min(12) * 30) as f32))
                .into_any_element()
            })
    }
}
