//! Structured plans saved in [`crate::model::Snapshot`].
//!
//! When the user asks for a plan, the Captain creates or reuses the read-only `plan`
//! Mate, which starts a Bot to explore the codebase and hand in a structured plan. The
//! Captain publishes it with `propose_plan` (status [`PlanStatus::Proposed`]); pressing
//! Go transitions it to [`PlanStatus::Started`] and tracks each step's quest stage.

mod saved;

use serde::{Deserialize, Serialize};

pub use saved::{load_plans, plans_path, save_plan};

use crate::model::{CoordinatorId, NeedId, ProjectId, ProposedTask, QuestId, UnixSecs};

/// Lifecycle state of a [`Plan`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlanStatus {
    Drafting,
    #[default]
    Proposed,
    Started,
    Discarded,
}

impl PlanStatus {
    pub fn label(self) -> &'static str {
        match self {
            Self::Drafting => "drafting",
            Self::Proposed => "proposed",
            Self::Started => "started",
            Self::Discarded => "discarded",
        }
    }
}

/// One ordered step in a [`Plan`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanStep {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub scope: String,
    /// Owning Mate id, or `None` when a new Mate is needed or not yet assigned.
    #[serde(default)]
    pub mate: Option<CoordinatorId>,
    #[serde(default)]
    pub needs_new_mate: bool,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    /// Step ids (or 1-based step numbers like `"1"`) that must happen before this step.
    #[serde(default)]
    pub depends_on: Vec<String>,
    /// Quest id spawned for this step after Go.
    #[serde(default)]
    pub quest: Option<QuestId>,
}

impl PlanStep {
    pub fn to_proposed_task(&self) -> ProposedTask {
        let text = if self.scope.trim().is_empty() {
            self.title.clone()
        } else {
            format!("{}: {}", self.title, self.scope.trim())
        };
        ProposedTask {
            text,
            coordinator: self.mate.clone(),
            reason: self.reason.clone(),
        }
    }

    pub fn from_proposed_task(idx: usize, task: &ProposedTask) -> Self {
        Self {
            id: format!("s{}", idx + 1),
            title: task.text.clone(),
            scope: String::new(),
            mate: task.coordinator.clone(),
            needs_new_mate: false,
            reason: task.reason.clone(),
            effort: None,
            depends_on: Vec::new(),
            quest: None,
        }
    }
}

/// An open question attached to a [`Plan`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlanQuestion {
    pub id: String,
    pub question: String,
    #[serde(default)]
    pub answer: Option<String>,
    /// Inbox item id if escalated because it wasn't answered inline.
    #[serde(default)]
    pub need_id: Option<NeedId>,
}

/// A structured plan stored in [`crate::model::Snapshot`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub goal: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub steps: Vec<PlanStep>,
    #[serde(default)]
    pub risks: Vec<String>,
    #[serde(default)]
    pub open_questions: Vec<PlanQuestion>,
    /// Who authored the plan (e.g. `"captain"`, `"plan"`, or a Bot slug).
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub project: Option<ProjectId>,
    /// Associated Captain chat `TalkLine` id.
    #[serde(default)]
    pub line_id: Option<String>,
    /// Quest id of the `plan` Mate's drafting quest, while drafting.
    #[serde(default)]
    pub drafting_quest: Option<QuestId>,
    #[serde(default)]
    pub status: PlanStatus,
    #[serde(default)]
    pub created_at: UnixSecs,
    #[serde(default)]
    pub updated_at: UnixSecs,
}

impl Plan {
    /// Builds a [`Plan`] from the legacy `{text, mate, reason}` list.
    pub fn from_proposed_tasks(
        id: impl Into<String>,
        line_id: Option<String>,
        project: Option<ProjectId>,
        author: impl Into<String>,
        now: UnixSecs,
        tasks: &[ProposedTask],
    ) -> Self {
        let title = match tasks.first() {
            Some(first) if tasks.len() == 1 => first.text.clone(),
            Some(first) => format!("{} (+{} more)", first.text, tasks.len() - 1),
            None => "Plan".to_string(),
        };
        let steps = tasks
            .iter()
            .enumerate()
            .map(|(i, t)| PlanStep::from_proposed_task(i, t))
            .collect();
        Self {
            id: id.into(),
            title,
            goal: String::new(),
            summary: String::new(),
            steps,
            risks: Vec::new(),
            open_questions: Vec::new(),
            author: author.into(),
            project,
            line_id,
            drafting_quest: None,
            status: PlanStatus::Proposed,
            created_at: now,
            updated_at: now,
        }
    }

    pub fn to_proposed_tasks(&self) -> Vec<ProposedTask> {
        self.steps.iter().map(PlanStep::to_proposed_task).collect()
    }

