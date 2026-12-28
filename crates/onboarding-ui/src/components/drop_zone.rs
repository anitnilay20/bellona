//! The folder drop zone: idle (dashed), hot while a folder is dragged over, chosen (the
//! folder's header, git state, file count, stack hints). ⌘O opens the chooser.

use bellona_components::DesignButton as _;
use std::path::PathBuf;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use onboarding_core::FolderInfo;
use onboarding_core::path::tilde;

use super::Handler;
use crate::style::{R_PANEL, info, info_bg, kbd, mono, ok, ok_bg, pill, warn, warn_bg};

/// A handler that takes the dropped folder.
type PathHandler = Rc<dyn Fn(PathBuf, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct FolderDropZone {
    id: SharedString,
    chosen: Option<(PathBuf, FolderInfo)>,
    on_choose: Option<Handler>,
    on_drop: Option<PathHandler>,
}

impl FolderDropZone {
    pub fn new(id: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            chosen: None,
            on_choose: None,
            on_drop: None,
        }
    }

    pub fn chosen(mut self, chosen: Option<(PathBuf, FolderInfo)>) -> Self {
        self.chosen = chosen;
        self
    }

    pub fn on_choose(mut self, f: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_choose = Some(Rc::new(f));
        self
    }

    pub fn on_drop(mut self, f: impl Fn(PathBuf, &mut Window, &mut App) + 'static) -> Self {
        self.on_drop = Some(Rc::new(f));
        self
    }
}

impl RenderOnce for FolderDropZone {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let id = self.id.clone();
        let hot_border = info(&theme);
        let hot_fill = info_bg(&theme);
        let drop = self.on_drop.clone();
        let choose = self.on_choose.clone();
        let base = div()
            .id(self.id)
            .w_full()
            .rounded(px(R_PANEL))
            .bg(theme.muted)
            .drag_over::<ExternalPaths>(move |s, _, _, _| s.border_color(hot_border).bg(hot_fill))
            .when_some(drop, |el, f| {
                el.on_drop(move |paths: &ExternalPaths, w, cx| {
                    if let Some(p) = paths.paths().first() {
                        f(p.clone(), w, cx);
                    }
                })
            });
        match self.chosen {
            None => base
                .min_h(px(220.))
                .border(px(1.5))
                .border_dashed()
                .border_color(theme.border)
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .child(
                    div()
                        .text_size(px(15.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Drop a repo folder here"),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child("or"),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            Button::new(SharedString::from(format!("{id}-choose")))
                                .sm()
                                .strong()
                                .primary()
                                .label("Choose Folder…")
                                .cursor_pointer()
                                .when_some(choose, |b, f| b.on_click(move |_, w, cx| f(w, cx))),
                        )
                        .child(kbd("⌘O", &theme)),
                ),
            Some((path, info_)) => {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| tilde(&path));
                let git = if info_.is_git {
                    let branch = info_.branch.clone().unwrap_or_else(|| "no branch".into());
                    pill(format!("git · {branch}"), ok(&theme), ok_bg(&theme))
                } else {
                    pill("not a git repo", warn(&theme), warn_bg(&theme))
                };
                base.p_4()
                    .border_1()
                    .border_color(theme.border)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .size(px(36.))
                                    .flex_none()
                                    .rounded(px(10.))
                                    .bg(theme.popover)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child("▤"),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_size(px(14.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .child(name),
                                    )
                                    .child(
                                        mono(tilde(&path), &theme)
                                            .text_color(theme.muted_foreground)
                                            .truncate(),
                                    ),
                            )
                            .child(git)
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!("{} files", thousands(info_.file_count))),
                            )
                            .child(
                                Button::new(SharedString::from(format!("{id}-change")))
                                    .sm()
                                    .quiet()
                                    .ghost()
                                    .label("Change…")
                                    .cursor_pointer()
                                    .when_some(choose, |b, f| b.on_click(move |_, w, cx| f(w, cx))),
                            ),
                    )
                    .when(!info_.stack_hints.is_empty(), |el| {
                        el.child(div().flex().flex_wrap().gap_1().children(
                            info_.stack_hints.iter().map(|h| {
                                mono(h.clone(), &theme)
                                    .px_1p5()
                                    .rounded(px(6.))
                                    .bg(theme.popover)
                                    .text_color(theme.muted_foreground)
                            }),
                        ))
                    })
            }
        }
    }
}

/// `1284` → `1,284`.
pub fn thousands(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn thousands() {
        assert_eq!(super::thousands(1284), "1,284");
        assert_eq!(super::thousands(12), "12");
        assert_eq!(super::thousands(1_000_000), "1,000,000");
    }
}
