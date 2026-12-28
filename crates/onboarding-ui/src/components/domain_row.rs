//! A Domain as an editable table row: select · colour · name · globs · files · remove.
//! Inputs are borderless until hovered or focused, so the list reads as a table.

use bellona_components::Pressable;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    checkbox::Checkbox,
    input::{Input, InputState},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{Handler, ToggleHandler, tip};
use crate::style::{R_CONTROL, hex};

#[derive(IntoElement)]
pub struct DomainRow {
    id: SharedString,
    color: u32,
    name: Entity<InputState>,
    globs: Entity<InputState>,
    files: usize,
    selected: bool,
    error: Option<SharedString>,
    on_select: Option<ToggleHandler>,
    on_remove: Option<Handler>,
    on_split: Option<Handler>,
    splitting: bool,
}

impl DomainRow {
    pub fn new(
        id: impl Into<SharedString>,
        color: u32,
        name: Entity<InputState>,
        globs: Entity<InputState>,
        files: usize,
    ) -> Self {
        Self {
            id: id.into(),
            color,
            name,
            globs,
            files,
            selected: false,
            error: None,
            on_select: None,
            on_remove: None,
            on_split: None,
            splitting: false,
        }
    }

    pub fn selected(mut self, selected: bool) -> Self {
        self.selected = selected;
        self
    }

    /// A problem with the globs, shown under the row.
    pub fn error(mut self, error: Option<String>) -> Self {
        self.error = error.map(Into::into);
        self
    }

    pub fn on_select(mut self, f: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_select = Some(std::rc::Rc::new(f));
        self
    }

    /// Split: move some of its folders into a new Domain.
    pub fn on_split(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_split = Some(std::rc::Rc::new(f));
        self
    }

    /// The Split panel is open under this row.
    pub fn splitting(mut self, splitting: bool) -> Self {
        self.splitting = splitting;
        self
    }

    pub fn on_remove(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_remove = Some(std::rc::Rc::new(f));
        self
    }
}

/// The header over the rows.
pub fn domain_header(cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .text_xs()
        .text_color(theme.muted_foreground)
        .child(div().w(px(18.)))
        .child(div().w(px(20.)))
        .child(div().flex_1().child("Domain"))
        .child(
            div()
                .flex_grow(1.4)
                .flex_basis(relative(0.))
                .min_w_0()
                .child("Paths (globs)"),
        )
        .child(div().w(px(64.)).text_right().child("Files"))
        .child(div().w(px(64.)))
}

impl RenderOnce for DomainRow {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = self.id.clone();
        let on_select = self.on_select.clone();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .id(self.id)
                    .group("domain-row")
                    .h(px(40.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(R_CONTROL))
                    .hover(|s| s.bg(theme.muted))
                    .child(
                        div().w(px(18.)).child(
                            Checkbox::new(SharedString::from(format!("{id}-sel")))
                                .checked(self.selected)
                                .when_some(on_select, |c, f| {
                                    c.cursor_pointer()
                                        .on_click(move |on: &bool, w, cx| f(*on, w, cx))
                                }),
                        ),
                    )
                    .child(
                        div()
                            .w(px(20.))
                            .child(div().size(px(12.)).rounded(px(4.)).bg(hex(self.color))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(Input::new(&self.name).small().appearance(false)),
                    )
                    .child(
                        div()
                            .flex_grow(1.4)
                            .flex_basis(relative(0.))
                            .min_w_0()
                            .font_family(theme.mono_font_family.clone())
                            .child(Input::new(&self.globs).small().appearance(false)),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .text_right()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(self.files.to_string()),
                    )
                    .child(
                        div()
                            .w(px(64.))
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_1()
                            .when_some(self.on_split, |el, f| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("{id}-split")))
                                        .px_1()
                                        .rounded(px(4.))
                                        .cursor_pointer()
                                        .text_xs()
                                        .text_color(if self.splitting {
                                            theme.foreground
                                        } else {
                                            theme.muted_foreground
                                        })
                                        .when(self.splitting, |el| el.bg(theme.muted))
                                        .hover(|s| s.text_color(theme.foreground))
                                        .tooltip(tip(
                                            "Split · move some of its folders into a new Domain",
                                        ))
                                        .press()
                                        .on_click(move |_, w, cx| f(w, cx))
                                        .child("Split"),
                                )
                            })
                            .when_some(self.on_remove, |el, f| {
                                el.child(
                                    div()
                                        .id(SharedString::from(format!("{id}-remove")))
                                        .px_1()
                                        .cursor_pointer()
                                        .text_color(theme.muted_foreground)
                                        .hover(|s| s.text_color(theme.foreground))
                                        .tooltip(tip(
                                            "Remove · files stay, they just have no Coordinator",
                                        ))
                                        .press()
                                        .on_click(move |_, w, cx| f(w, cx))
                                        .child("×"),
                                )
                            }),
                    ),
            )
            .when_some(self.error, |el, e| {
                el.child(
                    div()
                        .pl(px(58.))
                        .text_xs()
                        .text_color(crate::style::bad(&theme))
                        .child(e),
                )
            })
    }
}
