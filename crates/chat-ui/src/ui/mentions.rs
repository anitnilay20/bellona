//! `@` mentions: typing `@` in the message box lists the project's files and folders,
//! narrowed as you type; Tab or Enter puts the picked path in.

use bellona_components::Pressable;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::chat_view::ChatView;
use crate::chat_core::files;

/// Rows in the list.
const SHOWN: usize = 8;

impl ChatView {
    /// The `@…` being typed at the cursor: where the `@` is and what follows it.
    fn typed_mention(&self, cx: &App) -> Option<(usize, String)> {
        let composer = self.composer.read(cx);
        files::mention_at(&composer.value(), composer.cursor())
    }

    /// Files matching the `@…` being typed (none when there isn't one).
    pub(crate) fn matching_files(&self, cx: &App) -> Vec<String> {
        let Some((_, typed)) = self.typed_mention(cx) else {
            return Vec::new();
        };
        files::matches(&self.project_files, &typed, SHOWN)
    }

    /// Lists the project's files again if the list is old (Claude makes files too).
    pub(crate) fn refresh_files(&mut self, cx: &mut Context<Self>) {
        if !self.environment.is_local()
            || self
                .files_loaded
                .is_some_and(|t| t.elapsed() < Duration::from_secs(10))
        {
            return;
        }
        self.files_loaded = Some(Instant::now());
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { files::list(&cwd) }).await;
            let _ = this.update(cx, |this, cx| {
                this.project_files = Arc::new(found);
                cx.notify();
            });
        })
        .detach();
    }

    /// Puts `path` in place of the `@…` being typed.
    pub(crate) fn complete_mention(
        &mut self,
        path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((at, _)) = self.typed_mention(cx) else {
            return;
        };
        let cursor = self.composer.read(cx).cursor();
        let text = self.composer.read(cx).value().to_string();
        let path = if path.contains(' ') {
            format!("\"{path}\"")
        } else {
            path.to_string()
        };
        let inserted = format!("@{path} ");
        let new_text = format!("{}{inserted}{}", &text[..at], &text[cursor..]);
        let end = at + inserted.len();
        self.composer.update(cx, |c, cx| {
            c.set_value(new_text, window, cx);
            c.set_selected_range(end..end, cx);
            c.focus(window, cx);
        });
        self.mention_ix = 0;
        self.highlight_composer(cx);
        cx.notify();
    }

    pub(crate) fn render_mentions(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let found = self.matching_files(cx);
        if found.is_empty() {
            return None;
        }
        let theme = cx.theme().clone();
        let selected = self.mention_ix.min(found.len() - 1);
        let mut list = v_flex()
            .id("mentions")
            .p_1()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.popover)
            .text_sm();
        for (i, path) in found.into_iter().enumerate() {
            let folder = path.ends_with('/');
            let trimmed = path.trim_end_matches('/');
            let (dir, name) = match trimmed.rsplit_once('/') {
                Some((d, n)) => (format!("{d}/"), n.to_string()),
                None => (String::new(), trimmed.to_string()),
            };
            let pick = path.clone();
            list = list.child(
                h_flex()
                    .id(("mention", i))
                    .test_support()
                    .aria_label(SharedString::from(path.clone()))
                    .px_2()
                    .py_1()
                    .gap_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(i == selected, |el| el.bg(theme.list_active))
                    .hover(|s| s.bg(theme.list_hover))
                    .child(
                        div()
                            .size_3p5()
                            .flex_none()
                            .text_color(theme.muted_foreground)
                            .child(if folder { Lucide::Folder } else { Lucide::File }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(if folder { format!("{name}/") } else { name }),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(dir),
                    )
                    .press()
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.complete_mention(&pick, window, cx)
                    })),
            );
        }
        Some(list.into_any_element())
    }
}
