//! What happens after the user answers: confirmations, failures, sign-in and the
//! environment to run in.

use super::*;

impl CoreRuntime {
    /// The user said how a held task runs: as picked, with the coordinator's own
    /// settings, or not at all.
    pub(super) fn confirm_answered(
        &self,
        need: &Need,
        choice: Option<usize>,
    ) -> anyhow::Result<()> {
        let Some(Confirming { coordinator, held }) = self.index().confirming.remove(&need.id)
        else {
            bail!("That task isn't waiting any more.");
        };
        let project = need.asker.project.as_str();
        match choice {
            Some(0) => {
                self.start_with_picks(project, &coordinator, &held, true)?;
            }
            Some(1) => {
                // Only where it runs stays: that isn't a rule.
                let plain = Held {
                    picks: TaskPicks {
                        environment: held.picks.environment.clone(),
                        ..Default::default()
                    },
                    ..held
                };
                self.start_with_picks(project, &coordinator, &plain, true)?;
            }
            _ => self.quest_command(&held.quest, QuestCommand::Cancel)?,
        }
        Ok(())
    }

    /// Where environments the user agreed to add go (the host saves them to settings).
    pub fn set_environment_sink(
        &self,
        sink: UnboundedSender<bellona_core::settings::EnvironmentEntry>,
    ) {
        *self
            .environment_sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(sink);
    }

