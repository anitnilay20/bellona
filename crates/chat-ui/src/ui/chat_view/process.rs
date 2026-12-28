//! The agent process behind a chat: starting and stopping it, the queue, its
//! initialize answer, and applying each batch of its updates.

use super::*;

impl ChatView {
    // The process.

    /// Starts Claude Code (continuing `resume`), replacing a running process.
    pub(crate) fn start(&mut self, resume: Option<String>, cx: &mut Context<Self>) {
        self.stop_process();
        let mut options = self.template.clone();
        options.cwd = self.cwd.clone();
        options.resume = resume;
        options.model = self.model.clone().filter(|m| m != "default");
        options.effort = self.effort.clone();
        options.permission_mode = Some(self.mode.clone());
        options.environment = self.environment.clone();
        options.add_dirs = self.add_dirs.clone();
        options.cloud_description = self.cloud_description.clone();
        options.fork = std::mem::take(&mut self.fork_next);
        // Its folders may have new skills: read them again with each start.
        self.extra = ExtraCommands::load(&options);
        self.restart_pending = false;
        self.banner = None;
        self.generation += 1;
        let generation = self.generation;
        self.starting = true;
        self.startup_error = None;
        self.stderr.clear();
        cx.notify();
        let connect = self.attached.as_ref().map(|a| a.connect.clone());
        self._pump = Some(cx.spawn(async move |this, cx| {
            // Finding `claude` may run the login shell: off the main thread.
            let spawned = cx
                .background_spawn(async move {
                    match connect {
                        Some(connect) => connect(),
                        None => agent::spawn(&options),
                    }
                })
                .await;
            let mut events = match spawned {
                Ok((process, events)) => {
                    let init = process.initialize();
                    let ok = this.update(cx, |this, cx| {
                        if this.generation != generation {
                            return false;
                        }
                        this.process = Some(process);
                        this.starting = false;
                        this.flush_queue(cx);
                        cx.notify();
                        true
                    });
                    if !matches!(ok, Ok(true)) {
                        return;
                    }
                    let weak = this.clone();
                    cx.spawn(async move |cx| {
                        if let Ok(Ok(reply)) = init.await {
                            let _ = weak.update(cx, |this, cx| {
                                this.apply_initialize(&reply, cx);
                                this.refresh_mcp(0, cx);
                                if this
                                    .transcript
                                    .entries()
                                    .iter()
                                    .any(|e| matches!(e, Entry::User { .. }))
                                {
                                    this.refresh_context(cx);
                                }
                            });
                        }
                    })
                    .detach();
                    events
                }
                Err(e) => {
                    let _ = this.update(cx, |this, cx| {
                        if this.generation == generation {
                            this.starting = false;
                            this.startup_error = Some(format!("{e:#}"));
                            cx.notify();
                        }
                    });
                    return;
                }
            };
            while let Some(first) = events.next().await {
                let mut batch = vec![first];
                while batch.len() < 512 {
                    match events.try_recv() {
                        Ok(e) => batch.push(e),
                        _ => break,
                    }
                }
                if this
                    .update(cx, |this, cx| this.handle_batch(generation, batch, cx))
                    .is_err()
                {
                    break;
                }
            }
        }));
    }

    pub(super) fn stop_process(&mut self) {
        if let Some(process) = self.process.take() {
            self.stopping = true;
            process.kill();
        }
        self._pump = None;
        self.transcript.process_ended();
        self.starting = false;
    }

    pub(super) fn flush_queue(&mut self, cx: &mut Context<Self>) {
        let Some(process) = self.process.clone() else {
            return;
        };
        for (text, images) in std::mem::take(&mut self.queued) {
            if let Err(e) = process.send_user(&text, &images) {
                self.transcript
                    .push_notice(NoticeKind::Error, format!("Couldn't send the message: {e}"));
            }
        }
        self.sync_scroller(cx);
    }

    pub(super) fn apply_initialize(&mut self, reply: &Value, cx: &mut Context<Self>) {
        let get = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let parsed = parse_initialize_models(reply);
        if !parsed.is_empty() {
            save_cached_provider_models(&self.template, &parsed);
            if let Some(active_id) = &self.active_provider_id
                && let Some(prov) = self
                    .available_providers
                    .iter_mut()
                    .find(|p| &p.id == active_id)
            {
                prov.models = parsed.clone();
            }
            self.models = parsed;
        }
        if let Some(commands) = reply.get("commands").and_then(Value::as_array) {
            self.commands = commands
                .iter()
                .map(|c| CommandInfo {
                    name: get(c, "name"),
                    description: get(c, "description"),
                    argument_hint: get(c, "argumentHint"),
                    kind: CommandKind::Agent,
                })
                .filter(|c| !c.name.is_empty())
                .collect();
            self.commands.sort_by(|a, b| a.name.cmp(&b.name));
        }
        cx.notify();
    }

