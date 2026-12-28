use std::rc::Rc;

use gpui_kit::component::list::ListItem;
use gpui_kit::component::{ActiveTheme, h_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;

use super::radius;

/// Reusable sidebar status/action row with icon, label, and right-aligned count or shortcut.
#[derive(IntoElement)]
pub struct SidebarRow {
    id: ElementId,
    icon: AnyElement,
    icon_color: Option<Hsla>,
    label: SharedString,
    trailing: Option<SharedString>,
    trailing_element: Option<AnyElement>,
    indent: Pixels,
    strong: bool,
    muted: bool,
    active: bool,
    on_click: Option<crate::ClickHandler>,
}

impl SidebarRow {
    pub fn new(
        id: impl Into<ElementId>,
        icon: impl IntoElement,
        label: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            icon: icon.into_any_element(),
            icon_color: None,
            label: label.into(),
            trailing: None,
            trailing_element: None,
            indent: px(0.0),
            strong: false,
            muted: false,
            active: false,
            on_click: None,
        }
    }

    /// Anything after the label (a badge, a mark), after the trailing text.
    pub fn trailing_element(mut self, element: impl IntoElement) -> Self {
        self.trailing_element = Some(element.into_any_element());
        self
    }

    /// Nested under the row above it.
    pub fn indent(mut self, indent: Pixels) -> Self {
        self.indent = indent;
        self
    }

    /// The label in semibold foreground (a group's head row).
    pub fn strong(mut self, strong: bool) -> Self {
        self.strong = strong;
        self
    }

    /// A quieter row (`+ New coordinator`, `6 idle hidden`).
    pub fn muted(mut self, muted: bool) -> Self {
        self.muted = muted;
        self
    }

    pub fn icon_color(mut self, color: impl Into<Hsla>) -> Self {
        self.icon_color = Some(color.into());
        self
    }

    pub fn trailing(mut self, text: impl Into<SharedString>) -> Self {
        self.trailing = Some(text.into());
        self
    }

    pub fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for SidebarRow {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let active = self.active;
        let on_click = self.on_click;
        let t = cx.theme();
        let fg = t.foreground;
        let muted = t.muted_foreground;
        let icon_fg = if active {
            fg
        } else {
            self.icon_color.unwrap_or(muted)
        };

        let label_fg = if active || self.strong {
            fg
        } else if self.muted {
            muted.opacity(0.8)
        } else {
            muted
        };
        let strong = self.strong;
        let indent = f32::from(self.indent);
        ListItem::new(self.id)
            .w_full()
            .pl(px(8.0) + self.indent)
            .pr(px(8.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .selected(active)
            .cursor_pointer()
            // Press: scale to 0.96 (faked, see `scale`).
            .active(move |s| {
                crate::scale::apply(s, &row_shape(8.0 + indent, 8.0), crate::scale::PRESS)
            })
            .child(
                h_flex()
                    .w_full()
                    .justify_between()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        h_flex()
                            .gap(px(8.0))
                            .items_center()
                            .min_w_0()
                            .flex_1()
                            .child(
                                div()
                                    .text_color(icon_fg)
                                    .text_size(px(13.0))
                                    .child(self.icon),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(label_fg)
                                    .when(strong, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .truncate()
                                    .child(self.label),
                            ),
                    )
                    .when_some(self.trailing.filter(|t| !t.is_empty()), |this, val| {
                        this.child(
                            div()
                                .flex_none()
                                .text_size(px(10.5))
                                .text_color(muted)
                                .child(val),
                        )
                    })
                    .when_some(self.trailing_element, |this, el| {
                        this.child(div().flex_none().child(el))
                    }),
            )
            .when_some(on_click, |this, cb| {
                this.on_click(move |ev, win, cx| cb(ev, win, cx))
            })
    }
}

/// Reusable collapsible Domain Commander header in the sidebar.
#[derive(IntoElement)]
pub struct DomainHeader {
    id: ElementId,
    title: SharedString,
    count: SharedString,
    expanded: bool,
    chevron: AnyElement,
    on_click: Option<crate::ClickHandler>,
}

impl DomainHeader {
    pub fn new(
        id: impl Into<ElementId>,
        title: impl Into<SharedString>,
        count: impl Into<SharedString>,
        expanded: bool,
        chevron: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            count: count.into(),
            expanded,
            chevron: chevron.into_any_element(),
            on_click: None,
        }
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }
}

impl RenderOnce for DomainHeader {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let on_click = self.on_click;
        let _ = self.expanded;
        let t = cx.theme();
        let hover_bg = t.accent;
        let muted = t.muted_foreground;
        let fg = t.foreground;

        h_flex()
            .id(self.id)
            .w_full()
            .justify_between()
            .items_center()
            .px(px(6.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .cursor_pointer()
            .hover(move |s| s.bg(hover_bg))
            .active(|s| crate::scale::apply(s, &row_shape(6.0, 6.0), crate::scale::PRESS))
            .child(
                h_flex()
                    .gap(px(6.0))
                    .items_center()
                    .overflow_hidden()
                    .child(
                        div()
                            .text_color(muted)
                            .text_size(px(12.0))
                            .child(self.chevron),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg)
                            .truncate()
                            .child(self.title),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(muted)
                    .pl(px(6.0))
                    .child(self.count),
            )
            .when_some(on_click, |this, cb| {
                this.on_click(move |ev, win, cx| cb(ev, win, cx))
            })
    }
}

/// A sidebar row for the press: it fills the sidebar (about 200 px) and is about
/// 28 px tall, with 5 px padding above and below.
fn row_shape(left: f32, right: f32) -> crate::scale::Shape {
    crate::scale::Shape::padded((200.0, 28.0), [left, right, 5.0, 5.0]).stretch()
}
