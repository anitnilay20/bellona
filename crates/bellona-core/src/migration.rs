use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::mcp_registry::{McpServerEntry, parse_mcp_json_str, save_mcp_server_to_file};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MigrationOrigin {
    Claude,
    Codex,
    Cursor,
    Gemini,
}

impl MigrationOrigin {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Claude => "claude",
            Self::Codex => "codex",
            Self::Cursor => "cursor",
            Self::Gemini => "gemini",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Claude => "Claude Code (.claude)",
            Self::Codex => "Codex (.codex)",
            Self::Cursor => "Cursor (.cursor)",
            Self::Gemini => "Gemini (.gemini)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MigrationItemKind {
    Rule,
    Skill,
    McpServer,
}

impl MigrationItemKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Rule => "Rule / Instructions",
            Self::Skill => "Skill (SKILL.md)",
            Self::McpServer => "MCP Server",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DetectedMigrationItem {
    pub id: String,
    pub origin: MigrationOrigin,
    pub kind: MigrationItemKind,
    pub name: String,
    pub source_path: PathBuf,
    pub preview: String,
    pub mcp_entry: Option<McpServerEntry>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MigrationImportReport {
    pub rules_imported: usize,
    pub skills_imported: usize,
    pub mcp_servers_imported: usize,
}

/// Scans the repository and user home directory for existing `.claude/`, `.codex/`,
/// `.cursor/`, and `.gemini/` rules, skills, and MCP servers (#23).
pub fn scan_external_agent_configs(
    repo_root: Option<&Path>,
    home_dir: Option<&Path>,
) -> Vec<DetectedMigrationItem> {
    let mut items = Vec::new();

    if let Some(root) = repo_root {
        // Repo instruction / rule files
        for (origin, rel, name) in [
            (
                MigrationOrigin::Claude,
                "CLAUDE.md",
                "claude-project-instructions",
            ),
            (
                MigrationOrigin::Claude,
                ".claude/CLAUDE.md",
                "claude-dir-instructions",
            ),
            (MigrationOrigin::Cursor, ".cursorrules", "cursor-rules"),
            (
                MigrationOrigin::Gemini,
                "GEMINI.md",
                "gemini-project-instructions",
            ),
            (
                MigrationOrigin::Gemini,
                ".gemini/GEMINI.md",
                "gemini-dir-instructions",
            ),
        ] {
            push_rule_if_exists(&mut items, origin, &root.join(rel), name);
        }
        scan_rules_dir(
            &mut items,
            MigrationOrigin::Claude,
            &root.join(".claude").join("rules"),
        );
        scan_rules_dir(
            &mut items,
            MigrationOrigin::Cursor,
            &root.join(".cursor").join("rules"),
        );

        // Repo skill directories
        for (origin, folder) in [
            (MigrationOrigin::Claude, ".claude/skills"),
            (MigrationOrigin::Codex, ".codex/skills"),
            (MigrationOrigin::Cursor, ".cursor/skills"),
            (MigrationOrigin::Gemini, ".gemini/skills"),
        ] {
            scan_skills_dir(&mut items, origin, &root.join(folder), "repo");
        }

        // Repo MCP configs
        scan_mcp_file(&mut items, MigrationOrigin::Claude, &root.join(".mcp.json"));
        scan_mcp_file(
            &mut items,
            MigrationOrigin::Cursor,
            &root.join(".cursor").join("mcp.json"),
        );
        scan_mcp_file(
            &mut items,
            MigrationOrigin::Gemini,
            &root.join(".gemini").join("settings.json"),
        );
    }

    if let Some(home) = home_dir {
        for (origin, rel, name) in [
            (
                MigrationOrigin::Claude,
                ".claude/CLAUDE.md",
                "claude-global-instructions",
            ),
            (
                MigrationOrigin::Codex,
                ".codex/instructions.md",
                "codex-global-instructions",
            ),
            (
                MigrationOrigin::Codex,
                ".codex/AGENTS.md",
                "codex-global-agents",
            ),
            (
                MigrationOrigin::Gemini,
                ".gemini/GEMINI.md",
                "gemini-global-instructions",
            ),
        ] {
            push_rule_if_exists(&mut items, origin, &home.join(rel), name);
        }

        for (origin, folder) in [
            (MigrationOrigin::Claude, ".claude/skills"),
            (MigrationOrigin::Codex, ".codex/skills"),
            (MigrationOrigin::Cursor, ".cursor/skills"),
            (MigrationOrigin::Gemini, ".gemini/skills"),
        ] {
            scan_skills_dir(&mut items, origin, &home.join(folder), "home");
        }

        scan_mcp_file(
            &mut items,
            MigrationOrigin::Claude,
            &home.join(".claude.json"),
        );
        scan_mcp_file(
            &mut items,
            MigrationOrigin::Cursor,
            &home.join(".cursor").join("mcp.json"),
        );
        scan_mcp_file(
            &mut items,
            MigrationOrigin::Gemini,
            &home.join(".gemini").join("settings.json"),
        );
    }

    items
}

fn push_rule_if_exists(
    out: &mut Vec<DetectedMigrationItem>,
    origin: MigrationOrigin,
    path: &Path,
    name: &str,
) {
    if !path.is_file() {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    if raw.trim().is_empty() {
        return;
    }
    let preview: String = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(2)
        .collect::<Vec<_>>()
        .join(" · ")
        .chars()
        .take(120)
        .collect();
    let id = format!("rule:{}:{}", origin.slug(), path.display());
    if !out.iter().any(|x| x.id == id) {
        out.push(DetectedMigrationItem {
            id,
            origin,
            kind: MigrationItemKind::Rule,
            name: name.to_string(),
            source_path: path.to_path_buf(),
            preview,
            mcp_entry: None,
        });
    }
}

fn scan_rules_dir(out: &mut Vec<DetectedMigrationItem>, origin: MigrationOrigin, dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for p in paths {
        if p.is_file() {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("");
            if matches!(ext, "md" | "mdc" | "txt") {
                let stem = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("rule")
                    .to_string();
                push_rule_if_exists(out, origin, &p, &format!("{}-{stem}", origin.slug()));
            }
        }
    }
}

fn scan_skills_dir(
    out: &mut Vec<DetectedMigrationItem>,
    origin: MigrationOrigin,
    dir: &Path,
    scope_tag: &str,
) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort();
    for p in paths {
        let skill_md = if p.is_dir() {
            p.join("SKILL.md")
        } else {
            continue;
        };
        if !skill_md.is_file() {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&skill_md) else {
            continue;
        };
        let folder_name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("skill")
            .to_string();
        let preview: String = raw
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && *l != "---")
            .take(2)
            .collect::<Vec<_>>()
            .join(" · ")
            .chars()
            .take(120)
            .collect();
        let id = format!("skill:{}:{scope_tag}:{folder_name}", origin.slug());
        if !out.iter().any(|x| x.id == id) {
            out.push(DetectedMigrationItem {
                id,
                origin,
                kind: MigrationItemKind::Skill,
                name: folder_name,
                source_path: p,
                preview,
                mcp_entry: None,
            });
        }
    }
}

