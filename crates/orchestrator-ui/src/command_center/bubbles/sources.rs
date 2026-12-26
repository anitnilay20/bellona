//! Where bubbles come from (§3.2–3.4): the Captain's newest line (thinking, an answer,
//! a plan, the plan started, or a note of its own), a Mate's escalation, answer or merge,
//! and a Bot's milestones and failures. What was already there at the first look is
//! history and never pops up.

use std::collections::HashSet;

use bellona_components::motion;
use orchestrator_core::{
    derive,
    model::{Snapshot, Stage, TalkFrom, TalkLine, UnixSecs, WorkerStatus},
    talk,
};

use super::super::CommandCenter;
use super::super::drawer::Who;
use super::{BOT_GAP_SECS, BOT_SECS, Bubble, BubbleAction, CARD_SECS, Look, Urgency};

/// The first sentence of `text` as plain words, for a bubble's three lines.
pub(super) fn summary(text: &str) -> String {
    let plain = orchestrator_core::text::plain(text);
    let first = plain
        .split("\n\n")
        .find(|p| !p.trim().is_empty())
        .unwrap_or_default();
    let words = first.split_whitespace().collect::<Vec<_>>().join(" ");
    // Up to the first sentence's end, when one comes soon enough.
    match words
        .char_indices()
        .find(|(i, c)| *i > 20 && matches!(c, '.' | '!' | '?'))
    {
        Some((i, _)) if i < 220 => words[..=i].to_string(),
        _ => words,
    }
}

impl CommandCenter {
    /// Every bubble that wants the screen now, before [`super::pick`].
    pub(in crate::command_center) fn bubble_candidates(
        &mut self,
        s: &Snapshot,
        now: UnixSecs,
    ) -> Vec<Bubble> {
        let mut out: Vec<Bubble> = Vec::new();
        self.captain_bubble(s, &mut out);
        self.mate_bubbles(s, now, &mut out);
        self.bot_bubbles(s);
        out.extend(self.bubbles.bot.iter().cloned());
        let clock = motion::clock();
        // The first look: everything there now is history (but a Captain still
        // thinking is happening now).
        if self.bubbles.old.is_none() {
            self.bubbles.old = Some(
                out.iter()
                    .filter(|b| b.look != Look::Thinking)
                    .map(|b| b.key.clone())
                    .collect(),
            );
        }
        let old = self.bubbles.old.as_ref().cloned().unwrap_or_default();
        for b in &mut out {
            b.born = *self.bubbles.born.entry(b.key.clone()).or_insert(clock);
        }
        out.retain(|b| !old.contains(&b.key) && !self.bubbles.dismissed.contains(&b.key));
        // Timed out: gone for good.
        let expired: Vec<String> = out
            .iter()
            .filter(|b| self.bubbles.expires(b).is_some_and(|at| clock >= at))
            .map(|b| b.key.clone())
            .collect();
        for k in &expired {
            self.bubbles.dismissed.insert(k.clone());
        }
        out.retain(|b| !expired.contains(&b.key));
        self.bubbles
            .bot
            .retain(|b| !expired.contains(&b.key) && clock - b.born < BOT_SECS + 1.0);
        out
    }

