//! The Command Center's `Runtime`, backed by Bellona's state and agents.

use super::*;

impl Runtime for CoreRuntime {
    fn project_dir(&self, project: &str) -> Option<PathBuf> {
        self.project_root(project).ok()
    }

    fn start_task(
        &self,
        project: Option<&str>,
        task: orchestrator_ui::orchestrator_core::agent::TaskDraft,
    ) -> anyhow::Result<String> {
        // The Captain hands work only to its own project's Mates.
        let mate = task.mate.trim();
        if let (Some(p), Some(theirs)) = (project, self.index().project_of(mate))
            && p != theirs
        {
            bail!("{mate} is in another project; list_mates shows yours.");
        }
        self.start_task_for(task)
    }

    fn propose_plan(
        &self,
        project: Option<&str>,
        plan: orchestrator_ui::orchestrator_core::plan::Plan,
    ) -> anyhow::Result<String> {
        self.propose_plan_for(project, plan)
    }

    fn submit_plan(
        &self,
        caller: &orchestrator_ui::orchestrator_core::agent::Caller,
        project: Option<&str>,
        plan: orchestrator_ui::orchestrator_core::plan::Plan,
    ) -> anyhow::Result<String> {
        self.submit_plan_for(caller, project, plan)
    }

    fn update_plan(
        &self,
        plan: orchestrator_ui::orchestrator_core::plan::Plan,
    ) -> anyhow::Result<()> {
        self.update_plan_for(plan)
    }

    fn ask_user(
        &self,
        caller: &orchestrator_ui::orchestrator_core::agent::Caller,
        project: Option<&str>,
        question: orchestrator_ui::orchestrator_core::agent::QuestionDraft,
    ) -> anyhow::Result<String> {
        self.ask_user_for(caller, project, question)
    }

    fn ask_up(
        &self,
        caller: &orchestrator_ui::orchestrator_core::agent::Caller,
        project: Option<&str>,
        question: orchestrator_ui::orchestrator_core::agent::QuestionDraft,
    ) -> anyhow::Result<String> {
        self.ask_up_for(caller, project, question)
    }

    fn check_machine(
        &self,
        caller: &orchestrator_ui::orchestrator_core::agent::Caller,
        machine: &str,
        agent: Option<&str>,
    ) -> anyhow::Result<String> {
        self.check_machine_for(caller, machine, agent)
    }

    fn answer_mate(&self, ask: &str, answer: &str) -> anyhow::Result<String> {
        self.answer_mate_for(ask, answer)
    }

    fn message_mate(
        &self,
        project: Option<&str>,
        mate: &str,
        text: &str,
    ) -> anyhow::Result<String> {
        self.message_mate_for(project, mate, text)
    }

    fn remove_mate(&self, project: Option<&str>, mate: &str) -> anyhow::Result<String> {
        self.remove_mate_for(project, mate)
    }

    fn change_setting(
        &self,
        project: Option<&str>,
        change: orchestrator_ui::orchestrator_core::agent::SettingChange,
    ) -> anyhow::Result<String> {
        self.change_setting_for(project, change)
    }

    fn feed_posted(&self, post: orchestrator_ui::orchestrator_core::record::FeedPost) {
        self.note_for_rollup(&post);
        let _ = self.events.send(vec![Event::FeedPosted(Box::new(post))]);
    }

    fn bot(
        &self,
        caller: &orchestrator_ui::orchestrator_core::agent::Caller,
        action: orchestrator_ui::orchestrator_core::agent::BotAction,
    ) -> anyhow::Result<String> {
        self.bot_for(caller, action)
    }

    fn message_worker(&self, coordinator: &str, worker: &str, text: &str) -> anyhow::Result<()> {
        let text = text.trim();
        if text.is_empty() {
            bail!("Write something first.");
        }
        let (task, project) = self
            .find_worker(coordinator, worker)
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        let engine = self.engine(&project)?;
        // Running: it gets the message when its turn ends. Finished: it runs again.
        let live = bellona_core::orphans::is_live(&task);
        let rerun = if live {
            None
        } else {
            let record = engine
                .store
                .list_workers()?
                .into_iter()
                .find(|w| w.task_id == task)
                .ok_or_else(|| anyhow!("That worker is gone."))?;
            if !Path::new(&record.worktree_path).is_dir() {
                bail!(
                    "{worker}'s worktree is gone (merged or cleaned up), so it can't pick this up."
                );
            }
            if self.paused(&project) {
                bail!("This project is paused. Resume it to message its workers.");
            }
            let tokio = self
                .tokio
                .ok_or_else(|| anyhow!("The background runtime isn't running."))?;
            Some((self.plan_worker(&project, coordinator)?, tokio))
        };
        engine.store.queue_worker_message(&task, text)?;
        engine
            .store
            .append_worker_timeline(&bellona_core::WorkerTimelineRecord {
                task_id: task.clone(),
                domain: coordinator.to_string(),
                backend: "user".into(),
                kind: "user_message".into(),
                message: text.to_string(),
            })?;
        if let Some((mut plan, tokio)) = rerun {
            let (globs, protected, _) = self.worker_bounds(coordinator, "");
            if let Some(p) = self
                .picked_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .get(&task)
                .cloned()
            {
                plan.options = p.options;
                plan.approval = p.approval;
            }
            let backend: Arc<dyn WorkerBackend> = Arc::new(worker::AgentWorker {
                options: plan.options,
                store: plan.root.join(".bellona").join("bellona.db"),
                globs: globs.clone(),
                protected,
                mcp: self.worker_socket(&project, &engine),
                remote: self
                    .remote_tasks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .get(&task)
                    .cloned(),
                approval: plan.approval,
            });
            let waker = self.mate_waker(&project, coordinator);
            tokio.spawn(async move {
                follow_ups(engine.clone(), task.clone(), backend, globs).await;
                // Its Mate hears it ended, as after its first run.
                if let Some(w) = waker
                    && !worker::stopping(&task)
                {
                    let what = engine
                        .store
                        .worker_prompt(&task)
                        .ok()
                        .flatten()
                        .unwrap_or_default();
                    w.bot_ended(&what, "it ran again to pick up a message, and stopped.");
                }
            });
        }
        Ok(())
    }

