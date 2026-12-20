//! The chat screen: [`ChatView`] holds the state and the Claude Code process,
//! `entries` draws transcript rows and tool cards, `render` draws the rest.

mod changes_panel;
mod chat_view;
mod context;
mod entries;
mod find;
pub mod host;
mod markdown_entry;
mod mentions;
mod render;
mod rewind;
mod sessions;

pub use chat_view::{
    AttachedAgent, Attachment, ChatEvent, ChatOptions, ChatView, CommandInfo, CommandKind,
    ConfiguredEnvironment, ConnectAgent, MODES, ModelChoice, ProviderModels, default_models_for,
    mode_label,
};
pub use context::ContextUsage;
pub use rewind::FilesPreview;
