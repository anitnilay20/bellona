//! A Mate's tools for its Bots: start, message, stop, merge and remove. Each checks the
//! Bot is the Mate's and does what it asks; the Mate decides.

use super::*;

impl CoreRuntime {
    /// A Mate (`caller`) acts on its Bots. Returns what to tell it.
    pub(crate) fn bot_for(&self, caller: &Caller, action: BotAction) -> anyhow::Result<String> {
        let mate = caller
            .coordinator
            .clone()
            .ok_or_else(|| anyhow!("Only a Mate runs Bots."))?;
        let project = self
            .index()
            .project_of(&mate)
            .ok_or_else(|| anyhow!("There's no Mate {mate}."))?;
        let task_of = |bot: &str| {
            self.find_worker(&mate, bot.trim())
                .map(|(task, _)| task)
                .ok_or_else(|| anyhow!("{mate} has no Bot {bot}. mate_brief lists yours."))
        };
        match action {
            BotAction::Start(draft) => self.start_bot(&project, &mate, &draft),
            BotAction::Message { bot, text } => {
                task_of(&bot)?;
                self.message_worker(&mate, bot.trim(), &format!("(From {mate}) {text}"))?;
                Ok(format!(
                    "Sent to {bot}. A running Bot gets it when its turn ends; a finished one runs \
                     again to pick it up."
                ))
            }
            BotAction::Answer { bot, answer } => {
                let task = task_of(&bot)?;
                let engine = self.engine(&project)?;
                let gate = engine
                    .store
                    .list_open_decision_gates()?
                    .into_iter()
                    .find(|g| g.task_id == task)
                    .ok_or_else(|| {
                        anyhow!("{bot} isn't waiting on a question. message_bot writes to it.")
                    })?;
                engine.reply_decision_gate(&gate.gate_id, answer.trim(), &mate)?;
                // The Inbox item it waited with is settled too.
                let need = format!("gate:{}", gate.gate_id);
                let option = gate
                    .options
                    .iter()
                    .position(|o| o.trim().eq_ignore_ascii_case(answer.trim()));
                let _ = self.events.send(vec![Event::NeedAnswered {
                    need,
                    answer: NeedAnswer {
                        option,
                        text: option.is_none().then(|| answer.trim().to_string()),
                        by: Actor::new(ActorKind::Coordinator, mate.as_str()),
                        at: now(),
                    },
                }]);
                Ok(format!("Answered {bot}; it picks up from there."))
            }
            BotAction::Stop { bot } => {
                let task = task_of(&bot)?;
                if !self.stop_task(&project, &task)? {
                    return Ok(format!(
                        "{bot} isn't running; its worktree is as it left it."
                    ));
                }
                Ok(format!(
                    "Stopped {bot}. Its worktree stays until you remove it."
                ))
            }
            BotAction::Merge { bot } => {
                let task = task_of(&bot)?;
                self.merge(&project, &task)?;
                Ok(format!(
                    "Merging {bot} into its task's branch after the merge checks. A conflict or a \
                     failed check shows on the task and in the user's Inbox."
                ))
            }
            BotAction::Remove {
                bot,
                delete_worktree,
            } => {
                let task = task_of(&bot)?;
                self.remove_task(&project, &task, delete_worktree)?;
                Ok(if delete_worktree {
                    format!("Removed {bot} and its worktree. Its branch is kept.")
                } else {
                    format!("Removed {bot}. Its worktree is still there.")
                })
            }
        }
    }

