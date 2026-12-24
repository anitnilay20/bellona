//! Going back: editing a sent message, and rewinding the conversation (and the files
//! Claude changed) to before a message.
//!
//! Both use Claude Code's own checkpoints, in the running process: `rewind_files` puts
//! files back as they were before a user message, and `rewind_conversation` removes that
//! message and everything after it. Messages get their ids from Claude Code echoing them
//! (`--replay-user-messages`), or from the saved session.

use bellona_components::DesignButton as _;
use std::sync::Arc;
use std::time::Duration;

use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::clipboard::Clipboard;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::{ActiveTheme as _, Disableable as _, Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::Value;

use super::chat_view::ChatView;
use super::entries::markdown;
use crate::chat_core::Agent;
use crate::chat_core::transcript::{Entry, NoticeKind};

/// Which files going back would change, as Claude Code reports it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FilesPreview {
    pub can_rewind: bool,
    pub files: Vec<String>,
    pub insertions: u64,
    pub deletions: u64,
    /// Why files can't go back.
    pub error: Option<String>,
}

impl FilesPreview {
    pub fn parse(reply: &Value) -> Self {
        Self {
            can_rewind: reply
                .get("canRewind")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            files: reply
                .get("filesChanged")
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(|f| f.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            insertions: reply.get("insertions").and_then(Value::as_u64).unwrap_or(0),
            deletions: reply.get("deletions").and_then(Value::as_u64).unwrap_or(0),
            error: reply
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string),
        }
    }

    /// Whether there are file changes to undo.
    pub fn has_changes(&self) -> bool {
        self.can_rewind && !self.files.is_empty()
    }
}

/// A sent message being edited.
pub(crate) struct Editing {
    pub ix: usize,
    pub input: Entity<TextareaState>,
    /// Files that sending would put back (`None` while asking).
    pub preview: Option<FilesPreview>,
    /// Undo Claude's file changes since the message, too.
    pub undo_files: bool,
}

/// "Rewind to here?", under a message.
pub(crate) struct RewindPrompt {
    pub ix: usize,
    pub preview: Option<FilesPreview>,
}

/// What happens once the conversation went back.
enum After {
    /// The message's text goes back in the composer.
    Prefill,
    /// Send this instead of the message.
    Send(String),
}

impl ChatView {
    /// The id of the user message at `ix`.
    pub(crate) fn message_uuid(&self, ix: usize) -> Option<String> {
        match self.transcript.entries().get(ix) {
            Some(Entry::User { uuid, .. }) => uuid.clone(),
            _ => None,
        }
    }

    /// Whether going back is possible now: a local or SSH session, idle, and nothing
    /// else rewinding.
    pub(crate) fn can_rewind(&self) -> bool {
        !self.transcript.is_busy()
            && !self.rewinding
            && self.environment != crate::chat_core::Environment::Cloud
    }

    /// The running process, starting it (continuing the session) if it stopped.
    async fn running_process(this: &WeakEntity<Self>, cx: &mut AsyncApp) -> Option<Arc<dyn Agent>> {
        let _ = this.update(cx, |this, cx| {
            if this.process.is_none() && !this.starting {
                this.start(this.session_id.clone(), cx);
            }
        });
        for _ in 0..200 {
            match this.update(cx, |this, _| (this.process.clone(), this.starting)) {
                Ok((Some(p), _)) => return Some(p),
                Ok((None, true)) => {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await
                }
                _ => return None,
            }
        }
        None
    }

    /// Asks Claude Code which files going back to message `ix` would change.
    fn fetch_preview(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(uuid) = self.message_uuid(ix) else {
            return;
        };
        cx.spawn(async move |this, cx| {
            let Some(process) = Self::running_process(&this, cx).await else {
                return;
            };
            let preview = match process.rewind_files(&uuid, true).await {
                Ok(Ok(reply)) => FilesPreview::parse(&reply),
                Ok(Err(e)) => FilesPreview {
                    error: Some(e),
                    ..Default::default()
                },
                Err(_) => return,
            };
            let _ = this.update(cx, |this, cx| {
                if let Some(e) = this.editing.as_mut().filter(|e| e.ix == ix) {
                    e.undo_files = preview.has_changes();
                    e.preview = Some(preview.clone());
                }
                if let Some(p) = this.rewind_prompt.as_mut().filter(|p| p.ix == ix) {
                    p.preview = Some(preview);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Turns message `ix` into a box for changing it.
    pub fn edit_message(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        if !self.capabilities().rewind {
            return;
        }
        let Some(Entry::User { text, .. }) = self.transcript.entries().get(ix).cloned() else {
            return;
        };
        let input = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .submit_on_enter(true)
                .default_value(text)
        });
        cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter {
                shift: false,
                secondary: false,
            } = event
            {
                this.send_edit(window, cx);
            }
        })
        .detach();
        input.update(cx, |i, cx| i.focus(window, cx));
        self.rewind_prompt = None;
        self.editing = Some(Editing {
            ix,
            input,
            preview: None,
            undo_files: false,
        });
        self.fetch_preview(ix, cx);
        self.remeasure_from(ix, cx);
    }

    pub fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(e) = self.editing.take() {
            self.remeasure_from(e.ix, cx);
        }
        self.focus_composer(window, cx);
    }

    /// Sends the edited message: the conversation (and, if chosen, the files) go back to
    /// before the original, then the new text is sent.
    pub fn send_edit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.as_ref() else {
            return;
        };
        let text = editing.input.read(cx).value().trim().to_string();
        if text.is_empty() || !self.can_rewind() {
            return;
        }
        let (ix, undo) = (editing.ix, editing.undo_files);
        self.go_back(ix, undo, After::Send(text), cx);
    }

