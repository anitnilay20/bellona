//! Coordinator levels (spec §8, R16): XP for each quest merged without rework, the
//! level curve, and level-up prompts.
//!
//! A level never changes a rule by itself. Reaching one raises an Inbox item that offers
//! the next approval step; answering yes saves an Autonomy rule. At most one such item a
//! day; the others wait in the daily recap. [`Progress`] is what the host persists.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::derive::earns_xp;
use crate::model::*;

/// XP for one quest merged without rework.
pub const XP_PER_QUEST: u32 = 40;
/// How many credited quest ids [`Progress`] remembers.
const CREDITED_KEEP: usize = 500;
/// The prefix of a level-up item's id: `level:{coordinator}:{level}`.
pub const NEED_PREFIX: &str = "level:";

/// XP from `level` to the next one: 100 × level.
pub fn xp_to_next(level: u8) -> u32 {
    100 * u32::from(level.max(1))
}

/// The level and the percent of the way to the next, for a total of `xp`. Level 1 starts
/// at 0 XP, level 2 at 100, level 3 at 300, level 4 at 600.
pub fn level_for(xp: u32) -> (u8, u8) {
    let mut level = 1u8;
    let mut left = xp;
    while level < u8::MAX && left >= xp_to_next(level) {
        left -= xp_to_next(level);
        level += 1;
    }
    let pct = (left * 100 / xp_to_next(level)).min(99) as u8;
    (level, pct)
}

/// The total XP for `level` and `pct` of the way to the next ([`level_for`] reversed).
pub fn xp_of(level: u8, pct: u8) -> u32 {
    let below: u32 = (1..level.max(1)).map(xp_to_next).sum();
    below + xp_to_next(level) * u32::from(pct.min(99)) / 100
}

/// XP earned by one merged quest.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credit {
    pub quest: QuestId,
    pub coordinator: CoordinatorId,
    pub xp: u32,
}

/// A coordinator that reached a new level.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LevelUp {
    pub coordinator: CoordinatorId,
    pub project: ProjectId,
    pub level: u8,
    pub at: UnixSecs,
}

/// What the host keeps between runs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Progress {
    /// Total XP per coordinator. Coordinators without an entry keep the level their
    /// runtime reports.
    pub xp: BTreeMap<CoordinatorId, u32>,
    /// Merged quests already looked at, newest last.
    pub credited: Vec<QuestId>,
    /// The highest level each coordinator was seen at.
    pub seen: BTreeMap<CoordinatorId, u8>,
    /// The local day (days since the epoch) of the last level-up item.
    pub prompt_day: i64,
    /// Level-ups that didn't get an item, for the recap.
    pub held: Vec<LevelUp>,
    /// The level-up whose item waits for an answer: raised again after a restart.
    pub pending: Option<LevelUp>,
}

impl Progress {
    /// Credits each newly merged quest once: [`XP_PER_QUEST`] to every coordinator on it,
    /// when it merged without rework (otherwise nothing).
    pub fn credit(&mut self, s: &Snapshot) -> Vec<Credit> {
        let mut credits = Vec::new();
        for q in s.quests.iter().filter(|q| q.stage == Stage::Merged) {
            if self.credited.contains(&q.id) {
                continue;
            }
            self.credited.push(q.id.clone());
            if !earns_xp(q) {
                continue;
            }
            for c in &q.coordinators {
                // A coordinator's first XP here starts from the level its runtime reports.
                if !self.xp.contains_key(c) {
                    let (level, pct) = s.coordinator(c).map_or((1, 0), |c| (c.level, c.xp_pct));
                    self.xp.insert(c.clone(), xp_of(level, pct));
                    self.seen.entry(c.clone()).or_insert(level.max(1));
                }
                *self.xp.entry(c.clone()).or_default() += XP_PER_QUEST;
                credits.push(Credit {
                    quest: q.id.clone(),
                    coordinator: c.clone(),
                    xp: XP_PER_QUEST,
                });
            }
        }
        let extra = self.credited.len().saturating_sub(CREDITED_KEEP);
        self.credited.drain(..extra);
        credits
    }

