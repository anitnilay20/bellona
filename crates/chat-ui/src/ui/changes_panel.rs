//! The Changes panel: every file Claude changed in this conversation, each compared with
//! how it was before, with Revert per file.

use bellona_components::DesignButton as _;
use bellona_components::Pressable;
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, IconName, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::chat_view::ChatView;
use crate::chat_core::changes::{self, Before, FileState};
use crate::chat_core::transcript::NoticeKind;

/// "Revert all" in the confirm state.
const ALL: &str = "\u{0}all";

impl ChatView {
    /// Works out the changed files again (after a turn, a rewind, a revert, opening a
    /// session), reading them off the main thread.
    pub(crate) fn refresh_changes(&mut self, cx: &mut Context<Self>) {
        let found = changes::collect(self.transcript.entries(), &self.cwd);
        let local = self.environment.is_local();
        let cwd = self.cwd.clone();
        self._changes_task = Some(cx.spawn(async move |this, cx| {
            let states = cx
                .background_spawn(async move {
                    if local {
                        changes::compare(found, &cwd, Some(&changes::read_file))
                    } else {
                        changes::compare(found, &cwd, None)
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.changes = states;
                cx.notify();
            });
        }));
    }

    pub fn toggle_changes(&mut self, cx: &mut Context<Self>) {
        self.show_changes = !self.show_changes;
        self.confirm_revert = None;
        if self.show_changes {
            self.refresh_changes(cx);
        }
        cx.notify();
    }

    /// How many files Claude changed in this conversation that still differ from before.
    pub fn changed_files(&self) -> usize {
        self.changes.iter().filter(|c| !c.unchanged).count()
    }

    /// Puts files back (all of them for `None`), after a second click to confirm.
    pub fn revert_files(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let key = path.clone().unwrap_or_else(|| ALL.to_string());
        if self.confirm_revert.as_deref() != Some(key.as_str()) {
            self.confirm_revert = Some(key);
            cx.notify();
            return;
        }
        self.confirm_revert = None;
        let targets: Vec<_> = self
            .changes
            .iter()
            .filter(|c| {
                !c.unchanged
                    && c.change.before != Before::Unknown
                    && path.as_ref().is_none_or(|p| &c.change.path == p)
            })
            .map(|c| c.change.clone())
            .collect();
        let mut reverted = Vec::new();
        for change in &targets {
            match changes::revert(change) {
                Ok(()) => reverted.push(crate::chat_core::tools::display_path(
                    &change.path,
                    &self.cwd,
                )),
                Err(e) => {
                    let name = crate::chat_core::tools::display_path(&change.path, &self.cwd);
                    self.transcript
                        .push_notice(NoticeKind::Error, format!("Couldn't revert {name}: {e}"));
                }
            }
        }
        if !reverted.is_empty() {
            let list = reverted
                .iter()
                .map(|r| format!("`{r}`"))
                .collect::<Vec<_>>()
                .join(", ");
            self.transcript.push_notice(
                NoticeKind::Info,
                format!("Reverted {list} to how it was before this conversation."),
            );
        }
        self.sync_scroller(cx);
        self.refresh_changes(cx);
        cx.notify();
    }

    pub(crate) fn render_changes(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let local = self.environment.is_local();
        let states: Vec<FileState> = self.changes.clone();
        let (added, removed) = states
            .iter()
            .filter(|s| !s.unchanged)
            .fold((0, 0), |(a, r), s| (a + s.added, r + s.removed));
        let changed = self.changed_files();
        let revertible = states
            .iter()
            .filter(|s| !s.unchanged && s.change.before != Before::Unknown)
            .count();
        let mut list = v_flex()
            .id("changes-list")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_2()
            .pb_3()
            .gap_1();
        if states.is_empty() {
            list = list.child(
                div()
                    .p_3()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child("Claude hasn't changed any files in this conversation."),
            );
        }
        for (i, state) in states.into_iter().enumerate() {
            let path = state.change.path.clone();
            let shown = crate::chat_core::tools::display_path(&path, &self.cwd);
            let (dir, name) = match shown.rsplit_once('/') {
                Some((d, n)) => (format!("{d}/"), n.to_string()),
                None => (String::new(), shown.clone()),
            };
            let key = format!("change-{path}");
            let open = self.is_open(&key, false);
            let confirming = self.confirm_revert.as_deref() == Some(path.as_str());
            let can_revert = local && !state.unchanged && state.change.before != Before::Unknown;
            let revert_label = match (&state.change.before, confirming) {
                (Before::Missing, true) => "Delete file?",
                (_, true) => "Revert?",
                _ => "Revert",
            };
            let tooltip = if !local {
                "Revert works for sessions on this computer".to_string()
            } else if state.change.before == Before::Unknown {
                "Claude Code didn't say what this file was before".to_string()
            } else if state.change.before == Before::Missing {
                "Claude made this file: reverting deletes it".to_string()
            } else {
                "Put this file back as it was before this conversation".to_string()
            };
            let header = h_flex()
                .id(("change-row", i))
                .test_support()
                .px_2()
                .py_1()
                .gap_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|s| s.bg(theme.muted.opacity(0.5)))
                .child(
                    div()
                        .size_3()
                        .text_color(theme.muted_foreground)
                        .child(if open {
                            Lucide::ChevronDown
                        } else {
                            Lucide::ChevronRight
                        }),
                )
                .child(
                    div()
                        .size_3p5()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(if state.change.before == Before::Missing {
                            Lucide::FilePlus
                        } else {
                            Lucide::FilePen
                        }),
                )
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .text_sm()
                        .child(
                            div()
                                .truncate()
                                .text_color(theme.muted_foreground)
                                .child(dir),
                        )
                        .child(
                            div()
                                .flex_none()
                                .when(state.unchanged, |el| {
                                    el.line_through().text_color(theme.muted_foreground)
                                })
                                .child(name),
                        ),
                )
                .when(state.unchanged, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child("reverted"),
                    )
                })
                .when(!state.unchanged, |el| {
                    el.child(
                        div()
                            .text_xs()
                            .text_color(theme.success)
                            .child(format!("+{}", state.added)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.danger)
                            .child(format!("−{}", state.removed)),
                    )
                })
                .when(
                    self.file_links && self.cwd.join(&state.change.path).exists(),
                    |el| {
                        let path = self.cwd.join(&state.change.path);
                        el.child(
                            bellona_components::IconButton::new(
                                ("open-file", i),
                                Lucide::ExternalLink,
                                "Open in the editor",
                            )
                            .icon_size(px(14.))
                            .on_click(cx.listener(
                                move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.open_file(path.clone(), None, cx);
                                },
                            )),
                        )
                    },
                )
                .child(
                    Button::new(("revert-file", i))
                        .sm()
                        .map(|b| if confirming { b.danger() } else { b.ghost() })
                        .label(revert_label)
                        .tooltip(tooltip)
                        .disabled(!can_revert)
                        .cursor_pointer()
                        .on_click(cx.listener({
                            let path = path.clone();
                            move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.revert_files(Some(path.clone()), cx);
                            }
                        })),
                )
                .press()
                .on_click(cx.listener({
                    let key = key.clone();
                    move |this, _, _, cx| this.toggle(&key, cx)
                }));
            let mut item = v_flex().child(header);
            if open && !state.diff.is_empty() {
                item = item.child(div().pl_6().pr_1().child(self.render_diff(
                    &state.diff,
                    &key,
                    cx,
                )));
            }
            list = list.child(item);
        }
        let confirming_all = self.confirm_revert.as_deref() == Some(ALL);
        v_flex()
            .id("changes-panel")
            .w(px(440.))
            .flex_none()
            .h_full()
            .bg(theme.sidebar)
            .border_l_1()
            .border_color(theme.sidebar_border)
            .child(
                h_flex()
                    .px_3()
                    .py_2()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted_foreground)
                            .child("CHANGES"),
                    )
                    .when(changed > 0, |el| {
                        el.child(div().text_xs().text_color(theme.muted_foreground).child(
                            if changed == 1 {
                                "1 file".to_string()
                            } else {
                                format!("{changed} files")
                            },
                        ))
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.success)
                                .child(format!("+{added}")),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(theme.danger)
                                .child(format!("−{removed}")),
                        )
                    })
                    .child(div().flex_1())
                    .when(revertible > 1 && local, |el| {
                        el.child(
                            Button::new("revert-all")
                                .sm()
                                .map(|b| {
                                    if confirming_all {
                                        b.danger()
                                    } else {
                                        b.ghost()
                                    }
                                })
                                .label(if confirming_all {
                                    "Revert all?"
                                } else {
                                    "Revert all"
                                })
                                .tooltip("Put every file back as it was before this conversation")
                                .cursor_pointer()
                                .on_click(
                                    cx.listener(|this, _, _, cx| this.revert_files(None, cx)),
                                ),
                        )
                    })
                    .child(
                        bellona_components::IconButton::new(
                            "changes-refresh",
                            Lucide::RefreshCw,
                            "Compare again",
                        )
                        .icon_size(px(14.))
                        .on_click(cx.listener(|this, _, _, cx| this.refresh_changes(cx))),
                    )
                    .child(
                        bellona_components::IconButton::new(
                            "changes-close",
                            IconName::Close,
                            "Close",
                        )
                        .icon_size(px(14.))
                        .on_click(cx.listener(|this, _, _, cx| this.toggle_changes(cx))),
                    ),
            )
            .child(list)
            .into_any_element()
    }
}
