//! A language server client (LSP over stdio).

pub mod client;
pub mod transport;

pub use client::{EXITED, LanguageServer, RequestFuture, ServerNotification, Spawn};
