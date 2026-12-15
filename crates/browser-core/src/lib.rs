//! UI-independent logic.
//!
//! Nothing in this module knows about GPUI or wry: it holds the data model (settings,
//! bookmarks, history, sessions), importers for other browsers' data, address-bar resolution, download naming, the
//! built-in WebAuthn passkey authenticator and the MCP server agents use to drive the browser. The rest of the crate renders it.

pub mod adblock;
pub mod agent;
pub mod closed_tabs;
pub mod downloads;
pub mod import;
pub mod library;
pub mod omnibox;
pub mod passkeys;
pub mod paths;
pub mod session;
pub mod settings;
pub mod suggest;

pub use library::{Entry, Library};
pub use session::Session;
pub use settings::Settings;
