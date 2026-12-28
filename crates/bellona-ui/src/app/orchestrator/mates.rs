//! The Mates. Each runs as its project's agent with the Mate tools: on the user's
//! messages in its chat, on work the Captain hands it, and when one of its Bots ends. It
//! starts, steers, stops, merges and removes its Bots itself ([`CoreRuntime::bot_for`]);
//! Bellona only carries out what it asks.

use std::process::Command;

use orchestrator_ui::orchestrator_core::agent::{BotAction, BotDraft, Caller};
use orchestrator_ui::orchestrator_core::talk as core_talk;

use super::talk::AgentSpec;
use super::*;

/// Everything that runs Mate `caller` once: its agent, scoped to the Mate tools.
#[derive(Clone)]
pub(super) struct MateSpec {
    pub(super) agent: AgentSpec,
    pub(super) caller: Caller,
}

impl MateSpec {
    /// The command that runs the Mate once on `prompt`.
    pub(super) fn command(&self, prompt: &str) -> Option<Command> {
        self.agent.command(
            prompt,
            bellona_core::ApprovalMode::AskOnWriteShell,
            &self.caller,
        )
    }
}

/// Wakes a Mate later, when one of its Bots ends, without holding the runtime.
#[derive(Clone)]
pub(super) struct MateWaker {
    spec: MateSpec,
    project: ProjectId,
    root: PathBuf,
    snapshot: Arc<RwLock<Snapshot>>,
    events: UnboundedSender<Vec<Event>>,
    sessions: Arc<super::sessions::SessionPool>,
    tokio: Option<&'static tokio::runtime::Runtime>,
}

impl MateWaker {
    /// Tells the Mate its Bot on `task` ended, and how. Its reply goes in its chat.
    pub(super) fn bot_ended(&self, task: &str, ended: &str) {
        self.wake(
            &core_talk::bot_ended_message(task, ended),
            format!("A Bot ended: {}", one_line(task)),
            || {},
        );
    }

    /// Hands the Mate what its Bots reported and which went quiet; `done` runs once its
    /// turn is over.
    pub(super) fn reports(
        &self,
        reports: &[String],
        quiet: &[String],
        done: impl FnOnce() + Send + 'static,
    ) {
        let heading = match (reports.len(), quiet.len()) {
            (0, q) => format!("{q} quiet Bot{}", if q == 1 { "" } else { "s" }),
            (r, _) => format!("{r} Bot update{}", if r == 1 { "" } else { "s" }),
        };
        self.wake(
            &core_talk::bots_report_message(reports, quiet),
            heading,
            done,
        );
    }

    /// Runs the Mate once on `text` (a question or an answer for it), its reply under
    /// `heading` in its chat.
    pub(in crate::app::orchestrator) fn tell(&self, text: &str, heading: String) {
        self.wake(text, heading, || {});
    }

    /// Says `text` in the Mate's chat, without a turn: for the record, and its next turn.
    pub(in crate::app::orchestrator) fn note(&self, text: &str) {
        let mut line = talk::orchestrator_line(Some(&self.project), text.to_string(), now());
        line.coordinator = self.spec.caller.coordinator.clone();
        talk::save_lines(&self.root, std::slice::from_ref(&line));
        let _ = self.events.send(vec![Event::Said(Box::new(line))]);
    }

    /// Runs the Mate once on `text`, its reply under `heading` in its chat. `done` runs
    /// when the turn is over, or at once when the Mate can't run.
    fn wake(&self, text: &str, heading: String, done: impl FnOnce() + Send + 'static) {
        let Some(mate) = self.spec.caller.coordinator.clone() else {
            return done();
        };
        let (full_prompt, delta_prompt) = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            let Some(c) = s.coordinator(&mate) else {
                return done();
            };
            (
                mate_prompt_from(&s, c, text),
                core_talk::mate_delta_briefing(&s, c, text),
            )
        };
        let fallback = self.spec.command(&full_prompt);
        if fallback.is_none() && self.tokio.is_none() {
            return done();
        }
        let mut answer = talk::orchestrator_line(
            Some(&self.project),
            format!("{heading}\n\nLooking at it…"),
            now(),
        );
        answer.coordinator = Some(mate.clone());
        answer.pending = true;
        talk::save_lines(&self.root, std::slice::from_ref(&answer));
        let _ = self
            .events
            .send(vec![Event::Said(Box::new(answer.clone()))]);
        self.sessions.run(
            self.tokio,
            super::sessions::TurnRequest {
                project: self.project.clone(),
                coordinator: Some(mate),
                root: self.root.clone(),
                options: self.spec.agent.options.clone(),
                caller: self.spec.caller.clone(),
                delta_prompt,
                full_prompt,
                fallback,
                urgent: false,
                answer,
                heading: Some(heading),
                events: self.events.clone(),
                done: Box::new(done),
            },
        );
    }
}

/// What a Mate reads: its skill, then the turn's facts.
fn mate_prompt_from(s: &Snapshot, c: &Coordinator, text: &str) -> String {
    let skill = bellona_core::skills::role_skill_text("mate").unwrap_or_default();
    format!("{skill}\n\n{}", core_talk::mate_briefing(s, c, text))
}

/// The first line of `text`, cut to a readable length.
fn one_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(100) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_string(),
    }
}

impl CoreRuntime {
    /// What runs Mate `mate` of `project` once. `None` when no agent can.
    pub(super) fn mate_spec(&self, project: &str, mate: &str) -> Option<MateSpec> {
        Some(MateSpec {
            agent: self.agent_spec(project, Some(mate))?,
            caller: Caller {
                project: Some(project.to_string()),
                ..Caller::coordinator(mate)
            },
        })
    }