    /// Shows "Rewind to here?" under message `ix`.
    pub fn ask_rewind(&mut self, ix: usize, cx: &mut Context<Self>) {
        if !self.capabilities().rewind {
            return;
        }
        self.editing = None;
        self.rewind_prompt = Some(RewindPrompt { ix, preview: None });
        self.fetch_preview(ix, cx);
        self.remeasure_from(ix, cx);
    }

    pub fn cancel_rewind(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = self.rewind_prompt.take() {
            self.remeasure_from(p.ix, cx);
        }
    }

    /// Goes back to before message `ix`, undoing Claude's file changes since then when
    /// `undo_files`. The message's text goes back in the composer.
    pub fn rewind_to(&mut self, ix: usize, undo_files: bool, cx: &mut Context<Self>) {
        if self.can_rewind() {
            self.go_back(ix, undo_files, After::Prefill, cx);
        }
    }

    fn go_back(&mut self, ix: usize, undo_files: bool, after: After, cx: &mut Context<Self>) {
        let Some(uuid) = self.message_uuid(ix) else {
            return;
        };
        self.rewinding = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let fail = |this: &WeakEntity<Self>, cx: &mut AsyncApp, text: String| {
                let _ = this.update(cx, |this, cx| {
                    this.rewinding = false;
                    this.transcript.push_notice(NoticeKind::Error, text);
                    this.sync_scroller(cx);
                    cx.notify();
                });
            };
            let Some(process) = Self::running_process(&this, cx).await else {
                return fail(
                    &this,
                    cx,
                    "Couldn't go back: Claude Code isn't running.".into(),
                );
            };
            if undo_files {
                match process.rewind_files(&uuid, false).await {
                    Ok(Ok(reply))
                        if reply.get("canRewind").and_then(Value::as_bool) != Some(false) => {}
                    Ok(Ok(reply)) => {
                        let why = reply
                            .get("error")
                            .and_then(Value::as_str)
                            .unwrap_or("Claude Code has no copy of them");
                        return fail(
                            &this,
                            cx,
                            format!("Couldn't put the files back: {why}. Nothing was changed."),
                        );
                    }
                    Ok(Err(e)) => {
                        return fail(
                            &this,
                            cx,
                            format!("Couldn't put the files back: {e}. Nothing was changed."),
                        );
                    }
                    Err(_) => {
                        return fail(
                            &this,
                            cx,
                            "Claude Code stopped while putting the files back.".into(),
                        );
                    }
                }
            }
            let reply = match process.rewind_conversation(&uuid).await {
                Ok(Ok(reply)) => reply,
                Ok(Err(e)) => {
                    let files = if undo_files {
                        " The files were put back, though."
                    } else {
                        ""
                    };
                    return fail(
                        &this,
                        cx,
                        format!("Couldn't go back in the conversation: {e}.{files}"),
                    );
                }
                Err(_) => return fail(&this, cx, "Claude Code stopped while going back.".into()),
            };
            let prefill = reply
                .get("prefillText")
                .and_then(Value::as_str)
                .map(str::to_string);
            let _ = this.update_in(cx, |this, window, cx| {
                let original = match this.transcript.entries().get(ix) {
                    Some(Entry::User { text, .. }) => text.clone(),
                    _ => String::new(),
                };
                this.rewinding = false;
                this.editing = None;
                this.rewind_prompt = None;
                this.transcript.truncate(ix);
                this.forget_questions();
                this.sync_scroller(cx);
                this.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
                this.refresh_changes(cx);
                this.refresh_context(cx);
                match after {
                    After::Prefill => {
                        let text = prefill.unwrap_or(original);
                        this.composer.update(cx, |c, cx| {
                            c.set_value(text, window, cx);
                            c.focus(window, cx);
                        });
                        this.highlight_composer(cx);
                    }
                    After::Send(text) => this.send_text(text, Vec::new(), cx),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Rows from `ix` on changed height.
    fn remeasure_from(&mut self, ix: usize, cx: &mut Context<Self>) {
        let count = self.transcript.entries().len();
        if ix < count {
            self.scroller
                .update(cx, |s, cx| s.remeasure_items(ix..count, cx));
        }
        cx.notify();
    }

    // Drawing.

    /// A message the user sent: the bubble, with Copy, Edit and Rewind on hover; or the
    /// box for editing it.
    pub(crate) fn render_user(
        &mut self,
        text: &str,
        images: usize,
        ix: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        if let Some(editing) = self.editing.as_ref().filter(|e| e.ix == ix) {
            return self.render_editing(
                editing.input.clone(),
                editing.preview.clone(),
                editing.undo_files,
                cx,
            );
        }
        let has_id = self.message_uuid(ix).is_some();
        let ready = self.can_rewind() && has_id;
        let why_not = if !has_id {
            "Claude Code hasn't given this message an id yet"
        } else if self.environment == crate::chat_core::Environment::Cloud {
            "Not available for cloud sessions"
        } else {
            "Wait until the agent is done"
        };
        let group: SharedString = format!("user-{ix}").into();
        let bubble = v_flex()
            .max_w(relative(0.85))
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(theme.secondary)
            .text_color(theme.secondary_foreground)
            .gap_1()
            .when(images > 0, |el| {
                el.child(
                    h_flex()
                        .gap_1()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(div().size_3().child(Lucide::Image))
                        .child(if images == 1 {
                            "1 image".to_string()
                        } else {
                            format!("{images} images")
                        }),
                )
            })
            .when(!text.is_empty(), |el| {
                el.child(markdown(("user", ix), text, false))
            });
        let prompt_open = self.rewind_prompt.as_ref().is_some_and(|p| p.ix == ix);
        let actions = h_flex()
            .gap_0p5()
            .when(!prompt_open, |el| {
                el.opacity(0.).group_hover(group.clone(), |s| s.opacity(1.))
            })
            .child(
                Clipboard::new(("copy-user", ix))
                    .value(text.to_string())
                    .tooltip("Copy"),
            )
            .when(self.capabilities().rewind, |el| {
                el.child(
                    Button::new(("edit-user", ix))
                        .icon_sm()
                        .dim()
                        .ghost()
                        .icon(Lucide::Pencil)
                        .tooltip(if ready { "Edit and resend" } else { why_not })
                        .disabled(!ready)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.edit_message(ix, window, cx)
                        })),
                )
                .child(
                    Button::new(("rewind-user", ix))
                        .icon_sm()
                        .dim()
                        .ghost()
                        .icon(Lucide::RotateCcw)
                        .tooltip(if ready {
                            "Rewind to before this message"
                        } else {
                            why_not
                        })
                        .disabled(!ready)
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| this.ask_rewind(ix, cx))),
                )
            });
        v_flex()
            .id(("user-row", ix))
            .group(group)
            .w_full()
            .items_end()
            .pt_4()
            .pb_1()
            .gap_0p5()
            .child(bubble)
            .child(actions)
            .when_some(
                self.rewind_prompt
                    .as_ref()
                    .filter(|p| p.ix == ix)
                    .map(|p| p.preview.clone()),
                |el, preview| el.child(self.render_rewind_prompt(ix, preview, cx)),
            )
            .into_any_element()
    }

    fn render_editing(
        &mut self,
        input: Entity<TextareaState>,
        preview: Option<FilesPreview>,
        undo: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let busy = self.rewinding;
        let files_line = match &preview {
            None => Some(
                div()
                    .child("Checking which files changed since…")
                    .into_any_element(),
            ),
            Some(p) if p.has_changes() => Some(
                Checkbox::new("edit-undo-files")
                    .small()
                    .checked(undo)
                    .label(format!(
                        "Also undo Claude's changes to {} since then (+{} −{})",
                        files_label(&p.files, &self.cwd),
                        p.insertions,
                        p.deletions
                    ))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, checked: &bool, _, cx| {
                        if let Some(e) = this.editing.as_mut() {
                            e.undo_files = *checked;
                        }
                        cx.notify();
                    }))
                    .into_any_element(),
            ),
            Some(_) => None,
        };
        h_flex()
            .w_full()
            .justify_end()
            .pt_4()
            .pb_2()
            .child(
                v_flex()
                    .id("editing")
                    .w(relative(0.85))
                    .p_2()
                    .gap_2()
                    .rounded_lg()
                    .border_1()
                    .border_color(theme.primary.opacity(0.6))
                    .bg(theme.secondary)
                    .child(Textarea::new(&input).appearance(false))
                    .child(div().text_xs().text_color(theme.muted_foreground).child(
                        "Sending goes back to this point: Claude's replies after it are removed.",
                    ))
                    .when_some(files_line, |el, line| {
                        el.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(line),
                        )
                    })
                    .child(
                        h_flex()
                            .gap_1()
                            .justify_end()
                            .child(
                                Button::new("edit-cancel")
                                    .sm()
                                    .quiet()
                                    .ghost()
                                    .label("Cancel")
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.cancel_edit(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("edit-send")
                                    .sm()
                                    .strong()
                                    .primary()
                                    .label(if busy { "Going back…" } else { "Send" })
                                    .disabled(busy || !self.can_rewind())
                                    .cursor_pointer()
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.send_edit(window, cx)
                                    })),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_rewind_prompt(
        &mut self,
        ix: usize,
        preview: Option<FilesPreview>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let busy = self.rewinding;
        let (detail, can_files) = match &preview {
            None => ("Checking which files changed since…".to_string(), false),
            Some(p) if p.has_changes() => (
                format!(
                    "Claude's changes to {} since then (+{} −{}) are undone too.",
                    files_label(&p.files, &self.cwd),
                    p.insertions,
                    p.deletions
                ),
                true,
            ),
            Some(p) if p.can_rewind => (
                "Claude hasn't changed any files since then.".to_string(),
                false,
            ),
            Some(p) => (
                format!(
                    "Files can't be put back: {}.",
                    p.error
                        .clone()
                        .unwrap_or_else(|| "Claude Code has no copy of them".into())
                ),
                false,
            ),
        };
        v_flex()
            .id("rewind-prompt")
            .w(relative(0.85))
            .p_3()
            .gap_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.warning.opacity(0.6))
            .bg(theme.popover)
            .child(h_flex().gap_2().text_sm().font_weight(FontWeight::MEDIUM).child(div().size_4().text_color(theme.warning).child(Lucide::RotateCcw)).child("Rewind to before this message?"))
            .child(div().text_xs().text_color(theme.muted_foreground).child("This message and everything after it are removed; its text goes back in the message box."))
            .child(div().text_xs().text_color(theme.muted_foreground).child(detail))
            .child(
                h_flex()
                    .gap_1()
                    .justify_end()
                    .child(Button::new("rewind-cancel").sm().quiet().ghost().label("Cancel").on_click(cx.listener(|this, _, _, cx| this.cancel_rewind(cx))))
                    .when(can_files, |el| {
                        el.child(
                            Button::new("rewind-chat-only").sm()
                                .label("Keep files, rewind chat")
                                .disabled(busy)
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _, _, cx| this.rewind_to(ix, false, cx))),
                        )
                    })
                    .child(
                        Button::new("rewind-confirm").sm()
                            .danger()
                            .label(if busy { "Going back…" } else { "Rewind" })
                            .disabled(busy || preview.is_none())
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.rewind_to(ix, can_files, cx))),
                    ),
            )
            .into_any_element()
    }
}

/// "a.txt", "a.txt and b.rs", "a.txt and 3 other files".
fn files_label(files: &[String], cwd: &std::path::Path) -> String {
    let name = |f: &String| crate::chat_core::tools::display_path(f, cwd);
    match files {
        [] => "no files".into(),
        [a] => name(a),
        [a, b] => format!("{} and {}", name(a), name(b)),
        [a, rest @ ..] => format!("{} and {} other files", name(a), rest.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::{FilesPreview, files_label};

    #[test]
    fn reads_previews() {
        let p = FilesPreview::parse(
            &serde_json::json!({"canRewind": true, "filesChanged": ["/p/a.txt"], "insertions": 1, "deletions": 2}),
        );
        assert!(p.has_changes());
        assert_eq!((p.insertions, p.deletions), (1, 2));
        let p =
            FilesPreview::parse(&serde_json::json!({"canRewind": false, "error": "No checkpoint"}));
        assert!(!p.has_changes());
        assert_eq!(p.error.as_deref(), Some("No checkpoint"));
        let cwd = std::path::Path::new("/p");
        assert_eq!(
            files_label(&["/p/a".into(), "/p/b".into(), "/p/c".into()], cwd),
            "a and 2 other files"
        );
    }
}