    /// The Captain's newest line: thinking while it's being written, then a plan, the
    /// plan started, an answer, or a note of its own.
    fn captain_bubble(&self, s: &Snapshot, out: &mut Vec<Bubble>) {
        let lines: Vec<&TalkLine> = s.talk.iter().filter(|l| talk::in_chat(l, None)).collect();
        let Some(ix) = lines.iter().rposition(|l| l.from == TalkFrom::Orchestrator) else {
            return;
        };
        let l = lines[ix];
        let bubble = |key: String, urgency, look, text: String, actions, timeout| Bubble {
            key,
            who: Who::Captain,
            urgency,
            look,
            text,
            actions,
            timeout,
            born: 0.0,
            halo_once: false,
        };
        // Still being written: three dots at the tower until the answer comes.
        if l.pending {
            out.push(bubble(
                format!("think:{}", l.id),
                Urgency::Answer,
                Look::Thinking,
                String::new(),
                Vec::new(),
                None,
            ));
            return;
        }
        if !l.tasks.is_empty() {
            if self.plans.is_discarded(&l.id) {
                return;
            }
            let n = l.tasks.len();
            if self.plans.started(&l.id).is_some() {
                let mut actions = Vec::new();
                if let Some(q) = &l.quest {
                    actions.push(BubbleAction::OpenQuest(q.clone()));
                }
                if self.plans.can_undo(&l.id) {
                    actions.push(BubbleAction::Undo);
                }
                out.push(bubble(
                    format!("started:{}", l.id),
                    Urgency::Answer,
                    Look::Card,
                    format!("Started {n} part{}.", if n == 1 { "" } else { "s" }),
                    actions,
                    Some(CARD_SECS),
                ));
                return;
            }
            let first = l.tasks.first().map(|t| t.text.clone()).unwrap_or_default();
            let text = match n {
                1 => format!("One part: {first}"),
                _ => format!("{} parts: {first}…", spelled(n)),
            };
            out.push(bubble(
                format!("plan:{}", l.id),
                Urgency::Plan,
                Look::Card,
                text,
                vec![
                    BubbleAction::Go(l.id.clone()),
                    BubbleAction::EditPlan(l.id.clone()),
                ],
                // A plan waiting for Go needs you: it doesn't time out.
                None,
            ));
            return;
        }
        let replied = l.asked.is_some()
            || ix > 0
                && lines[ix - 1].from == TalkFrom::User
                && talk::internal_note(&lines[ix - 1].text).is_none();
        let mut actions = Vec::new();
        if let Some(c) = super::super::spotlight::subject(s, l) {
            actions.push(BubbleAction::OpenMate(c.clone()));
            actions.push(BubbleAction::SeeFeed(c));
        }
        if let Some(q) = &l.quest {
            actions.insert(0, BubbleAction::OpenQuest(q.clone()));
        }
        if let Some((c, w)) = &l.worker {
            actions.insert(
                0,
                BubbleAction::OpenChat(Who::Bot {
                    mate: c.clone(),
                    bot: w.clone(),
                }),
            );
        }
        // One action for a note of its own; two for an answer.
        actions.truncate(if replied { 2 } else { 1 });
        let mut b = bubble(
            format!("talk:{}", l.id),
            if replied {
                Urgency::Answer
            } else {
                Urgency::Progress
            },
            Look::Card,
            summary(&l.text),
            actions,
            Some(CARD_SECS),
        );
        b.halo_once = !replied;
        out.push(b);
    }

    /// A Mate speaks when it asks you something, answers in its own chat, or merges.
    fn mate_bubbles(&self, s: &Snapshot, now: UnixSecs, out: &mut Vec<Bubble>) {
        for p in s
            .plans
            .iter()
            .filter(|p| p.status == orchestrator_core::plan::PlanStatus::Drafting)
        {
            let Some(plan_mate) = s.coordinators.iter().find(|c| {
                orchestrator_core::coordinators::is_plan_id(&c.id)
                    && p.project.as_deref().is_none_or(|pr| pr == c.project)
            }) else {
                continue;
            };
            let step = plan_mate
                .workers
                .iter()
                .find(|w| w.status == WorkerStatus::Running)
                .and_then(|w| w.progress.as_deref())
                .filter(|a| !a.trim().is_empty())
                .unwrap_or("Inspecting codebase…");
            out.push(Bubble {
                key: format!("drafting:{}", p.id),
                who: Who::Mate(plan_mate.id.clone()),
                urgency: Urgency::Progress,
                look: Look::Card,
                text: format!("Drafting plan: {} — {step}", p.title),
                actions: vec![BubbleAction::OpenChat(Who::Mate(plan_mate.id.clone()))],
                timeout: None,
                born: 0.0,
                halo_once: false,
            });
        }
        for n in derive::open_needs(s, now) {
            let who = match s.coordinator(&n.coordinator) {
                Some(c) => Who::Mate(c.id.clone()),
                None => Who::Captain,
            };
            out.push(Bubble {
                key: format!("need:{}", n.id),
                who: who.clone(),
                urgency: Urgency::NeedsYou,
                look: Look::Card,
                text: summary(&n.question),
                actions: vec![
                    BubbleAction::Answer(n.id.clone()),
                    BubbleAction::OpenChat(who),
                ],
                timeout: None,
                born: 0.0,
                halo_once: false,
            });
        }
        for l in s
            .talk
            .iter()
            .filter(|l| l.from == TalkFrom::Orchestrator && !l.pending)
        {
            let Some(c) = l
                .coordinator
                .as_deref()
                .filter(|c| s.coordinator(c).is_some())
            else {
                continue;
            };
            out.push(Bubble {
                key: format!("talk:{}", l.id),
                who: Who::Mate(c.to_string()),
                urgency: Urgency::Answer,
                look: Look::Card,
                text: summary(&l.text),
                actions: vec![BubbleAction::OpenChat(Who::Mate(c.to_string()))],
                timeout: Some(CARD_SECS),
                born: 0.0,
                halo_once: false,
            });
        }
        for q in s.quests.iter().filter(|q| q.stage == Stage::Merged) {
            let Some(c) = q.coordinators.iter().find(|c| s.coordinator(c).is_some()) else {
                continue;
            };
            out.push(Bubble {
                key: format!("merged:{}", q.id),
                who: Who::Mate(c.clone()),
                urgency: Urgency::Progress,
                look: Look::Card,
                text: format!("Merged: {}", q.title),
                actions: vec![BubbleAction::OpenQuest(q.id.clone())],
                timeout: Some(CARD_SECS),
                born: 0.0,
                halo_once: false,
            });
        }
    }

