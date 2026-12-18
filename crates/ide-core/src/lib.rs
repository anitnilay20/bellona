//! The IDE without GPUI: languages and their servers, the LSP client, settings, finding
//! programs, the project's files, and the MCP server for agents. Usable (and tested)
//! on its own.

pub mod agent;
pub mod config;
pub mod edit;
pub mod env;
pub mod language;
pub mod lsp;
pub mod project;
pub mod text;

pub use config::{AgentConfig, Config, ServerSettings};
pub use env::ServerCheck;
pub use language::{Language, ServerSpec};
