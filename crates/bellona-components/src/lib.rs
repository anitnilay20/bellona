pub mod action_card;
pub mod button;
pub mod drag_card;
pub mod focus;
pub mod hint;
pub mod icon_button;
pub mod links;
pub mod logo;
pub mod motion;
pub mod outgoing;
pub mod pill_chip;
pub mod press;
pub mod rail_button;
pub mod scale;
pub mod sidebar;
pub mod sidebar_row;
pub mod splash;
pub mod squircle;
pub mod turned_text;

pub use action_card::ActionCard;
pub use button::{DesignButton, DesignInput};
pub use focus::focus_ring;
pub use hint::hint_label;
pub use icon_button::IconButton;
pub use logo::{BellonaLogo, LogoState};
pub use pill_chip::PillChip;
pub use press::Pressable;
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
    pub const CARD: Pixels = px(12.0);
    /// Menus and popovers.
    pub const MENU: Pixels = px(14.0);
    pub const CONTROL: Pixels = px(10.0);
    pub const PILL: Pixels = px(8.0);
    pub const BADGE: Pixels = px(6.0);
}
