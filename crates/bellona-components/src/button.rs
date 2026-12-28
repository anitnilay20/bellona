//! Bellona's buttons, as the design draws them, on top of `gpui-kit`'s `Button`.
//!
//! The kit sizes small buttons 20–24 px tall but keeps the theme's 10 px
//! corner, so they come out as pills, and its default and outline buttons
//! draw a border. The design has two sizes and no borders:
//!
//! | Kind | Height | Padding | Corner | Text |
//! |---|---|---|---|---|
//! | button | 32 | 12 | 10 | weight 500 |
//! | small button | 28 | 10 | 9 | weight 500 |
//! | icon button | 32 square | – | 10 | – |
//! | small icon button | 26 square | – | 8 | – |
//!
//! Primary labels are weight 600. Ghost labels use the secondary text colour
//! and icon buttons the muted one; both turn to the full text colour on hover.

use gpui_kit::component::Sizable;
use gpui_kit::component::Size;
use gpui_kit::component::button::{Button, ButtonRounded};
use gpui_kit::{FontWeight, Styled, px};

use crate::press;

/// Design sizes and colours for a kit [`Button`]. Call one size right after
/// `Button::new`; later builder calls (an explicit `rounded`, `text_color`)
/// still win.
pub trait DesignButton: Sized {
    /// A 32 px button with a label.
    fn md(self) -> Self;
    /// A 28 px button with a label.
    fn sm(self) -> Self;
    /// A 32 px square icon button.
    fn icon_md(self) -> Self;
    /// A 26 px square icon button.
    fn icon_sm(self) -> Self;
    /// The primary label weight (600).
    fn strong(self) -> Self;
    /// The ghost label colour (`sfg`).
    fn quiet(self) -> Self;
    /// The icon button colour (`mfg`).
    fn dim(self) -> Self;
}

impl DesignButton for Button {
    fn md(self) -> Self {
        self.with_size(Size::Medium)
            .rounded(ButtonRounded::Size(px(10.)))
            .h(px(32.))
            .px(px(12.))
            .border_0()
            .font_weight(FontWeight::MEDIUM)
    }

    fn sm(self) -> Self {
        self.with_size(Size::XSmall)
            .rounded(ButtonRounded::Size(px(9.)))
            .h(px(28.))
            .px(px(10.))
            .border_0()
            .font_weight(FontWeight::MEDIUM)
    }

    fn icon_md(self) -> Self {
        self.with_size(Size::Medium)
            .rounded(ButtonRounded::Size(px(10.)))
            .size(px(32.))
            .border_0()
    }

    fn icon_sm(self) -> Self {
        self.with_size(Size::Small)
            .rounded(ButtonRounded::Size(px(8.)))
            .size(px(26.))
            .border_0()
    }

    fn strong(self) -> Self {
        self.font_weight(FontWeight::SEMIBOLD)
    }

    fn quiet(self) -> Self {
        self.text_color(press::secondary_fg())
    }

    fn dim(self) -> Self {
        self.text_color(press::muted_fg())
    }
}

/// Design heights for a kit text field: 36 px (small 28), radius 10 (small 9).
/// Uses a minimum height, so multi-line fields still grow.
pub trait DesignInput: Sized {
    /// A 36 px field.
    fn field(self) -> Self;
    /// A 28 px field, to sit in a row of small buttons.
    fn field_sm(self) -> Self;
}

impl DesignInput for gpui_kit::component::input::Textarea {
    fn field(self) -> Self {
        self.px(px(12.)).py(px(8.)).rounded(px(10.))
    }

    fn field_sm(self) -> Self {
        self.px(px(10.)).py(px(6.)).rounded(px(9.))
    }
}

impl DesignInput for gpui_kit::component::input::NumberInput {
    fn field(self) -> Self {
        self.min_h(px(36.)).rounded(px(10.))
    }

    fn field_sm(self) -> Self {
        self.min_h(px(28.)).rounded(px(9.))
    }
}

impl DesignInput for gpui_kit::component::input::Input {
    fn field(self) -> Self {
        self.min_h(px(36.)).px(px(12.)).rounded(px(10.))
    }

    fn field_sm(self) -> Self {
        self.min_h(px(28.)).px(px(10.)).rounded(px(9.))
    }
}
