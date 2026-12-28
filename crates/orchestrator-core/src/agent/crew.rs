//! The Captain's hold on its Mates: `message_mate`, `remove_mate` and `change_setting`,
//! and the settings `change_setting` may change.
//!
//! A change that lets agents do more without asking (more approval, a higher or no
//! budget, more Bots at once, fewer protected paths, more folders, merging without asking)
//! is reported by [`change_policy`] and [`change_mate`], so the app can ask the user
//! first. The rest apply at once.

use serde_json::{Value, json};

use super::{Caller, Command};
use crate::coordinators::CoordinatorDraft;
use crate::model::*;

/// One setting the Captain changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingChange {
    pub setting: String,
    pub value: String,
    /// The Mate whose setting it is; `None`: the project's.
    pub mate: Option<String>,
}

/// The project's settings the Captain may change, with what each takes.
pub const PROJECT_SETTINGS: &[(&str, &str)] = &[
    (
        "approval",
        "how far agents' work may go without asking: read_only_plan, ask_on_write, scoped_auto_approve or full_access",
    ),
    (
        "mate_approval",
        "the same for Mates, or `same` to follow `approval`",
    ),
    (
        "bot_approval",
        "the same for Bots, or `same` to follow `approval`",
    ),
    (
        "max_parallel_workers",
        "how many Bots run at once in the project, 1 to 32",
    ),
    (
        "daily_budget_usd",
        "what the project may spend a day, in USD, or `none`",
    ),
    (
        "on_window_limit",
        "when an agent account's usage window runs out: ask, switch (to its fallback account) or pause",
    ),
];

/// A Mate's settings the Captain may change (with `mate`), with what each takes.
pub const MATE_SETTINGS: &[(&str, &str)] = &[
    (
        "folders",
        "the globs it owns, comma-separated (services/api/**)",
    ),
    (
        "exclude",
        "globs inside its folders that ask first, comma-separated",
    ),
    (
        "protected",
        "globs its Bots may never change, comma-separated",
    ),
    ("keywords", "words that are its area, comma-separated"),
    (
        "agent",
        "the agent its Bots run, or `project` to follow the project's",
    ),
    (
        "autonomy",
        "the most its Bots may do without asking (as `approval`), or `none` for no cap",
    ),
    (
        "budget_usd",
        "what its Bots may spend a day, in whole USD, or `none`",
    ),
    (
        "max_workers",
        "how many of its Bots run at once, 1 to 32, or `none`",
    ),
    (
        "ask_before_merge",
        "true to ask the user before any of its PRs merges",
    ),
    ("brief", "standing instructions for every Bot it starts"),
    (
        "environment",
        "the machine its Bots run on, by name, or `this computer`",
    ),
];