    /// Marks merged quests as looked at without crediting them, so the first run doesn't
    /// pay out for history.
    pub fn skip_merged(&mut self, s: &Snapshot) {
        for q in s.quests.iter().filter(|q| q.stage == Stage::Merged) {
            if !self.credited.contains(&q.id) {
                self.credited.push(q.id.clone());
            }
        }
    }

    /// Sets the level and XP bar of each coordinator that has earned XP here.
    pub fn apply(&self, s: &mut Snapshot) {
        for c in &mut s.coordinators {
            if let Some(xp) = self.xp.get(&c.id) {
                (c.level, c.xp_pct) = level_for(*xp);
            }
        }
    }

    /// Coordinators whose level rose since they were last seen. Marks them seen.
    pub fn level_ups(&mut self, s: &Snapshot, now: UnixSecs) -> Vec<LevelUp> {
        let mut ups = Vec::new();
        for c in &s.coordinators {
            let Some(xp) = self.xp.get(&c.id) else {
                continue;
            };
            let (level, _) = level_for(*xp);
            let seen = self.seen.entry(c.id.clone()).or_insert(1);
            if level > *seen {
                *seen = level;
                ups.push(LevelUp {
                    coordinator: c.id.clone(),
                    project: c.project.clone(),
                    level,
                    at: now,
                });
            }
        }
        ups
    }

    /// The one level-up that gets an Inbox item today, if today has none yet. The rest go
    /// to [`Progress::held`]. Level-ups with no approval step left to offer are held too.
    pub fn route(&mut self, s: &Snapshot, ups: Vec<LevelUp>, today: i64) -> Option<LevelUp> {
        let mut prompt = None;
        for up in ups {
            let offerable = s
                .coordinator(&up.coordinator)
                .and_then(|c| next_step(c.autonomy))
                .is_some();
            if prompt.is_none() && offerable && self.prompt_day < today {
                self.prompt_day = today;
                self.pending = Some(up.clone());
                prompt = Some(up);
            } else {
                self.held.push(up);
            }
        }
        prompt
    }

    /// The item for the pending level-up while `s` doesn't have it (after a restart, or
    /// right after [`Progress::route`]). Forgets the level-up once its item is answered,
    /// or when there is nothing left to offer.
    pub fn pending_need(&mut self, s: &Snapshot) -> Option<Need> {
        let up = self.pending.clone()?;
        let id = need_id(&up.coordinator, up.level);
        match s.needs.iter().find(|n| n.id == id) {
            Some(n) => {
                if n.state == NeedState::Answered {
                    self.pending = None;
                }
                None
            }
            None => {
                let need = need(s, &up);
                if need.is_none() {
                    self.pending = None;
                }
                need
            }
        }
    }

    /// Forgets held level-ups from before `since` (the recap shows a day at a time).
    pub fn prune_held(&mut self, since: UnixSecs) {
        self.held.retain(|u| u.at >= since);
    }
}

/// The approval step after `a`, if there is one.
pub fn next_step(a: Autonomy) -> Option<Autonomy> {
    match a {
        Autonomy::ReadOnlyPlan => Some(Autonomy::AskOnWrite),
        Autonomy::AskOnWrite => Some(Autonomy::ScopedAutoApprove),
        Autonomy::ScopedAutoApprove => Some(Autonomy::FullAccess),
        Autonomy::FullAccess => None,
    }
}

pub fn need_id(coordinator: &str, level: u8) -> NeedId {
    format!("{NEED_PREFIX}{coordinator}:{level}")
}

/// The Inbox item for `up`: offer the coordinator its next approval step.
pub fn need(s: &Snapshot, up: &LevelUp) -> Option<Need> {
    let c = s.coordinator(&up.coordinator)?;
    let step = next_step(c.autonomy)?;
    Some(Need {
        id: need_id(&c.id, up.level),
        kind: NeedKind::Level,
        asker: Asker {
            project: c.project.clone(),
            coordinator: c.id.clone(),
            worker: None,
            agent: Some(c.agent.clone()),
            detail: None,
        },
        question: format!(
            "{} reached Lv {}. Let it work with {} from now on?",
            c.id,
            up.level,
            step.label()
        ),
        why: Why {
            rule: None,
            text: Some(format!(
                "Lv {} · it's on {} now. {}",
                up.level,
                c.autonomy.label(),
                crate::text::XP_DEFINITION
            )),
        },
        options: vec![format!("Allow {}", step.label()), "Not yet".into()],
        recommended: 1,
        blocked: Vec::new(),
        created_at: up.at,
        coordinator: c.id.clone(),
        quest: String::new(),
        escalated_via: None,
        state: NeedState::Open,
        snoozed_until: None,
        answer: None,
        reminded_at: None,
        auto_answer_at: None,
    })
}

