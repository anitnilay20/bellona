//! UI-free orchestration: the Command Center's domain model ([`model`]), the values every
//! screen derives from it ([`derive`]), the [`runtime::Runtime`] the host implements, and
//! fixture datasets for tests and the standalone window. No GPUI and no `bellona-core`.

#[cfg(test)]
mod acceptance;
pub mod agent;
pub mod board_move;
pub mod coordinators;
pub mod derive;
pub mod explain;
#[cfg(any(test, feature = "fixtures"))]
pub mod fixtures;
pub mod layout;
pub mod levels;
pub mod model;
pub mod notify;
pub mod palette;
pub mod plan;
pub mod posts;
pub mod recap;
pub mod record;
pub mod rules;
pub mod runtime;
pub mod screens;
pub mod talk;
pub mod text;
