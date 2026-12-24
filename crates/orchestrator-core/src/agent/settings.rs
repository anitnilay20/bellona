//! `get_settings`: the settings each role may see, as text an agent reads and follows.
//!
//! - The Captain sees everything in the project: policy, rules, every Mate, machines and
//!   accounts.
//! - A Mate sees the project's rules and policy, its own folders and guards, and the
//!   machines.
//! - A Bot sees only what its task must follow: its folders, protected paths, how far it
//!   may go, and the rules about paths, review and approval.
//!
//! Secrets and account emails aren't in the snapshot, so they can't leak from here.

use std::fmt::Write as _;

use super::{Caller, Role, ToolOutput};
use crate::model::*;

/// The settings `caller` may see, with its role's `lessons` and the names the project
/// shows for the roles (`None`: Captain, Mate, Bot).
pub fn role_settings(
    s: &Snapshot,
    caller: &Caller,
    names: Option<[String; 3]>,
    lessons: &str,
) -> ToolOutput {
    let names = names.unwrap_or_else(|| ["Captain".into(), "Mate".into(), "Bot".into()]);
    let Some(project) = caller.project_in(s) else {
        return ToolOutput::error("Bellona couldn't tell which project you're in.");
    };
    let coordinator = caller.coordinator.as_deref().and_then(|c| s.coordinator(c));
    if caller.role != Role::Orchestrator && coordinator.is_none() {
        return ToolOutput::error("Bellona couldn't find your coordinator.");
    }
    let policy = s.policy(&project);
    let rules: Vec<&Rule> = s
        .rules
        .iter()
        .filter(|r| r.project == project && r.enabled)
        .collect();
    let project_name = s.project(&project).map_or(project.as_str(), |p| &p.name);

    let mut out = String::new();
    let me = &names[caller.role.index()];
    let internal = caller.role.name();
    if names.iter().zip(Role::ALL).all(|(n, r)| n == r.name()) {
        let _ = writeln!(
            out,
            "You are the {me} in project {project_name}. Follow these settings: nothing else \
             checks them for you."
        );
    } else {
        let _ = writeln!(
            out,
            "You are the {me} (Bellona's {internal}) in project {project_name}. The user calls \
             the roles {} (Captain), {} (Mates) and {} (Bots): use their names with them. \
             Follow these settings: nothing else checks them for you.",
            names[0], names[1], names[2],
        );
    }

    match caller.role {
        Role::Orchestrator => {
            policy_lines(&mut out, &policy, true);
            rule_lines(&mut out, &rules, |_| true);
            let mine: Vec<&Coordinator> = s
                .coordinators
                .iter()
                .filter(|c| c.project == project)
                .collect();
            out.push_str("\nMates:\n");
            if mine.is_empty() {
                out.push_str("- none yet\n");
            }
            for c in mine {
                coordinator_lines(&mut out, c);
            }
            machine_lines(&mut out, s);
            if !s.accounts.is_empty() {
                out.push_str("\nAgent accounts (label and usage window only):\n");
                for a in &s.accounts {
                    let _ = writeln!(
                        out,
                        "- {} · {}: {}% of its {}h window used",
                        a.agent, a.label, a.window_pct, a.window_hours
                    );
                }
            }
        }
        Role::Coordinator => {
            let c = coordinator.expect("checked above");
            out.push_str("\nYou:\n");
            coordinator_lines(&mut out, c);
            policy_lines(&mut out, &policy, false);
            rule_lines(&mut out, &rules, |_| true);
            machine_lines(&mut out, s);
        }
        Role::Worker => {
            let c = coordinator.expect("checked above");
            let _ = writeln!(
                out,
                "\nYour task: {}, for the {} {}.",
                caller.task.as_deref().unwrap_or("(not named)"),
                names[1],
                c.title
            );
            list_line(
                &mut out,
                "Folders you may change",
                &c.scope,
                "the whole project",
            );
            list_line(
                &mut out,
                "Folders that ask first",
                &c.guards.exclude,
                "none",
            );
            list_line(
                &mut out,
                "Paths you must never change",
                &c.guards.protected,
                "none",
            );
            let approval = policy.worker_approval.unwrap_or(policy.approval);
            let approval = c
                .guards
                .autonomy_cap
                .map_or(approval, |cap| cap.min(approval));
            let _ = writeln!(out, "- Without asking you may: {}", approval.label());
            if !c.memory.brief.trim().is_empty() {
                let _ = writeln!(out, "- Standing instructions: {}", c.memory.brief.trim());
            }
            rule_lines(&mut out, &rules, |r| {
                matches!(
                    r.section,
                    RuleSection::Paths | RuleSection::Review | RuleSection::Approval
                )
            });
        }
    }

    out.push_str("\nLessons:\n");
    if lessons.trim().is_empty() {
        out.push_str("- none yet\n");
    } else {
        out.push_str(lessons.trim());
        out.push('\n');
    }
    ToolOutput::text(out.trim_end().to_string())
}

