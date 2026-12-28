//! The index that turns Bellona's state into the Command Center's snapshot: projects,
//! coordinators, quests, budgets and the merge gate.

use super::*;

impl Index {
    /// The coordinator for a domain named by id, name or `Domain` key, preferring
    /// `project`'s.
    pub fn coordinator(&self, project: Option<&str>, domain: &str) -> Option<CoordinatorId> {
        let key = norm(domain);
        let matches = |(_, (_, id, name)): &(&CoordinatorId, &(ProjectId, String, String))| {
            norm(id) == key || norm(name) == key
        };
        let mut found: Vec<_> = self.coordinators.iter().filter(matches).collect();
        found.sort_by_key(|(id, _)| (*id).clone());
        found
            .iter()
            .find(|(_, (p, _, _))| Some(p.as_str()) == project)
            .or(found.first())
            .map(|(id, _)| (*id).clone())
    }

    pub(super) fn project_of(&self, coordinator: &str) -> Option<ProjectId> {
        self.coordinators
            .get(coordinator)
            .map(|(p, _, _)| p.clone())
    }

    /// Converts one `bellona-core` hierarchy event from `project`'s engine.
    pub fn convert(&mut self, project: &str, event: &HierarchyEvent, now: UnixSecs) -> Vec<Event> {
        match event {
            HierarchyEvent::EpicAssigned {
                epic_id, summary, ..
            } => {
                let id = quest_id(project, &epic_id.to_string());
                self.quests
                    .insert(id.clone(), (project.into(), epic_id.to_string()));
                vec![Event::QuestUpdated(Box::new(new_quest(
                    &id, project, summary, now,
                )))]
            }
            HierarchyEvent::WorkerSpawned {
                task_id,
                domain,
                worktree_path,
                model,
            } => {
                let Some(coordinator) = self.coordinator(Some(project), &domain_key(domain)) else {
                    return Vec::new();
                };
                let task = task_id.to_string();
                let slug = short(&task);
                let quest = quest_id(project, DEFAULT_EPIC);
                self.workers
                    .insert(task, (coordinator.clone(), slug.clone(), quest.clone()));
                let agent = self
                    .projects
                    .get(project)
                    .and_then(|p| p.account.as_ref())
                    .map_or_else(|| "claude".into(), |(_, a)| a.clone());
                vec![Event::WorkerUpdated {
                    coordinator,
                    worker: Worker {
                        slug,
                        agent,
                        model: (!model.is_empty()).then(|| model.clone()),
                        status: WorkerStatus::Running,
                        ctx_pct: 0,
                        worktree: Some(worktree_path.clone()),
                        disk_bytes: 0,
                        quest: Some(quest),
                        last_activity_at: Some(now),
                        spend_usd: 0.0,
                        progress: None,
                        checks: None,
                    },
                }]
            }
            HierarchyEvent::WorkerReported {
                task_id,
                summary,
                passed,
            } => {
                let task = task_id.to_string();
                let Some((coordinator, slug, quest)) = self.workers.get(&task).cloned() else {
                    return Vec::new();
                };
                let checks = passed.map(|passed| Checks {
                    passed,
                    summary: summary.clone(),
                });
                let mut events = vec![Event::WorkerReported {
                    coordinator,
                    worker: slug.clone(),
                    progress: passed.is_none().then(|| summary.clone()),
                    checks: checks.clone(),
                    at: now,
                }];
                // Checks also go in the quest's feed; progress lines would drown it.
                if let Some(checks) = checks {
                    events.push(Event::QuestEventAdded {
                        quest,
                        event: QuestEvent {
                            id: format!("checks-{task}-{now}"),
                            at: now,
                            kind: EventKind::Ci,
                            verb: if checks.passed {
                                "Checks passed"
                            } else {
                                "Checks failed"
                            }
                            .into(),
                            text: format!("{slug}: {}", checks.summary),
                            by: Actor::new(ActorKind::Worker, slug),
                        },
                    });
                }
                events
            }
            HierarchyEvent::WorkerStatusChanged { task_id, status } => {
                let Some((coordinator, slug, _)) = self.workers.get(&task_id.to_string()) else {
                    return Vec::new();
                };
                vec![Event::WorkerStatusChanged {
                    coordinator: coordinator.clone(),
                    worker: slug.clone(),
                    status: map_status(status),
                }]
            }
            HierarchyEvent::DependencyRequest {
                from_task,
                from_domain,
                target_domain,
                reason,
            } => {
                let from = self.coordinator(Some(project), &domain_key(from_domain));
                let target = domain_key(target_domain);
                let quest = self
                    .workers
                    .get(&from_task.to_string())
                    .map(|(_, _, q)| q.clone())
                    .unwrap_or_else(|| quest_id(project, DEFAULT_EPIC));
                match (from, self.coordinator(None, &target)) {
                    // Known on both ends: a contract between coordinators.
                    (Some(from), Some(to)) => vec![Event::QuestEventAdded {
                        quest,
                        event: QuestEvent {
                            id: format!("dep-{from_task}"),
                            at: now,
                            kind: EventKind::Contract,
                            verb: "Asked".into(),
                            text: format!("{from} ↔ {to}: {reason}"),
                            by: Actor::new(ActorKind::Coordinator, from),
                        },
                    }],
                    // The target isn't onboarded here: only the user can bring it in.
                    (Some(from), None) => {
                        vec![Event::NeedRaised(Box::new(access_need(
                            project, &from, &quest, &target, reason, now,
                        )))]
                    }
                    _ => Vec::new(),
                }
            }
            HierarchyEvent::StateConflictRaised {
                conflict_id,
                domains,
                overlapping_files,
            } => {
                let a = self.coordinator(Some(project), &domain_key(&domains.0));
                let b = self.coordinator(Some(project), &domain_key(&domains.1));
                let (Some(a), Some(b)) = (a, b) else {
                    return Vec::new();
                };
                let id = format!("conflict:{conflict_id}");
                // The later side rebases: the first of its workers in conflict.
                if let Some(task) = self
                    .workers
                    .iter()
                    .find(|(_, (c, _, _))| *c == b)
                    .map(|(t, _)| t.clone())
                {
                    self.conflicts.insert(id.clone(), task);
                }
                vec![Event::NeedRaised(Box::new(conflict_need(
                    id,
                    project,
                    &a,
                    &b,
                    overlapping_files,
                    quest_id(project, DEFAULT_EPIC),
                    now,
                )))]
            }
            HierarchyEvent::SandboxDenied {
                denial_id,
                worker_id,
                domain,
                blocked_path,
                reason,
                kind,
            } => {
                let Some(coordinator) = self.coordinator(Some(project), domain) else {
                    return Vec::new();
                };
                let quest = self.quest_of(worker_id, project);
                vec![Event::NeedRaised(Box::new(sandbox_need(
                    project,
                    &coordinator,
                    &quest,
                    denial_id,
                    worker_id,
                    blocked_path,
                    reason,
                    kind,
                    now,
                )))]
            }
            HierarchyEvent::DecisionGateRaised {
                gate_id,
                task_id,
                domain,
                question,
                options,
            } => {
                let Some(coordinator) = self.coordinator(Some(project), domain) else {
                    return Vec::new();
                };
                let task = task_id.to_string();
                let quest = self.quest_of(&task, project);
                let worker = self.workers.get(&task).map(|(_, s, _)| s.clone());
                vec![Event::NeedRaised(Box::new(question_need(
                    project,
                    &coordinator,
                    &quest,
                    gate_id,
                    worker,
                    question,
                    options,
                    now,
                )))]
            }
        }
    }

