pub mod action_card;
pub mod pill_chip;
pub mod rail_button;
pub mod sidebar_row;
pub mod squircle;

pub use action_card::ActionCard;
pub use pill_chip::PillChip;
pub use rail_button::RailButton;
pub use sidebar_row::{DomainHeader, SidebarRow};
pub use squircle::{DotGridCanvas, IconSquircle, SquircleCard};

use gpui_kit::{Pixels, Rgba, px, rgb};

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

/// Shared dark neutral surface & semantic signal tokens matching the shell reference.
pub mod colors {
    use super::*;

    pub fn bg_frame() -> Rgba {
        rgb(0x09090b)
    }
    pub fn bg_base() -> Rgba {
        rgb(0x121215)
    }
    pub fn bg_sidebar() -> Rgba {
        rgb(0x141417)
    }
    pub fn bg_card() -> Rgba {
        rgb(0x19191d)
    }
    pub fn bg_elevated() -> Rgba {
        rgb(0x212127)
    }
    pub fn bg_hover() -> Rgba {
        rgb(0x1e1e24)
    }
    pub fn border_subtle() -> Rgba {
        rgb(0x222228)
    }
    pub fn border_card() -> Rgba {
        rgb(0x2b2b33)
    }
    pub fn text_primary() -> Rgba {
        rgb(0xf4f4f5)
    }
    pub fn text_secondary() -> Rgba {
        rgb(0xa1a1aa)
    }
    pub fn text_muted() -> Rgba {
        rgb(0x71717a)
    }
    pub fn text_dim() -> Rgba {
        rgb(0x52525b)
    }
    pub fn signal_crimson() -> Rgba {
        rgb(0xb8405e)
    }
    pub fn signal_crimson_fg() -> Rgba {
        rgb(0xf43f5e)
    }
    pub fn signal_crimson_bg() -> Rgba {
        rgb(0x331b22)
    }
    pub fn signal_green() -> Rgba {
        rgb(0x4ade80)
    }
    pub fn signal_green_bg() -> Rgba {
        rgb(0x16291e)
    }
    pub fn signal_amber() -> Rgba {
        rgb(0xfbbf24)
    }
}