/// The rule a level-up answer saves: none for "Not yet".
pub fn rule_for(s: &Snapshot, need: &Need, answer: &NeedAnswer) -> Option<Rule> {
    if need.kind != NeedKind::Level || answer.option != Some(0) {
        return None;
    }
    let level = need.id.rsplit(':').next()?;
    let c = s.coordinator(&need.coordinator)?;
    let step = next_step(c.autonomy)?;
    Some(Rule {
        id: rule_id(need)?,
        project: c.project.clone(),
        section: RuleSection::Autonomy,
        sentence: format!(
            "Let {} work with {} (reached Lv {level})",
            c.id,
            step.label()
        ),
        when: format!("coordinator = {}", c.id),
        then: format!("approval: {}", step.label()),
        enabled: true,
        last_fired_at: None,
        fired_this_week: 0,
    })
}

/// The approval step enabled Autonomy rules grant `coordinator`: the highest `then` of
/// the rules shaped `coordinator = <id>` → `approval: <mode>`, which accepted level-ups
/// save. Hosts hold the coordinator's workers to it on top of the project's policy.
pub fn granted(rules: &[Rule], coordinator: &str) -> Option<Autonomy> {
    let when = format!("coordinator = {coordinator}");
    rules
        .iter()
        .filter(|r| r.enabled && r.section == RuleSection::Autonomy && r.when.trim() == when)
        .filter_map(|r| r.then.trim().strip_prefix("approval:"))
        .filter_map(|label| {
            Autonomy::ALL
                .into_iter()
                .find(|a| a.label() == label.trim())
        })
        .max()
}

/// The autonomy `c` runs with: its project's policy, raised by any grant in `rules`.
pub fn effective_autonomy(policy: &ProjectPolicy, rules: &[Rule], c: &Coordinator) -> Autonomy {
    let base = policy.coordinator_approval.unwrap_or(policy.approval);
    granted(rules, &c.id).map_or(base, |g| g.max(base))
}

