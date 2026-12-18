//! The IDE's views.

pub mod approvals;
pub mod document;
pub mod file_tree;
pub mod lsp_store;
pub mod quick_open;
pub mod search_panel;
pub mod settings_view;
pub mod workspace;

pub use approvals::{Approvals, Decision};
pub use document::{Content, Document, DocumentEvent};
pub use lsp_store::{InstanceInfo, LspEvent, LspStore, ServerStatus};
pub use settings_view::{SettingsEvent, SettingsSection, SettingsView};
pub use workspace::{IdeEvent, IdeMode, IdeWorkspace, PanelOptions};
