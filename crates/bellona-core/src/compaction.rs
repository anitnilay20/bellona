use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Returns the token context window limit for a known model identifier.
pub fn model_context_limit(model: &str) -> u64 {
    let m = model.to_ascii_lowercase();
    if m.contains("gemini") {
        1_048_576
    } else if m.contains("1m") {
        1_000_000
    } else if m.contains("gpt-5") || m.contains("codex") {
        272_000
    } else if m.contains("claude")
        || m.contains("opus")
        || m.contains("sonnet")
        || m.contains("haiku")
        || m.contains("o3")
    {
        200_000
    } else {
        128_000
    }
}

/// Fast, deterministic token estimate (~4 UTF-8 bytes per token).
pub fn estimate_text_tokens(text: &str) -> u64 {
    (text.len() as u64).div_ceil(4)
}

/// Tracks per-session token usage against the active model's context limit.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionContextTracker {
    pub unit_id: String,
    pub model: String,
    pub context_limit: u64,
    pub used_tokens: u64,
    pub auto_compact_ratio: f64,
}

impl SessionContextTracker {
    pub fn new(unit_id: impl Into<String>, model: impl Into<String>) -> Self {
        let model_str = model.into();
        let context_limit = model_context_limit(&model_str);
        Self {
            unit_id: unit_id.into(),
            model: model_str,
            context_limit,
            used_tokens: 0,
            auto_compact_ratio: 0.80,
        }
    }

    pub fn record_tokens(&mut self, input_tokens: u64, output_tokens: u64) {
        // The latest turn's input_tokens + output_tokens represents the live context footprint.
        let turn_total = input_tokens.saturating_add(output_tokens);
        if turn_total > self.used_tokens {
            self.used_tokens = turn_total;
        } else {
            self.used_tokens = self.used_tokens.saturating_add(output_tokens);
        }
    }

    pub fn usage_ratio(&self) -> f64 {
        if self.context_limit == 0 {
            return 0.0;
        }
        (self.used_tokens as f64) / (self.context_limit as f64)
    }

    pub fn should_auto_compact(&self) -> bool {
        self.usage_ratio() >= self.auto_compact_ratio
    }

