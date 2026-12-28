//! Launching workers and following their output: tools, sockets, the follow-ups
//! after a run, and a worker's chat.

use super::*;

impl CoreRuntime {
    /// Lends workers' MCP servers the browser. Sockets already serving keep what they had.
    pub fn set_worker_tools(&self, tools: WorkerTools) {
        *self
            .worker_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = tools;
    }

    /// `project`'s workers' MCP socket, served the first time a worker needs it. `None`
    /// when it can't be served: workers then run without Bellona's tools.
    pub(super) fn worker_socket(&self, project: &str, engine: &Arc<CoreEngine>) -> Option<PathBuf> {
        let mut sockets = self
            .worker_sockets
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(handle) = sockets.get(project) {
            return Some(handle.socket_path.clone());
        }
        let tokio = self.tokio?;
        let tools = self
            .worker_tools
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut server = bellona_core::McpServer::new(engine.clone()).for_workers();
        if let Some(dispatch) = tools.orchestrator {
            server = server.with_orchestrator_dispatch(dispatch);
        }
        if let Some(browser) = tools.browser {
            server = server.with_browser_dispatch(browser);
            if let Some(guide) = tools.browser_guide {
                server = server.with_instructions(guide);
            }
        }
        let path = engine.repo_root.join(".bellona").join("workers.sock");
        // On the sockets' own runtime, so busy agent work can't keep Bots from their tools.
        let _entered = crate::app::mcp::socket_runtime().unwrap_or(tokio).enter();
        match Arc::new(server).serve_unix_socket(&path) {
            Ok(handle) => {
                sockets.insert(project.into(), handle);
                Some(path)
            }
            Err(err) => {
                tracing::warn!(socket = %path.display(), %err, "Couldn't serve the workers' MCP socket");
                None
            }
        }
    }

