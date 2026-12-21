//! Project rules (§7G): the Rules editor's sections, where each one saves, and turning a
//! plain-language sentence into the structured form shown on its row.
//!
//! Team-shareable sections (routing, review, merge, approval, protected paths) save in the
//! repository's `.bellona/project.json`; personal ones (autonomy, budgets, limits,
//! accounts) save in the user's own settings.

use crate::model::{NeedKind, Rule, RuleSection};

impl RuleSection {
    /// The Rules editor's sections, in its order.
    pub const ALL: [RuleSection; 9] = [
        RuleSection::Routing,
        RuleSection::Review,
        RuleSection::Autonomy,
        RuleSection::Merge,
        RuleSection::Approval,
        RuleSection::Budgets,
        RuleSection::Limits,
        RuleSection::Paths,
        RuleSection::Accounts,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Routing => "Routing",
            Self::Review => "Review",
            Self::Autonomy => "Autonomy",
            Self::Merge => "Merge policy",
            Self::Approval => "Approval mode",
            Self::Budgets => "Budgets",
            Self::Limits => "Limits",
            Self::Paths => "Protected paths",
            Self::Accounts => "Accounts",
        }
    }

    /// One sentence under the section's title.
    pub fn description(self) -> &'static str {
        match self {
            Self::Routing => "Which agent takes which kind of work.",
            Self::Review => "Who reviews a PR before it can merge.",
            Self::Autonomy => "What agents decide on their own, and when they ask you.",
            Self::Merge => "When a finished PR merges, and how.",
            Self::Approval => "How far each role may go without asking.",
            Self::Budgets => "Daily spending caps, and what happens at the cap.",
            Self::Limits => "How much runs at once, and what's cleaned up after a merge.",
            Self::Paths => "Files agents must not change without someone's say-so.",
            Self::Accounts => {
                "Which sign-in each agent uses here, and what to do when its window runs out."
            }
        }
    }

    pub fn storage(self) -> Storage {
        match self {
            Self::Routing | Self::Review | Self::Merge | Self::Approval | Self::Paths => {
                Storage::Team
            }
            Self::Autonomy | Self::Budgets | Self::Limits | Self::Accounts => Storage::Personal,
        }
    }

    /// The structured form's `then` when a sentence doesn't say.
    fn default_then(self, agent: Option<&str>) -> String {
        match self {
            Self::Routing => format!("agent: {}", agent.unwrap_or("claude")),
            Self::Review => format!("reviewer: {}", agent.unwrap_or("coderabbit")),
            Self::Merge => "merge: squash".into(),
            Self::Paths => "policy: ask user".into(),
            Self::Budgets => "action: pause".into(),
            Self::Autonomy | Self::Approval | Self::Limits | Self::Accounts => "ask: user".into(),
        }
    }
}

/// Where a section's rules are saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Storage {
    /// The repository's `.bellona/project.json`, shared with everyone on the project.
    Team,
    /// The user's Bellona settings.
    Personal,
}

impl Storage {
    pub fn label(self) -> &'static str {
        match self {
            Self::Team => "Saves to .bellona/project.json · shared with the team",
            Self::Personal => "Saves to your Bellona settings · only you",
        }
    }
}

/// Kinds the auto-answer rule never answers: approvals of shell or infra commands, sandbox
/// denials, merges, cross-project access, conflicts and level-ups.
pub const NEVER_AUTO_ANSWER: [NeedKind; 6] = [
    NeedKind::Approval,
    NeedKind::Sandbox,
    NeedKind::Pr,
    NeedKind::Access,
    NeedKind::Conflict,
    NeedKind::Level,
];

/// The agents a sentence can name, by the words people use for them.
const AGENTS: [(&str, &str); 6] = [
    ("claude", "claude"),
    ("codex", "codex"),
    ("gemini", "gemini"),
    ("antigravity", "gemini"),
    ("coderabbit", "coderabbit"),
    ("code rabbit", "coderabbit"),
];