    pub fn apply_compaction(&mut self, tokens_after: u64) {
        self.used_tokens = tokens_after;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompactionTurn {
    pub role: String,
    pub content: String,
    pub tool_name: Option<String>,
    pub file_paths: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompactionResult {
    pub tokens_before: u64,
    pub tokens_after: u64,
    pub tokens_saved: u64,
    pub preserved_paths: Vec<String>,
    pub preserved_decisions: Vec<String>,
    pub active_diffs: Vec<String>,
    pub summary_markdown: String,
    pub kept_recent_turns: Vec<CompactionTurn>,
}

/// Summarizes older turns and bulky tool outputs while preserving key file paths,
/// architectural decisions, error signals, and active diff state.
pub fn compact_conversation(
    turns: &[CompactionTurn],
    active_diff_paths: &[String],
    keep_recent: usize,
) -> CompactionResult {
    let tokens_before: u64 = turns
        .iter()
        .map(|t| estimate_text_tokens(&t.content) + 8)
        .sum();

    let split_idx = turns.len().saturating_sub(keep_recent);
    let (older, recent) = turns.split_at(split_idx);

    let mut paths = BTreeSet::new();
    for p in active_diff_paths {
        if !p.trim().is_empty() {
            paths.insert(p.trim().to_string());
        }
    }

    let mut decisions = Vec::new();
    let mut tool_digests = Vec::new();
    let mut user_goals = Vec::new();

    for turn in older {
        for p in &turn.file_paths {
            if !p.trim().is_empty() {
                paths.insert(p.trim().to_string());
            }
        }
        extract_inline_paths(&turn.content, &mut paths);

        if turn.role == "user" && turn.tool_name.is_none() {
            let first_line = turn
                .content
                .lines()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim();
            if !first_line.is_empty() && user_goals.len() < 8 {
                user_goals.push(truncate_chars(first_line, 140));
            }
        }

        if let Some(tool) = &turn.tool_name {
            let line_count = turn.content.lines().count();
            let err_line = turn.content.lines().find(|l| {
                let lower = l.to_ascii_lowercase();
                lower.contains("error:") || lower.contains("failed") || lower.contains("panic")
            });
            let digest = match err_line {
                Some(e) => format!(
                    "{tool} ({line_count} lines) -> {}",
                    truncate_chars(e.trim(), 110)
                ),
                None => format!("{tool} ({line_count} lines, ok)"),
            };
            if tool_digests.len() < 12 {
                tool_digests.push(digest);
            }
        }

        for line in turn.content.lines() {
            let trimmed = line.trim();
            let lower = trimmed.to_ascii_lowercase();
            if (lower.starts_with("decision:")
                || lower.starts_with("- decision")
                || lower.starts_with("resolved:")
                || lower.starts_with("architecture:")
                || lower.contains("we decided")
                || lower.contains("must preserve"))
                && decisions.len() < 12
            {
                let clean = truncate_chars(trimmed, 160);
                if !decisions.contains(&clean) {
                    decisions.push(clean);
                }
            }
        }
    }

    let preserved_paths: Vec<String> = paths.into_iter().collect();
    let active_diffs: Vec<String> = active_diff_paths.to_vec();

    let mut md = String::from("## Context Compaction Summary\n");
    if !user_goals.is_empty() {
        md.push_str("\n### Goals\n");
        for g in &user_goals {
            md.push_str(&format!("- {g}\n"));
        }
    }
    if !decisions.is_empty() {
        md.push_str("\n### Key Decisions\n");
        for d in &decisions {
            md.push_str(&format!("- {d}\n"));
        }
    }
    if !preserved_paths.is_empty() {
        md.push_str("\n### Referenced Files\n");
        for p in &preserved_paths {
            md.push_str(&format!("- `{p}`\n"));
        }
    }
    if !active_diffs.is_empty() {
        md.push_str("\n### Active Worktree Diffs\n");
        for d in &active_diffs {
            md.push_str(&format!("- `{d}`\n"));
        }
    }
    if !tool_digests.is_empty() {
        md.push_str("\n### Compacted Tool Runs\n");
        for td in &tool_digests {
            md.push_str(&format!("- {td}\n"));
        }
    }

    let recent_tokens: u64 = recent
        .iter()
        .map(|t| estimate_text_tokens(&t.content) + 8)
        .sum();
    let summary_tokens = if older.is_empty() {
        0
    } else {
        estimate_text_tokens(&md) + 8
    };
    let tokens_after = summary_tokens.saturating_add(recent_tokens);
    let tokens_saved = tokens_before.saturating_sub(tokens_after);

    CompactionResult {
        tokens_before,
        tokens_after,
        tokens_saved,
        preserved_paths,
        preserved_decisions: decisions,
        active_diffs,
        summary_markdown: md,
        kept_recent_turns: recent.to_vec(),
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    let mut out: String = s.chars().take(max).collect();
    if s.chars().count() > max {
        out.push('…');
    }
    out
}

fn extract_inline_paths(text: &str, out: &mut BTreeSet<String>) {
    const EXTENSIONS: [&str; 12] = [
        ".rs", ".toml", ".json", ".md", ".ts", ".tsx", ".js", ".py", ".go", ".yml", ".yaml", ".sql",
    ];
    for raw in text.split_whitespace() {
        let token = raw.trim_matches(|c: char| {
            matches!(
                c,
                '`' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | ':'
            )
        });
        if token.contains('/')
            && !token.starts_with("http://")
            && !token.starts_with("https://")
            && EXTENSIONS.iter().any(|ext| token.ends_with(ext))
        {
            out.insert(token.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_context_limit_and_triggers_auto_compaction() {
        let mut tracker = SessionContextTracker::new("worker-1", "claude-sonnet-4");
        assert_eq!(tracker.context_limit, 200_000);
        tracker.record_tokens(150_000, 5_000);
        assert!(!tracker.should_auto_compact());

        tracker.record_tokens(158_000, 6_000);
        assert!(tracker.should_auto_compact());

        tracker.apply_compaction(24_000);
        assert!(!tracker.should_auto_compact());
        assert_eq!(tracker.used_tokens, 24_000);
    }

    #[test]
    fn compacts_older_turns_preserving_paths_decisions_and_diffs() {
        let bulky_log = "Compiling foo v0.1.0\n".repeat(400);
        let turns = vec![
            CompactionTurn {
                role: "user".into(),
                content: "Refactor crates/bellona-core/src/broker.rs for decision gates".into(),
                tool_name: None,
                file_paths: Vec::new(),
            },
            CompactionTurn {
                role: "assistant".into(),
                content: "Decision: Store decision gates in SQLite WAL table `decision_gates`."
                    .into(),
                tool_name: None,
                file_paths: vec!["crates/bellona-core/src/state.rs".into()],
            },
            CompactionTurn {
                role: "tool".into(),
                content: bulky_log,
                tool_name: Some("cargo test".into()),
                file_paths: Vec::new(),
            },
            CompactionTurn {
                role: "user".into(),
                content: "Now wire the UI badge".into(),
                tool_name: None,
                file_paths: Vec::new(),
            },
        ];
        let active_diffs = vec!["crates/orchestrator-ui/src/ui.rs".to_string()];
        let res = compact_conversation(&turns, &active_diffs, 1);

        assert!(res.tokens_saved > 1500);
        assert_eq!(res.kept_recent_turns.len(), 1);
        assert!(
            res.preserved_paths
                .contains(&"crates/bellona-core/src/broker.rs".to_string())
        );
        assert!(
            res.preserved_paths
                .contains(&"crates/bellona-core/src/state.rs".to_string())
        );
        assert!(
            res.preserved_paths
                .contains(&"crates/orchestrator-ui/src/ui.rs".to_string())
        );
        assert_eq!(res.preserved_decisions.len(), 1);
        assert!(res.summary_markdown.contains("Active Worktree Diffs"));
        assert!(res.summary_markdown.contains("cargo test"));
    }
}
