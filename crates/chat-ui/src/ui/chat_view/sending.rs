//! Sending: messages, app commands, interrupts, and starting or opening a chat.

use super::*;

impl ChatView {
    // What the user does.

    /// Sends what's in the composer.
    pub fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).value().trim().to_string();
        if text.is_empty() && self.attachments.is_empty() {
            return;
        }
        // A waiting question takes typed text as the shown question's "Other" answer.
        if let Some(pending) = self
            .transcript
            .pending()
            .first()
            .filter(|p| p.request.tool_name == "AskUserQuestion")
            .cloned()
        {
            let step = self
                .question_step
                .get(&pending.request_id)
                .copied()
                .unwrap_or(0);
            if let Some(other) = self
                .other_boxes
                .get(&pending.request_id)
                .and_then(|b| b.get(step))
                .cloned()
            {
                other.update(cx, |o, cx| o.set_value(text, window, cx));
                self.other_typed(&pending.request_id, step, cx);
            }
            self.composer.update(cx, |c, cx| c.clean(window, cx));
            self.question_next(window, cx);
            return;
        }
        if self.attachments.is_empty() && self.run_app_command(&text, window, cx) {
            return;
        }
        if self.template.kind != AgentKind::Claude && self.attached.is_none() {
            let sid = self.session_id.get_or_insert_with(|| {
                let ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_millis();
                format!("bellona-{ms}")
            });
            history::append_bellona_session_message(&self.cwd, sid, "user", &text);
            self.refresh_sessions(cx);
        }
        let images: Vec<ImageData> = self.attachments.drain(..).map(|a| a.data).collect();
        self.composer.update(cx, |c, cx| c.clean(window, cx));
        self.send_text(text, images, cx);
    }

    /// Carries out the chat's own commands (`/clear`, `/model …`); `false` when `text`
    /// isn't one. They work the same for every agent and win over its own of the name.
    pub(super) fn run_app_command(
        &mut self,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((name, rest)) = slash_command(text) else {
            return false;
        };
        let has_models = self.capabilities().models && !self.models.is_empty();
        match name {
            "clear" if rest.is_empty() => {
                self.composer.update(cx, |c, cx| c.clean(window, cx));
                self.new_chat(window, cx);
                true
            }
            "model" if has_models && rest.is_empty() => {
                // Lists the models to pick from.
                self.composer.update(cx, |c, cx| {
                    c.set_value("/model ", window, cx);
                    c.focus(window, cx);
                });
                window.dispatch_action(Box::new(MoveToEnd), cx);
                self.command_ix = 0;
                cx.notify();
                true
            }
            "model" if has_models => {
                let wanted = rest.to_lowercase();
                let found = self
                    .models
                    .iter()
                    .find(|m| {
                        m.value.to_lowercase() == wanted || m.display_name.to_lowercase() == wanted
                    })
                    .map(|m| (m.value.clone(), m.display_name.clone()));
                self.composer.update(cx, |c, cx| c.clean(window, cx));
                match found {
                    Some((value, shown)) => {
                        self.set_model(&value, cx);
                        let shown = if shown.is_empty() { value } else { shown };
                        self.transcript
                            .push_notice(NoticeKind::Info, format!("Model: {shown}"));
                    }
                    None => self
                        .transcript
                        .push_notice(NoticeKind::Warning, format!("No model called \"{rest}\".")),
                }
                self.sync_scroller(cx);
                cx.notify();
                true
            }
            _ => false,
        }
    }

    /// Sends a message (as if typed).
    pub fn send_text(&mut self, text: String, images: Vec<ImageData>, cx: &mut Context<Self>) {
        let first = !self
            .transcript
            .entries()
            .iter()
            .any(|e| matches!(e, Entry::User { .. }));
        let caps = self.capabilities();
        let images = if images.is_empty() || caps.images {
            images
        } else {
            self.transcript.push_notice(
                NoticeKind::Warning,
                format!(
                    "{} doesn't take images: sending the text only.",
                    self.agent_name()
                ),
            );
            Vec::new()
        };
        let busy = self.transcript.is_busy();
        self.transcript.push_user(text.clone(), images.len());
        // A configured command or skill goes as its prompt; the typed text is shown.
        let text = self
            .extra
            .expand(&text, |name| self.commands.iter().any(|c| c.name == name))
            .unwrap_or(text);
        match self.process.clone() {
            // It takes one message at a time: this one goes when the turn ends.
            Some(_) if busy && !caps.queue_while_busy => self.held.push_back((text, images)),
            Some(process) => {
                if let Err(e) = process.send_user(&text, &images) {
                    self.transcript
                        .push_notice(NoticeKind::Error, format!("Couldn't send the message: {e}"));
                }
            }
            None => {
                self.queued.push((text, images));
                if !self.starting {
                    self.start(self.session_id.clone(), cx);
                }
            }
        }
        self.sync_scroller(cx);
        self.scroller.update(cx, |s, cx| s.scroll_to_end(cx));
        self.start_ticker(cx);
        if first {
            cx.emit(ChatEvent::TitleChanged);
        }
        cx.notify();
    }

    pub fn interrupt(&mut self, cx: &mut Context<Self>) {
        if !self.transcript.is_busy() {
            return;
        }
        if let Some(process) = &self.process {
            self.transcript.interrupting();
            drop(process.interrupt());
        }
        cx.notify();
    }

    pub fn new_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.stop_process();
        self.transcript = Transcript::new();
        self.session_id = None;
        self.resumed_session = false;
        self.toggled.clear();
        self.forget_questions();
        self.forget_going_back();
        self.changes.clear();
        self.mark_reported();
        self.context_usage = None;
        self.context_banner_dismissed = false;
        self.find = None;
        self.queued.clear();
        self.held.clear();
        self.scroller.update(cx, |s, cx| s.reset(0, cx));
        self.apply_defaults(cx);
        self.start(None, cx);
        self.focus_composer(window, cx);
        cx.emit(ChatEvent::TitleChanged);
        cx.notify();
    }

    /// Opens a saved session and continues it.
    pub fn open_session(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.session_id.as_deref() == Some(&id) && (self.process.is_some() || self.starting) {
            return;
        }
        self.stop_process();
        self.session_id = Some(id.clone());
        self.resumed_session = true;
        self.toggled.clear();
        self.forget_questions();
        self.forget_going_back();
        self.context_usage = None;
        self.context_banner_dismissed = false;
        self.find = None;
        self.queued.clear();
        let path = self
            .sessions
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.path.clone())
            .or_else(|| self.project_dir().map(|d| d.join(format!("{id}.jsonl"))));
        cx.spawn_in(window, async move |this, cx| {
            let events = match path {
                Some(path) => cx
                    .background_spawn(async move { history::load_events(&path) })
                    .await
                    .unwrap_or_default(),
                None => Vec::new(),
            };
            let _ = this.update_in(cx, |this, window, cx| {
                if this.session_id.as_deref() != Some(&id) {
                    return;
                }
                this.transcript = Transcript::from_history(events);
                this.mark_reported();
                let count = this.transcript.entries().len();
                this.scroller.update(cx, |s, cx| {
                    s.reset(count, cx);
                    s.scroll_to_end(cx);
                });
                this.start(Some(id), cx);
                this.refresh_changes(cx);
                this.focus_composer(window, cx);
                cx.emit(ChatEvent::TitleChanged);
                cx.notify();
            });
        })
        .detach();
    }
}
