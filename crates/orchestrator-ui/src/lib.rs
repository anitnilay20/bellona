//! 2.5D Isometric Command Map UI (`OrchestratorView`).

mod artifacts;
pub mod diff_drawer;
mod state;
mod ui;

use std::path::PathBuf;
use std::time::Duration;

use bellona_core::DiscoveredDomain;
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter};
use orchestrator_core::{ArtifactItem, ProjectSnapshot, discover_project_artifacts};

pub use diff_drawer::DiffReviewState;
pub use orchestrator_core;
pub use state::{
    CameraAnim, CoordinatorCluster, DragMode, HoveredUnit, IsoGridCanvas, OrchestratorState,
    PlateSprites, UnitAvatar, render_iso_plate, render_minimap,
};

pub enum OrchestratorEvent {
    OpenDomainChat { domain_name: String },
    OpenIde,
    OpenProjectOnboarding,
    OpenArtifactInBrowser(PathBuf),
}

#[derive(Clone, Debug, Default)]
pub struct PanelOptions {
    pub project_name: String,
    pub project_cwd: Option<PathBuf>,
    pub saved_domains: Vec<DiscoveredDomain>,
    pub all_projects: Vec<(String, PathBuf)>,
    pub ssh_hosts: Vec<String>,
}

impl PanelOptions {
    pub fn new(project_name: impl Into<String>, project_cwd: Option<PathBuf>) -> Self {
        Self {
            project_name: project_name.into(),
            project_cwd,
            saved_domains: Vec::new(),
            all_projects: Vec::new(),
            ssh_hosts: Vec::new(),
        }
    }

    fn snapshot(&self) -> ProjectSnapshot {
        ProjectSnapshot::load_with_domains(
            &self.project_name,
            self.project_cwd.as_deref(),
            &self.saved_domains,
        )
    }
}

pub fn panel(options: PanelOptions, cx: &mut App) -> Entity<OrchestratorView> {
    cx.new(|cx| OrchestratorView::new(options, cx))
}

/// Interactive 2.5D Orchestrator Command Map backed by the active project's real domains.
pub struct OrchestratorView {
    pub orch: OrchestratorState,
    pub(crate) options: PanelOptions,
    pub snapshot: ProjectSnapshot,
    pub artifacts: Vec<ArtifactItem>,
    pub show_artifacts: bool,
    pub selected_artifact: usize,
    pub show_inactive: bool,
    pub status_banner: Option<(bool, String)>,
    pub diff_review: Option<DiffReviewState>,
}

impl EventEmitter<OrchestratorEvent> for OrchestratorView {}

impl OrchestratorView {
    pub fn new(options: PanelOptions, cx: &mut Context<Self>) -> Self {
        let snapshot = options.snapshot();

        cx.spawn(async move |this, cx| {
            loop {
                let is_fast = this
                    .read_with(cx, |view, _| view.orch.is_transitioning())
                    .unwrap_or(false);
                cx.background_executor()
                    .timer(Duration::from_millis(if is_fast { 8 } else { 33 }))
                    .await;
                let alive = this
                    .update(cx, |view, cx| {
                        view.orch.tick_ambient();
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !alive {
                    break;
                }
            }
        })
        .detach();

        let artifacts = snapshot
            .project_cwd
            .as_deref()
            .map(discover_project_artifacts)
            .unwrap_or_default();

        Self {
            options,
            orch: OrchestratorState::from_snapshot(&snapshot),
            snapshot,
            artifacts,
            show_artifacts: false,
            selected_artifact: 0,
            show_inactive: false,
            status_banner: None,
            diff_review: None,
        }
    }

    pub fn is_cluster_active(&self, c_idx: usize) -> bool {
        let Some(c) = self.orch.clusters.get(c_idx) else {
            return false;
        };
        let name = c.name.as_ref();
        let safe_dom: String = name
            .to_ascii_lowercase()
            .chars()
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
            .collect();
        self.snapshot.worktrees.iter().any(|w| {
            w.domain.eq_ignore_ascii_case(&safe_dom) || w.domain.eq_ignore_ascii_case(name)
        }) || self
            .snapshot
            .active_domains
            .iter()
            .any(|d| d.eq_ignore_ascii_case(name) || d.eq_ignore_ascii_case(&safe_dom))
            || self.snapshot.decision_gates.iter().any(|g| {
                g.domain.eq_ignore_ascii_case(name) || g.domain.eq_ignore_ascii_case(&safe_dom)
            })
            || self.snapshot.tool_approvals.iter().any(|a| {
                a.domain.eq_ignore_ascii_case(name) || a.domain.eq_ignore_ascii_case(&safe_dom)
            })
            || self.snapshot.contracts.iter().any(|ct| {
                matches!(ct.status.as_str(), "pending" | "proposed")
                    && (ct.source_coordinator.eq_ignore_ascii_case(name)
                        || ct.target_coordinator.eq_ignore_ascii_case(name))
            })
    }

    pub fn refresh_snapshot(&mut self, cx: &mut Context<Self>) {
        let prev_multi = self.snapshot.multi_project_enabled;
        let prev_count = self.snapshot.coordinators.len();
        self.snapshot = self.options.snapshot();
        if self.snapshot.multi_project_enabled != prev_multi
            || self.snapshot.coordinators.len() != prev_count
        {
            self.orch = OrchestratorState::from_snapshot(&self.snapshot);
        }
        cx.notify();
    }

    pub fn refresh_artifacts(&mut self, cx: &mut Context<Self>) {
        self.artifacts = self
            .snapshot
            .project_cwd
            .as_deref()
            .map(discover_project_artifacts)
            .unwrap_or_default();
        if self.selected_artifact >= self.artifacts.len() {
            self.selected_artifact = 0;
        }
        cx.notify();
    }

    pub fn set_project(
        &mut self,
        project_name: impl Into<String>,
        project_cwd: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        self.set_project_options(
            PanelOptions::new(project_name, project_cwd.map(PathBuf::from)),
            cx,
        );
    }

    pub fn set_project_options(&mut self, options: PanelOptions, cx: &mut Context<Self>) {
        self.options = options;
        self.snapshot = self.options.snapshot();
        self.orch = OrchestratorState::from_snapshot(&self.snapshot);
        self.refresh_artifacts(cx);
    }

    pub fn focus_cluster(&mut self, idx: usize, cx: &mut Context<Self>) {
        let anim_id = self.orch.semantic_zoom_to(idx);
        self.run_camera_anim(anim_id, cx);
        cx.notify();
    }

    pub fn run_camera_anim(&self, anim_id: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(8))
                    .await;
                let keep_going = this
                    .update(cx, |view, cx| {
                        if view.orch.anim_gen != anim_id {
                            return false;
                        }
                        let more = view.orch.tick_anim();
                        cx.notify();
                        more
                    })
                    .unwrap_or(false);
                if !keep_going {
                    break;
                }
            }
        })
        .detach();
    }
}
