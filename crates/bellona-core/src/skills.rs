use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context as _, Result, bail};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::settings::{BellonaSettings, ProjectSettings};

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SkillTargetScope {
    Global,
    Project { project_id: Uuid },
    Provider { provider: String },
}

impl SkillTargetScope {
    pub fn label(&self, projects: &[ProjectSettings]) -> String {
        match self {
            Self::Global => "Global (~/.bellona/skills)".to_string(),
            Self::Project { project_id } => projects
                .iter()
                .find(|p| p.id == *project_id)
                .map(|p| format!("Project ({})", p.name))
                .unwrap_or_else(|| "Project".to_string()),
            Self::Provider { provider } => format!("Provider ({provider})"),
        }
    }

    pub fn short_badge(&self, projects: &[ProjectSettings]) -> String {
        match self {
            Self::Global => "Global".to_string(),
            Self::Project { project_id } => projects
                .iter()
                .find(|p| p.id == *project_id)
                .map(|p| format!("Project · {}", p.name))
                .unwrap_or_else(|| "Project".to_string()),
            Self::Provider { provider } => format!("Provider · {provider}"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSourceEntry {
    pub id: Uuid,
    pub label: String,
    pub path: String,
    #[serde(default)]
    pub origin_url: Option<String>,
    pub scope: SkillTargetScope,
    #[serde(default = "default_true")]
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredSkillItem {
    pub name: String,
    pub description: String,
    pub path: PathBuf,
    pub scope: SkillTargetScope,
    pub source_label: String,
    pub enabled: bool,
}

pub fn global_skills_dir() -> PathBuf {
    crate::config_dir::config_root()
        .unwrap_or_else(|| PathBuf::from(".bellona"))
        .join("skills")
}

pub fn provider_skills_root() -> PathBuf {
    crate::config_dir::config_root()
        .unwrap_or_else(|| PathBuf::from(".bellona"))
        .join("provider-skills")
}

pub fn provider_skills_dir(provider: &str) -> PathBuf {
    let safe = sanitize_slug(provider);
    provider_skills_root().join(safe)
}

pub fn project_skills_dir(project_root: &Path) -> PathBuf {
    project_root.join(".bellona").join("skills")
}

pub fn target_dir_for_scope(
    scope: &SkillTargetScope,
    projects: &[ProjectSettings],
) -> Option<PathBuf> {
    match scope {
        SkillTargetScope::Global => Some(global_skills_dir()),
        SkillTargetScope::Project { project_id } => projects
            .iter()
            .find(|p| p.id == *project_id)
            .and_then(|p| p.project_locations.first())
            .map(|loc| project_skills_dir(Path::new(loc))),
        SkillTargetScope::Provider { provider } => Some(provider_skills_dir(provider)),
    }
}

/// Standard CLI skill directories on this machine that users can import from.
pub fn standard_cli_skill_dirs() -> Vec<(&'static str, PathBuf)> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
        return Vec::new();
    };
    [
        (
            "Shared Agents (~/.agents/skills)",
            home.join(".agents/skills"),
        ),
        (
            "Claude Code (~/.claude/skills)",
            home.join(".claude/skills"),
        ),
        ("Codex (~/.codex/skills)", home.join(".codex/skills")),
        ("Gemini CLI (~/.gemini/skills)", home.join(".gemini/skills")),
        ("Rovo (~/.rovo/skills)", home.join(".rovo/skills")),
    ]
    .into_iter()
    .filter(|(_, p)| p.is_dir())
    .collect()
}

/// Discovers all skills from the active project, global `~/.bellona/skills`,
/// provider-specific folders, and registered `skill_sources`.
pub fn discover_all_skills(settings: &BellonaSettings) -> Vec<DiscoveredSkillItem> {
    let mut out = Vec::new();
    let mut seen_paths = std::collections::HashSet::new();

    if let Some(active_id) = settings.active_project
        && let Some(project) = settings.projects.iter().find(|p| p.id == active_id)
    {
        for loc in &project.project_locations {
            let dir = project_skills_dir(Path::new(loc));
            scan_dir_into(
                &dir,
                SkillTargetScope::Project {
                    project_id: project.id,
                },
                format!("{} (.bellona/skills)", project.name),
                settings,
                &mut seen_paths,
                &mut out,
            );
        }
    }

    scan_dir_into(
        &global_skills_dir(),
        SkillTargetScope::Global,
        "Bellona Global".into(),
        settings,
        &mut seen_paths,
        &mut out,
    );

    if let Ok(entries) = std::fs::read_dir(provider_skills_root()) {
        let mut prov_dirs: Vec<PathBuf> = entries
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect();
        prov_dirs.sort();
        for dir in prov_dirs {
            let prov = dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("provider")
                .to_string();
            scan_dir_into(
                &dir,
                SkillTargetScope::Provider {
                    provider: prov.clone(),
                },
                format!("Provider ({prov})"),
                settings,
                &mut seen_paths,
                &mut out,
            );
        }
    }

    for src in &settings.skill_sources {
        let path = expand_tilde(&src.path);
        scan_dir_into(
            &path,
            src.scope.clone(),
            src.label.clone(),
            settings,
            &mut seen_paths,
            &mut out,
        );
    }

    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

fn scan_dir_into(
    dir: &Path,
    scope: SkillTargetScope,
    source_label: String,
    settings: &BellonaSettings,
    seen_paths: &mut std::collections::HashSet<PathBuf>,
    out: &mut Vec<DiscoveredSkillItem>,
) {
    if !dir.is_dir() {
        return;
    }
    let mut skill_files = Vec::new();
    collect_skill_files(dir, 0, &mut skill_files);
    for file in skill_files {
        let canonical = std::fs::canonicalize(&file).unwrap_or_else(|_| file.clone());
        if !seen_paths.insert(canonical) {
            continue;
        }
        let Ok(raw) = std::fs::read_to_string(&file) else {
            continue;
        };
        let fallback_name = file
            .parent()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("skill");
        let (name, description) = parse_skill_metadata(&raw, fallback_name);
        let enabled = !settings.is_skill_disabled(&name);
        out.push(DiscoveredSkillItem {
            name,
            description,
            path: file,
            scope: scope.clone(),
            source_label: source_label.clone(),
            enabled,
        });
    }
}

fn collect_skill_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    children.sort();
    for path in children {
        if path.is_file() {
            if path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.eq_ignore_ascii_case("SKILL.md"))
            {
                out.push(path);
            }
        } else if path.is_dir() {
            let skip = path
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with('.'));
            if !skip {
                collect_skill_files(&path, depth + 1, out);
            }
        }
    }
}

fn parse_skill_metadata(raw: &str, fallback_name: &str) -> (String, String) {
    let mut name = None;
    let mut description = None;
    let trimmed = raw.trim_start();
    if let Some(rest) = trimmed.strip_prefix("---")
        && let Some((fm, body)) = rest.split_once("\n---")
    {
        for line in fm.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let k = k.trim();
                let v = v.trim().trim_matches('"').trim_matches('\'');
                if k == "name" && !v.is_empty() {
                    name = Some(v.to_string());
                } else if k == "description" && !v.is_empty() {
                    description = Some(v.to_string());
                }
            }
        }
        if description.is_none() {
            description = first_body_line(body);
        }
    } else {
        description = first_body_line(raw);
    }