    /// The user said what to do about a worker that stopped on an error: try again (on
    /// the same computer), run it on this one, cancel the task, or their own words, which
    /// the worker tries again with.
    pub(super) fn failure_answered(&self, need: &Need, text: &str) -> anyhow::Result<()> {
        use orchestrator_ui::orchestrator_core::talk::{FAILED_CANCEL, FAILED_HERE, FAILED_RETRY};
        // The item follows a sign-in under way: the answer is for that.
        if let Some((machine, agent, ..)) = signin::all()
            .into_iter()
            .find(|(_, _, a, p)| a.need == need.id && p.done != Some(Ok(())))
        {
            return self.sign_in_answered(need, &machine, &agent, text);
        }
        let task = need
            .id
            .strip_prefix("failed:")
            .and_then(|r| r.rsplit_once(':'))
            .map(|(t, _)| t.to_string())
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        let worker = need
            .asker
            .worker
            .clone()
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        if text == FAILED_CANCEL {
            if need.quest.is_empty() {
                bail!("That task is gone.");
            }
            return self.quest_command(&need.quest, QuestCommand::Cancel);
        }
        if let Some(machine) = text.strip_prefix("Sign in on ") {
            let ask = signin::Ask {
                project: need.asker.project.clone(),
                coordinator: need.coordinator.clone(),
                quest: need.quest.clone(),
                worker,
                task,
                since: need.created_at,
                need: need.id.clone(),
            };
            return self.start_sign_in(machine, ask);
        }
        if text == FAILED_HERE {
            self.remote_tasks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&task);
        }
        let message = match text {
            FAILED_RETRY => {
                "Try the task again: the user fixed what stopped you last time.".to_string()
            }
            FAILED_HERE => "Try the task again, on this computer this time.".to_string(),
            own => own.to_string(),
        };
        self.message_worker(&need.coordinator, &worker, &message)
    }

    /// Starts signing the agent of `ask`'s worker in on `machine`; the Inbox item follows
    /// it, and the worker starts again there once it's signed in.
    pub(super) fn start_sign_in(&self, machine: &str, ask: signin::Ask) -> anyhow::Result<()> {
        let store = &self.engine(&ask.project)?.store;
        let backend = store
            .list_workers()?
            .into_iter()
            .find(|w| w.task_id == ask.task)
            .map(|w| w.backend)
            .ok_or_else(|| anyhow!("That worker is gone."))?;
        // What its last run named as not signed in (the git host's CLI), else its agent.
        let program = store
            .list_worker_timeline(&ask.task)
            .unwrap_or_default()
            .into_iter()
            .filter(|r| r.task_id == ask.task)
            .find(|r| r.kind == "failed")
            .and_then(|r| signed_out_program(&r.message))
            .unwrap_or(backend);
        let r = self.remote_run(&ask.project, &ask.task, machine)?;
        // Its retry once signed in runs there too, even after Bellona restarted.
        self.remote_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(ask.task.clone(), r.clone());
        let agent = signin::binary(&program);
        let weak = self.handle().map(|rt| Arc::downgrade(&rt));
        let (m, a, who) = (machine.to_string(), agent.clone(), ask.clone());
        let changed: Arc<dyn Fn(signin::Progress) + Send + Sync> = Arc::new(move |p| {
            let Some(rt) = weak.as_ref().and_then(std::sync::Weak::upgrade) else {
                return;
            };
            rt.sign_in_changed(&m, &a, &who, &p);
        });
        signin::start(&r, &program, ask, changed)
    }

    /// Where a sign-in is, for the Inbox; once it's done, the worker tries again there.
    pub(super) fn sign_in_changed(
        &self,
        machine: &str,
        agent: &str,
        ask: &signin::Ask,
        p: &signin::Progress,
    ) {
        let need = signin_need(machine, agent, ask, p, now());
        let mut events = vec![Event::NeedRaised(Box::new(need.clone()))];
        if p.done == Some(Ok(())) {
            events.push(Event::NeedAnswered {
                need: need.id.clone(),
                answer: NeedAnswer {
                    option: None,
                    text: Some(format!("Signed `{agent}` in on {machine}.")),
                    by: Actor::user(),
                    at: now(),
                },
            });
        }
        let _ = self.events.send(events);
        if p.done == Some(Ok(())) {
            signin::stop(machine, agent);
            if !ask.worker.is_empty() {
                let _ = self.message_worker(
                    &ask.coordinator,
                    &ask.worker,
                    &format!("Try the task again: `{agent}` is signed in on {machine} now."),
                );
            }
        }
    }

    /// The user answered a sign-in's item: open its page again, stop it, sign in again,
    /// run the worker on this computer instead, cancel the task, or paste the code the
    /// sign-in page gave them.
    pub(super) fn sign_in_answered(
        &self,
        need: &Need,
        machine: &str,
        agent: &str,
        text: &str,
    ) -> anyhow::Result<()> {
        use orchestrator_ui::orchestrator_core::talk::{
            FAILED_CANCEL, FAILED_HERE, SIGN_IN_AGAIN, SIGN_IN_REOPEN, SIGN_IN_STOP,
        };
        let ask = signin::ask(machine, agent).ok_or_else(|| anyhow!("That sign-in is gone."))?;
        let show = |rt: &Self| {
            if let Some(p) = signin::progress(machine, agent) {
                rt.sign_in_changed(machine, agent, &ask, &p);
            }
        };
        if orchestrator_ui::orchestrator_core::talk::copied(text).is_some() {
            // The Inbox copied the code itself; nothing to send.
            show(self);
            return Ok(());
        }
        match text {
            SIGN_IN_REOPEN => {
                signin::reopen(machine, agent);
                show(self);
            }
            SIGN_IN_STOP => {
                signin::cancel(machine, agent);
                show(self);
            }
            SIGN_IN_AGAIN => self.start_sign_in(machine, ask)?,
            FAILED_HERE | FAILED_CANCEL => {
                signin::stop(machine, agent);
                let _ = self.events.send(vec![Event::NeedAnswered {
                    need: need.id.clone(),
                    answer: NeedAnswer {
                        option: None,
                        text: Some(text.to_string()),
                        by: Actor::user(),
                        at: now(),
                    },
                }]);
                if text == FAILED_CANCEL {
                    return self.quest_command(&ask.quest, QuestCommand::Cancel);
                }
                self.remote_tasks
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .remove(&ask.task);
                self.message_worker(
                    &ask.coordinator,
                    &ask.worker,
                    "Try the task again, on this computer this time.",
                )?;
            }
            code => {
                signin::paste(machine, agent, code)?;
                show(self);
            }
        }
        Ok(())
    }

    /// How `project`'s `task` worker reaches `machine`: the computer it ran on, else the
    /// environment of that name.
    pub(super) fn remote_run(
        &self,
        project: &str,
        task: &str,
        machine: &str,
    ) -> anyhow::Result<remote::RemoteRun> {
        if let Some(r) = self
            .remote_tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(task)
        {
            return Ok(r.clone());
        }
        let env = self
            .places
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .find(|p| p.env.name == machine)
            .map(|p| p.env.clone())
            .ok_or_else(|| anyhow!("{machine} isn't in your environments any more."))?;
        self.place_for(project, &env)?
            .ok_or_else(|| anyhow!("{machine} is this computer."))
    }

    /// The user said whether to add the machine an agent asked for.
    pub(super) fn environment_answered(
        &self,
        need: &Need,
        choice: Option<usize>,
    ) -> anyhow::Result<()> {
        use bellona_core::settings::{EnvironmentEntry, EnvironmentKind};
        let Some(draft) = self.index().adding.remove(&need.id) else {
            bail!("That request isn't waiting any more.");
        };
        let project = need.asker.project.clone();
        self.drop_question(&project, &need.id);
        let at = now();
        if choice != Some(0) {
            self.say(
                Some(&project),
                vec![talk::orchestrator_line(
                    Some(&project),
                    format!("Okay, I didn't add {}.", draft.name),
                    at,
                )],
            );
            return Ok(());
        }
        let entry = EnvironmentEntry {
            id: uuid::Uuid::new_v4(),
            name: draft.name.clone(),
            kind: EnvironmentKind::Ssh {
                host: draft.host.clone(),
                user: draft.user.clone(),
                port: draft.port,
                identity_file: draft.identity_file.clone(),
            },
            icon: None,
            icon_color: None,
        };
        let sink = self
            .environment_sink
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
            .ok_or_else(|| anyhow!("Bellona's settings can't be changed from here."))?;
        sink.send(entry)
            .map_err(|_| anyhow!("Bellona's settings can't be changed from here."))?;
        let bots = self
            .snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .words(Some(&project))
            .bots();
        self.say(
            Some(&project),
            vec![talk::orchestrator_line(
                Some(&project),
                format!(
                    "Added {} ({}) to your environments. Say \"on {}\" in a task to run its {bots} there. You can check the connection in Settings → Environments.",
                    draft.name, draft.host, draft.name
                ),
                at,
            )],
        );
        Ok(())
    }
}
