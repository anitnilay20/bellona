//! 2.5D Isometric Command Map UI (`OrchestratorView`).

mod state;
mod ui;

use std::path::PathBuf;
use std::time::Duration;

use gpui_kit::{App, AppContext, Context, Entity, EventEmitter};
use orchestrator_core::ProjectSnapshot;

pub use orchestrator_core;
pub use state::{
    CameraAnim, CoordinatorCluster, DragMode, HoveredUnit, IsoGridCanvas, OrchestratorState,
    PlateSprites, UnitAvatar, render_iso_plate, render_minimap,
};

pub enum OrchestratorEvent {
    OpenDomainChat { domain_name: String },
    OpenIde,
    OpenProjectOnboarding,
}

#[derive(Clone, Debug, Default)]
pub struct PanelOptions {
    pub project_name: String,
    pub project_cwd: Option<PathBuf>,
}

impl PanelOptions {
    pub fn new(project_name: impl Into<String>, project_cwd: Option<PathBuf>) -> Self {
        Self {
            project_name: project_name.into(),
            project_cwd,
        }
    }
}

pub fn panel(options: PanelOptions, cx: &mut App) -> Entity<OrchestratorView> {
    cx.new(|cx| OrchestratorView::new(options, cx))
}

/// Interactive 2.5D Orchestrator Command Map backed by the active project's real domains.
pub struct OrchestratorView {
    pub orch: OrchestratorState,
    pub snapshot: ProjectSnapshot,
}

impl EventEmitter<OrchestratorEvent> for OrchestratorView {}

impl OrchestratorView {
    pub fn new(options: PanelOptions, cx: &mut Context<Self>) -> Self {
        let snapshot = ProjectSnapshot::load(options.project_name, options.project_cwd.as_deref());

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

        Self {
            orch: OrchestratorState::from_snapshot(&snapshot),
            snapshot,
        }
    }

    pub fn set_project(
        &mut self,
        project_name: impl Into<String>,
        project_cwd: Option<&std::path::Path>,
        cx: &mut Context<Self>,
    ) {
        self.snapshot = ProjectSnapshot::load(project_name, project_cwd);
        self.orch = OrchestratorState::from_snapshot(&self.snapshot);
        cx.notify();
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
