//! UI-independent logic.
//!
//! Nothing in this module knows about GPUI: it runs shells in pseudo-terminals
//! (portable-pty), keeps their screens and scrollback (alacritty_terminal), turns keys,
//! pastes and mouse events into the bytes programs expect, maps terminal colors to a
//! palette, searches the buffer and finds a repository's git worktrees. The rest of the
//! crate renders it.

pub mod agent;
pub mod input;
pub mod palette;
pub mod search;
pub mod session;
pub mod shell_integration;
pub mod worktree;

pub use palette::Palette;
pub use session::{GridSize, RunError, RunResult, Session, SessionEvent, SessionOptions};
pub use worktree::Worktree;

/// Re-exported so hosts can read the grid without depending on alacritty_terminal.
pub use alacritty_terminal;
