//! Finishing onboarding and launching the project.

use super::*;

impl OnboardingView {
    pub(super) fn finish_and_launch(&mut self, cx: &mut Context<Self>) {
        let repo_root = self.project_path(cx);
        if !self.scan_state.can_launch(&repo_root) {
            return;
        }
        if !repo_root.is_dir() {
            self.step = OnboardingStep::ProjectScan;
            self.refresh_manifests(cx);
            return;
        }
        // A relative entry must reopen in the same folder after an app restart.
        let repo_root = std::path::absolute(&repo_root).unwrap_or(repo_root);
        let icons_dir = project_icons_dir(self.project_id);
        let custom_svg_paths = RoleSvgPaths {
            orchestrator: self
                .svg_paths
                .orchestrator
                .as_ref()
                .map(|p| copy_svg_to_dir(&icons_dir, "orchestrator", p)),
            coordinator: self
                .svg_paths
                .coordinator
                .as_ref()
                .map(|p| copy_svg_to_dir(&icons_dir, "coordinator", p)),
            worker: self
                .svg_paths
                .worker
                .as_ref()
                .map(|p| copy_svg_to_dir(&icons_dir, "worker", p)),
        };
        let name = repo_root
            .file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Project")
            .to_string();
        let project = ProjectSettings {
            id: self.project_id,
            name,
            default_agent: self.selected_agent_ids.first().copied(),
            available_agents: self.selected_agent_ids.clone(),
            project_locations: vec![repo_root],
            plugins: Vec::new(),
            skills: Vec::new(),
            rules: self
                .routing_rules
                .iter()
                .map(|r| r.instruction.clone())
                .collect(),
            routing_rules: self.routing_rules.clone(),
            compression_enabled: self.compression_enabled,
            seatbelt_enabled: self.seatbelt_enabled,
            cow_worktrees_enabled: self.cow_enabled,
            roles: RoleNames {
                orchestrator: self.role_orch_name.clone(),
                coordinator: self.role_coord_name.clone(),
                worker: self.role_worker_name.clone(),
            },
            custom_svg_paths,
            orchestrator: Default::default(),
        };
        // The wizard is reused for subsequent projects. Keep their domain files separate.
        self.project_id = Uuid::new_v4();
        self.step = OnboardingStep::ProjectScan;
        cx.emit(OnboardingCompletedEvent {
            project,
            domains: self.domains.clone(),
        });
    }
}