fn scan_mcp_file(out: &mut Vec<DetectedMigrationItem>, origin: MigrationOrigin, file: &Path) {
    if !file.is_file() {
        return;
    }
    let Ok(raw) = std::fs::read_to_string(file) else {
        return;
    };
    for entry in parse_mcp_json_str(&raw, origin.label(), file) {
        let id = format!("mcp:{}:{}:{}", origin.slug(), entry.name, file.display());
        if out.iter().any(|x| x.id == id) {
            continue;
        }
        let preview = if entry.args.is_empty() {
            entry.command.clone()
        } else {
            format!("{} {}", entry.command, entry.args.join(" "))
        };
        out.push(DetectedMigrationItem {
            id,
            origin,
            kind: MigrationItemKind::McpServer,
            name: entry.name.clone(),
            source_path: file.to_path_buf(),
            preview,
            mcp_entry: Some(entry),
        });
    }
}

/// Imports the user-selected migration items into `<repo_root>/.bellona/`
/// (`rules/`, `skills/`, and `mcp.json`) (#23).
pub fn import_selected_migration_items(
    repo_root: &Path,
    items: &[DetectedMigrationItem],
) -> Result<MigrationImportReport> {
    let bellona_dir = repo_root.join(".bellona");
    let rules_dir = bellona_dir.join("rules");
    let skills_dir = bellona_dir.join("skills");
    let mcp_file = bellona_dir.join("mcp.json");

    let mut report = MigrationImportReport::default();

    for item in items {
        match item.kind {
            MigrationItemKind::Rule => {
                if let Ok(content) = std::fs::read_to_string(&item.source_path) {
                    std::fs::create_dir_all(&rules_dir)?;
                    let safe_name: String = item
                        .name
                        .chars()
                        .map(|c| {
                            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                                c
                            } else {
                                '-'
                            }
                        })
                        .collect();
                    std::fs::write(rules_dir.join(format!("{safe_name}.md")), content)?;
                    report.rules_imported += 1;
                }
            }
            MigrationItemKind::Skill => {
                let target_skill_dir = skills_dir.join(&item.name);
                copy_dir_flat_or_recursive(&item.source_path, &target_skill_dir)?;
                report.skills_imported += 1;
            }
            MigrationItemKind::McpServer => {
                if let Some(mcp) = &item.mcp_entry {
                    save_mcp_server_to_file(
                        &mcp_file,
                        &mcp.name,
                        &mcp.command,
                        &mcp.args,
                        &mcp.env,
                    )?;
                    report.mcp_servers_imported += 1;
                } else {
                    let empty_env = HashMap::new();
                    save_mcp_server_to_file(&mcp_file, &item.name, &item.preview, &[], &empty_env)?;
                    report.mcp_servers_imported += 1;
                }
            }
        }
    }

    Ok(report)
}

