//! UI-free orchestration domain model, radial layout, and project snapshot loader.

use std::path::{Path, PathBuf};

use bellona_core::{
    DependencyContractRecord, DiscoveredDomain, MergeCheckResult, ProjectConfig, RoleNames,
    RoleSvgPaths, SandboxDenialRecord, StateStore, WorktreeInfo, WorktreeManager,
    discover_workspace_domains, grant_temporary_lease,
};

pub const WORLD_W: f32 = 1360.0;
pub const WORLD_H: f32 = 820.0;
pub const ROOT_X: f32 = 680.0;
pub const ROOT_Y: f32 = 440.0;

#[derive(Clone, Debug)]
pub struct CoordinatorNode {
    pub name: String,
    pub paths: Vec<String>,
    pub x: f32,
    pub y: f32,
}

#[derive(Clone, Debug)]
pub struct ProjectSnapshot {
    pub project_name: String,
    pub project_cwd: Option<PathBuf>,
    pub role_names: RoleNames,
    pub custom_svg_paths: RoleSvgPaths,
    pub coordinators: Vec<CoordinatorNode>,
    pub worktrees: Vec<WorktreeInfo>,
    pub contracts: Vec<DependencyContractRecord>,
    pub sandbox_denials: Vec<SandboxDenialRecord>,
    pub active_domains: Vec<String>,
}

impl ProjectSnapshot {
    pub fn empty() -> Self {
        Self {
            project_name: "No Project".into(),
            project_cwd: None,
            role_names: RoleNames::default(),
            custom_svg_paths: RoleSvgPaths::default(),
            coordinators: Vec::new(),
            worktrees: Vec::new(),
            contracts: Vec::new(),
            sandbox_denials: Vec::new(),
            active_domains: Vec::new(),
        }
    }

    pub fn load(project_name: impl Into<String>, project_cwd: Option<&Path>) -> Self {
        Self::load_with_domains(project_name, project_cwd, &[])
    }

    pub fn load_with_domains(
        project_name: impl Into<String>,
        project_cwd: Option<&Path>,
        saved_domains: &[DiscoveredDomain],
    ) -> Self {
        let Some(cwd) = project_cwd else {
            return Self::empty();
        };
        let config = ProjectConfig::load(cwd).ok();
        let domains: Vec<DiscoveredDomain> = config
            .as_ref()
            .map(|c| c.domains.clone())
            .filter(|d| !d.is_empty())
            .or_else(|| (!saved_domains.is_empty()).then(|| saved_domains.to_vec()))
            .unwrap_or_else(|| discover_workspace_domains(cwd));
        let role_names = config.as_ref().map(|c| c.roles.clone()).unwrap_or_default();
        let custom_svg_paths = config
            .as_ref()
            .map(|c| c.custom_svg_paths.clone())
            .unwrap_or_default();
        let total = domains.len();
        let coordinators = domains
            .into_iter()
            .enumerate()
            .map(|(i, d)| {
                let (x, y) = cluster_coords(i, total);
                CoordinatorNode {
                    name: d.name,
                    paths: vec![d.glob_scope],
                    x,
                    y,
                }
            })
            .collect();

        let worktrees = WorktreeManager::new(cwd)
            .list_worktrees()
            .unwrap_or_default();
        let db_path = cwd.join(".bellona").join("bellona.db");
        let (contracts, sandbox_denials, active_domains) = if db_path.is_file()
            && let Ok(store) = StateStore::open(&db_path)
        {
            let active = store
                .list_active_worker_coordinators("epic-cow-worktrees")
                .unwrap_or_default();
            (
                store.list_dependency_contracts().unwrap_or_default(),
                store.list_open_sandbox_denials().unwrap_or_default(),
                active,
            )
        } else {
            (Vec::new(), Vec::new(), Vec::new())
        };

        Self {
            project_name: project_name.into(),
            project_cwd: Some(cwd.to_path_buf()),
            role_names,
            custom_svg_paths,
            coordinators,
            worktrees,
            contracts,
            sandbox_denials,
            active_domains,
        }
    }
}

pub fn create_domain_worktree(cwd: &Path, domain: &str) -> std::result::Result<PathBuf, String> {
    let safe: String = domain
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    WorktreeManager::new(cwd)
        .create_worktree(&safe, uuid::Uuid::new_v4(), "HEAD")
        .map_err(|e| e.to_string())
}

pub fn rebase_domain_worktree(cwd: &Path, wt_path: &Path) -> std::result::Result<(), String> {
    WorktreeManager::new(cwd)
        .rebase_worktree(wt_path, "HEAD")
        .map_err(|e| e.to_string())
}

pub fn merge_domain_worktree(
    cwd: &Path,
    branch: &str,
) -> std::result::Result<MergeCheckResult, String> {
    let head_branch = std::process::Command::new("git")
        .current_dir(cwd)
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|_| "main".to_string());
    WorktreeManager::new(cwd)
        .merge_branch_into_target(branch, &head_branch)
        .map_err(|e| e.to_string())
}