    fn worker_history(&self, coordinator: &str, worker: &str, limit: usize) -> Vec<WorkerLine> {
        let Some((task, project)) = self.find_worker(coordinator, worker) else {
            return Vec::new();
        };
        let Ok(engine) = self.engine(&project) else {
            return Vec::new();
        };
        engine
            .store
            .worker_history(&task, limit)
            .unwrap_or_default()
            .into_iter()
            // A discovery report, kept whole for the orchestrator; its lines are already here.
            .filter(|(_, e)| e.kind != "reply")
            .map(|(at, e)| WorkerLine {
                at,
                kind: line_kind(&e.kind),
                text: e.message,
            })
            .collect()
    }

    fn ask(&self, request: DispatchRequest) -> anyhow::Result<()> {
        self.ask_question(request, None)
    }

    fn ask_coordinator(&self, coordinator: &str, request: DispatchRequest) -> anyhow::Result<()> {
        self.ask_question(request, Some(coordinator))
    }

    fn dispatch_to(&self, coordinator: &str, request: DispatchRequest) -> anyhow::Result<()> {
        // Work for one Mate goes to that Mate, which starts its Bots.
        let mut text = request.text.trim().to_string();
        for a in &request.attachments {
            text.push_str("\n\n");
            text.push_str(a);
        }
        self.hand_to_mate(coordinator, &text, request.picks, "you")
            .map(|_| ())
    }