    pub(super) fn quest_of(&self, task: &str, project: &str) -> QuestId {
        self.workers
            .get(task)
            .map(|(_, _, q)| q.clone())
            .unwrap_or_else(|| quest_id(project, DEFAULT_EPIC))
    }

    /// A budget check: spend for the day, and a `budget` item when workers were paused.
    pub fn budget(
        &mut self,
        project: &str,
        outcome: &BudgetCheckOutcome,
        now: UnixSecs,
    ) -> Vec<Event> {
        match outcome {
            BudgetCheckOutcome::Exceeded {
                spent_usd,
                limit_usd,
                paused_workers,
            } if !paused_workers.is_empty() => {
                self.budget_paused
                    .insert(project.into(), paused_workers.clone());
                let coordinator = paused_workers
                    .iter()
                    .find_map(|t| self.workers.get(t).map(|(c, _, _)| c.clone()))
                    .unwrap_or_default();
                let blocked = paused_workers
                    .iter()
                    .filter_map(|t| self.workers.get(t).map(|(_, s, _)| s.clone()))
                    .collect();
                vec![Event::NeedRaised(Box::new(budget_need(
                    project,
                    &coordinator,
                    *spent_usd,
                    *limit_usd,
                    blocked,
                    now,
                )))]
            }
            _ => Vec::new(),
        }
    }