    /// Formats the whole plan as readable markdown (for handing up from Mate to Captain
    /// without losing any steps, dependencies, risks, or open questions).
    pub fn to_markdown(&self) -> String {
        let mut out = String::new();
        out.push_str(&format!("# {}\n", self.title));
        if !self.goal.trim().is_empty() {
            out.push_str(&format!("\nGoal: {}\n", self.goal.trim()));
        }
        if !self.summary.trim().is_empty() {
            out.push_str(&format!("\n{}\n", self.summary.trim()));
        }
        if !self.steps.is_empty() {
            out.push_str("\n## Steps\n");
            for (i, s) in self.steps.iter().enumerate() {
                let owner = if s.needs_new_mate {
                    "needs a new mate".to_string()
                } else {
                    s.mate.clone().unwrap_or_else(|| "unassigned".to_string())
                };
                let effort = s
                    .effort
                    .as_deref()
                    .filter(|e| !e.trim().is_empty())
                    .map(|e| format!(" [{e}]"))
                    .unwrap_or_default();
                let deps = if s.depends_on.is_empty() {
                    String::new()
                } else {
                    format!(" (after {})", s.depends_on.join(", "))
                };
                out.push_str(&format!(
                    "{}. {} — {owner}{effort}{deps}\n",
                    i + 1,
                    s.title
                ));
                if !s.scope.trim().is_empty() {
                    out.push_str(&format!("   Scope: {}\n", s.scope.trim()));
                }
                if let Some(r) = s.reason.as_deref().filter(|r| !r.trim().is_empty()) {
                    out.push_str(&format!("   Reason: {}\n", r.trim()));
                }
            }
        }
        if !self.risks.is_empty() {
            out.push_str("\n## Risks\n");
            for r in &self.risks {
                out.push_str(&format!("- {r}\n"));
            }
        }
        if !self.open_questions.is_empty() {
            out.push_str("\n## Open questions\n");
            for q in &self.open_questions {
                match &q.answer {
                    Some(a) => out.push_str(&format!("- {} → {a}\n", q.question)),
                    None => out.push_str(&format!("- {}\n", q.question)),
                }
            }
        }
        out
    }

    /// Resolves a dependency label (either a step `id` or a 1-based index like `"1"`).
    pub fn resolve_dep(&self, dep: &str) -> Option<usize> {
        let d = dep.trim().trim_start_matches('#');
        if let Some(ix) = self.steps.iter().position(|s| s.id == d) {
            return Some(ix);
        }
        d.parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .filter(|&i| i < self.steps.len())
    }

    /// Returns step indices in dependency order (topological sort, falling back to
    /// declared order if a cycle exists).
    pub fn dependency_order(&self) -> Vec<usize> {
        let n = self.steps.len();
        let mut visited = vec![false; n];
        let mut visiting = vec![false; n];
        let mut order = Vec::with_capacity(n);

        fn visit(
            plan: &Plan,
            i: usize,
            visited: &mut [bool],
            visiting: &mut [bool],
            order: &mut Vec<usize>,
        ) {
            if visited[i] || visiting[i] {
                return;
            }
            visiting[i] = true;
            for dep in &plan.steps[i].depends_on {
                if let Some(di) = plan.resolve_dep(dep) {
                    visit(plan, di, visited, visiting, order);
                }
            }
            visiting[i] = false;
            visited[i] = true;
            order.push(i);
        }

        for i in 0..n {
            visit(self, i, &mut visited, &mut visiting, &mut order);
        }
        order
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dependency_order_places_prerequisites_first() {
        let plan = Plan {
            id: "p1".into(),
            title: "Add SSO".into(),
            steps: vec![
                PlanStep {
                    id: "web".into(),
                    title: "Add login button".into(),
                    depends_on: vec!["api".into()],
                    ..Default::default()
                },
                PlanStep {
                    id: "api".into(),
                    title: "Add OIDC endpoint".into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        assert_eq!(plan.dependency_order(), vec![1, 0]);
    }

    #[test]
    fn legacy_tasks_round_trip_to_plan() {
        let tasks = vec![ProposedTask {
            text: "Wire API".into(),
            coordinator: Some("api".into()),
            reason: Some("Owns endpoints".into()),
        }];
        let plan = Plan::from_proposed_tasks("pl-1", None, Some("proj".into()), "captain", 10, &tasks);
        assert_eq!(plan.status, PlanStatus::Proposed);
        assert_eq!(plan.steps.len(), 1);
        assert_eq!(plan.to_proposed_tasks(), tasks);
        let md = plan.to_markdown();
        assert!(md.contains("Wire API"));
        assert!(md.contains("Owns endpoints"));
    }
}