pub fn cleanup_domain_worktree(
    cwd: &Path,
    wt_path: &Path,
    branch: &str,
) -> std::result::Result<(), String> {
    if let Some(wt_str) = wt_path.to_str() {
        let _ = std::process::Command::new("git")
            .current_dir(cwd)
            .args(["worktree", "remove", "--force", wt_str])
            .output();
    }
    let _ = std::process::Command::new("git")
        .current_dir(cwd)
        .args(["branch", "-D", branch])
        .output();
    Ok(())
}

pub fn set_contract_approval(
    cwd: &Path,
    contract_id: &str,
    approved: bool,
) -> std::result::Result<(), String> {
    let store =
        StateStore::open(cwd.join(".bellona").join("bellona.db")).map_err(|e| e.to_string())?;
    let status = if approved { "approved" } else { "rejected" };
    store
        .set_dependency_contract_status(contract_id, status, None)
        .map_err(|e| e.to_string())
}

pub fn approve_temp_lease(
    cwd: &Path,
    denial_id: &str,
    worker_id: &str,
    path_pattern: &str,
) -> std::result::Result<String, String> {
    let store =
        StateStore::open(cwd.join(".bellona").join("bellona.db")).map_err(|e| e.to_string())?;
    grant_temporary_lease(
        &store,
        "epic-cow-worktrees",
        denial_id,
        worker_id,
        path_pattern,
    )
    .map_err(|e| e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArtifactKind {
    Markdown,
    Mermaid,
    Html,
}

impl ArtifactKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Markdown => "Markdown",
            Self::Mermaid => "Mermaid",
            Self::Html => "HTML",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ArtifactItem {
    pub title: String,
    pub rel_path: String,
    pub abs_path: PathBuf,
    pub kind: ArtifactKind,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MermaidEdge {
    pub from: String,
    pub to: String,
    pub label: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MermaidGraph {
    pub diagram_type: String,
    pub nodes: Vec<String>,
    pub edges: Vec<MermaidEdge>,
}

/// Discovers markdown, Mermaid, and HTML artifacts in `.bellona/artifacts/` and key root docs.
pub fn discover_project_artifacts(cwd: &Path) -> Vec<ArtifactItem> {
    let mut items = Vec::new();
    let artifacts_dir = cwd.join(".bellona").join("artifacts");
    if artifacts_dir.is_dir()
        && let Ok(entries) = std::fs::read_dir(&artifacts_dir)
    {
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.is_file())
            .collect();
        paths.sort();
        for path in paths.into_iter().take(24) {
            if let Some(item) = read_artifact_file(cwd, &path) {
                items.push(item);
            }
        }
    }

    for doc in ["ROADMAP.md", "DESIGN.md", "README.md", "AGENTS.md"] {
        let path = cwd.join(doc);
        if path.is_file()
            && let Some(item) = read_artifact_file(cwd, &path)
        {
            items.push(item);
        }
    }
    items
}

/// Persists a structured worker/orchestrator artifact under `.bellona/artifacts/`.
pub fn write_artifact(cwd: &Path, filename: &str, content: &str) -> std::io::Result<PathBuf> {
    let dir = cwd.join(".bellona").join("artifacts");
    std::fs::create_dir_all(&dir)?;
    let safe_name: String = filename
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let path = dir.join(safe_name);
    std::fs::write(&path, content)?;
    Ok(path)
}

fn read_artifact_file(cwd: &Path, path: &Path) -> Option<ArtifactItem> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let kind = match ext.as_str() {
        "md" | "markdown" => ArtifactKind::Markdown,
        "mmd" | "mermaid" => ArtifactKind::Mermaid,
        "html" | "htm" => ArtifactKind::Html,
        _ => return None,
    };
    let content = std::fs::read_to_string(path).ok()?;
    let rel_path = path.strip_prefix(cwd).unwrap_or(path).display().to_string();
    let title = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("artifact")
        .to_string();
    Some(ArtifactItem {
        title,
        rel_path,
        abs_path: path.to_path_buf(),
        kind,
        content,
    })
}

/// Extracts fenced ```` ```mermaid ```` blocks from markdown content.
pub fn extract_mermaid_blocks(markdown: &str) -> Vec<String> {
    let mut blocks = Vec::new();
    let mut in_block = false;
    let mut current = Vec::new();
    for line in markdown.lines() {
        let trimmed = line.trim();
        if !in_block {
            if trimmed.starts_with("```mermaid") {
                in_block = true;
                current.clear();
            }
        } else if trimmed.starts_with("```") {
            in_block = false;
            let joined = current.join("\n");
            if !joined.trim().is_empty() {
                blocks.push(joined);
            }
        } else {
            current.push(line);
        }
    }
    blocks
}

/// Parses common Mermaid flowchart/graph/sequence edges for native GPUI preview.
pub fn parse_mermaid_graph(source: &str) -> MermaidGraph {
    let mut graph = MermaidGraph::default();
    let mut push_node = |n: String| {
        if !n.is_empty() && !graph.nodes.contains(&n) {
            graph.nodes.push(n);
        }
    };

    for (ix, raw_line) in source.lines().enumerate() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if ix == 0
            || line.starts_with("flowchart")
            || line.starts_with("graph")
            || line.starts_with("sequenceDiagram")
            || line.starts_with("stateDiagram")
        {
            if graph.diagram_type.is_empty() {
                graph.diagram_type = line.to_string();
            }
            continue;
        }
        let mut matched = false;
        for arrow in ["-->", "->>", "-.->", "==>", "->"] {
            if let Some((lhs, rhs)) = line.split_once(arrow) {
                let (label, target_raw) = if let Some(rest) = rhs.trim().strip_prefix('|')
                    && let Some((lbl, tgt)) = rest.split_once('|')
                {
                    (Some(lbl.trim().to_string()), tgt)
                } else {
                    (None, rhs)
                };
                let from = clean_mermaid_node(lhs);
                let to = clean_mermaid_node(target_raw);
                if !from.is_empty() && !to.is_empty() {
                    push_node(from.clone());
                    push_node(to.clone());
                    graph.edges.push(MermaidEdge { from, to, label });
                }
                matched = true;
                break;
            }
        }
        if !matched
            && !line.contains('{')
            && !line.contains('}')
            && !line.starts_with("subgraph")
            && line != "end"
        {
            let node = clean_mermaid_node(line);
            if !node.is_empty() {
                push_node(node);
            }
        }
    }
    graph
}

fn clean_mermaid_node(raw: &str) -> String {
    let s = raw.trim().trim_end_matches(';').trim();
    if let Some((_, inner)) = s.split_once('[') {
        return inner
            .trim_end_matches(']')
            .trim_matches('"')
            .trim()
            .to_string();
    }
    if let Some((_, inner)) = s.split_once('(') {
        return inner
            .trim_end_matches(')')
            .trim_matches('"')
            .trim()
            .to_string();
    }
    s.trim_matches('"').trim().to_string()
}

/// Computes concentric radial orbit coordinates around `(ROOT_X, ROOT_Y)`.
pub fn cluster_coords(idx: usize, total: usize) -> (f32, f32) {
    let mut ring = 0usize;
    let mut start = 0usize;
    loop {
        let cap = 8 + ring * 8;
        if idx < start + cap {
            let in_ring = idx - start;
            let count_in_ring = (total - start).min(cap).max(1);
            let angle = (in_ring as f32 / count_in_ring as f32) * std::f32::consts::TAU
                - std::f32::consts::FRAC_PI_2
                + (ring as f32) * 0.22;
            let base_r = 250.0 + (ring as f32) * 185.0;
            let x = ROOT_X + angle.cos() * base_r * 1.28;
            let y = ROOT_Y + angle.sin() * base_r * 0.86;
            return (x, y);
        }
        start += cap;
        ring += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_snapshot_has_no_coordinators() {
        let snap = ProjectSnapshot::empty();
        assert!(snap.project_cwd.is_none());
        assert!(snap.coordinators.is_empty());
    }

    #[test]
    fn command_map_uses_saved_scan_before_manifest_discovery() {
        let root = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(root.join("src")).unwrap();
        let domains = [DiscoveredDomain {
            id: "weather".into(),
            name: "Weather CLI".into(),
            glob_scope: "tools/weather/**".into(),
            source: "ai:rovo".into(),
        }];
        let saved = ProjectSnapshot::load_with_domains("test", Some(&root), &domains);
        let fallback = ProjectSnapshot::load("test", Some(&root));
        std::fs::remove_dir(root.join("src")).unwrap();
        std::fs::remove_dir(root).unwrap();
        assert_eq!(saved.coordinators.len(), 1);
        assert_eq!(saved.coordinators[0].name, "Weather CLI");
        assert_eq!(saved.coordinators[0].paths, ["tools/weather/**"]);
        assert!(fallback.coordinators.iter().any(|c| c.paths == ["src/**"]));
    }

    #[test]
    fn radial_coords_place_clusters_around_root() {
        let (x0, y0) = cluster_coords(0, 4);
        assert!((x0 - ROOT_X).abs() < 1.0);
        assert!(y0 < ROOT_Y);
    }

    #[test]
    fn extracts_and_parses_mermaid_graph() {
        let md =
            "# Plan\n```mermaid\nflowchart TD\n  A[Orchestrator] -->|assigns| B[Worker]\n```\n";
        let blocks = extract_mermaid_blocks(md);
        assert_eq!(blocks.len(), 1);
        let graph = parse_mermaid_graph(&blocks[0]);
        assert_eq!(graph.diagram_type, "flowchart TD");
        assert_eq!(graph.nodes, vec!["Orchestrator", "Worker"]);
        assert_eq!(graph.edges.len(), 1);
        assert_eq!(graph.edges[0].label.as_deref(), Some("assigns"));
    }

    #[test]
    fn writes_and_discovers_artifacts() {
        let dir = std::env::temp_dir().join(format!("orch-artifacts-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_artifact(&dir, "report.md", "# Report\nOk").unwrap();
        assert!(path.is_file());
        let found = discover_project_artifacts(&dir);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].title, "report.md");
        assert_eq!(found[0].kind, ArtifactKind::Markdown);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
