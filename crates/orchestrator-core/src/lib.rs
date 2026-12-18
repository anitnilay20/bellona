//! UI-free orchestration domain model, radial layout, and project snapshot loader.

use std::path::{Path, PathBuf};

use bellona_core::{
    DiscoveredDomain, ProjectConfig, RoleNames, RoleSvgPaths, discover_workspace_domains,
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
}

impl ProjectSnapshot {
    pub fn empty() -> Self {
        Self {
            project_name: "No Project".into(),
            project_cwd: None,
            role_names: RoleNames::default(),
            custom_svg_paths: RoleSvgPaths::default(),
            coordinators: Vec::new(),
        }
    }

    pub fn load(project_name: impl Into<String>, project_cwd: Option<&Path>) -> Self {
        let Some(cwd) = project_cwd else {
            return Self::empty();
        };
        let config = ProjectConfig::load(cwd).ok();
        let domains: Vec<DiscoveredDomain> = config
            .as_ref()
            .map(|c| c.domains.clone())
            .filter(|d| !d.is_empty())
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

        Self {
            project_name: project_name.into(),
            project_cwd: Some(cwd.to_path_buf()),
            role_names,
            custom_svg_paths,
            coordinators,
        }
    }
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
    fn radial_coords_place_clusters_around_root() {
        let (x0, y0) = cluster_coords(0, 4);
        assert!((x0 - ROOT_X).abs() < 1.0);
        assert!(y0 < ROOT_Y);
    }
}
