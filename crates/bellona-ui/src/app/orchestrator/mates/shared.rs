//! Tasks several Mates share. The Captain hands the first Mate its share with
//! `start_task`, then each other Mate its own with that task's id (`quest`): one quest
//! shows them all, and the Captain rolls their posts up into one (see `rollups`).

use orchestrator_ui::orchestrator_core::talk as core_talk;

use super::*;

impl CoreRuntime {
    /// Hands Mate `mate` its share (`text`) of task `quest`, which other Mates work on
    /// too. `from` says who sent it. Returns the quest.
    pub(in crate::app::orchestrator) fn join_task(
        &self,
        mate: &str,
        quest: &str,
        text: &str,
        picks: TaskPicks,
        from: &str,
    ) -> anyhow::Result<QuestId> {
        let text = text.trim();
        if text.is_empty() {
            bail!("Say what its share is first.");
        }
        let (project, epic) = self
            .index()
            .quests
            .get(quest)
            .cloned()
            .ok_or_else(|| anyhow!("There's no task {quest}. quest_status shows one."))?;
        let theirs = self
            .index()
            .project_of(mate)
            .ok_or_else(|| anyhow!("There's no Mate {mate}. list_mates shows them."))?;
        if theirs != project {
            bail!("{mate} is in another project than task {quest}.");
        }
        if self.paused(&project) {
            bail!("Resume first: new work is paused.");
        }
        let mut q = {
            let s = self.snapshot.read().unwrap_or_else(PoisonError::into_inner);
            s.quest(quest)
                .cloned()
                .ok_or_else(|| anyhow!("There's no task {quest}."))?
        };
        if q.stage == Stage::Closed {
            bail!("Task {quest} is closed: start a new one without `quest`.");
        }
        // The Mate it was handed to first, should its update not be shown yet.
        if let Some(first) = self.index().mate_tasks.get(quest).map(|t| t.mate.clone())
            && !q.coordinators.contains(&first)
        {
            q.coordinators.insert(0, first);
        }
        if q.coordinators.iter().any(|c| c == mate) {
            bail!("{mate} already works on task {quest}: message_mate tells it more.");
        }
        self.check_guards(&project, mate)?;
        let others = q.coordinators.clone();
        q.coordinators.push(mate.to_string());
        let engine = self.engine(&project)?;
        let at = now();
        let note = save_note(
            &engine.store,
            &epic,
            "Shared with",
            &format!("{mate}: from {from}"),
            None,
            at,
        );
        let _ = engine.store.record_epic_event(
            &epic,
            ROUTED,
            &serde_json::json!({ "coordinator": mate }).to_string(),
        );
        self.index()
            .mate_tasks
            .entry(quest.to_string())
            .or_insert(MateTask {
                mate: mate.to_string(),
                picks,
                at,
            });
        let _ = self.events.send(vec![
            Event::QuestUpdated(Box::new(q)),
            Event::QuestEventAdded {
                quest: quest.to_string(),
                event: note,
            },
        ]);
        // The Mates already on it hear who joined, for their next turn.
        for other in &others {
            if let Some(waker) = self.mate_waker(&project, other) {
                waker.note(&format!(
                    "{mate} now works on task {quest} too, on its share: {}",
                    one_line(text)
                ));
            }
        }
        let message = core_talk::shared_task_message(from, quest, &others, text);
        let heading = format!("Your share of a task from {from}: {}", one_line(text));
        self.mate_on_task(&project, mate, quest, &message, heading, text)?;
        Ok(quest.to_string())
    }
}
