//! Hierarchical project memory & rules loader (`AGENTS.md`, `CLAUDE.md`, `.bellona/rules/**`).

use std::path::{Path, PathBuf};

use anyhow::Result;
use globset::Glob;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadedRule {
    pub source: PathBuf,
    pub scopes: Vec<String>,
    pub content: String,
}

pub struct RulesLoader;

impl RulesLoader {
    /// Discovers root `AGENTS.md` / `CLAUDE.md`, directory-scoped instruction files
    /// along `target_rel_path`, and `.bellona/rules/**` (respecting `paths:` / `globs:`
    /// YAML frontmatter).
    pub fn load_for_path(repo_root: &Path, target_rel_path: Option<&Path>) -> Vec<LoadedRule> {
        let mut rules = Vec::new();

        for filename in ["AGENTS.md", "CLAUDE.md"] {
            let root_file = repo_root.join(filename);
            if root_file.is_file()
                && let Ok(raw) = std::fs::read_to_string(&root_file)
                && !raw.trim().is_empty()
            {
                rules.push(parse_rule_file(root_file, &raw));
            }
        }

        if let Some(rel) = target_rel_path {
            let mut acc = PathBuf::new();
            for comp in rel.components() {
                acc.push(comp);
                let dir = repo_root.join(&acc);
                if !dir.is_dir() {
                    break;
                }
                for filename in ["AGENTS.md", "CLAUDE.md"] {
                    let sub_file = dir.join(filename);
                    if sub_file.is_file()
                        && let Ok(raw) = std::fs::read_to_string(&sub_file)
                        && !raw.trim().is_empty()
                    {
                        rules.push(parse_rule_file(sub_file, &raw));
                    }
                }
            }
        }

        let rules_dir = repo_root.join(".bellona").join("rules");
        if rules_dir.is_dir() {
            let mut files = Vec::new();
            collect_markdown_files(&rules_dir, &mut files);
            files.sort();
            for file in files {
                if let Ok(raw) = std::fs::read_to_string(&file)
                    && !raw.trim().is_empty()
                {
                    let rule = parse_rule_file(file, &raw);
                    if rule_applies(&rule, target_rel_path) {
                        rules.push(rule);
                    }
                }
            }
        }

        rules
    }

    /// Merges all applicable rules into a single system-prompt memory block.
    pub fn render_prompt_memory(repo_root: &Path, target_rel_path: Option<&Path>) -> String {
        let rules = Self::load_for_path(repo_root, target_rel_path);
        rules
            .into_iter()
            .map(|r| {
                let rel = r.source.strip_prefix(repo_root).unwrap_or(&r.source);
                format!("<!-- {} -->\n{}", rel.display(), r.content.trim())
            })
            .collect::<Vec<_>>()
            .join("\n\n")
    }

    /// Persists a project-level learning into `.bellona/rules/learnings.md`.
    pub fn save_project_learning(repo_root: &Path, title: &str, body: &str) -> Result<PathBuf> {
        let dir = repo_root.join(".bellona").join("rules");
        std::fs::create_dir_all(&dir)?;
        let path = dir.join("learnings.md");
        let mut existing = std::fs::read_to_string(&path).unwrap_or_default();
        if !existing.is_empty() && !existing.ends_with('\n') {
            existing.push('\n');
        }
        existing.push_str(&format!("\n## {title}\n{body}\n"));
        std::fs::write(&path, existing)?;
        Ok(path)
    }
}

fn collect_markdown_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_markdown_files(&path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "md" | "txt"))
        {
            out.push(path);
        }
    }
}

fn parse_rule_file(source: PathBuf, raw: &str) -> LoadedRule {
    let mut scopes = Vec::new();
    let mut body = raw;
    if let Some(after_start) = raw.strip_prefix("---\n")
        && let Some((frontmatter, rest)) = after_start.split_once("\n---\n")
    {
        body = rest;
        for line in frontmatter.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed
                .strip_prefix("paths:")
                .or_else(|| trimmed.strip_prefix("globs:"))
            {
                for item in val.trim().trim_matches(|c| c == '[' || c == ']').split(',') {
                    let s = item.trim().trim_matches(|c| c == '"' || c == '\'');
                    if !s.is_empty() {
                        scopes.push(s.to_string());
                    }
                }
            } else if let Some(item) = trimmed.strip_prefix("- ") {
                let s = item.trim().trim_matches(|c| c == '"' || c == '\'');
                if !s.is_empty() {
                    scopes.push(s.to_string());
                }
            }
        }
    }

    LoadedRule {
        source,
        scopes,
        content: body.to_string(),
    }
}

fn rule_applies(rule: &LoadedRule, target_rel_path: Option<&Path>) -> bool {
    if rule.scopes.is_empty() {
        return true;
    }
    let Some(target) = target_rel_path else {
        return true;
    };
    let target_str = target.to_string_lossy();
    rule.scopes.iter().any(|pattern| {
        Glob::new(pattern)
            .map(|g| g.compile_matcher().is_match(target_str.as_ref()))
            .unwrap_or(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_root_scoped_and_persists_learnings() {
        let dir = std::env::temp_dir().join(format!("bellona-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".bellona/rules")).unwrap();
        std::fs::create_dir_all(dir.join("crates/ui")).unwrap();

        std::fs::write(dir.join("AGENTS.md"), "Root rule").unwrap();
        std::fs::write(dir.join("crates/ui/CLAUDE.md"), "UI subdir rule").unwrap();
        std::fs::write(
            dir.join(".bellona/rules/rust.md"),
            "---\npaths: [crates/core/**]\n---\nCore only rule",
        )
        .unwrap();

        let ui_rules = RulesLoader::load_for_path(&dir, Some(Path::new("crates/ui/src/lib.rs")));
        assert_eq!(ui_rules.len(), 2);
        assert!(ui_rules.iter().any(|r| r.content.contains("Root rule")));
        assert!(
            ui_rules
                .iter()
                .any(|r| r.content.contains("UI subdir rule"))
        );

        let core_rules = RulesLoader::load_for_path(&dir, Some(Path::new("crates/core/lib.rs")));
        assert!(
            core_rules
                .iter()
                .any(|r| r.content.contains("Core only rule"))
        );

        RulesLoader::save_project_learning(&dir, "Check tests", "Always run cargo test").unwrap();
        let after = RulesLoader::render_prompt_memory(&dir, None);
        assert!(after.contains("Always run cargo test"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