    /// Wakes `mate` when a Bot of its ends or asks. `None` when there's no such Mate or no
    /// agent can run it.
    pub(super) fn mate_waker(&self, project: &str, mate: &str) -> Option<MateWaker> {
        self.snapshot
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .coordinator(mate)?;
        Some(MateWaker {
            spec: self.mate_spec(project, mate)?,
            project: project.to_string(),
            root: self.project_root(project).ok()?,
            snapshot: self.snapshot.clone(),
            events: self.events.clone(),
            sessions: self.sessions.clone(),
            tokio: self.tokio,
        })
    }

    /// Compact delta prompt for Mate `mate` on a warm/resumed session.
    pub(super) fn mate_delta_prompt(&self, mate: &str, text: &str) -> String {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        match s.coordinator(mate) {
            Some(c) => core_talk::mate_delta_briefing(&s, c, text),
            None => text.to_string(),
        }
    }

    /// What Mate `mate` reads for `text`.
    pub(super) fn mate_prompt(&self, mate: &str, text: &str) -> String {
        let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
        match s.coordinator(mate) {
            Some(c) => mate_prompt_from(&s, c, text),
            None => text.to_string(),
        }
    }

    /// Hands `text` to Mate `mate` as a task of its own: a quest for it, then a turn of
    /// the Mate, which starts its Bots. With no agent to run the Mate, one Bot starts on
    /// the whole task. `from` says who sent it ("the Captain", "you"). Returns the quest.
    pub(super) fn hand_to_mate(
        &self,
        mate: &str,
        text: &str,
        picks: TaskPicks,
        from: &str,
    ) -> anyhow::Result<QuestId> {
        let text = text.trim();
        if text.is_empty() {
            bail!("Say what to do first.");
        }
        let project = self
            .index()
            .project_of(mate)
            .ok_or_else(|| anyhow!("There's no Mate {mate}. list_mates shows them."))?;
        if self.paused(&project) {
            bail!("Resume first: new work is paused.");
        }
        self.check_guards(&project, mate)?;
        let engine = self.engine(&project)?;
        let epic = engine.dispatch_epic(text)?.to_string();
        let quest = quest_id(&project, &epic);
        let at = now();
        {
            let mut ix = self.index();
            ix.quests
                .insert(quest.clone(), (project.clone(), epic.clone()));
            ix.mate_tasks.insert(
                quest.clone(),
                MateTask {
                    mate: mate.to_string(),
                    picks: picks.clone(),
                    at,
                },
            );
        }
        let mut q = new_quest(&quest, &project, text, at);
        q.coordinators = vec![mate.to_string()];
        let note = save_note(
            &engine.store,
            &epic,
            "Sent to",
            &format!("{mate}: from {from}"),
            None,
            at,
        );
        let _ = engine.store.record_epic_event(
            &epic,
            ROUTED,
            &serde_json::json!({ "coordinator": mate }).to_string(),
        );
        let _ = self.events.send(vec![
            Event::QuestUpdated(Box::new(q)),
            Event::QuestEventAdded {
                quest: quest.clone(),
                event: note,
            },
        ]);
        let message = format!(
            "(From {from}) A new task for you, quest {quest}:\n\n{text}\n\nPlan it and start your \
             Bots for it with start_bot (pass quest {quest})."
        );
        let heading = format!("New task from {from}: {}", one_line(text));
        self.mate_on_task(&project, mate, &quest, &message, heading, text)?;
        Ok(quest)
    }

    /// Gives Mate `mate` a turn on `message` about task `quest`, its reply under `heading`
    /// in its chat. With no agent to run the Mate, one Bot starts on the whole `text`.
    pub(super) fn mate_on_task(
        &self,
        project: &str,
        mate: &str,
        quest: &str,
        message: &str,
        heading: String,
        text: &str,
    ) -> anyhow::Result<()> {
        let full_prompt = self.mate_prompt(mate, message);
        let delta_prompt = self.mate_delta_prompt(mate, message);
        let spec = self.mate_spec(project, mate);
        let fallback = spec.as_ref().and_then(|s| s.command(&full_prompt));
        let Some(spec) = spec.filter(|_| fallback.is_some() || self.tokio.is_some()) else {
            self.start_bot(project, mate, &bot_for_all(text, quest))?;
            return Ok(());
        };
        let mut answer =
            talk::orchestrator_line(Some(project), format!("{heading}\n\nPlanning it…"), now());
        answer.coordinator = Some(mate.to_string());
        answer.quest = Some(quest.to_string());
        answer.pending = true;
        let root = spec.agent.root.clone();
        talk::save_lines(&root, std::slice::from_ref(&answer));
        let _ = self
            .events
            .send(vec![Event::Said(Box::new(answer.clone()))]);
        self.sessions.run(
            self.tokio,
            super::sessions::TurnRequest {
                project: project.to_string(),
                coordinator: Some(mate.to_string()),
                root,
                options: spec.agent.options,
                caller: spec.caller,
                delta_prompt,
                full_prompt,
                fallback,
                urgent: false,
                answer,
                heading: Some(heading),
                events: self.events.clone(),
                done: Box::new(|| {}),
            },
        );
        Ok(())
    }
}

/// One Bot on the whole task, when the Mate can't plan it itself.
fn bot_for_all(text: &str, quest: &str) -> BotDraft {
    BotDraft {
        task: text.to_string(),
        quest: Some(quest.to_string()),
        machine: None,
        agent: None,
    }
}

mod bots;
mod digest;
mod shared;
pub(crate) use digest::Digests;
