//! Writing markdown in the message box: ⌘B, ⌘I, ⌘E, ⌘⇧X and ⌘K wrap the selection,
//! ⇧Enter carries a list or quote on to the next line, Enter inside an open ``` block
//! adds a line instead of sending, and the box's top border drags to make it taller.

use gpui_kit::*;

pub(crate) use crate::chat_core::markdown_edit::{
    Edit, continue_list, in_open_fence, link, toggle_wrap,
};

use super::chat_view::ChatView;
use crate::actions::{FormatBold, FormatCode, FormatItalic, FormatLink, FormatStrike};

/// Rows the box grows to with its content when it hasn't been resized.
pub(crate) const AUTO_ROWS: usize = 12;
/// The smallest a drag makes the box.
const MIN_ROWS: usize = 2;
/// Height the text area adds around its lines, plus the box's border and padding above
/// it: what sits between the handle and the bottom of the last line, besides the lines.
const CHROME: Pixels = px(25.);

/// Dragged by the handle on the box's top border.
#[derive(Clone)]
pub(crate) struct ComposerResize;

impl Render for ComposerResize {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Empty
    }
}

impl ChatView {
    /// Replaces part of the message box and restyles it.
    fn apply_edit(&mut self, edit: Edit, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| {
            c.set_selected_range(edit.range, cx);
            c.replace(edit.text, window, cx);
            c.set_selected_range(edit.select, cx);
        });
        self.highlight_composer(cx);
        cx.notify();
    }

    fn format(&mut self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        let composer = self.composer.read(cx);
        let edit = toggle_wrap(composer.value().as_ref(), composer.selected_range(), mark);
        self.apply_edit(edit, window, cx);
    }

    /// ⇧Enter after the input added the line break.
    pub(crate) fn composer_new_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let composer = self.composer.read(cx);
        if let Some(edit) = continue_list(composer.value().as_ref(), composer.cursor()) {
            self.apply_edit(edit, window, cx);
        }
    }

    /// Enter: a line break inside an open code block, where sending is rarely meant.
    pub(crate) fn composer_enter_adds_line(&self, cx: &App) -> bool {
        let composer = self.composer.read(cx);
        in_open_fence(composer.value().as_ref(), composer.cursor())
    }

    pub(crate) fn insert_line_break(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |c, cx| c.insert("\n", window, cx));
        self.highlight_composer(cx);
        cx.notify();
    }

    /// The size the box was dragged to, as rows (`None`: it grows with what's typed).
    pub(crate) fn set_composer_rows(&mut self, rows: Option<usize>, cx: &mut Context<Self>) {
        if self.composer_rows == rows {
            return;
        }
        self.composer_rows = rows;
        self.composer.update(cx, |c, cx| match rows {
            // Grows on from the dragged size while there's room.
            Some(rows) => c.set_auto_grow(rows, rows.max(AUTO_ROWS), cx),
            None => c.set_auto_grow(1, AUTO_ROWS, cx),
        });
        cx.notify();
    }

    /// Follows the handle while it's dragged. `area` is the text area, whose bottom
    /// stays put: the box grows upward.
    pub(crate) fn drag_composer(
        &mut self,
        area: Bounds<Pixels>,
        y: Pixels,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let line = self.composer.read(cx).line_height().unwrap_or(px(20.));
        // No taller than about two thirds of the window.
        let most = ((window.viewport_size().height * 0.66) / line)
            .floor()
            .max(MIN_ROWS as f32);
        let rows = ((area.bottom() - y - CHROME) / line)
            .round()
            .clamp(MIN_ROWS as f32, most) as usize;
        self.set_composer_rows(Some(rows), cx);
    }

    pub(crate) fn register_format_actions(
        &self,
        el: Stateful<Div>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        el.on_action(cx.listener(|this, _: &FormatBold, w, cx| this.format("**", w, cx)))
            .on_action(cx.listener(|this, _: &FormatItalic, w, cx| this.format("_", w, cx)))
            .on_action(cx.listener(|this, _: &FormatCode, w, cx| this.format("`", w, cx)))
            .on_action(cx.listener(|this, _: &FormatStrike, w, cx| this.format("~~", w, cx)))
            .on_action(cx.listener(|this, _: &FormatLink, window, cx| {
                let composer = this.composer.read(cx);
                let edit = link(composer.value().as_ref(), composer.selected_range());
                this.apply_edit(edit, window, cx);
            }))
    }
}
