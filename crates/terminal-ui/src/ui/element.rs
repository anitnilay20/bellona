//! Draws a terminal's grid: cell backgrounds, selection and search highlights, text
//! (bold, italic, underline, strikethrough, wide characters) and the cursor.
//!
//! Each row is shaped as a few text lines with every glyph forced to the cell width, so
//! text stays on the grid whatever the font does. With smooth scrolling the rows are
//! offset by part of a line, and the row above the screen peeks in.

use alacritty_terminal::{
    grid::Dimensions as _,
    index::{Column, Line, Point as GridPoint},
    term::{cell::Flags, search::Match},
    vte::ansi::CursorShape,
};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::{
    theme::hsla,
    view::{GridLayout, PADDING, TerminalView},
};
use crate::{TerminalSettings, terminal_core::GridSize};

pub struct TerminalElement {
    view: Entity<TerminalView>,
}

impl TerminalElement {
    pub fn new(view: Entity<TerminalView>) -> Self {
        Self { view }
    }
}

pub struct Frame {
    rects: Vec<(Bounds<Pixels>, Hsla)>,
    lines: Vec<(Point<Pixels>, ShapedLine)>,
    cursor: Option<(Bounds<Pixels>, Hsla, CursorShape)>,
    line_height: Pixels,
}

/// The columns of `line` a match or selection covers (inclusive), if any.
fn columns_on(
    start: GridPoint,
    end: GridPoint,
    line: Line,
    last: usize,
    block: bool,
) -> Option<(usize, usize)> {
    if line < start.line || line > end.line {
        return None;
    }
    if block {
        let (a, b) = (
            start.column.0.min(end.column.0),
            start.column.0.max(end.column.0),
        );
        return Some((a, b));
    }
    let from = if line == start.line {
        start.column.0
    } else {
        0
    };
    let to = if line == end.line { end.column.0 } else { last };
    (from <= to).then_some((from, to))
}