    fn add_environment(
        &self,
        draft: orchestrator_ui::orchestrator_core::agent::EnvironmentDraft,
    ) -> anyhow::Result<String> {
        let taken = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.environments
                .iter()
                .any(|e| e.name.eq_ignore_ascii_case(&draft.name))
        };
        if taken {
            bail!(
                "There's already an environment called {}. Pick another name.",
                draft.name
            );
        }
        let project = self
            .pick_project("")
            .ok_or_else(|| anyhow!("Onboard a project first."))?;
        let at = now();
        let words = self
            .snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .words(Some(&project));
        let target = match draft.user.as_str() {
            "" => draft.host.clone(),
            user => format!("{user}@{}", draft.host),
        };
        let mut need = base_need(
            format!("environment:{}", uuid::Uuid::new_v4()),
            NeedKind::Approval,
            &project,
            "",
            "",
            format!(
                "Add {} ({target}, port {}) to your environments, so {} can run there?",
                draft.name,
                draft.port,
                words.bots()
            ),
            vec!["Add it".into(), "Don't add it".into()],
            at,
        );
        need.asker.coordinator = "setup".into();
        need.why.text = Some(format!(
            "Asked for during setup. {} you send there run over SSH as you.",
            words.bots()
        ));
        self.keep_asked(&project, &need, |q| {
            q.adding.push(super::asking::Kept {
                need: need.id.clone(),
                change: draft.clone(),
            });
        });
        self.index().adding.insert(need.id.clone(), draft.clone());
        self.send([Event::NeedRaised(Box::new(need))]);
        Ok(format!(
            "Asked the user to confirm adding {} in their Inbox. It isn't added until they say yes; tell them it's waiting there and end your turn.",
            draft.name
        ))
    }

    fn save_coordinator(
        &self,
        draft: orchestrator_ui::orchestrator_core::coordinators::CoordinatorDraft,
    ) -> anyhow::Result<CoordinatorId> {
        self.put_coordinator(draft)
    }

    fn answer(&self, need: &str, answer: NeedAnswer, remember: bool) -> anyhow::Result<()> {
        let item = self.need(need)?;
        self.act(&item, &answer, remember)?;
        self.send([Event::NeedAnswered {
            need: need.into(),
            answer,
        }]);
        Ok(())
    }

    fn snooze(&self, need: &str, until: UnixSecs) -> anyhow::Result<()> {
        self.need(need)?;
        self.send([Event::NeedSnoozed {
            need: need.into(),
            until,
        }]);
        Ok(())
    }

    fn delegate(&self, need: &str) -> anyhow::Result<()> {
        self.need(need)?;
        self.send([Event::NeedDelegated { need: need.into() }]);
        Ok(())
    }

    fn reopen(&self, need: &str) -> anyhow::Result<()> {
        let item = self.need(need)?;
        // An answer the engine already acted on can't be taken back.
        if item.state == NeedState::Answered
            && matches!(
                item.kind,
                NeedKind::Question | NeedKind::Approval | NeedKind::Sandbox | NeedKind::Conflict
            )
        {
            bail!("The agent already has that answer.");
        }
        // Undoing a level-up takes back the rule its answer saved.
        if item.kind == NeedKind::Level
            && let Some(rule) = orchestrator_ui::orchestrator_core::levels::rule_id(&item)
        {
            let _ = self.drop_rule(&item.asker.project, &rule);
        }
        self.send([Event::NeedReopened { need: need.into() }]);
        Ok(())
    }

    fn pause(&self, scope: PauseScope) -> anyhow::Result<()> {
        self.send([match scope {
            PauseScope::Workspace(mode) => Event::WorkspacePaused(Some(mode)),
            PauseScope::Project(project) => Event::ProjectPaused {
                project,
                paused: true,
            },
            PauseScope::Quest(quest) => Event::QuestPaused {
                quest,
                paused: true,
            },
        }]);
        Ok(())
    }

    fn resume(&self, scope: PauseScope) -> anyhow::Result<()> {
        self.send([match scope {
            PauseScope::Workspace(_) => Event::WorkspacePaused(None),
            PauseScope::Project(project) => Event::ProjectPaused {
                project,
                paused: false,
            },
            PauseScope::Quest(quest) => Event::QuestPaused {
                quest,
                paused: false,
            },
        }]);
        Ok(())
    }

    fn save_rule(&self, rule: Rule) -> anyhow::Result<()> {
        self.put_rule(rule)
    }

    fn remove_rule(&self, project: &str, rule: &str) -> anyhow::Result<()> {
        self.drop_rule(project, rule)
    }

    fn set_policy(&self, policy: ProjectPolicy) -> anyhow::Result<()> {
        self.put_policy(policy)
    }

    fn quest_command(&self, quest: &str, command: QuestCommand) -> anyhow::Result<()> {
        let (project, epic) = self
            .index()
            .quests
            .get(quest)
            .cloned()
            .ok_or_else(|| anyhow!("That quest is gone."))?;
        let mut q = self
            .snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .quest(quest)
            .cloned()
            .ok_or_else(|| anyhow!("That quest is gone."))?;
        let verb = match command {
            QuestCommand::Cancel => {
                let engine = self.engine(&project)?;
                let branch = engine
                    .store
                    .list_epics()?
                    .into_iter()
                    .find(|e| e.epic_id == epic)
                    .map(|e| e.branch_name)
                    .unwrap_or_else(|| engine.active_epic_branch.clone());
                engine
                    .store
                    .upsert_epic(&epic, &q.title, &branch, "cancelled")?;
                for w in engine
                    .store
                    .list_workers()?
                    .iter()
                    .filter(|w| w.epic_id == epic && !record_status(w).is_finished())
                {
                    worker::stop(&w.task_id);
                    engine
                        .store
                        .update_worker_status(&w.task_id, "terminated", false)?;
                }
                q.side = Some(SideState::Cancelled);
                q.stage = Stage::Closed;
                "Cancelled"
            }
            QuestCommand::Close => {
                let engine = self.engine(&project)?;
                let branch = engine
                    .store
                    .list_epics()?
                    .into_iter()
                    .find(|e| e.epic_id == epic)
                    .map(|e| e.branch_name)
                    .unwrap_or_else(|| engine.active_epic_branch.clone());
                engine.store.upsert_epic(&epic, &q.title, &branch, CLOSED)?;
                q.stage = Stage::Closed;
                "Closed"
            }
            QuestCommand::Reprioritize { .. } => "Reprioritized",
            QuestCommand::Reassign { .. } => {
                bail!("Bellona can't move a quest between coordinators yet.")
            }
        };
        q.events.insert(
            0,
            QuestEvent {
                id: format!("{quest}-{}-{}", verb.to_lowercase(), now()),
                at: now(),
                kind: EventKind::Decision,
                verb: verb.into(),
                text: if verb == "Cancelled" {
                    "its agents stopped".into()
                } else if verb == "Closed" {
                    "nothing more to do".into()
                } else {
                    q.title.clone()
                },
                by: Actor::user(),
            },
        );
        self.send([Event::QuestUpdated(Box::new(q))]);
        Ok(())
    }
}

impl CoreRuntime {
    /// Where `project` is on this computer.
    pub(super) fn project_root(&self, project: &str) -> anyhow::Result<PathBuf> {
        self.index()
            .projects
            .get(project)
            .map(|p| p.root.clone())
            .ok_or_else(|| anyhow!("That project isn't onboarded."))
    }
}
