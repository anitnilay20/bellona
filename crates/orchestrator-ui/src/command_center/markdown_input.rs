//! Markdown in the orchestrator's input, as in the chat's message box: bold, italics,
//! code, links, quotes and headings are styled as they're typed, ⇧Enter adds a line, and
//! Enter inside an open ``` block adds a line instead of sending.

use chat_core::markdown_marks::{Mark, marks};
use gpui_kit::component::Theme;
use gpui_kit::component::input::TextDecoration;
use gpui_kit::*;

/// Rows the input grows to with what's typed.
pub(super) const ROWS: usize = 10;

/// The styles for the markdown in `text`.
pub(super) fn decorations(text: &str, theme: &Theme) -> Vec<TextDecoration> {
    let tint = hsla(0., 0., 0.5, 0.12);
    let styled: Vec<(std::ops::Range<usize>, HighlightStyle)> = marks(text)
        .into_iter()
        .map(|(range, mark)| {
            let style = match mark {
                Mark::Heading | Mark::Bold => HighlightStyle {
                    font_weight: Some(FontWeight::BOLD),
                    ..Default::default()
                },
                Mark::Italic => HighlightStyle {
                    font_style: Some(FontStyle::Italic),
                    ..Default::default()
                },
                Mark::Strike => HighlightStyle {
                    strikethrough: Some(StrikethroughStyle {
                        thickness: px(1.),
                        color: Some(theme.muted_foreground),
                    }),
                    ..Default::default()
                },
                Mark::Code | Mark::CodeBlock => HighlightStyle {
                    background_color: Some(tint),
                    ..Default::default()
                },
                Mark::Link => HighlightStyle {
                    color: Some(theme.link),
                    underline: Some(UnderlineStyle {
                        thickness: px(1.),
                        color: Some(theme.link),
                        wavy: false,
                    }),
                    ..Default::default()
                },
                Mark::Quote => HighlightStyle {
                    color: Some(theme.muted_foreground),
                    font_style: Some(FontStyle::Italic),
                    ..Default::default()
                },
                Mark::Syntax => HighlightStyle {
                    color: Some(theme.muted_foreground.opacity(0.7)),
                    ..Default::default()
                },
            };
            (range, style)
        })
        .collect();
    flatten(&styled)
        .into_iter()
        .map(|(range, style)| TextDecoration::new(range, style))
        .collect()
}

/// The input draws one style per range: overlapping marks (`**` in a heading, code in a
/// quote) become pieces with their styles merged, inner on top.
fn flatten(
    marks: &[(std::ops::Range<usize>, HighlightStyle)],
) -> Vec<(std::ops::Range<usize>, HighlightStyle)> {
    let mut cuts: Vec<usize> = marks.iter().flat_map(|(r, _)| [r.start, r.end]).collect();
    cuts.sort_unstable();
    cuts.dedup();
    let mut out: Vec<(std::ops::Range<usize>, HighlightStyle)> = Vec::new();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let mut style: Option<HighlightStyle> = None;
        for (r, s) in marks {
            if r.start <= a && b <= r.end {
                style = Some(match style {
                    Some(st) => st.highlight(*s),
                    None => *s,
                });
            }
        }
        if let Some(style) = style {
            match out.last_mut() {
                Some((r, s)) if r.end == a && *s == style => r.end = b,
                _ => out.push((a..b, style)),
            }
        }
    }
    out
}

/// Whether `cursor` (a byte offset) is inside a ``` block that isn't closed yet.
pub(super) fn in_open_fence(text: &str, cursor: usize) -> bool {
    let before = &text[..cursor.min(text.len())];
    before
        .lines()
        .filter(|l| l.trim_start().starts_with("```"))
        .count()
        % 2
        == 1
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's own `test` macro would come with it.
    use super::{flatten, in_open_fence};
    use gpui_kit::{FontWeight, HighlightStyle};

    #[test]
    fn enter_in_an_open_code_block_adds_a_line() {
        assert!(!in_open_fence("fix the login", 13));
        assert!(in_open_fence("see\n```\nlet a = 1;", 18));
        assert!(!in_open_fence("```\nx\n```\n", 10));
    }

    #[test]
    fn overlapping_marks_become_separate_pieces() {
        let bold = HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        };
        let pieces = flatten(&[(0..10, bold), (2..4, bold)]);
        assert_eq!(pieces.len(), 1);
        assert_eq!(pieces[0].0, 0..10);
    }
}
