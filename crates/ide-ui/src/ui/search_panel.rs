//! ⌘⇧F: text search across the project, in the sidebar. Results group by file; clicking
//! one opens the file at the match.

use bellona_components::DesignButton as _;
use bellona_components::DesignInput as _;
use bellona_components::Pressable;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::ide_core::project::{self, SearchResults};

/// Matches kept.
const LIMIT: usize = 2000;

#[derive(Clone, Debug, PartialEq)]
pub enum SearchEvent {
    /// Open `path` (relative to the root) at a match: 0-based line, character column and
    /// length.
    Open {
        path: PathBuf,
        line: u32,
        column: u32,
        len: u32,
    },
}

enum Row {
    File { path: PathBuf, count: usize },
    Match(usize),
}

pub(crate) type UnsavedLookup = Box<dyn Fn(&App) -> HashMap<PathBuf, String>>;

pub struct SearchPanel {
    root: PathBuf,
    /// Open files' unsaved text, searched in place of the disk's.
    unsaved: UnsavedLookup,
    input: Entity<InputState>,
    case_sensitive: bool,
    results: SearchResults,
    rows: Vec<Row>,
    searching: bool,
    searched: Option<String>,
    cancel: Arc<AtomicBool>,
    scroll: UniformListScrollHandle,
    _task: Option<Task<()>>,
    _subscription: Subscription,
}

impl EventEmitter<SearchEvent> for SearchPanel {}

impl SearchPanel {
    pub fn new(
        root: PathBuf,
        unsaved: impl Fn(&App) -> HashMap<PathBuf, String> + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search in files"));
        let subscription =
            cx.subscribe(
                &input,
                |this: &mut Self, _, event: &InputEvent, cx| match event {
                    // Searches as you type, after a pause; Enter searches now.
                    InputEvent::Change => this.schedule(Duration::from_millis(250), cx),
                    InputEvent::PressEnter { .. } => this.schedule(Duration::ZERO, cx),
                    _ => {}
                },
            );
        Self {
            root,
            unsaved: Box::new(unsaved),
            input,
            case_sensitive: false,
            results: SearchResults::default(),
            rows: Vec::new(),
            searching: false,
            searched: None,
            cancel: Arc::default(),
            scroll: UniformListScrollHandle::new(),
            _task: None,
            _subscription: subscription,
        }
    }

    /// Focuses the field, starting from `query` (the editor's selection) when given.
    pub fn focus(&mut self, query: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            if let Some(query) = query.filter(|q| !q.is_empty() && !q.contains('\n')) {
                input.set_value(query, window, cx);
            }
            input.focus(window, cx);
            input.select_all(window, cx);
        });
    }

    fn schedule(&mut self, delay: Duration, cx: &mut Context<Self>) {
        let query = self.input.read(cx).value().to_string();
        self.cancel.store(true, Ordering::Relaxed);
        if query.is_empty() {
            self.results = SearchResults::default();
            self.rows.clear();
            self.searching = false;
            self.searched = None;
            self._task = None;
            cx.notify();
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        let (root, case_sensitive) = (self.root.clone(), self.case_sensitive);
        self.searching = true;
        cx.notify();
        self._task = Some(cx.spawn(async move |this, cx| {
            if !delay.is_zero() {
                cx.background_executor().timer(delay).await;
            }
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            // Taken now, after the pause, so the latest typing counts.
            let Ok(unsaved) = this.update(cx, |this, cx| (this.unsaved)(cx)) else {
                return;
            };
            let q = query.clone();
            let flag = cancel.clone();
            let results = cx
                .background_spawn(async move {
                    project::search(&root, &q, case_sensitive, LIMIT, &unsaved, &flag)
                })
                .await;
            if cancel.load(Ordering::Relaxed) {
                return;
            }
            let _ = this.update(cx, |this, cx| {
                this.set_results(results);
                this.searching = false;
                this.searched = Some(query);
                cx.notify();
            });
        }));
    }

    fn set_results(&mut self, results: SearchResults) {
        let mut rows = Vec::new();
        let mut i = 0;
        while i < results.matches.len() {
            let path = results.matches[i].path.clone();
            let count = results.matches[i..]
                .iter()
                .take_while(|m| m.path == path)
                .count();
            rows.push(Row::File { path, count });
            rows.extend((i..i + count).map(Row::Match));
            i += count;
        }
        self.rows = rows;
        self.results = results;
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
    }

    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(m) = self.results.matches.get(ix) else {
            return;
        };
        cx.emit(SearchEvent::Open {
            path: m.path.clone(),
            line: m.line as u32,
            column: m.column as u32,
            len: m.text[m.range.clone()].chars().count() as u32,
        });
    }

    fn summary(&self) -> Option<String> {
        let query = self.searched.as_ref()?;
        let n = self.results.matches.len();
        let files = self
            .rows
            .iter()
            .filter(|r| matches!(r, Row::File { .. }))
            .count();
        Some(if n == 0 {
            format!("No results for “{query}”")
        } else {
            let more = if self.results.truncated { "+" } else { "" };
            format!(
                "{n}{more} results in {files} file{}",
                if files == 1 { "" } else { "s" }
            )
        })
    }
}