impl Element for TerminalElement {
    type RequestLayoutState = ();
    type PrepaintState = Frame;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let style = Style {
            size: Size::full(),
            ..Default::default()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Frame {
        let settings = TerminalSettings::get(cx).clone();
        let font_size = px(settings.font_size);
        let regular = font(settings.font_family.clone());
        let bold = Font {
            weight: FontWeight::BOLD,
            ..regular.clone()
        };
        let italic = Font {
            style: FontStyle::Italic,
            ..regular.clone()
        };
        let bold_italic = Font {
            weight: FontWeight::BOLD,
            style: FontStyle::Italic,
            ..regular.clone()
        };
        let text_system = window.text_system().clone();
        let font_id = text_system.resolve_font(&regular);
        let cell_width = text_system
            .advance(font_id, font_size, 'm')
            .map(|s| s.width)
            .unwrap_or(font_size * 0.6);
        let line_height = (font_size * settings.line_height).round();
        let pad = px(PADDING);
        let columns = (((bounds.size.width - pad * 2.) / cell_width).floor() as u16).max(2);
        let rows = (((bounds.size.height - pad * 2.) / line_height).floor() as u16).max(1);
        let selection_color = cx.theme().selection;
        let match_color = cx.theme().yellow.opacity(0.35);
        let current_match_color = cx.theme().yellow.opacity(0.8);
        let focused = self.view.read(cx).focus_handle.is_focused(window);

        // Size the grid to the space, and remember the layout for mouse positions.
        let matches: Vec<Match> = self.view.update(cx, |view, _| {
            view.layout = Some(GridLayout {
                bounds,
                cell_width,
                line_height,
            });
            let Ok(session) = &view.session else {
                return Vec::new();
            };
            session.resize(GridSize {
                columns,
                rows,
                cell_width: f32::from(cell_width) as u16,
                cell_height: f32::from(line_height) as u16,
            });
            let term = session.term();
            view.search.visible_matches(&term)
        });

        let view = self.view.read(cx);
        let mut frame = Frame {
            rects: Vec::new(),
            lines: Vec::new(),
            cursor: None,
            line_height,
        };
        let Ok(session) = &view.session else {
            return frame;
        };
        let palette = view.palette;
        let current = view.search.current.clone();
        let scroll_px = view.scroll_px;
        let term = session.term();
        let grid = term.grid();
        let colors = term.colors();
        let display_offset = grid.display_offset() as i32;
        let history = grid.history_size() as i32;
        let screen_lines = grid.screen_lines() as i32;
        let grid_columns = grid.columns();
        let last = grid_columns.saturating_sub(1);
        let selection = term.selection.as_ref().and_then(|s| s.to_range(&term));
        let content = term.renderable_content();
        let cursor = content.cursor;
        let origin = point(bounds.left() + pad, bounds.top() + pad);
        let default_bg = palette.background;

        // The row above the screen shows while scrolled part of a line into the history.
        let first = if scroll_px > px(0.) && display_offset < history {
            -1
        } else {
            0
        };
        for row in first..(rows as i32).min(screen_lines) {
            let line = Line(row - display_offset);
            let y = origin.y + line_height * row as f32 + scroll_px;
            let cells = &grid[line];

            // Highlights behind the text: selection, then search matches.
            let mut highlights = Vec::new();
            if let Some(sel) = &selection {
                highlights.push((sel.start, sel.end, sel.is_block, selection_color));
            }
            for m in &matches {
                let color = if current.as_ref() == Some(m) {
                    current_match_color
                } else {
                    match_color
                };
                highlights.push((*m.start(), *m.end(), false, color));
            }

            // Text segments: split at wide characters, which take two cells.
            let mut segments: Vec<(usize, String, Vec<TextRun>)> = Vec::new();
            let mut bg_run: Option<(usize, usize, Hsla)> = None;
            let flush_bg = |run: Option<(usize, usize, Hsla)>,
                            rects: &mut Vec<(Bounds<Pixels>, Hsla)>| {
                if let Some((from, to, color)) = run {
                    let x = origin.x + cell_width * from as f32;
                    rects.push((
                        Bounds::new(
                            point(x, y),
                            size(cell_width * (to - from + 1) as f32, line_height),
                        ),
                        color,
                    ));
                }
            };
            let start_segment = |segments: &mut Vec<(usize, String, Vec<TextRun>)>, col: usize| {
                segments.push((col, String::new(), Vec::new()));
            };
            start_segment(&mut segments, 0);
            for col in 0..grid_columns.min(columns as usize) {
                let cell = &cells[Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                let point_here = GridPoint::new(line, Column(col));
                let (fg, bg) = palette.cell_colors(cell.fg, cell.bg, cell.flags, colors);
                let wide = cell.flags.contains(Flags::WIDE_CHAR);
                let width = if wide { 2 } else { 1 };

                // Backgrounds, merged across neighbouring cells of the same color.
                if bg != default_bg {
                    let color = hsla(bg);
                    match &mut bg_run {
                        Some((_, to, c)) if *c == color && *to + 1 == col => *to = col + width - 1,
                        run => {
                            flush_bg(run.take(), &mut frame.rects);
                            *run = Some((col, col + width - 1, color));
                        }
                    }
                } else {
                    flush_bg(bg_run.take(), &mut frame.rects);
                }

                let is_cursor = point_here == cursor.point && cursor.shape != CursorShape::Hidden;
                let mut fg = hsla(fg);
                if is_cursor {
                    let shape = if focused {
                        cursor.shape
                    } else {
                        CursorShape::HollowBlock
                    };
                    let bounds = Bounds::new(
                        point(origin.x + cell_width * col as f32, y),
                        size(cell_width * width as f32, line_height),
                    );
                    frame.cursor = Some((bounds, hsla(palette.cursor), shape));
                    if focused && shape == CursorShape::Block {
                        fg = hsla(palette.background);
                    }
                }

                if wide {
                    start_segment(&mut segments, col);
                }
                let font = match (
                    cell.flags.contains(Flags::BOLD),
                    cell.flags.contains(Flags::ITALIC),
                ) {
                    (true, true) => bold_italic.clone(),
                    (true, false) => bold.clone(),
                    (false, true) => italic.clone(),
                    (false, false) => regular.clone(),
                };
                let underline =
                    cell.flags
                        .intersects(Flags::ALL_UNDERLINES)
                        .then(|| UnderlineStyle {
                            thickness: px(1.),
                            color: Some(fg),
                            wavy: cell.flags.contains(Flags::UNDERCURL),
                        });
                let strikethrough =
                    cell.flags
                        .contains(Flags::STRIKEOUT)
                        .then(|| StrikethroughStyle {
                            thickness: px(1.),
                            color: Some(fg),
                        });
                let c = if cell.c == '\0' || cell.flags.contains(Flags::HIDDEN) {
                    ' '
                } else {
                    cell.c
                };
                let (_, text, runs) = segments.last_mut().unwrap();
                let len = c.len_utf8();
                text.push(c);
                match runs.last_mut() {
                    Some(run)
                        if run.color == fg
                            && run.font == font
                            && run.underline == underline
                            && run.strikethrough == strikethrough =>
                    {
                        run.len += len
                    }
                    _ => runs.push(TextRun {
                        len,
                        font,
                        color: fg,
                        background_color: None,
                        underline,
                        strikethrough,
                    }),
                }
                if wide {
                    start_segment(&mut segments, col + 2);
                }
            }
            flush_bg(bg_run.take(), &mut frame.rects);
            for (start, end, block, color) in highlights {
                if let Some((from, to)) = columns_on(start, end, line, last, block) {
                    let x = origin.x + cell_width * from as f32;
                    frame.rects.push((
                        Bounds::new(
                            point(x, y),
                            size(cell_width * (to - from + 1) as f32, line_height),
                        ),
                        color,
                    ));
                }
            }

            for (col, text, mut runs) in segments {
                // Trailing blanks draw nothing (backgrounds are painted separately).
                let trimmed = text.trim_end_matches(' ');
                if trimmed.is_empty() {
                    continue;
                }
                let mut keep = trimmed.len();
                runs.retain_mut(|run| {
                    if keep == 0 {
                        return false;
                    }
                    run.len = run.len.min(keep);
                    keep -= run.len;
                    true
                });
                let wide_char = trimmed.chars().count() == 1
                    && text.chars().next().is_some_and(|c| c.len_utf8() > 1);
                let force = if wide_char { None } else { Some(cell_width) };
                let shaped = text_system.shape_line(
                    SharedString::from(trimmed.to_string()),
                    font_size,
                    &runs,
                    force,
                );
                frame
                    .lines
                    .push((point(origin.x + cell_width * col as f32, y), shaped));
            }
        }
        frame
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        frame: &mut Frame,
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (rect, color) in &frame.rects {
                window.paint_quad(fill(*rect, *color));
            }
            let mut hollow = None;
            if let Some((rect, color, shape)) = frame.cursor {
                match shape {
                    CursorShape::Block => window.paint_quad(fill(rect, color)),
                    CursorShape::Beam => window.paint_quad(fill(
                        Bounds::new(rect.origin, size(px(2.), rect.size.height)),
                        color,
                    )),
                    CursorShape::Underline => window.paint_quad(fill(
                        Bounds::new(
                            point(rect.left(), rect.bottom() - px(2.)),
                            size(rect.size.width, px(2.)),
                        ),
                        color,
                    )),
                    CursorShape::HollowBlock => hollow = Some((rect, color)),
                    CursorShape::Hidden => {}
                }
            }
            for (origin, line) in &frame.lines {
                let _ = line.paint(
                    *origin,
                    frame.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            }
            if let Some((rect, color)) = hollow {
                window.paint_quad(outline(rect, color, BorderStyle::Solid));
            }
        });
        let focus = self.view.read(cx).focus_handle.clone();
        window.handle_input(
            &focus,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );
    }
}