    /// The merge gate's result for `task` (its Mate asked to merge it): merged, or a
    /// conflict for the user.
    pub fn merge_gate(
        &mut self,
        task: &str,
        outcome: &MergeGateOutcome,
        now: UnixSecs,
    ) -> Vec<Event> {
        let Some((coordinator, slug, quest)) = self.workers.get(task).cloned() else {
            return Vec::new();
        };
        let project = self.project_of(&coordinator).unwrap_or_default();
        let mut events = Vec::new();
        if !outcome.review_findings.is_empty() {
            events.push(Event::QuestEventAdded {
                quest: quest.clone(),
                event: QuestEvent {
                    id: format!("review-{task}"),
                    at: now,
                    kind: EventKind::Review,
                    verb: "Reviewed".into(),
                    text: format!(
                        "{} finding{} on {slug}",
                        outcome.review_findings.len(),
                        if outcome.review_findings.len() == 1 {
                            ""
                        } else {
                            "s"
                        }
                    ),
                    by: Actor::new(ActorKind::Reviewer, "coderabbit"),
                },
            });
        }
        if outcome.merged {
            events.push(Event::WorkerStatusChanged {
                coordinator: coordinator.clone(),
                worker: slug.clone(),
                status: WorkerStatus::Completed,
            });
            events.push(Event::QuestEventAdded {
                quest,
                event: QuestEvent {
                    id: format!("merged-{task}"),
                    at: now,
                    kind: EventKind::Merged,
                    verb: "Merged".into(),
                    text: format!("{slug} into the epic branch"),
                    by: Actor::new(ActorKind::Coordinator, coordinator),
                },
            });
        } else if !outcome.conflicting_files.is_empty() {
            let id = format!("conflict:{task}");
            self.conflicts.insert(id.clone(), task.into());
            events.push(Event::NeedRaised(Box::new(conflict_need(
                id,
                &project,
                &coordinator,
                &coordinator,
                &outcome.conflicting_files,
                quest,
                now,
            ))));
        }
        events
    }
}

/// A usage-window reading from an agent, such as Claude Code's `rate_limit_info`:
/// `{"status": "allowed_warning", "utilization": 0.72, "resetsAt": 1734567890}`.
/// Returns the account's usage and, at [`LIMIT_PCT`] or when rejected, a `limit` item.
pub(crate) fn usage_events(account: &AgentAccount, reading: &Value, now: UnixSecs) -> Vec<Event> {
    let number = |keys: &[&str]| {
        keys.iter()
            .find_map(|k| reading.get(*k).and_then(Value::as_f64))
    };
    let rejected = reading
        .get("status")
        .and_then(Value::as_str)
        .is_some_and(|s| s == "rejected");
    let Some(used) =
        number(&["utilization", "used_percent", "usedPercent"]).or(rejected.then_some(1.0))
    else {
        return Vec::new();
    };
    let pct = if used <= 1.0 { used * 100.0 } else { used };
    let pct = if rejected {
        100
    } else {
        pct.round().clamp(0.0, 100.0) as u8
    };
    let resets_at = number(&["resetsAt", "resets_at"]).map_or(
        now + i64::from(WINDOW_HOURS) * 3600,
        // Milliseconds when it's that large.
        |t| {
            if t > 1e11 {
                (t / 1000.0) as i64
            } else {
                t as i64
            }
        },
    );
    let mut events = vec![Event::AccountUsage {
        account: account.id.clone(),
        window_pct: pct,
        resets_at,
    }];
    if pct >= LIMIT_PCT {
        events.push(Event::NeedRaised(Box::new(limit_need(
            account, pct, resets_at, now,
        ))));
    }
    events
}
