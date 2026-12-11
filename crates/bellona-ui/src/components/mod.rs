pub mod action_card;
pub mod icon_button;
pub mod pill_chip;
pub mod rail_button;
pub mod sidebar_row;
pub mod squircle;

pub use action_card::ActionCard;
pub use icon_button::IconButton;
pub use pill_chip::PillChip;
pub use rail_button::RailButton;
pub use sidebar_row::{DomainHeader, SidebarRow};
pub use squircle::{DotGridCanvas, IconSquircle, SquircleCard};

use gpui_kit::{Pixels, Rgba, px};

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

/// Shared surface & semantic signal tokens sourced from the active `crate::theme::ThemePalette`.
pub mod colors {
    use super::*;

    pub fn bg_frame() -> Rgba {
        crate::theme::palette().bg_frame
    }
    pub fn bg_base() -> Rgba {
        crate::theme::palette().bg_base
    }
    pub fn bg_sidebar() -> Rgba {
        crate::theme::palette().bg_sidebar
    }
    pub fn bg_card() -> Rgba {
        crate::theme::palette().bg_card
    }
    pub fn bg_elevated() -> Rgba {
        crate::theme::palette().bg_elevated
    }
    pub fn bg_hover() -> Rgba {
        crate::theme::palette().bg_hover
    }
    pub fn border_subtle() -> Rgba {
        crate::theme::palette().border_subtle
    }
    pub fn border_card() -> Rgba {
        crate::theme::palette().border_card
    }
    pub fn text_primary() -> Rgba {
        crate::theme::palette().text_primary
    }
    pub fn text_secondary() -> Rgba {
        crate::theme::palette().text_secondary
    }
    pub fn text_muted() -> Rgba {
        crate::theme::palette().text_muted
    }
    pub fn text_dim() -> Rgba {
        crate::theme::palette().text_dim
    }
    pub fn signal_crimson() -> Rgba {
        crate::theme::palette().signal_crimson
    }
    pub fn signal_crimson_fg() -> Rgba {
        crate::theme::palette().signal_crimson_fg
    }
    pub fn signal_crimson_bg() -> Rgba {
        crate::theme::palette().signal_crimson_bg
    }
    pub fn signal_green() -> Rgba {
        crate::theme::palette().signal_green
    }
    pub fn signal_green_bg() -> Rgba {
        crate::theme::palette().signal_green_bg
    }
    pub fn signal_amber() -> Rgba {
        crate::theme::palette().signal_amber
    }
    pub fn accent_blue() -> Rgba {
        crate::theme::palette().accent_blue
    }
}
