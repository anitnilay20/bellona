//! A feed post on the board: a task the agents post about that no quest stands for. Like
//! the quest card (`s1`, radius 12, no stroke): who posted it with its status tag, the
//! task (two lines), the latest post's first line, and how many updates its thread has.
//! It opens the thread in the Live feed.

use bellona_components::Pressable;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    derive::Token,
    record::{BoardPost, FeedStatus},
};

use super::{CoordinatorAvatar, Handler, mono_chip, pill, theme};

#[derive(IntoElement)]
pub struct PostCard {
    id: SharedString,
    task: String,
    text: String,
    author: Option<String>,
    status: FeedStatus,
    updates: usize,
    project: Option<String>,
    on_click: Option<Handler>,
}

impl PostCard {
    pub fn new(p: &BoardPost) -> Self {
        Self {
            id: format!("post-card-{}", p.id).into(),
            task: p.task.clone(),
            text: p.text.clone(),
            author: p.author.clone(),
            status: p.status,
            updates: p.updates,
            project: None,
            on_click: None,
        }
    }

    /// Shows its project (the board spans several projects).
    pub fn project(mut self, project: Option<String>) -> Self {
        self.project = project;
        self
    }

    pub fn on_click(mut self, f: Handler) -> Self {
        self.on_click = Some(f);
        self
    }
}

/// Its status tag: only what needs an eye, else the status itself, quiet.
fn tag(status: FeedStatus) -> (&'static str, Token) {
    match status {
        FeedStatus::Blocked => ("Blocked", Token::Bad),
        FeedStatus::NeedsYou => ("Needs you", Token::Warn),
        FeedStatus::Done => ("Done", Token::Ok),
        other => (other.as_str(), Token::MutedForeground),
    }
}

impl RenderOnce for PostCard {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = theme(cx);
        let (label, tone) = tag(self.status);
        let done = matches!(self.status, FeedStatus::Done | FeedStatus::Closed);
        v_flex()
            .id(self.id)
            .gap_1p5()
            .px(px(14.))
            .py(px(12.))
            .rounded(px(12.))
            .bg(theme.sidebar)
            .when(done, |el| el.opacity(0.7))
            .when_some(self.on_click, |el, f| {
                el.relative()
                    .press()
                    .hover(|s| s.bg(theme.secondary).top(px(-2.)).shadow_md())
                    .on_click(move |_, w, cx| f(w, cx))
            })
            .child(
                h_flex()
                    .gap_1p5()
                    .items_center()
                    .min_w_0()
                    .children(
                        self.author
                            .clone()
                            .map(|c| CoordinatorAvatar::new(c, px(16.))),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(11.))
                            .text_color(theme.muted_foreground)
                            .child(self.author.unwrap_or_else(|| crate::words::words().captain)),
                    )
                    .when_some(self.project, |el, project| {
                        el.child(
                            mono_chip(project, &theme)
                                .flex_shrink(1.)
                                .min_w_0()
                                .overflow_hidden()
                                .text_ellipsis(),
                        )
                    })
                    .child(div().flex_1().min_w(px(4.)))
                    .child(pill(label, tone, &theme)),
            )
            .child(
                div()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .text_ellipsis()
                    .child(self.task),
            )
            .when(!self.text.is_empty(), |el| {
                el.child(
                    div()
                        .text_size(px(11.5))
                        .text_color(theme.muted_foreground)
                        .line_clamp(2)
                        .text_ellipsis()
                        .child(self.text),
                )
            })
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(theme.muted_foreground)
                    .child(match self.updates {
                        1 => "feed post".to_string(),
                        n => format!("feed post · {n} updates"),
                    }),
            )
    }
}
