//! Everything the user sees. Views read state from `crate::state` and talk to pages
//! through `crate::engine`; the logic itself lives in `browser-core`.

pub(crate) mod agent_bridge;
pub mod browser;
mod chrome;
mod import_page;
pub mod island;
mod load_progress;
mod omnibox;
mod passkey_prompt;
pub mod settings_page;
pub mod tab;
mod theme;

pub use browser::{BrowserEvent, BrowserMode, BrowserWindow, PanelOptions};