fn policy_lines(out: &mut String, p: &ProjectPolicy, everything: bool) {
    out.push_str("\nProject settings:\n");
    let _ = writeln!(out, "- Approval: {}", p.approval.label());
    if let Some(a) = p.coordinator_approval {
        let _ = writeln!(out, "- Mates' approval: {}", a.label());
    }
    if let Some(a) = p.worker_approval {
        let _ = writeln!(out, "- Bots' approval: {}", a.label());
    }
    let _ = writeln!(out, "- At most {} Bots at once", p.max_parallel_workers);
    for b in &p.budgets {
        let _ = writeln!(
            out,
            "- Budget {}: ${:.0} a day, ${:.2} used; at the cap: {}",
            b.label,
            b.cap_usd,
            b.used_usd,
            if b.pause { "pause" } else { "ask" }
        );
    }
    let _ = writeln!(
        out,
        "- When a Bot's job is done: {} its worktree, {} its branch once merged",
        if p.archive_on_merge {
            "archive"
        } else {
            "keep"
        },
        if p.delete_branch_on_merge {
            "delete"
        } else {
            "keep"
        },
    );
    if everything {
        if let Some(min) = p.auto_answer_after_min {
            let _ = writeln!(
                out,
                "- Answer a question nobody answered with its recommendation after {min} min"
            );
        }
        let window = match p.on_window_limit {
            WindowAction::Ask => "ask the user",
            WindowAction::Switch => "move new work to the fallback account",
            WindowAction::Pause => "hold new work until it resets",
        };
        let _ = writeln!(out, "- When an account's usage window runs out: {window}");
        for pin in &p.accounts {
            let _ = writeln!(
                out,
                "- {} uses account {}{}",
                pin.agent,
                pin.account.as_deref().unwrap_or("(default)"),
                pin.fallback
                    .as_deref()
                    .map(|f| format!(", falling back to {f}"))
                    .unwrap_or_default()
            );
        }
    }
}

fn rule_lines(out: &mut String, rules: &[&Rule], keep: impl Fn(&Rule) -> bool) {
    let kept: Vec<&&Rule> = rules.iter().filter(|r| keep(r)).collect();
    out.push_str("\nThe user's rules:\n");
    if kept.is_empty() {
        out.push_str("- none\n");
    }
    for r in kept {
        let _ = writeln!(out, "- [{}] {}", section(r.section), r.sentence.trim());
    }
}

fn section(s: RuleSection) -> &'static str {
    match s {
        RuleSection::Routing => "routing",
        RuleSection::Review => "review",
        RuleSection::Autonomy => "autonomy",
        RuleSection::Merge => "merge",
        RuleSection::Approval => "approval",
        RuleSection::Budgets => "budgets",
        RuleSection::Limits => "limits",
        RuleSection::Paths => "paths",
        RuleSection::Accounts => "accounts",
    }
}

fn coordinator_lines(out: &mut String, c: &Coordinator) {
    let g = &c.guards;
    let _ = writeln!(out, "- {} (id {}), agent {}", c.title, c.id, c.agent);
    list_line(out, "  Folders", &c.scope, "a topic, no folders");
    if !g.keywords.is_empty() {
        let _ = writeln!(
            out,
            "  - Words that send work to it: {}",
            g.keywords.join(", ")
        );
    }
    if !g.exclude.is_empty() {
        let _ = writeln!(out, "  - Asks before writing: {}", g.exclude.join(", "));
    }
    if !g.protected.is_empty() {
        let _ = writeln!(out, "  - Never changes: {}", g.protected.join(", "));
    }
    if let Some(cap) = g.autonomy_cap {
        let _ = writeln!(out, "  - Its Bots may at most: {}", cap.label());
    }
    if let Some(b) = g.budget_usd {
        let _ = writeln!(out, "  - Budget: ${b} a day");
    }
    if let Some(m) = g.max_workers {
        let _ = writeln!(out, "  - At most {m} Bots at once");
    }
    if g.ask_before_merge {
        out.push_str("  - Asks the user before merging\n");
    }
    let _ = writeln!(
        out,
        "  - Its Bots run on: {}",
        g.environment
            .as_deref()
            .unwrap_or("this computer, unless a task says where")
    );
    if !c.memory.brief.trim().is_empty() {
        let _ = writeln!(out, "  - Standing instructions: {}", c.memory.brief.trim());
    }
}

fn machine_lines(out: &mut String, s: &Snapshot) {
    out.push_str(
        "\nMachines Bots can run on (Mates and the Captain always run on this computer):\n",
    );
    if s.environments.is_empty() {
        out.push_str("- this computer\n");
    }
    for e in &s.environments {
        let _ = writeln!(out, "- {} ({})", e.name, e.kind.label());
    }
}

fn list_line(out: &mut String, label: &str, items: &[String], none: &str) {
    let text = if items.is_empty() {
        none.to_string()
    } else {
        items.join(", ")
    };
    let _ = writeln!(out, "- {}: {text}", label.trim_start());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Scenario, snapshot};

    #[test]
    fn each_role_sees_its_share() {
        let s = snapshot(Scenario::Busy);
        let c = s.coordinators.first().expect("a coordinator").clone();
        let project = Some(c.project.clone());

        let captain = role_settings(&s, &Caller::orchestrator(project.clone()), None, "");
        assert!(!captain.is_error, "{}", captain.text);
        assert!(captain.text.starts_with("You are the Captain in project"));
        assert!(captain.text.contains("Mates:"));
        assert!(captain.text.contains("Lessons:\n- none yet"));

        let mate = role_settings(
            &s,
            &Caller::coordinator(c.id.clone()),
            Some(["King".into(), "Knight".into(), "Pawn".into()]),
            "- Use gh on new machines. (sso)",
        );
        assert!(mate.text.contains("You are the Knight (Bellona's Mate)"));
        assert!(mate.text.contains("Pawn (Bots)"));
        assert!(mate.text.contains(&format!("(id {})", c.id)));
        assert!(mate.text.ends_with("- Use gh on new machines. (sso)"));
        assert!(!mate.text.contains("Agent accounts"));

        let bot = role_settings(&s, &Caller::worker(c.id.clone(), "T1"), None, "");
        assert!(bot.text.contains("Your task: T1"));
        assert!(bot.text.contains("Paths you must never change"));
        assert!(!bot.text.contains("Mates:"));
        assert!(!bot.text.contains("Agent accounts"));

        let lost = role_settings(&s, &Caller::coordinator("nobody"), None, "");
        assert!(lost.is_error);
    }
}
