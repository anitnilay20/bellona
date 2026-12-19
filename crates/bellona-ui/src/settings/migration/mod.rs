mod ui;

use std::collections::HashSet;
use std::path::PathBuf;

use bellona_core::{
    DetectedMigrationItem, import_selected_migration_items, scan_external_agent_configs,
};
use gpui_kit::*;

use crate::settings::automations::active_project_root;

pub struct MigrationSettingsPage {
    pub(crate) detected: Vec<DetectedMigrationItem>,
    pub(crate) selected_ids: HashSet<String>,
    pub(crate) status_banner: Option<(bool, String)>,
}

impl MigrationSettingsPage {
    pub fn new(cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut page = Self {
                detected: Vec::new(),
                selected_ids: HashSet::new(),
                status_banner: None,
            };
            page.rescan(cx);
            page
        })
    }

    pub fn rescan(&mut self, cx: &mut Context<Self>) {
        let repo = active_project_root(cx);
        let home = std::env::var("HOME").ok().map(PathBuf::from);
        self.detected = scan_external_agent_configs(repo.as_deref(), home.as_deref());
        self.selected_ids = self.detected.iter().map(|i| i.id.clone()).collect();
        cx.notify();
    }

    pub(crate) fn import_selected(&mut self, cx: &mut Context<Self>) {
        let Some(repo) = active_project_root(cx) else {
            self.status_banner = Some((false, "Onboard or select a project first.".into()));
            cx.notify();
            return;
        };
        let chosen: Vec<DetectedMigrationItem> = self
            .detected
            .iter()
            .filter(|i| self.selected_ids.contains(&i.id))
            .cloned()
            .collect();
        if chosen.is_empty() {
            self.status_banner = Some((false, "Select at least one item to import.".into()));
            cx.notify();
            return;
        }
        match import_selected_migration_items(&repo, &chosen) {
            Ok(rep) => {
                self.status_banner = Some((
                    true,
                    format!(
                        "Imported {} rule(s), {} skill(s), and {} MCP server(s) into {}/.bellona/",
                        rep.rules_imported,
                        rep.skills_imported,
                        rep.mcp_servers_imported,
                        repo.display()
                    ),
                ));
            }
            Err(e) => {
                self.status_banner = Some((false, format!("Import failed: {e}")));
            }
        }
        cx.notify();
    }
}