/// The three tools, as `tools/list` shows them.
pub(super) fn tools() -> Vec<Value> {
    let writes = json!({ "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false });
    let settings: Vec<&str> = PROJECT_SETTINGS
        .iter()
        .chain(MATE_SETTINGS)
        .map(|(k, _)| *k)
        .collect();
    let list = |set: &[(&str, &str)]| {
        set.iter()
            .map(|(k, what)| format!("{k} ({what})"))
            .collect::<Vec<_>>()
            .join("; ")
    };
    vec![
        json!({
            "name": "message_mate",
            "title": "Message a Mate",
            "description": "Writes to one of your Mates: it reads it in a turn that starts now. Use it to steer work you handed it, pass on what the user said about its task, or ask where something stands; its answer shows in its chat and in its posts.",
            "inputSchema": { "type": "object", "properties": {
                "mate": { "type": "string", "description": "The Mate's id, from list_mates." },
                "text": { "type": "string", "description": "What to tell it, in full." },
            }, "required": ["mate", "text"], "additionalProperties": false },
            "annotations": writes,
        }),
        json!({
            "name": "remove_mate",
            "title": "Remove a Mate",
            "description": "Removes a Mate the user no longer wants, from the project's settings. The user confirms it in their Inbox first; the reply says it's waiting. Its running Bots stop then (their worktrees and branches stay), and its tasks and chat stay in the history. The setup Mate can't be removed.",
            "inputSchema": { "type": "object", "properties": {
                "mate": { "type": "string", "description": "The Mate's id, from list_mates." },
            }, "required": ["mate"], "additionalProperties": false },
            "annotations": { "readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false },
        }),
        json!({
            "name": "change_setting",
            "title": "Change a setting",
            "description": format!(
                "Changes one setting of the project, or of a Mate when `mate` is given. A change that lets agents do more without asking (more approval, a higher or no budget, more Bots at once, fewer protected or excluded paths, more folders, merging without asking) waits for the user's yes in their Inbox; the rest apply at once. Change settings only when the user asked, or to follow their rules. get_settings shows where they stand. Project settings: {}. Mate settings: {}.",
                list(PROJECT_SETTINGS),
                list(MATE_SETTINGS)
            ),
            "inputSchema": { "type": "object", "properties": {
                "setting": { "type": "string", "enum": settings, "description": "Which setting." },
                "value": { "type": "string", "description": "Its new value, as the description says." },
                "mate": { "type": "string", "description": "The Mate whose setting it is, from list_mates. Leave out for a project setting." },
            }, "required": ["setting", "value"], "additionalProperties": false },
            "annotations": writes,
        }),
    ]
}

/// Turns a call of one of the three tools into a [`Command`]; `None` for other tools.
pub(super) fn parse(name: &str, arguments: &Value) -> Option<Result<Command, String>> {
    let string = |key: &str| -> Result<String, String> {
        arguments
            .get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(Into::into)
            .ok_or_else(|| format!("`{key}` is required"))
    };
    let parsed = match name {
        "message_mate" => (|| {
            Ok(Command::MessageMate {
                caller: Caller::default(),
                mate: string("mate")?,
                text: string("text")?,
            })
        })(),
        "remove_mate" => string("mate").map(|mate| Command::RemoveMate {
            caller: Caller::default(),
            mate,
        }),
        "change_setting" => (|| {
            let setting = string("setting")?;
            let mate = string("mate").ok();
            let known = match mate {
                Some(_) => MATE_SETTINGS,
                None => PROJECT_SETTINGS,
            };
            if !known.iter().any(|(k, _)| *k == setting) {
                return Err(match mate {
                    Some(_) => format!("A Mate has no setting `{setting}`."),
                    None if MATE_SETTINGS.iter().any(|(k, _)| *k == setting) => {
                        format!("`{setting}` is a Mate's setting: say which Mate (`mate`).")
                    }
                    None => format!("The project has no setting `{setting}`."),
                });
            }
            // A brief may be cleared; every other setting needs a value.
            let value = match arguments.get("value").and_then(Value::as_str) {
                Some(v) if setting == "brief" || !v.trim().is_empty() => v.trim().to_string(),
                _ => return Err("`value` is required".into()),
            };
            Ok(Command::ChangeSetting {
                caller: Caller::default(),
                change: SettingChange {
                    setting,
                    value,
                    mate,
                },
            })
        })(),
        _ => return None,
    };
    Some(parsed)
}

fn autonomy(value: &str) -> Result<Autonomy, String> {
    serde_json::from_value::<Autonomy>(Value::String(value.trim().to_string())).map_err(|_| {
        format!(
            "`{value}` isn't an approval level: read_only_plan, ask_on_write, scoped_auto_approve \
             or full_access."
        )
    })
}

fn none(value: &str) -> bool {
    matches!(
        value.trim().to_ascii_lowercase().as_str(),
        "none" | "off" | "no limit" | "unlimited" | ""
    )
}

fn number(value: &str, what: &str) -> Result<f64, String> {
    value
        .trim()
        .trim_start_matches('$')
        .parse::<f64>()
        .ok()
        .filter(|n| n.is_finite() && *n > 0.0)
        .ok_or_else(|| format!("{what} needs a number above 0 (or `none`), not `{value}`."))
}

fn count(value: &str, what: &str) -> Result<u8, String> {
    value
        .trim()
        .parse::<u8>()
        .ok()
        .filter(|n| (1..=32).contains(n))
        .ok_or_else(|| format!("{what} needs a number from 1 to 32, not `{value}`."))
}

fn list(value: &str) -> Vec<String> {
    value
        .split([',', '\n'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn label(a: Autonomy) -> &'static str {
    match a {
        Autonomy::ReadOnlyPlan => "read_only_plan",
        Autonomy::AskOnWrite => "ask_on_write",
        Autonomy::ScopedAutoApprove => "scoped_auto_approve",
        Autonomy::FullAccess => "full_access",
    }
}

/// Changes `setting` of `policy` to `value`. Returns what it lets agents do that they
/// couldn't before, in words for the user: empty when nothing.
pub fn change_policy(
    policy: &mut ProjectPolicy,
    setting: &str,
    value: &str,
) -> Result<Vec<String>, String> {
    let mut wider = Vec::new();
    match setting {
        "approval" => {
            let next = autonomy(value)?;
            if next > policy.approval {
                wider.push(format!(
                    "agents' approval goes from {} to {}",
                    label(policy.approval),
                    label(next)
                ));
            }
            policy.approval = next;
        }
        "mate_approval" | "bot_approval" => {
            let next = match value.trim() {
                "same" | "none" => None,
                v => Some(autonomy(v)?),
            };
            let (slot, who) = if setting == "mate_approval" {
                (&mut policy.coordinator_approval, "Mates'")
            } else {
                (&mut policy.worker_approval, "Bots'")
            };
            let before = slot.unwrap_or(policy.approval);
            let after = next.unwrap_or(policy.approval);
            if after > before {
                wider.push(format!(
                    "{who} approval goes from {} to {}",
                    label(before),
                    label(after)
                ));
            }
            *slot = next;
        }
        "max_parallel_workers" => {
            let n = count(value, "max_parallel_workers")?;
            if n > policy.max_parallel_workers {
                wider.push(format!(
                    "up to {n} Bots run at once (was {})",
                    policy.max_parallel_workers
                ));
            }
            policy.max_parallel_workers = n;
        }
        "daily_budget_usd" => {
            let project = policy.project.clone();
            let at = policy.budgets.iter().position(|b| b.scope == project);
            let before = at.map(|i| policy.budgets[i].cap_usd);
            if none(value) {
                if let Some(cap) = before {
                    wider.push(format!("the project's ${cap} daily cap goes away"));
                }
                policy.budgets.retain(|b| b.scope != project);
            } else {
                let cap = number(value, "daily_budget_usd")?;
                match before {
                    None => {}
                    Some(old) if cap > old => wider.push(format!(
                        "the project's daily cap goes from ${old} to ${cap}"
                    )),
                    Some(_) => {}
                }
                match at {
                    Some(i) => policy.budgets[i].cap_usd = cap,
                    None => policy.budgets.push(Budget {
                        scope: project.clone(),
                        label: project,
                        cap_usd: cap,
                        used_usd: 0.0,
                        pause: true,
                    }),
                }
            }
        }
        "on_window_limit" => {
            policy.on_window_limit = match value.trim().to_ascii_lowercase().as_str() {
                "ask" => WindowAction::Ask,
                "switch" => WindowAction::Switch,
                "pause" => WindowAction::Pause,
                other => {
                    return Err(format!(
                        "on_window_limit is ask, switch or pause, not `{other}`."
                    ));
                }
            };
        }
        other => return Err(format!("The project has no setting `{other}`.")),
    }
    Ok(wider)
}

/// Changes `setting` of a Mate (`draft`, from [`CoordinatorDraft::of`]) to `value`.
/// Returns what it lets its Bots do that they couldn't before: empty when nothing.
pub fn change_mate(
    draft: &mut CoordinatorDraft,
    setting: &str,
    value: &str,
) -> Result<Vec<String>, String> {
    let mut wider = Vec::new();
    let g = &mut draft.guards;
    let dropped = |before: &[String], after: &[String]| -> Vec<String> {
        before
            .iter()
            .filter(|b| !after.contains(b))
            .cloned()
            .collect()
    };
    match setting {
        "folders" => {
            let next = list(value);
            let added: Vec<String> = dropped(&next, &draft.scope);
            if !added.is_empty() {
                wider.push(format!("it also owns {}", added.join(", ")));
            }
            draft.scope = next;
        }
        "exclude" => {
            let next = list(value);
            let gone = dropped(&g.exclude, &next);
            if !gone.is_empty() {
                wider.push(format!("{} no longer ask first", gone.join(", ")));
            }
            g.exclude = next;
        }
        "protected" => {
            let next = list(value);
            let gone = dropped(&g.protected, &next);
            if !gone.is_empty() {
                wider.push(format!("its Bots may change {}", gone.join(", ")));
            }
            g.protected = next;
        }
        "keywords" => g.keywords = list(value),
        "agent" => {
            let next = match value.trim() {
                "project" | "none" | "" => None,
                v => Some(v.to_string()),
            };
            g.agent = next.clone();
            draft.agent = next;
        }
        "autonomy" => {
            let next = if none(value) {
                None
            } else {
                Some(autonomy(value)?)
            };
            let rank = |a: Option<Autonomy>| a.unwrap_or(Autonomy::FullAccess);
            if rank(next) > rank(g.autonomy_cap) {
                wider.push(match next {
                    Some(a) => format!("its Bots may go up to {}", label(a)),
                    None => "its Bots lose their approval cap".into(),
                });
            }
            g.autonomy_cap = next;
        }
        "budget_usd" => {
            let next = if none(value) {
                None
            } else {
                let n = number(value, "budget_usd")?;
                Some(n.ceil().min(f64::from(u32::MAX)) as u32)
            };
            match (g.budget_usd, next) {
                (Some(old), None) => wider.push(format!("its ${old} daily cap goes away")),
                (Some(old), Some(new)) if new > old => {
                    wider.push(format!("its daily cap goes from ${old} to ${new}"))
                }
                _ => {}
            }
            g.budget_usd = next;
        }
        "max_workers" => {
            let next = if none(value) {
                None
            } else {
                Some(count(value, "max_workers")?)
            };
            match (g.max_workers, next) {
                (Some(old), None) => wider.push(format!("its limit of {old} Bots goes away")),
                (Some(old), Some(new)) if new > old => {
                    wider.push(format!("up to {new} of its Bots run at once (was {old})"))
                }
                _ => {}
            }
            g.max_workers = next;
        }
        "ask_before_merge" => {
            let next = match value.trim().to_ascii_lowercase().as_str() {
                "true" | "yes" | "on" => true,
                "false" | "no" | "off" => false,
                other => return Err(format!("ask_before_merge is true or false, not `{other}`.")),
            };
            if g.ask_before_merge && !next {
                wider.push("its PRs may merge without asking you".into());
            }
            g.ask_before_merge = next;
        }
        "brief" => draft.brief = value.trim().to_string(),
        "environment" => {
            g.environment = match value.trim().to_ascii_lowercase().as_str() {
                "this computer" | "local" | "none" | "" => None,
                _ => Some(value.trim().to_string()),
            };
        }
        other => return Err(format!("A Mate has no setting `{other}`.")),
    }
    Ok(wider)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_tools_parse() {
        let call = |name: &str, args: Value| parse(name, &args).unwrap();
        assert_eq!(
            call("message_mate", json!({ "mate": "api", "text": "Use v2" })),
            Ok(Command::MessageMate {
                caller: Caller::default(),
                mate: "api".into(),
                text: "Use v2".into(),
            })
        );
        assert!(call("remove_mate", json!({})).is_err());
        assert!(
            call(
                "change_setting",
                json!({ "setting": "budget_usd", "value": "5" })
            )
            .unwrap_err()
            .contains("Mate's setting")
        );
        assert!(
            call(
                "change_setting",
                json!({ "setting": "approval", "value": "x", "mate": "api" })
            )
            .is_err()
        );
        assert!(parse("list_needs", &json!({})).is_none());
    }

    #[test]
    fn widening_changes_are_told_apart() {
        let mut p = ProjectPolicy {
            project: "p".into(),
            ..Default::default()
        };
        assert!(
            change_policy(&mut p, "approval", "read_only_plan")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            change_policy(&mut p, "approval", "full_access")
                .unwrap()
                .len(),
            1
        );
        assert!(
            change_policy(&mut p, "max_parallel_workers", "2")
                .unwrap()
                .is_empty()
        );
        assert!(
            !change_policy(&mut p, "max_parallel_workers", "9")
                .unwrap()
                .is_empty()
        );
        // A first cap only narrows; raising or removing it widens.
        assert!(
            change_policy(&mut p, "daily_budget_usd", "10")
                .unwrap()
                .is_empty()
        );
        assert_eq!(p.budgets[0].cap_usd, 10.0);
        assert!(
            !change_policy(&mut p, "daily_budget_usd", "none")
                .unwrap()
                .is_empty()
        );
        assert!(p.budgets.is_empty());
        assert!(change_policy(&mut p, "on_window_limit", "later").is_err());

        let mut d = CoordinatorDraft {
            project: "p".into(),
            id: Some("api".into()),
            title: "api".into(),
            scope: vec!["api/**".into()],
            guards: Guards {
                protected: vec!["api/keys/**".into()],
                max_workers: Some(2),
                ask_before_merge: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(
            change_mate(&mut d, "protected", "api/keys/**, api/env/**")
                .unwrap()
                .is_empty()
        );
        assert!(
            !change_mate(&mut d, "protected", "api/env/**")
                .unwrap()
                .is_empty()
        );
        assert!(change_mate(&mut d, "max_workers", "1").unwrap().is_empty());
        assert!(
            !change_mate(&mut d, "max_workers", "none")
                .unwrap()
                .is_empty()
        );
        assert!(
            !change_mate(&mut d, "ask_before_merge", "false")
                .unwrap()
                .is_empty()
        );
        assert!(
            change_mate(&mut d, "autonomy", "ask_on_write")
                .unwrap()
                .is_empty()
        );
        assert!(!change_mate(&mut d, "autonomy", "none").unwrap().is_empty());
        assert!(
            !change_mate(&mut d, "folders", "api/**, shared/**")
                .unwrap()
                .is_empty()
        );
        assert!(change_mate(&mut d, "brief", "").unwrap().is_empty());
        assert_eq!(d.scope, vec!["api/**", "shared/**"]);
    }
}
