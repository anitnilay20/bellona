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
            active: false,
            on_click: None,
        }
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

        ListItem::new(self.id)
            .w_full()
            .px(px(8.0))
            .py(px(5.0))
            .rounded(radius::PILL)
            .selected(active)
            .cursor_pointer()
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
                                    .text_color(if active { fg } else { muted })
                                    .truncate()
                                    .child(self.label),
                            ),
                    )
                    .when_some(self.trailing.filter(|t| !t.is_empty()), |this, val| {
                        this.child(div().text_xs().text_color(muted).child(val))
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
