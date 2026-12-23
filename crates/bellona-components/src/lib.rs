pub mod action_card;
pub mod icon_button;
pub mod links;
pub mod pill_chip;
pub mod rail_button;
pub mod sidebar;
pub mod sidebar_row;
pub mod squircle;

pub use action_card::ActionCard;
pub use icon_button::IconButton;
pub use pill_chip::PillChip;
pub use rail_button::RailButton;
pub use sidebar::Sidebar;
pub use sidebar_row::{DomainHeader, SidebarRow};
pub use squircle::{DotGridCanvas, IconSquircle, SquircleCard};

use std::rc::Rc;

use gpui_kit::{App, ClickEvent, Pixels, Window, px};

pub(crate) type ClickHandler = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Concentric Apple-style squircle corner radii across the Bellona shell.
pub mod radius {
    use super::*;
    pub const ISLAND: Pixels = px(16.0);
    pub const PANEL: Pixels = px(14.0);
    pub const CARD: Pixels = px(13.0);
    pub const CONTROL: Pixels = px(10.0);
    pub const PILL: Pixels = px(8.0);
    pub const BADGE: Pixels = px(6.0);
}
