//! Writing markdown in the message box: ⌘B, ⌘I, ⌘E, ⌘⇧X and ⌘K wrap the selection,
//! ⇧Enter carries a list or quote on to the next line, Enter inside an open ``` block
//! adds a line instead of sending, and the box's top border drags to make it taller.

use std::ops::Range;

use gpui_kit::*;

use super::chat_view::ChatView;
use crate::actions::{FormatBold, FormatCode, FormatItalic, FormatLink, FormatStrike};

/// Rows the box grows to with its content when it hasn't been resized.
pub(crate) const AUTO_ROWS: usize = 12;
/// The smallest a drag makes the box.
const MIN_ROWS: usize = 2;
/// Height the text area adds around its lines, plus the box's border and padding above
/// it: what sits between the handle and the bottom of the last line, besides the lines.
const CHROME: Pixels = px(25.);

/// What a format shortcut changes: the text in `range` becomes `text`, then `select`
/// is selected (byte offsets into the new value).
#[derive(Debug, PartialEq)]
pub(crate) struct Edit {
    pub range: Range<usize>,
    pub text: String,
    pub select: Range<usize>,
}

/// Wraps the selection in `mark` (`**`, `_`, `` ` ``, `~~`), or unwraps it when it's
/// wrapped already. With nothing selected it adds a pair with the cursor inside.
pub(crate) fn toggle_wrap(value: &str, sel: Range<usize>, mark: &str) -> Edit {
    let n = mark.len();
    let inner = &value[sel.clone()];
    // The marks sit just outside the selection: `**|word|**`.
    if sel.start >= n
        && value[..sel.start].ends_with(mark)
        && value[sel.end..].starts_with(mark)
        // `*` alone shouldn't match the inside of `**`.
        && !(n == 1 && value[..sel.start - 1].ends_with(mark))
    {
        let start = sel.start - n;
        return Edit {
            range: start..sel.end + n,
            text: inner.to_string(),
            select: start..start + inner.len(),
        };
    }
    // The marks are part of the selection: `|**word**|`.
    if inner.len() >= 2 * n && inner.starts_with(mark) && inner.ends_with(mark) {
        let text = inner[n..inner.len() - n].to_string();
        let select = sel.start..sel.start + text.len();
        return Edit {
            range: sel,
            text,
            select,
        };
    }
    let text = format!("{mark}{inner}{mark}");
    let start = sel.start + n;
    Edit {
        range: sel,
        text,
        select: start..start + inner.len(),
    }
}

/// Makes the selection a link and selects where the address goes; with nothing
/// selected, selects the link text placeholder.
pub(crate) fn link(value: &str, sel: Range<usize>) -> Edit {
    let inner = &value[sel.clone()];
    if inner.is_empty() {
        let text = "[text](url)".to_string();
        return Edit {
            select: sel.start + 1..sel.start + 5,
            range: sel,
            text,
        };
    }
    // A pasted-in address becomes the target, with the text to fill in.
    if inner.starts_with("http://") || inner.starts_with("https://") {
        let text = format!("[text]({inner})");
        return Edit {
            select: sel.start + 1..sel.start + 5,
            range: sel,
            text,
        };
    }
    let text = format!("[{inner}](url)");
    let url = sel.start + inner.len() + 3;
    Edit {
        range: sel,
        text,
        select: url..url + 3,
    }
}

/// The list, task or quote marker a line starts with, indent included
/// (`"  - "`, `"3. "`, `"- [x] "`, `"> "`).
fn line_marker(line: &str) -> Option<&str> {
    let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
    let rest = &line[indent..];
    let len = if let Some(task) = ["- [ ] ", "- [x] ", "- [X] ", "* [ ] ", "* [x] "]
        .iter()
        .find(|t| rest.starts_with(*t))
    {
        task.len()
    } else if ["- ", "* ", "+ ", "> "].iter().any(|m| rest.starts_with(m)) {
        2
    } else {
        let digits = rest.chars().take_while(char::is_ascii_digit).count();
        let after = &rest[digits..];
        if (1..10).contains(&digits) && (after.starts_with(". ") || after.starts_with(") ")) {
            digits + 2
        } else {
            return None;
        }
    };
    Some(&line[..indent + len])
}

/// The marker for the line after one that starts with `marker`: the next number, an
/// unticked box, the same bullet or quote.
fn next_marker(marker: &str) -> String {
    let indent = marker.len() - marker.trim_start_matches([' ', '\t']).len();
    let (pad, rest) = marker.split_at(indent);
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        let n: u64 = rest[..digits].parse().unwrap_or(0);
        return format!("{pad}{}{}", n + 1, &rest[digits..]);
    }
    if rest.contains('[') {
        return format!("{pad}{}[ ] ", &rest[..2]);
    }
    marker.to_string()
}