    /// A Bot speaks for milestones and failures only (finished, failed, hit a conflict),
    /// at most once in 30 s.
    fn bot_bubbles(&mut self, s: &Snapshot) {
        let now: std::collections::HashMap<(String, String), WorkerStatus> = s
            .workers()
            .map(|(c, w)| {
                (
                    (c.id.clone(), w.slug.clone()),
                    derive::effective_status(s, c, w),
                )
            })
            .collect();
        let Some(before) = self.bubbles.statuses.replace(now.clone()) else {
            return;
        };
        let clock = motion::clock();
        let mut spoke: HashSet<(String, String)> = HashSet::new();
        for ((mate, bot), status) in &now {
            if before.get(&(mate.clone(), bot.clone())) == Some(status) {
                continue;
            }
            let w = s
                .coordinator(mate)
                .and_then(|c| c.workers.iter().find(|w| &w.slug == bot));
            let (words, urgency) = match status {
                WorkerStatus::Completed => (
                    match w.and_then(|w| w.checks.as_ref()) {
                        Some(ch) => derive::checks_pill(ch).0.to_string(),
                        None => "finished".to_string(),
                    },
                    Urgency::Progress,
                ),
                WorkerStatus::Failed => ("stopped on a failure".to_string(), Urgency::Failure),
                WorkerStatus::Conflict => ("hit a merge conflict".to_string(), Urgency::Failure),
                _ => continue,
            };
            let id = (mate.clone(), bot.clone());
            if self
                .bubbles
                .bot_last
                .get(&id)
                .is_some_and(|t| clock - t < BOT_GAP_SECS)
                || !spoke.insert(id.clone())
            {
                continue;
            }
            self.bubbles.bot_last.insert(id, clock);
            self.bubbles.bot_seq += 1;
            let who = Who::Bot {
                mate: mate.clone(),
                bot: bot.clone(),
            };
            self.bubbles.bot.push(Bubble {
                key: format!("bot:{mate}:{bot}:{}", self.bubbles.bot_seq),
                who: who.clone(),
                urgency,
                look: Look::Pill,
                text: words,
                actions: vec![BubbleAction::OpenChat(who)],
                timeout: Some(BOT_SECS),
                born: clock,
                halo_once: false,
            });
        }
    }
}

/// "Two", "Three"… for a plan's opening words.
fn spelled(n: usize) -> String {
    const WORDS: [&str; 9] = [
        "Two", "Three", "Four", "Five", "Six", "Seven", "Eight", "Nine", "Ten",
    ];
    WORDS
        .get(n.wrapping_sub(2))
        .map_or_else(|| n.to_string(), |w| w.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_summary_is_the_first_sentence_in_plain_words() {
        assert_eq!(
            summary(
                "**api** is merging the export endpoint now. Then it runs the checks.\n\nMore below."
            ),
            "api is merging the export endpoint now."
        );
        assert_eq!(summary("Short."), "Short.");
        assert_eq!(spelled(4), "Four");
        assert_eq!(spelled(14), "14");
    }
}