    /// `start_bot`: a Bot of `mate` on `draft`.
    pub(super) fn start_bot(
        &self,
        project: &str,
        mate: &str,
        draft: &BotDraft,
    ) -> anyhow::Result<String> {
        let task = draft.task.trim();
        if task.is_empty() {
            bail!("Say what the Bot does first.");
        }
        if self.paused(project) {
            bail!("New work is paused here; the user resumes it.");
        }
        self.room_for_a_worker(project)?;
        self.check_guards(project, mate)?;
        // The machine and agent it names, checked before anything is opened.
        let machine = match draft
            .machine
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())
        {
            Some(name) => {
                let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
                let env = s
                    .environments
                    .iter()
                    .find(|e| e.name.eq_ignore_ascii_case(name) || e.id == name)
                    .ok_or_else(|| {
                        anyhow!("There's no machine called {name}. list_environments shows them.")
                    })?;
                Some(env.id.clone())
            }
            None => None,
        };
        let agent = match draft
            .agent
            .as_deref()
            .map(str::trim)
            .filter(|a| !a.is_empty())
        {
            Some(name) => {
                let ix = self.index();
                let account = ix
                    .accounts
                    .values()
                    .find(|a| {
                        a.agent.eq_ignore_ascii_case(name) || a.label.eq_ignore_ascii_case(name)
                    })
                    .ok_or_else(|| anyhow!("{name} isn't an agent set up here."))?;
                Some(account.agent.clone())
            }
            None => None,
        };
        // Its quest: the one named, else the Mate's newest open one, else a new one.
        let quest = match draft
            .quest
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
        {
            Some(q) => {
                let theirs = self.index().quests.get(q).map(|(p, _)| p.clone());
                match theirs {
                    Some(p) if p == project => q.to_string(),
                    Some(_) => bail!("Task {q} is in another project."),
                    None => bail!("There's no task {q}. quest_status finds tasks."),
                }
            }
            None => match self.open_quest_of(mate) {
                Some(q) => q,
                None => return self.bot_with_new_quest(project, mate, draft),
            },
        };
        let epic = self
            .index()
            .quests
            .get(&quest)
            .map(|(_, e)| e.clone())
            .ok_or_else(|| anyhow!("There's no task {quest}."))?;
        let mut picks = self
            .index()
            .mate_tasks
            .get(&quest)
            .map(|t| t.picks.clone())
            .unwrap_or_default();
        if machine.is_some() {
            picks.environment = machine;
        }
        if agent.is_some() {
            picks.agent = agent;
        }
        let remote = match picks.environment.as_deref() {
            Some(id) => self.place_by_id(project, id)?,
            None => None,
        };
        let held = self.start_with_picks(
            project,
            mate,
            &Held {
                prompt: task.to_string(),
                epic,
                quest: quest.clone(),
                picks,
                remote: remote.clone(),
            },
            false,
        )?;
        if held {
            return Ok(format!(
                "It waits for the user's yes in the Inbox (task {quest}): what was picked goes \
                 past your rules."
            ));
        }
        let place = remote.map_or("this computer".to_string(), |r| r.name);
        Ok(format!(
            "Started a Bot on {place} for task {quest}. It shows in mate_brief once its worktree \
             is ready, and you hear when it ends."
        ))
    }

    /// A Bot with no task to join: a quest for it first, then the Bot.
    fn bot_with_new_quest(
        &self,
        project: &str,
        mate: &str,
        draft: &BotDraft,
    ) -> anyhow::Result<String> {
        let task = draft.task.trim();
        let engine = self.engine(project)?;
        let epic = engine.dispatch_epic(task)?.to_string();
        let quest = quest_id(project, &epic);
        let at = now();
        {
            let mut ix = self.index();
            ix.quests
                .insert(quest.clone(), (project.to_string(), epic.clone()));
            ix.mate_tasks.insert(
                quest.clone(),
                MateTask {
                    mate: mate.to_string(),
                    picks: TaskPicks::default(),
                    at,
                },
            );
        }
        let _ = engine.store.record_epic_event(
            &epic,
            ROUTED,
            &serde_json::json!({ "coordinator": mate }).to_string(),
        );
        let mut q = new_quest(&quest, project, task, at);
        q.coordinators = vec![mate.to_string()];
        let _ = self.events.send(vec![Event::QuestUpdated(Box::new(q))]);
        self.start_bot(
            project,
            mate,
            &BotDraft {
                quest: Some(quest),
                ..draft.clone()
            },
        )
    }

    /// Mate `mate`'s newest task that isn't closed: one handed to it here, or one the
    /// Command Center shows as its.
    fn open_quest_of(&self, mate: &str) -> Option<QuestId> {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        let ix = self.index();
        let closed = |id: &str| s.quest(id).is_some_and(|q| q.stage == Stage::Closed);
        let handed = ix
            .mate_tasks
            .iter()
            .filter(|(_, t)| t.mate == mate)
            .map(|(id, t)| (id.clone(), t.at));
        let shown = s
            .quests
            .iter()
            .filter(|q| q.coordinators.iter().any(|c| c == mate))
            .map(|q| {
                (
                    q.id.clone(),
                    q.events.iter().map(|e| e.at).max().unwrap_or(0),
                )
            });
        handed
            .chain(shown)
            .filter(|(id, _)| ix.quests.contains_key(id) && !closed(id))
            .max_by_key(|(_, at)| *at)
            .map(|(id, _)| id)
    }

    /// Fails when `project` already runs as many workers as it may.
    pub(crate) fn room_for_a_worker(&self, project: &str) -> anyhow::Result<()> {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        let running = s
            .workers()
            .filter(|(c, w)| {
                c.project == project
                    && matches!(w.status, WorkerStatus::Running | WorkerStatus::Queued)
            })
            .count();
        let limit = usize::from(s.policy(project).max_parallel_workers.max(1));
        if running >= limit {
            bail!(
                "{running} workers are already running here, the most at once. Try again when one finishes."
            );
        }
        Ok(())
    }

    /// Stops worker `task` if it's running. Whether it was.
    pub(in crate::app::orchestrator) fn stop_task(
        &self,
        project: &str,
        task: &str,
    ) -> anyhow::Result<bool> {
        let engine = self.engine(project)?;
        let record = engine
            .store
            .list_workers()?
            .into_iter()
            .find(|w| w.task_id == task);
        let Some(record) = record else {
            return Ok(false);
        };
        if record_status(&record).is_finished() {
            return Ok(false);
        }
        worker::stop(task);
        engine
            .store
            .update_worker_status(task, "terminated", false)?;
        let (coordinator, slug) = self
            .index()
            .workers
            .get(task)
            .map(|(c, s, _)| (c.clone(), s.clone()))
            .unwrap_or_default();
        let _ = self.events.send(vec![Event::WorkerStatusChanged {
            coordinator,
            worker: slug,
            status: WorkerStatus::Terminated,
        }]);
        Ok(true)
    }

    /// Takes worker `task` off its Mate's list (stopping it first), and deletes its
    /// worktree folder when `delete_worktree`. Its branch is kept.
    fn remove_task(&self, project: &str, task: &str, delete_worktree: bool) -> anyhow::Result<()> {
        self.stop_task(project, task)?;
        let engine = self.engine(project)?;
        let record = engine
            .store
            .list_workers()?
            .into_iter()
            .find(|w| w.task_id == task);
        if let (true, Some(r)) = (delete_worktree, &record) {
            let path = Path::new(&r.worktree_path);
            let root = self.project_root(project)?;
            if path.is_dir() && path != root {
                let out = std::process::Command::new("git")
                    .current_dir(&root)
                    .args(["worktree", "remove", "--force"])
                    .arg(path)
                    .output()
                    .context("Couldn't run git")?;
                if !out.status.success() {
                    bail!(
                        "git couldn't remove its worktree: {}",
                        String::from_utf8_lossy(&out.stderr).trim()
                    );
                }
            }
        }
        engine.store.delete_worker(task)?;
        let removed = self.index().workers.remove(task);
        if let Some((coordinator, slug, _)) = removed {
            let _ = self.events.send(vec![Event::WorkerRemoved {
                coordinator,
                worker: slug,
            }]);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orchestrator_ui::orchestrator_core::runtime::Runtime;

    #[test]
    fn a_mate_starts_and_controls_its_bots() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = std::env::temp_dir().join(format!("bellona-mates-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        // A stand-in agent: any Bot or Mate run just ends.
        let fake = dir.join("bin").join("claude");
        std::fs::write(&fake, "#!/bin/sh\necho 'Done.'\n").unwrap();
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions {
                program: Some(fake),
                ..Default::default()
            }),
        };
        let (s, ix) = load(&[project], &[agent], 50);
        let shared = Arc::new(RwLock::new(s));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tokio: &'static tokio::runtime::Runtime =
            Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let rt = CoreRuntime::new(shared.clone(), ix, tx, Some(tokio));
        let start = |task: &str, quest: Option<&str>, machine: Option<&str>| {
            BotAction::Start(BotDraft {
                task: task.into(),
                quest: quest.map(str::to_string),
                machine: machine.map(str::to_string),
                agent: None,
            })
        };
        let mate = Caller::coordinator("api");

        // Only a Mate runs Bots, on machines and tasks that exist, and Bots it has.
        let err = rt
            .bot(
                &Caller::orchestrator(Some("p1".into())),
                start("x", None, None),
            )
            .unwrap_err();
        assert!(err.to_string().contains("Only a Mate"), "{err}");
        let err = rt.bot(&mate, start("x", None, Some("mars"))).unwrap_err();
        assert!(err.to_string().contains("list_environments"), "{err}");
        let err = rt
            .bot(&mate, start("x", Some("p1:nope"), None))
            .unwrap_err();
        assert!(err.to_string().contains("There's no task"), "{err}");
        let err = rt
            .bot(
                &mate,
                BotAction::Message {
                    bot: "T9".into(),
                    text: "hi".into(),
                },
            )
            .unwrap_err();
        assert!(err.to_string().contains("mate_brief"), "{err}");

        // With no task open, its first Bot opens one; the next joins it.
        let first = rt.bot(&mate, start("Add rate limits", None, None)).unwrap();
        assert!(
            first.starts_with("Started a Bot on this computer"),
            "{first}"
        );
        let quest = tokio.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    for e in rx.recv().await.unwrap() {
                        // The one opened for it (the engine's own updates come too).
                        let found = match &e {
                            Event::QuestUpdated(q) if first.contains(&q.id) => Some((**q).clone()),
                            _ => None,
                        };
                        shared.write().unwrap().apply(e);
                        if let Some(q) = found {
                            return q;
                        }
                    }
                }
            })
            .await
            .expect("its task opens")
        });
        assert_eq!(rt.index().mate_tasks.get(&quest.id).unwrap().mate, "api");
        let second = rt
            .bot(&mate, start("Add tests for it", None, None))
            .unwrap();
        assert!(second.contains(&quest.id), "{second}");

        // Removing a Bot takes it off its Mate's list.
        rt.index()
            .workers
            .insert("t1".into(), ("api".into(), "T1".into(), quest.id.clone()));
        let said = rt
            .bot(
                &mate,
                BotAction::Remove {
                    bot: "T1".into(),
                    delete_worktree: false,
                },
            )
            .unwrap();
        assert_eq!(said, "Removed T1. Its worktree is still there.");
        assert!(!rt.index().workers.contains_key("t1"));
        // Its workers may still be writing there.
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_bot_that_cant_start_is_reported_and_the_limit_holds() {
        let dir = std::env::temp_dir().join(format!("bellona-orch-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        // Not a git repository: the worktree fails before any agent runs.
        let project = ProjectRef {
            id: "p1".into(),
            name: "demo".into(),
            root: dir.clone(),
            saved_domains: vec![DiscoveredDomain {
                id: "api".into(),
                name: "API".into(),
                glob_scope: "api/**".into(),
                source: "saved".into(),
            }],
            account: Some(("acct".into(), "claude".into())),
            ..Default::default()
        };
        let agent = AccountRef {
            id: "acct".into(),
            agent: "claude".into(),
            label: "Claude Code".into(),
            run: Ok(chat_ui::chat_core::AgentOptions::default()),
        };
        let (s, ix) = load(&[project], &[agent], 50);
        let shared = Arc::new(RwLock::new(s));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tokio: &'static tokio::runtime::Runtime =
            Box::leak(Box::new(tokio::runtime::Runtime::new().unwrap()));
        let rt = CoreRuntime::new(shared.clone(), ix, tx, Some(tokio));
        let bot = |task: &str| BotDraft {
            task: task.into(),
            quest: None,
            machine: None,
            agent: None,
        };
        rt.start_bot("p1", "api", &bot("Add rate limits to the API"))
            .unwrap();

        let events = tokio.block_on(async {
            tokio::time::timeout(std::time::Duration::from_secs(10), async {
                loop {
                    let batch = rx.recv().await.unwrap();
                    if batch.iter().any(|e| {
                        matches!(e, Event::QuestEventAdded { event, .. } if event.verb == "Couldn't start a worker")
                    }) {
                        return batch;
                    }
                }
            })
            .await
            .expect("the failed start is reported")
        });
        let Some(Event::QuestEventAdded { event, .. }) = events.into_iter().find(
            |e| matches!(e, Event::QuestEventAdded { event, .. } if event.verb == "Couldn't start a worker"),
        )
        else {
            unreachable!()
        };
        assert_eq!(event.verb, "Couldn't start a worker");
        assert_eq!(event.by.id.as_deref(), Some("api"));

        // At the limit, nothing more starts.
        {
            let mut s = shared.write().unwrap();
            let policy = ProjectPolicy {
                project: "p1".into(),
                max_parallel_workers: 1,
                ..Default::default()
            };
            s.policies = vec![policy];
            s.coordinators[0].workers.push(Worker {
                slug: "w1".into(),
                agent: "claude".into(),
                model: None,
                status: WorkerStatus::Running,
                ctx_pct: 0,
                worktree: None,
                disk_bytes: 0,
                quest: None,
                last_activity_at: None,
                spend_usd: 0.0,
                progress: None,
                checks: None,
            });
        }
        let err = rt.start_bot("p1", "api", &bot("One more")).unwrap_err();
        assert!(err.to_string().contains("already running"));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