/// After ⇧Enter put a line break before `cursor`: carries the line's list, task or
/// quote marker on to the new line, or, when that item was empty, removes its marker
/// to end the list.
pub(crate) fn continue_list(value: &str, cursor: usize) -> Option<Edit> {
    if cursor == 0 || !value[..cursor].ends_with('\n') {
        return None;
    }
    let line_end = cursor - 1;
    let line_start = value[..line_end].rfind('\n').map_or(0, |i| i + 1);
    let line = &value[line_start..line_end];
    let marker = line_marker(line)?;
    if line.len() == marker.len() {
        // An empty item: leave a blank line where it was.
        return Some(Edit {
            range: line_start..cursor,
            text: String::new(),
            select: line_start..line_start,
        });
    }
    let text = next_marker(marker);
    let end = cursor + text.len();
    Some(Edit {
        range: cursor..cursor,
        text,
        select: end..end,
    })
}

/// Whether `cursor` is inside a ``` block that hasn't been closed yet.
pub(crate) fn in_open_fence(value: &str, cursor: usize) -> bool {
    value[..cursor]
        .lines()
        .filter(|l| l.trim_start().starts_with("```"))
        .count()
        % 2
        == 1
}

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

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` attribute would come in with it.
    use super::{Edit, continue_list, in_open_fence, link, toggle_wrap};

    fn apply(value: &str, e: &Edit) -> String {
        format!(
            "{}{}{}",
            &value[..e.range.start],
            e.text,
            &value[e.range.end..]
        )
    }

    #[test]
    fn wraps_and_unwraps() {
        let v = "say hello now";
        let e = toggle_wrap(v, 4..9, "**");
        let out = apply(v, &e);
        assert_eq!(out, "say **hello** now");
        assert_eq!(&out[e.select.clone()], "hello");
        // Again with the word still selected: unwrapped.
        let e2 = toggle_wrap(&out, e.select.clone(), "**");
        assert_eq!(apply(&out, &e2), v);
        // Selecting the marks too also unwraps.
        let e3 = toggle_wrap(&out, 4..13, "**");
        assert_eq!(apply(&out, &e3), v);
    }

    #[test]
    fn empty_selection_adds_a_pair() {
        let e = toggle_wrap("ab", 1..1, "`");
        assert_eq!(apply("ab", &e), "a``b");
        assert_eq!(e.select, 2..2);
    }

    #[test]
    fn single_mark_ignores_double() {
        // `_` around a word inside `__…__` isn't the same mark.
        let v = "__x__";
        let e = toggle_wrap(v, 2..3, "_");
        assert_eq!(apply(v, &e), "___x___");
    }

    #[test]
    fn links() {
        let e = link("see docs", 4..8);
        let out = apply("see docs", &e);
        assert_eq!(out, "see [docs](url)");
        assert_eq!(&out[e.select.clone()], "url");
        let e = link("https://a.b", 0..11);
        let out = apply("https://a.b", &e);
        assert_eq!(out, "[text](https://a.b)");
        assert_eq!(&out[e.select.clone()], "text");
    }

    #[test]
    fn continues_lists() {
        let cases = [
            ("- one\n", "- one\n- "),
            ("  * one\n", "  * one\n  * "),
            ("9. nine\n", "9. nine\n10. "),
            ("1) a\n", "1) a\n2) "),
            ("- [x] done\n", "- [x] done\n- [ ] "),
            ("> quoted\n", "> quoted\n> "),
        ];
        for (v, want) in cases {
            let e = continue_list(v, v.len()).unwrap();
            assert_eq!(apply(v, &e), want, "{v:?}");
            assert_eq!(e.select.end, want.len());
        }
    }

    #[test]
    fn empty_item_ends_the_list() {
        let v = "- one\n- \n";
        let e = continue_list(v, v.len()).unwrap();
        assert_eq!(apply(v, &e), "- one\n");
        assert_eq!(e.select, 6..6);
    }

    #[test]
    fn plain_lines_are_left_alone() {
        assert!(continue_list("hello\n", 6).is_none());
        assert!(continue_list("-not a list\n", 12).is_none());
        assert!(continue_list("2024. a year\n", 13).is_some());
        assert!(continue_list("no break", 8).is_none());
    }

    #[test]
    fn fences() {
        let v = "look:\n```rust\nfn x() {}\n";
        assert!(in_open_fence(v, v.len()));
        assert!(!in_open_fence(v, 5));
        let closed = format!("{v}```\n");
        assert!(!in_open_fence(&closed, closed.len()));
    }
}