    /// Starts a worker for `coordinator` on `prompt` in the background, under `epic`. The
    /// agent ([`Self::plan_worker`]) runs as the chat runs it, held to the coordinator's
    /// approval mode (see [`worker`]). The worker shows up when the Command Center rereads
    /// the project's store. A worker that can't start says why on its quest.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn launch(
        &self,
        plan: WorkerPlan,
        epic: &str,
        quest: &str,
        coordinator: &str,
        prompt: &str,
        project: &str,
        picked: bool,
    ) -> anyhow::Result<()> {
        let tokio = self
            .tokio
            .ok_or_else(|| anyhow!("The background runtime isn't running."))?;
        let WorkerPlan {
            domain,
            root,
            options,
            remote,
            approval,
        } = plan;
        let remote_tasks = self.remote_tasks.clone();
        let picked_tasks = self.picked_tasks.clone();
        let picked = picked.then(|| PickedRun {
            options: options.clone(),
            approval,
        });
        let bot_task = prompt.to_string();
        let (globs, protected, prompt) = self.worker_bounds(coordinator, prompt);
        let engine = self.engine(project)?;
        let _ = engine.store.record_epic_event(
            epic,
            ROUTED,
            &serde_json::json!({ "coordinator": coordinator }).to_string(),
        );
        self.show_started(quest, coordinator);
        let mcp = self.worker_socket(project, &engine);
        let bot_word = self.words(project).bot;
        let events = self.events.clone();
        let coordinator_id = coordinator.to_string();
        let (epic, quest) = (epic.to_string(), quest.to_string());
        let by = Actor::new(ActorKind::Coordinator, coordinator);
        let talk_root = root.clone();
        let talk_project = project.to_string();
        // Its Mate hears when it ends, and decides what's next (merge, clean up, ask).
        let waker = self.mate_waker(project, coordinator);
        let index = self.index.clone();
        tokio.spawn(async move {
            let backend: Arc<dyn WorkerBackend> = Arc::new(worker::AgentWorker {
                options,
                store: root.join(".bellona").join("bellona.db"),
                globs: globs.clone(),
                protected,
                mcp,
                remote: remote.clone(),
                approval,
            });
            // Nothing reads the worker's own stream here: the store has it.
            let (tx, rx) = tokio::sync::mpsc::channel(1);
            drop(rx);
            let req = bellona_core::SpawnWorkerRequest {
                epic_id: Some(epic.clone()),
                domain,
                domain_globs: globs.clone(),
                prompt,
                base_ref: "HEAD".into(),
                command_override: None,
                use_sandbox: false,
                backend: backend.clone(),
            };
            // Read-only Bots get a worktree too (a pre-warmed one starts in ~30 ms): what
            // they change is checked there, never in the user's own checkout.
            let result = engine.run_worker_in_worktree(req, tx).await;
            // A message to it later runs it on the same computer.
            if let (Ok(outcome), Some(r)) = (&result, &remote) {
                remote_tasks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(outcome.task_id.to_string(), r.clone());
            }
            // And with the same picks.
            if let (Ok(outcome), Some(p)) = (&result, picked) {
                picked_tasks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(outcome.task_id.to_string(), p);
            }
            // Stopped (moved elsewhere, or cancelled): it ends there, quietly.
            if let Ok(outcome) = &result
                && worker::stopping(&outcome.task_id.to_string())
            {
                let _ = engine.store.update_worker_status(
                    &outcome.task_id.to_string(),
                    "terminated",
                    false,
                );
                return;
            }
            // Messages that came as its run ended: it picks them up in a run of its own.
            if let Ok(outcome) = &result {
                follow_ups(engine.clone(), outcome.task_id.to_string(), backend, globs).await;
            }
            let error = match &result {
                Err(e) => Some(format!("{e:#}")),
                Ok(outcome) if !outcome.passed && outcome.glob_violations.is_empty() => {
                    Some(outcome.summary.clone())
                }
                Ok(_) => None,
            };
            // A finished Bot goes to its Mate; so does one that stopped on an error, with
            // the Inbox item waiting with the Mate (the user gets it when there's none).
            if let (Some(w), Some(text)) = (&waker, &error) {
                w.bot_ended(
                    &bot_task,
                    &format!("it stopped on an error: {}", text.trim()),
                );
                if let Ok(outcome) = &result {
                    let task = outcome.task_id.to_string();
                    let record = engine
                        .store
                        .list_workers()
                        .ok()
                        .and_then(|ws| ws.into_iter().find(|w| w.task_id == task));
                    let slug = index
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .workers
                        .get(&task)
                        .map(|(_, slug, _)| slug.clone());
                    if let (Some(record), Some(slug)) = (record, slug) {
                        let mut need = failed_need(
                            &engine.store,
                            &talk_project,
                            &coordinator_id,
                            &quest,
                            &record,
                            &slug,
                            now(),
                        );
                        need.state = NeedState::Delegated;
                        let _ = events.send(vec![Event::NeedRaised(Box::new(need))]);
                    }
                }
            }
            if let (Some(w), Ok(outcome), None) = (&waker, &result, &error) {
                let how = if outcome.summary.trim().is_empty() {
                    "it finished.".to_string()
                } else {
                    format!("it finished. It said: {}", outcome.summary.trim())
                };
                w.bot_ended(&bot_task, &how);
            }
            if let Some(text) = error {
                let mut event = save_note(
                    &engine.store,
                    &epic,
                    COULDNT_START,
                    &text,
                    Some(&coordinator_id),
                    now(),
                );
                event.by = by;
                // Said in the conversation too, so a task doesn't just go quiet.
                let mut said = talk::orchestrator_line(
                    Some(&talk_project),
                    format!(
                        "{coordinator_id}'s {bot_word} stopped on this: {}. {}",
                        text.lines()
                            .next()
                            .unwrap_or("it stopped")
                            .trim_end_matches('.'),
                        if waker.is_some() {
                            format!("{coordinator_id} is looking at it.")
                        } else {
                            "It asks you what to do in the Inbox.".to_string()
                        }
                    ),
                    now(),
                );
                said.quest = Some(quest.clone());
                talk::save_lines(&talk_root, std::slice::from_ref(&said));
                let _ = events.send(vec![
                    Event::QuestEventAdded { quest, event },
                    Event::Said(Box::new(said)),
                ]);
            }
        });
        Ok(())
    }

    /// Shows `quest` as `coordinator`'s and building at once, while its worker starts
    /// (making its worktree can take a while in a big repo).
    pub(super) fn show_started(&self, quest: &str, coordinator: &str) {
        let updated = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.quest(quest).cloned().map(|mut q| {
                if !q.coordinators.iter().any(|c| c == coordinator) {
                    q.coordinators.push(coordinator.to_string());
                }
                if q.stage < Stage::Building {
                    q.stage = Stage::Building;
                }
                q
            })
        };
        if let Some(q) = updated {
            let _ = self.events.send(vec![Event::QuestUpdated(Box::new(q))]);
        }
    }

    /// A worker of `coordinator`'s globs (with `!` for what it skips and may never change),
    /// its protected paths, and `prompt` with what it should know about its area.
    pub(super) fn worker_bounds(
        &self,
        coordinator: &str,
        prompt: &str,
    ) -> (Vec<String>, Vec<String>, String) {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        match s.coordinator(coordinator) {
            Some(c) => {
                let mut text = coordinators::worker_prompt(prompt, c);
                // So a Bot that talks to the user uses the project's names too.
                if let Some(names) = s.words(Some(&c.project)).briefing_line() {
                    text.push_str(&format!("\n\n{names}\n"));
                }
                (
                    coordinators::worker_globs(c),
                    c.guards.protected.clone(),
                    text,
                )
            }
            None => (Vec::new(), Vec::new(), prompt.to_string()),
        }
    }

    /// Converts the engine's bus events as they come.
    pub(super) fn follow(&self, project: &str, engine: &CoreEngine) {
        use tokio::sync::broadcast::error::RecvError;
        let Some(tokio) = self.tokio else { return };
        let mut rx = engine.bus.subscribe();
        let index = self.index.clone();
        let digests = self.digests.clone();
        let tx = self.events.clone();
        let project = project.to_string();
        // A Bot's question goes to its Mate first, through the runtime.
        let me = self
            .me
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        tokio.spawn(async move {
            loop {
                match rx.recv().await {
                    Ok(event) => {
                        let events = index
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .convert(&project, &event, now());
                        digests
                            .lock()
                            .unwrap_or_else(PoisonError::into_inner)
                            .note(&project, &events);
                        let runtime = me.upgrade();
                        let events: Vec<Event> = events
                            .into_iter()
                            .filter(|e| match (e, &runtime) {
                                (Event::NeedRaised(need), Some(rt))
                                    if need.id.starts_with("gate:") =>
                                {
                                    !rt.bot_asked(&project, need)
                                }
                                _ => true,
                            })
                            .collect();
                        if !events.is_empty() && tx.send(events).is_err() {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => break,
                }
            }
        });
    }

    /// The task id and project of `worker` under `coordinator`.
    pub(super) fn find_worker(
        &self,
        coordinator: &str,
        worker: &str,
    ) -> Option<(String, ProjectId)> {
        let ix = self.index();
        ix.workers
            .iter()
            .find(|(_, (c, slug, _))| c == coordinator && slug == worker)
            .map(|(task, _)| task.clone())
            .zip(ix.project_of(coordinator))
    }

    /// A worker's chat: its worktree (where it works), and the line to it: what its agent
    /// said (see [`worker_chat`]), with what the user writes going to the worker.
    pub(crate) fn worker_chat(
        self: &Arc<Self>,
        coordinator: &str,
        worker: &str,
    ) -> Option<(PathBuf, chat_ui::AttachedAgent)> {
        let (task, project) = self.find_worker(coordinator, worker)?;
        let record = self
            .engine(&project)
            .ok()?
            .store
            .list_workers()
            .ok()?
            .into_iter()
            .find(|w| w.task_id == task)?;
        let placeholder = format!("Message {worker}…");
        let (runtime, coordinator, worker) =
            (self.clone(), coordinator.to_string(), worker.to_string());
        let connect: chat_ui::ConnectAgent = Arc::new(move || {
            let send: worker_chat::SendToWorker = {
                let (runtime, coordinator, worker) =
                    (runtime.clone(), coordinator.clone(), worker.clone());
                Arc::new(move |text: &str| runtime.message_worker(&coordinator, &worker, text))
            };
            let earlier =
                || worker_chat::from_history(&runtime.worker_history(&coordinator, &worker, 500));
            Ok(worker_chat::connect(&task, earlier, send))
        });
        Some((
            PathBuf::from(record.worktree_path),
            chat_ui::AttachedAgent {
                connect,
                capabilities: worker_chat::capabilities(),
                placeholder,
            },
        ))
    }
}

/// Runs the finished worker `task` again, in its worktree, for each batch of the user's
/// messages it hasn't had, until none are left. One loop per worker at a time: a message
/// that comes while one runs is picked up by it.
pub(super) async fn follow_ups(
    engine: Arc<CoreEngine>,
    task: String,
    backend: Arc<dyn WorkerBackend>,
    globs: Vec<String>,
) {
    static BUSY: std::sync::LazyLock<Mutex<std::collections::HashSet<String>>> =
        std::sync::LazyLock::new(Default::default);
    if !BUSY
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(task.clone())
    {
        return;
    }
    loop {
        let messages = engine.store.take_worker_messages(&task).unwrap_or_default();
        if messages.is_empty() {
            break;
        }
        let record = engine
            .store
            .list_workers()
            .ok()
            .and_then(|ws| ws.into_iter().find(|w| w.task_id == task));
        // The whole task: the title is cut short.
        let task_text = engine
            .store
            .worker_prompt(&task)
            .ok()
            .flatten()
            .or_else(|| record.as_ref().map(|w| w.title.clone()))
            .unwrap_or_default();
        let (tx, rx) = tokio::sync::mpsc::channel(1);
        drop(rx);
        let request = bellona_core::SpawnWorkerRequest {
            epic_id: None,
            domain: String::new(),
            domain_globs: globs.clone(),
            prompt: continuation_prompt(&task_text, &messages),
            base_ref: "HEAD".into(),
            command_override: None,
            use_sandbox: false,
            backend: backend.clone(),
        };
        if let Err(e) = engine.continue_worker(&task, request, tx).await {
            let _ = engine
                .store
                .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                    task_id: task.clone(),
                    domain: record.map(|w| w.coordinator_id).unwrap_or_default(),
                    backend: "bellona".into(),
                    kind: "failed".into(),
                    message: format!("Couldn't pass on your message: {e:#}"),
                });
            break;
        }
    }
    BUSY.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(&task);
}

/// What a finished worker is told when the user writes to it.
pub(super) fn continuation_prompt(task: &str, messages: &[String]) -> String {
    format!(
        "You worked on this task before, in this same worktree:\n\n{task}\n\nWhat you \
         changed is still here (see git status and git diff). The user wrote to you in \
         Bellona:\n\n{}\n\nPick up from where you left off.",
        messages.join("\n\n")
    )
}

/// How a timeline entry reads in the worker's history.
pub(super) fn line_kind(kind: &str) -> WorkerLineKind {
    match kind {
        "started" => WorkerLineKind::Started,
        "output" => WorkerLineKind::Output,
        "progress" => WorkerLineKind::Progress,
        "checks_passed" => WorkerLineKind::ChecksPassed,
        "checks_failed" => WorkerLineKind::ChecksFailed,
        "decision_reply" => WorkerLineKind::Answer,
        "user_message" => WorkerLineKind::User,
        "completed" => WorkerLineKind::Finished,
        "failed" => WorkerLineKind::Failed,
        _ => WorkerLineKind::Note,
    }
}