/// A draft rule from a plain-language `sentence`: its section (the one it clearly belongs
/// to, else `section`), and `when` / `then`. `agent` is the input row's agent picker;
/// `areas` are the project's coordinator names, which routing rules match on.
pub fn draft(
    sentence: &str,
    section: RuleSection,
    agent: Option<&str>,
    areas: &[&str],
) -> (RuleSection, String, String) {
    let sentence = sentence.trim().trim_end_matches('.');
    let lower = sentence.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| lower.contains(w));
    let named_agent = AGENTS
        .iter()
        .find(|(word, _)| lower.contains(word))
        .map(|(_, id)| *id);
    let agent = agent.or(named_agent);
    let glob = sentence
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| c == ',' || c == '`' || c == '"'))
        .find(|w| w.contains('*') || (w.contains('/') && !w.contains("://") && *w != "and/or"));
    let area = areas
        .iter()
        .find(|a| !a.is_empty() && words(&lower).any(|w| w == a.to_lowercase()))
        .map(|a| a.to_string())
        .or_else(|| {
            // "Send auth work to Codex" names the area even when no task has used it yet.
            let w: Vec<_> = words(&lower).collect();
            w.windows(2)
                .find(|p| {
                    p[1] == "work"
                        && !["send", "route", "all", "any", "the", "other", "more"].contains(&p[0])
                })
                .map(|p| p[0].to_string())
        });

    let section = if glob.is_some() || has(&["protected", "never touch", "don't touch"]) {
        RuleSection::Paths
    } else if has(&["budget", "spend", "$", "cost"]) {
        RuleSection::Budgets
    } else if has(&["usage window", "account", "sign-in"]) {
        RuleSection::Accounts
    } else if has(&["review"]) || named_agent == Some("coderabbit") {
        RuleSection::Review
    } else if has(&["merge"]) {
        RuleSection::Merge
    } else if has(&["parallel", "at most", "at once", "worktree"]) {
        RuleSection::Limits
    } else if named_agent.is_some() && has(&["send", "route", "use ", "give", "assign", "→"]) {
        RuleSection::Routing
    } else if has(&["ask me", "without asking", "retry", "auto-answer"]) {
        RuleSection::Autonomy
    } else {
        section
    };

    let condition = [" when ", " if ", " for ", " before ", " after "]
        .iter()
        .filter_map(|k| lower.find(k).map(|ix| (ix, k.len())))
        .min()
        .map(|(ix, len)| {
            // `lower` can differ from `sentence` in byte length for a few letters.
            sentence
                .get(ix + len..)
                .unwrap_or(&lower[ix + len..])
                .trim()
                .to_string()
        })
        .filter(|c| !c.is_empty());
    let number = sentence
        .split(|c: char| !c.is_ascii_digit() && c != '.')
        .find(|w| !w.is_empty() && w.chars().any(|c| c.is_ascii_digit()));

    let when = match section {
        RuleSection::Paths => glob.map_or_else(
            || condition.clone().unwrap_or_default(),
            |g| format!("path ~ {g}"),
        ),
        RuleSection::Routing => match area {
            Some(a) => format!("task.area = {}", a.to_lowercase()),
            None => condition
                .clone()
                .unwrap_or_else(|| "task.area = any".into()),
        },
        RuleSection::Budgets => number.map_or_else(
            || "spend ≥ daily cap".into(),
            |n| format!("spend ≥ ${n} a day"),
        ),
        RuleSection::Limits => number.map_or_else(String::new, |n| format!("workers > {n}")),
        _ => condition.clone().unwrap_or_default(),
    };
    let then = match section {
        RuleSection::Paths if has(&["never"]) => "policy: never".into(),
        RuleSection::Paths if has(&["owner"]) => "policy: owner".into(),
        RuleSection::Merge if has(&["never", "don't", "do not", "ask"]) => "ask: user".into(),
        RuleSection::Merge if has(&["rebase"]) => "merge: rebase".into(),
        RuleSection::Autonomy if has(&["retry"]) => "retry: once".into(),
        RuleSection::Autonomy if !has(&["ask"]) => "allow".into(),
        RuleSection::Budgets if has(&["ask", "warn"]) && !has(&["pause"]) => "ask: user".into(),
        RuleSection::Accounts if has(&["switch", "fallback"]) => "switch: fallback".into(),
        RuleSection::Accounts if has(&["pause", "wait"]) => "action: pause".into(),
        _ => section.default_then(agent),
    };
    (section, when, then)
}

/// A new rule id from `sentence`, unique among `taken`.
pub fn new_id(sentence: &str, taken: &[&str]) -> String {
    let base: String = words(&sentence.to_lowercase())
        .take(5)
        .collect::<Vec<_>>()
        .join("-");
    let base = if base.is_empty() { "rule".into() } else { base };
    let mut id = base.clone();
    let mut n = 2;
    while taken.contains(&id.as_str()) {
        id = format!("{base}-{n}");
        n += 1;
    }
    id
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !c.is_alphanumeric() && c != '-' && c != '_')
        .filter(|w| !w.is_empty())
}

/// The routing tag a routing rule matches on (`task.area = auth` → `auth`), for the
/// runtime's own routing table.
pub fn routing_tag(rule: &Rule) -> Option<String> {
    let (key, value) = rule.when.split_once('=')?;
    (key.trim() == "task.area")
        .then(|| value.trim().to_string())
        .filter(|v| !v.is_empty() && v != "any")
}