fn copy_dir_flat_or_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let p = entry.path();
        let dest_p = dst.join(entry.file_name());
        if p.is_dir() {
            copy_dir_flat_or_recursive(&p, &dest_p)?;
        } else if p.is_file() {
            std::fs::copy(&p, &dest_p)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_and_imports_claude_codex_cursor_and_gemini_configs() {
        let repo = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();

        std::fs::write(
            repo.path().join("CLAUDE.md"),
            "# Claude Repo Rules\nAlways test.",
        )
        .unwrap();
        std::fs::write(repo.path().join(".cursorrules"), "Use gpui-kit.").unwrap();
        std::fs::create_dir_all(repo.path().join(".gemini/skills/deploy-check")).unwrap();
        std::fs::write(
            repo.path().join(".gemini/skills/deploy-check/SKILL.md"),
            "---\nname: deploy-check\n---\nVerify deploy.",
        )
        .unwrap();

        std::fs::create_dir_all(home.path().join(".codex")).unwrap();
        std::fs::write(
            home.path().join(".codex/instructions.md"),
            "Prefer concise diffs.",
        )
        .unwrap();
        std::fs::write(
            home.path().join(".claude.json"),
            r#"{"mcpServers":{"github":{"command":"gh-mcp","args":["--stdio"]}}}"#,
        )
        .unwrap();

        let detected = scan_external_agent_configs(Some(repo.path()), Some(home.path()));
        assert!(
            detected
                .iter()
                .any(|i| i.origin == MigrationOrigin::Claude && i.kind == MigrationItemKind::Rule)
        );
        assert!(
            detected
                .iter()
                .any(|i| i.origin == MigrationOrigin::Cursor && i.kind == MigrationItemKind::Rule)
        );
        assert!(
            detected
                .iter()
                .any(|i| i.origin == MigrationOrigin::Codex && i.kind == MigrationItemKind::Rule)
        );
        assert!(
            detected
                .iter()
                .any(|i| i.origin == MigrationOrigin::Gemini && i.kind == MigrationItemKind::Skill)
        );
        assert!(
            detected
                .iter()
                .any(|i| i.origin == MigrationOrigin::Claude
                    && i.kind == MigrationItemKind::McpServer)
        );

        let report = import_selected_migration_items(repo.path(), &detected).unwrap();
        assert_eq!(report.rules_imported, 3);
        assert_eq!(report.skills_imported, 1);
        assert_eq!(report.mcp_servers_imported, 1);
        assert!(
            repo.path()
                .join(".bellona/skills/deploy-check/SKILL.md")
                .is_file()
        );
        assert!(repo.path().join(".bellona/mcp.json").is_file());
    }
}