    pub(super) fn handle_batch(
        &mut self,
        generation: u64,
        batch: Vec<AgentUpdate>,
        cx: &mut Context<Self>,
    ) {
        if generation != self.generation {
            return;
        }
        let mut title_changed = false;
        let mut refresh_changes = false;
        let mut finished: Option<bool> = None;
        for event in batch {
            match event {
                AgentUpdate::Event(event) => {
                    match &event {
                        // An attached agent went on after it stopped (picked up again
                        // once signed in, say): what the banner said no longer holds.
                        AgentEvent::MessageStart { .. }
                            if self.attached.is_some() && self.banner.is_some() =>
                        {
                            self.banner = None;
                        }
                        AgentEvent::RateLimit(info) => {
                            cx.emit(ChatEvent::UsageLimit(info.clone()));
                        }
                        AgentEvent::Commands(commands) => {
                            self.commands = commands
                                .iter()
                                .map(|c| CommandInfo {
                                    name: c.name.clone(),
                                    description: c.description.clone(),
                                    argument_hint: c.argument_hint.clone(),
                                    kind: CommandKind::Agent,
                                })
                                .collect();
                            self.commands.sort_by(|a, b| a.name.cmp(&b.name));
                        }
                        AgentEvent::SessionStarted(init) if !init.session_id.is_empty() => {
                            if !init.mcp_servers.is_empty() {
                                self.mcp = init
                                    .mcp_servers
                                    .iter()
                                    .map(|(name, status)| McpServer {
                                        name: name.clone(),
                                        status: status.clone(),
                                        scope: self
                                            .mcp
                                            .iter()
                                            .find(|m| &m.name == name)
                                            .map(|m| m.scope.clone())
                                            .unwrap_or_default(),
                                    })
                                    .collect();
                            }
                            if self.session_id.as_deref() != Some(&init.session_id) {
                                self.session_id = Some(init.session_id.clone());
                                title_changed = true;
                            }
                        }
                        AgentEvent::TurnEnd(result) => {
                            self.turn_started = None;
                            if self.template.kind != AgentKind::Claude
                                && self.attached.is_none()
                                && let Some(sid) = self.session_id.clone()
                            {
                                let reply_text = result
                                    .result
                                    .clone()
                                    .filter(|s| !s.trim().is_empty())
                                    .unwrap_or_default();
                                if !reply_text.is_empty() {
                                    history::append_bellona_session_message(
                                        &self.cwd,
                                        &sid,
                                        "assistant",
                                        &reply_text,
                                    );
                                }
                            }
                            self.refresh_sessions(cx);
                            refresh_changes = true;
                            if result.is_error
                                && result
                                    .result
                                    .as_deref()
                                    .is_some_and(super::super::context::means_signed_out)
                            {
                                self.banner = Some(super::super::context::Banner::SignedOut);
                            }
                            finished = Some(result.is_error);
                        }
                        AgentEvent::Permission { request, .. } => {
                            let (title, body) = match request.tool_name.as_str() {
                                "AskUserQuestion" => (
                                    format!("{} has a question", self.agent_name()),
                                    Self::questions(&request.input)
                                        .first()
                                        .and_then(|q| {
                                            q.get("question")?.as_str().map(str::to_string)
                                        })
                                        .unwrap_or_default(),
                                ),
                                "ExitPlanMode" => (
                                    format!("{} has a plan for you to review", self.agent_name()),
                                    String::new(),
                                ),
                                name => (format!("{} needs your OK", self.agent_name()), {
                                    let t = crate::chat_core::tools::summarize(
                                        name,
                                        &request.input,
                                        &self.cwd,
                                        false,
                                    );
                                    format!("{} {}", t.verb, t.subject)
                                }),
                            };
                            self.call_attention(&title, &body);
                        }
                        _ => {}
                    }
                    // An attached agent's own messages from the user are the user's.
                    if let Some(text) = self.attached.as_ref().and(sent_by_user(&event)) {
                        self.transcript.push_user_sent(text);
                        continue;
                    }
                    self.transcript.apply(event);
                }
                AgentUpdate::Stderr(line) => {
                    self.stderr.push_back(line);
                    while self.stderr.len() > 12 {
                        self.stderr.pop_front();
                    }
                }
                AgentUpdate::Exited(code) => {
                    self.process = None;
                    let was_busy = self.transcript.is_busy();
                    self.transcript.process_ended();
                    self.turn_started = None;
                    if !std::mem::take(&mut self.stopping) {
                        let name = self.agent_name();
                        let mut text = match code {
                            Some(0) if !was_busy => format!("{name} stopped."),
                            Some(code) => format!("{name} stopped (exit code {code})."),
                            None => format!("{name} stopped."),
                        };
                        if !self.stderr.is_empty() {
                            text.push_str("\n\n");
                            text.push_str(
                                &self.stderr.iter().cloned().collect::<Vec<_>>().join("\n"),
                            );
                        }
                        if self
                            .stderr
                            .iter()
                            .any(|l| super::super::context::means_signed_out(l))
                        {
                            self.banner = Some(super::super::context::Banner::SignedOut);
                        } else {
                            self.banner = Some(super::super::context::Banner::Stopped(
                                match code {
                                    Some(code) if code != 0 => format!(
                                        "{name} stopped (exit code {code}). Reconnect to continue this conversation."
                                    ),
                                    _ => format!(
                                        "{name} stopped. Reconnect to continue this conversation."
                                    ),
                                },
                            ));
                        }
                        self.transcript.push_notice(NoticeKind::Error, text);
                        self.call_attention(
                            &format!("{name} stopped"),
                            "Reconnect to continue the conversation.",
                        );
                    }
                }
            }
        }
        // A turn the attached agent began (not from here) counts too.
        if self.transcript.is_busy() && self.turn_started.is_none() {
            self.start_ticker(cx);
        }
        self.sync_scroller(cx);
        self.report_to_host(cx);
        if refresh_changes {
            self.refresh_changes(cx);
            self.refresh_context(cx);
            self.files_loaded = None;
        }
        if finished.is_some()
            && let Some((text, images)) = self.held.pop_front()
            && let Some(process) = self.process.clone()
        {
            self.transcript.set_busy();
            if let Err(e) = process.send_user(&text, &images) {
                self.transcript
                    .push_notice(NoticeKind::Error, format!("Couldn't send the message: {e}"));
            }
        }
        if let Some(is_error) = finished {
            let last = self
                .transcript
                .entries()
                .iter()
                .rev()
                .find_map(|e| match e {
                    Entry::Text { text, .. } => Some(
                        text.lines()
                            .find(|l| !l.trim().is_empty())
                            .unwrap_or("")
                            .trim()
                            .chars()
                            .take(140)
                            .collect::<String>(),
                    ),
                    _ => None,
                });
            let title = if is_error {
                format!("{} ran into a problem", self.agent_name())
            } else {
                format!("{} is done", self.agent_name())
            };
            self.call_attention(&title, &last.unwrap_or_default());
        }
        if self.find.is_some() {
            self.update_find(cx);
        }
        if title_changed {
            cx.emit(ChatEvent::TitleChanged);
        }
        if self.restart_pending && !self.transcript.is_busy() && self.process.is_some() {
            self.restart(cx);
        }
        cx.notify();
    }