/// The agent a routing or review rule names (`agent: claude` → `claude`).
pub fn rule_agent(rule: &Rule) -> Option<String> {
    let (key, value) = rule.then.split_once(':')?;
    matches!(key.trim(), "agent" | "reviewer")
        .then(|| value.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Rules a project is missing, as sentences for the input row: a routing rule for each
/// coordinator without one, a review rule, a merge rule and a protected CI path.
pub fn suggest(s: &crate::model::Snapshot, project: &str) -> Vec<String> {
    let rules: Vec<&Rule> = s.rules.iter().filter(|r| r.project == project).collect();
    let has = |section: RuleSection| rules.iter().any(|r| r.section == section);
    let mut out = Vec::new();
    for c in s.coordinators.iter().filter(|c| c.project == project) {
        let routed = rules
            .iter()
            .any(|r| routing_tag(r).is_some_and(|t| t.eq_ignore_ascii_case(&c.id)));
        if !routed && out.len() < 3 {
            out.push(format!(
                "Send {} work to {}",
                c.id,
                crate::text::agent_name(if c.agent.is_empty() {
                    "claude"
                } else {
                    &c.agent
                })
            ));
        }
    }
    if !has(RuleSection::Review) {
        out.push("Every PR gets a CodeRabbit review".into());
    }
    if !has(RuleSection::Merge) {
        out.push("Merge when CI is green and review approves".into());
    }
    if !has(RuleSection::Paths) {
        out.push("Ask me before changing .github/workflows/**".into());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_rules_from_sentences() {
        let areas = ["auth", "billing"];
        let d = |s: &str| draft(s, RuleSection::Autonomy, None, &areas);

        let (section, when, then) = d("Send auth work to Codex");
        assert_eq!(section, RuleSection::Routing);
        assert_eq!(when, "task.area = auth");
        assert_eq!(then, "agent: codex");
        // An area no task has used yet still comes from "<area> work".
        let (_, when, _) = draft(
            "Send payments work to Claude",
            RuleSection::Routing,
            None,
            &[],
        );
        assert_eq!(when, "task.area = payments");

        let (section, when, then) = d("Never touch infra/prod/** without the owner");
        assert_eq!(section, RuleSection::Paths);
        assert_eq!(when, "path ~ infra/prod/**");
        assert_eq!(then, "policy: never");

        let (section, _, then) = d("Every PR gets a CodeRabbit review");
        assert_eq!(section, RuleSection::Review);
        assert_eq!(then, "reviewer: coderabbit");

        let (section, when, then) = d("Pause billing when spend passes $25");
        assert_eq!(section, RuleSection::Budgets);
        assert_eq!(when, "spend ≥ $25 a day");
        assert_eq!(then, "action: pause");

        let (section, _, then) = d("Don't merge on Fridays");
        assert_eq!(section, RuleSection::Merge);
        assert_eq!(then, "ask: user");

        // Nothing to go on: the section the user picked.
        let (section, when, then) = d("Ask me if a migration is involved");
        assert_eq!(section, RuleSection::Autonomy);
        assert_eq!(when, "a migration is involved");
        assert_eq!(then, "ask: user");
    }

    #[test]
    fn ids_text_and_routing_parts() {
        assert_eq!(
            new_id(
                "Send heavy tasks to Claude!",
                &["send-heavy-tasks-to-claude"]
            ),
            "send-heavy-tasks-to-claude-2"
        );
        let mut rule = Rule {
            id: "r".into(),
            project: "p".into(),
            section: RuleSection::Routing,
            sentence: "Send auth work to Codex".into(),
            when: "task.area = auth".into(),
            then: "agent: codex".into(),
            enabled: true,
            last_fired_at: None,
            fired_this_week: 0,
        };
        assert_eq!(routing_tag(&rule).as_deref(), Some("auth"));
        assert_eq!(rule_agent(&rule).as_deref(), Some("codex"));
        rule.when = "task.area = any".into();
        assert_eq!(routing_tag(&rule), None);
        assert_eq!(RuleSection::Paths.storage(), Storage::Team);
        let s = crate::fixtures::snapshot(crate::fixtures::Scenario::Normal);
        let ideas = suggest(&s, "acme-platform");
        assert!(ideas.iter().all(|i| !i.is_empty()));
        assert!(!ideas.iter().any(|i| i.contains("CodeRabbit review")));
        assert_eq!(RuleSection::Budgets.storage(), Storage::Personal);
    }
}