impl Render for SearchPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let muted = theme.muted_foreground;
        let count = self.rows.len();
        v_flex()
            .size_full()
            .gap_2()
            .child(
                h_flex()
                    .px_2()
                    .gap_1()
                    .child(
                        div().flex_1().child(
                            Input::new(&self.input)
                                .field_sm()
                                .small()
                                .prefix(IconName::Search),
                        ),
                    )
                    .child(
                        Button::new("case-sensitive")
                            .sm()
                            .map(|b| {
                                if self.case_sensitive {
                                    b.primary()
                                } else {
                                    b.ghost()
                                }
                            })
                            .label("Aa")
                            .tooltip("Match case")
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.case_sensitive = !this.case_sensitive;
                                this.schedule(Duration::ZERO, cx);
                            })),
                    ),
            )
            .child(
                div()
                    .px_3()
                    .text_xs()
                    .text_color(muted)
                    .child(if self.searching {
                        "Searching…".to_string()
                    } else {
                        self.summary().unwrap_or_default()
                    }),
            )
            .child(
                uniform_list(
                    "search-results",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                        let theme = cx.theme();
                        let (fg, muted, hover, accent) = (
                            theme.foreground,
                            theme.muted_foreground,
                            theme.list_hover,
                            theme.primary,
                        );
                        range
                            .map(|i| match &this.rows[i] {
                                Row::File { path, count } => h_flex()
                                    .id(("search-file", i))
                                    .h(px(26.))
                                    .px_2()
                                    .gap_1p5()
                                    .items_center()
                                    .text_sm()
                                    .text_color(fg)
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .size_4()
                                            .text_color(muted)
                                            .child(IconName::File),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(path.display().to_string()),
                                    )
                                    .child(
                                        div()
                                            .flex_shrink_0()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(count.to_string()),
                                    ),
                                Row::Match(ix) => {
                                    let m = &this.results.matches[*ix];
                                    // Trim the indentation, keeping the match's place.
                                    let trimmed = m.text.len() - m.text.trim_start().len();
                                    let shift = trimmed.min(m.range.start);
                                    let text = SharedString::from(m.text[shift..].to_string());
                                    let range = m.range.start - shift..m.range.end - shift;
                                    let style = HighlightStyle {
                                        background_color: Some(accent.opacity(0.25)),
                                        font_weight: Some(FontWeight::SEMIBOLD),
                                        ..Default::default()
                                    };
                                    let ix = *ix;
                                    h_flex()
                                        .id(("search-match", i))
                                        .h(px(24.))
                                        .pl(px(28.))
                                        .pr_2()
                                        .gap_2()
                                        .items_center()
                                        .rounded(px(6.))
                                        .hover(|s| s.bg(hover))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(32.))
                                                .text_xs()
                                                .text_color(muted)
                                                .child((m.line + 1).to_string()),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .truncate()
                                                .text_xs()
                                                .font_family(cx.theme().mono_font_family.clone())
                                                .child(
                                                    StyledText::new(text)
                                                        .with_highlights(vec![(range, style)]),
                                                ),
                                        )
                                        .press()
                                        .on_click(
                                            cx.listener(move |this, _, _, cx| this.open(ix, cx)),
                                        )
                                }
                            })
                            .collect()
                    }),
                )
                .track_scroll(&self.scroll)
                .flex_1()
                .px_1()
                .when(count == 0, |el| el.hidden()),
            )
    }
}
