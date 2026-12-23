//! The pieces every setup screen is built from (spec "Components"). Each is a
//! `RenderOnce` element; callbacks are optional, and without one the control is drawn but
//! does nothing. The editors that hold text inputs ([`KvEditor`]) are entities.

mod activity;
mod agent_card;
mod badges;
mod board_preview;
mod confirm;
mod domain_row;
mod drop_zone;
mod kv_editor;
mod monogram;
mod rule_chip;
mod safety_card;
mod stepper;
mod verify_row;

use std::rc::Rc;

use gpui_kit::*;

pub use activity::{Activity, ActivityPanel, ActivityState};
pub use agent_card::AgentCard;
pub use badges::CapabilityBadges;
pub use board_preview::{BoardPiece, BoardPreview, piece_image};
pub use confirm::ConfirmDialog;
pub use domain_row::{DomainRow, domain_header};
pub use drop_zone::FolderDropZone;
pub use kv_editor::KvEditor;
pub use monogram::{Monogram, agent_identity};
pub use orchestrator_ui::pieces::Piece;
pub use rule_chip::RuleChip;
pub use safety_card::{AppliesTo, SafetyToggleCard};
pub use stepper::{OuterStep, StepMark, StepperSidebar, inline_stepper};
pub use verify_row::{VerifyRow, VerifyTone};

/// A click handler.
pub type Handler = Rc<dyn Fn(&mut Window, &mut App)>;
/// A handler that takes a switch's or checkbox's new state.
pub type ToggleHandler = Rc<dyn Fn(bool, &mut Window, &mut App)>;
/// A handler that takes an index.
pub type IndexHandler = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// A tooltip builder for `.tooltip(…)`.
pub(crate) fn tip(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |window, cx| gpui_kit::component::tooltip::Tooltip::new(text.clone()).build(window, cx)
}
