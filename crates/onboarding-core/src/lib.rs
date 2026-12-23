//! Bellona's setup, without UI: agents (detect, describe, test), the project being set up
//! (scan into Domains, a resumable draft) and the files Launch writes.
//!
//! Agent-agnostic throughout: providers come from a registry (`providers.toml`), none is
//! special, Bellona never signs in to one, and secrets are references read at run time.

pub mod capabilities;
pub mod detect;
pub mod draft;
pub mod identity;
pub mod launch;
pub mod model;
pub mod path;
pub mod process;
pub mod providers;
pub mod scan;
pub mod svg;
pub mod verify;

#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;

pub use model::*;