/// The id of the rule a level-up item saves when accepted.
pub fn rule_id(need: &Need) -> Option<RuleId> {
    let rest = need.id.strip_prefix(NEED_PREFIX)?;
    let (coordinator, level) = rest.rsplit_once(':')?;
    Some(format!("level-{coordinator}-lv{level}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Scenario, snapshot};

    #[test]
    fn the_level_curve() {
        assert_eq!(level_for(0), (1, 0));
        assert_eq!(level_for(99), (1, 99));
        assert_eq!(level_for(100), (2, 0));
        assert_eq!(level_for(250), (2, 75));
        assert_eq!(level_for(300), (3, 0));
        assert_eq!(level_for(600), (4, 0));
        for xp in [0, 99, 100, 250, 300, 640] {
            let (level, pct) = level_for(xp);
            assert_eq!(level_for(xp_of(level, pct)), (level, pct));
        }
    }

    #[test]
    fn merged_quests_pay_once_and_level_ups_are_rationed() {
        let mut s = snapshot(Scenario::Normal);
        let quest = s
            .quests
            .iter()
            .position(earns_xp)
            .expect("a clean merge in the fixtures");
        let coordinator = s.quests[quest].coordinators[0].clone();
        for c in s.coordinators.iter_mut().filter(|c| c.id == coordinator) {
            (c.level, c.xp_pct) = (1, 0);
        }
        let mut p = Progress::default();
        let credits = p.credit(&s);
        assert!(credits.iter().any(|c| c.coordinator == coordinator));
        assert!(p.credit(&s).is_empty(), "each quest pays once");

        // Two more clean merges: 120 XP, Lv 2 and 20 of the 200 to Lv 3.
        for n in 0..2 {
            let mut q = s.quests[quest].clone();
            q.id = format!("again-{n}");
            s.quests.push(q);
        }
        p.credit(&s);
        p.apply(&mut s);
        let c = s.coordinator(&coordinator).unwrap();
        assert_eq!((c.level, c.xp_pct), (2, 10));

        s.coordinators
            .iter_mut()
            .find(|c| c.id == coordinator)
            .unwrap()
            .autonomy = Autonomy::AskOnWrite;
        let ups = p.level_ups(&s, 1_000);
        assert_eq!(ups.len(), 1);
        assert!(p.level_ups(&s, 1_000).is_empty(), "seen once");
        let today = 20_000;
        let up = p.route(&s, ups.clone(), today).expect("first prompt today");
        assert!(p.route(&s, ups, today).is_none(), "one a day");
        assert_eq!(p.held.len(), 1);

        let need = p.pending_need(&s).expect("raised until answered");
        assert_eq!(need, super::need(&s, &up).unwrap());
        assert_eq!(need.kind, NeedKind::Level);
        assert!(need.options[0].contains("scoped"));
        let yes = NeedAnswer {
            option: Some(0),
            text: None,
            by: Actor::user(),
            at: 2_000,
        };
        let rule = rule_for(&s, &need, &yes).unwrap();
        assert_eq!(rule.section, RuleSection::Autonomy);
        assert_eq!(rule.id, format!("level-{coordinator}-lv2"));
        let no = NeedAnswer {
            option: Some(1),
            ..yes
        };
        assert!(rule_for(&s, &need, &no).is_none());

        // In the snapshot and open: nothing to raise. Answered: forgotten.
        let mut answered = need.clone();
        s.needs.push(answered.clone());
        assert!(p.pending_need(&s).is_none());
        assert!(p.pending.is_some());
        answered.state = NeedState::Answered;
        *s.needs.last_mut().unwrap() = answered;
        assert!(p.pending_need(&s).is_none());
        assert!(p.pending.is_none());
    }

    #[test]
    fn an_accepted_level_up_raises_the_coordinator_until_its_rule_goes() {
        use crate::runtime::Event;
        let mut s = snapshot(Scenario::Normal);
        s.coordinators[0].autonomy = Autonomy::AskOnWrite;
        let c = s.coordinators[0].clone();
        let project = c.project.clone();
        s.policies.retain(|p| p.project != project);
        s.policies.push(ProjectPolicy {
            project: project.clone(),
            approval: Autonomy::AskOnWrite,
            ..Default::default()
        });
        let need = super::need(
            &s,
            &LevelUp {
                coordinator: c.id.clone(),
                project: project.clone(),
                level: 2,
                at: 1_000,
            },
        );
        let need = need.expect("a next step to offer");
        let yes = NeedAnswer {
            option: Some(0),
            text: None,
            by: Actor::user(),
            at: 2_000,
        };
        let rule = rule_for(&s, &need, &yes).unwrap();
        let step = Autonomy::ScopedAutoApprove;
        let others: Vec<Rule> = s
            .rules
            .iter()
            .filter(|r| r.project == project)
            .cloned()
            .collect();

        let mut with = others.clone();
        with.push(rule.clone());
        s.apply(Event::RulesChanged {
            project: project.clone(),
            rules: with.clone(),
        });
        assert_eq!(granted(&s.rules, &c.id), Some(step));
        assert_eq!(s.coordinator(&c.id).unwrap().autonomy, step);
        // Its next level offers the step after.
        assert_eq!(
            next_step(s.coordinator(&c.id).unwrap().autonomy),
            next_step(step)
        );

        // Turned off in the Rules editor: back to the project's mode.
        let mut off = rule.clone();
        off.enabled = false;
        let mut without = others.clone();
        without.push(off);
        s.apply(Event::RulesChanged {
            project: project.clone(),
            rules: without,
        });
        assert_eq!(granted(&s.rules, &c.id), None);
        assert_eq!(s.coordinator(&c.id).unwrap().autonomy, Autonomy::AskOnWrite);

        // A grant never lowers: a read-only rule leaves the policy's mode.
        let mut low = rule;
        low.then = format!("approval: {}", Autonomy::ReadOnlyPlan.label());
        let mut lowered = others;
        lowered.push(low);
        s.apply(Event::RulesChanged {
            project,
            rules: lowered,
        });
        assert_eq!(s.coordinator(&c.id).unwrap().autonomy, Autonomy::AskOnWrite);
    }
}