    (
        name.unwrap_or_else(|| sanitize_slug(fallback_name)),
        description.unwrap_or_else(|| "Custom skill".to_string()),
    )
}

fn first_body_line(body: &str) -> Option<String> {
    body.lines()
        .map(|l| l.trim().trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(120).collect())
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/")
        && let Some(home) = std::env::var_os("HOME")
    {
        return PathBuf::from(home).join(rest);
    }
    PathBuf::from(trimmed)
}

pub fn sanitize_slug(raw: &str) -> String {
    let slug: String = raw
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let trimmed = slug.trim_matches('-');
    if trimmed.is_empty() {
        "custom-skill".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Copies all skills (`SKILL.md` directories) found under `src` into `dest_root/<name>/`.
pub fn import_skills_from_folder(src: &Path, dest_root: &Path) -> Result<Vec<String>> {
    if !src.is_dir() {
        bail!("Folder does not exist: {}", src.display());
    }
    let mut files = Vec::new();
    collect_skill_files(src, 0, &mut files);
    if files.is_empty() {
        bail!("No SKILL.md files found in {}", src.display());
    }
    std::fs::create_dir_all(dest_root)?;
    let mut imported = Vec::new();
    for skill_md in files {
        let Some(skill_dir) = skill_md.parent() else {
            continue;
        };
        let raw = std::fs::read_to_string(&skill_md).unwrap_or_default();
        let fallback = skill_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("imported-skill");
        let (name, _) = parse_skill_metadata(&raw, fallback);
        let target_dir = dest_root.join(sanitize_slug(&name));
        copy_dir_recursive(skill_dir, &target_dir)?;
        imported.push(name);
    }
    Ok(imported)
}

/// Imports a single `SKILL.md` (or `.md`) file into `dest_root/<name>/SKILL.md`.
pub fn import_skill_file(file: &Path, dest_root: &Path) -> Result<String> {
    if !file.is_file() {
        bail!("File does not exist: {}", file.display());
    }
    let raw = std::fs::read_to_string(file)
        .with_context(|| format!("failed to read {}", file.display()))?;
    let fallback = file
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.eq_ignore_ascii_case("SKILL"))
        .or_else(|| {
            file.parent()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
        })
        .unwrap_or("imported-skill");
    let (name, _) = parse_skill_metadata(&raw, fallback);
    let target_dir = dest_root.join(sanitize_slug(&name));
    std::fs::create_dir_all(&target_dir)?;
    std::fs::write(target_dir.join("SKILL.md"), raw)?;
    Ok(name)
}

/// Clones a Git/GitHub repository (`https://...` or `owner/repo`) and imports its `SKILL.md` files.
pub fn import_skills_from_git(url_or_slug: &str, dest_root: &Path) -> Result<Vec<String>> {
    let url = normalize_git_url(url_or_slug);
    if url.is_empty() {
        bail!("Enter a Git repository URL or GitHub owner/repo.");
    }
    let tmp = std::env::temp_dir().join(format!("bellona-skill-import-{}", Uuid::new_v4()));
    let out = Command::new("git")
        .args(["clone", "--depth", "1", &url, &tmp.to_string_lossy()])
        .output()
        .context("failed to run `git clone`")?;
    if !out.status.success() {
        let _ = std::fs::remove_dir_all(&tmp);
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        bail!("git clone failed: {stderr}");
    }
    let res = import_skills_from_folder(&tmp, dest_root);
    let _ = std::fs::remove_dir_all(&tmp);
    res
}

fn normalize_git_url(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains("://") || trimmed.starts_with("git@") {
        return trimmed.to_string();
    }
    if trimmed.split('/').count() == 2 && !trimmed.contains(' ') {
        return format!("https://github.com/{trimmed}.git");
    }
    trimmed.to_string()
}

/// Creates a new `SKILL.md` file under `dest_root/<slug>/SKILL.md`.
pub fn create_skill_file(
    name: &str,
    description: &str,
    instructions: &str,
    dest_root: &Path,
) -> Result<PathBuf> {
    let slug = sanitize_slug(name);
    let target_dir = dest_root.join(&slug);
    std::fs::create_dir_all(&target_dir)?;
    let desc = if description.trim().is_empty() {
        format!("Custom skill {slug}")
    } else {
        description.trim().to_string()
    };
    let content = format!(
        "---\nname: {slug}\ndescription: {desc}\n---\n\n{}\n",
        instructions.trim()
    );
    let file = target_dir.join("SKILL.md");
    std::fs::write(&file, content)?;
    Ok(file)
}

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n == ".git") {
            continue;
        }
        let target = dst.join(name);
        if path.is_dir() {
            copy_dir_recursive(&path, &target)?;
        } else if path.is_file() {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_and_imports_skill_files() {
        let root = std::env::temp_dir().join(format!("bellona-skills-test-{}", Uuid::new_v4()));
        let src = root.join("src");
        let dst = root.join("dst");

        let created = create_skill_file("My Review", "Review code", "Check tests.", &src).unwrap();
        assert!(created.is_file());

        let imported = import_skills_from_folder(&src, &dst).unwrap();
        assert_eq!(imported, vec!["my-review"]);
        assert!(dst.join("my-review").join("SKILL.md").is_file());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn normalizes_github_shorthand() {
        assert_eq!(
            normalize_git_url("owner/skills-repo"),
            "https://github.com/owner/skills-repo.git"
        );
        assert_eq!(
            normalize_git_url("https://github.com/owner/repo.git"),
            "https://github.com/owner/repo.git"
        );
    }
}
