//! UI-free orchestration: the Command Center's domain model ([`model`]), the values every
//! screen derives from it ([`derive`]), the [`runtime::Runtime`] the host implements, and
//! fixture datasets for tests and the standalone window. Also the Command Map's radial
//! layout and the project artifact reader. No GPUI and no `bellona-core`.

#[cfg(test)]
mod acceptance;
pub mod agent;
pub mod derive;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;
pub mod layout;
pub mod levels;
pub mod model;
pub mod notify;
pub mod palette;
pub mod recap;
pub mod rules;
pub mod runtime;
pub mod screens;
pub mod text;

use std::path::{Path, PathBuf};

pub const WORLD_W: f32 = 1360.0;
pub const WORLD_H: f32 = 820.0;
pub const ROOT_X: f32 = 680.0;
pub const ROOT_Y: f32 = 440.0;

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