    /// Tells the list which rows changed or were added.
    pub(crate) fn sync_scroller(&mut self, cx: &mut Context<Self>) {
        let count = self.transcript.entries().len();
        let dirty = self.transcript.take_dirty();
        self.scroller.update(cx, |s, cx| {
            let old = s.item_count();
            if count < old {
                s.reset(count, cx);
                return;
            }
            let changed: Vec<usize> = dirty.into_iter().filter(|&i| i < old).collect();
            if let (Some(&first), Some(&last)) = (changed.first(), changed.last()) {
                s.remeasure_items(first..last + 1, cx);
            }
            if count > old {
                s.append(count - old, cx);
            }
        });
    }

    pub(super) fn refresh_sessions(&mut self, cx: &mut Context<Self>) {
        if !self.environment.has_local_history() || !self.capabilities().saved_sessions {
            self.sessions.clear();
            return;
        }
        let vars = self.template.env.clone();
        let cwd = self.cwd.clone();
        cx.spawn(async move |this, cx| {
            let sessions = cx
                .background_spawn(
                    async move { history::list_all_sessions_for_project(&vars, &cwd, 60) },
                )
                .await;
            let _ = this.update(cx, |this, cx| {
                this.sessions = sessions;
                cx.emit(ChatEvent::TitleChanged);
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn start_ticker(&mut self, cx: &mut Context<Self>) {
        self.turn_started.get_or_insert_with(Instant::now);
        self._ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let busy = this.update(cx, |this, cx| {
                    cx.notify();
                    this.transcript.is_busy() || this.starting
                });
                if !matches!(busy, Ok(true)) {
                    break;
                }
            }
        }));
    }
}
