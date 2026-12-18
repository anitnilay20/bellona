//! Find in the terminal: plain-text search over the screen and scrollback, smart case
//! (case-insensitive unless the query has capitals).

use alacritty_terminal::{
    Term,
    grid::Dimensions,
    index::{Boundary, Column, Direction, Line, Point, Side},
    term::search::{Match, RegexIter, RegexSearch},
};

/// Most matches highlighted on screen at once.
const MAX_VISIBLE: usize = 2_000;

#[derive(Default)]
pub struct Search {
    query: String,
    regex: Option<RegexSearch>,
    /// The match the search is on.
    pub current: Option<Match>,
}

impl Search {
    pub fn query(&self) -> &str {
        &self.query
    }

    /// Sets the text to find. Returns false if it can't be searched for.
    pub fn set_query(&mut self, query: &str) -> bool {
        if query == self.query {
            return self.regex.is_some() || query.is_empty();
        }
        self.query = query.to_string();
        self.current = None;
        self.regex = if query.is_empty() {
            None
        } else {
            RegexSearch::new(&escape(query)).ok()
        };
        self.regex.is_some() || query.is_empty()
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.regex = None;
        self.current = None;
    }

    /// Moves to the next match: `Direction::Left` goes up (older output), `Right` down.
    /// The first search starts from the bottom of the screen going up. Wraps around.
    pub fn find<T>(&mut self, term: &Term<T>, direction: Direction) -> Option<Match> {
        let regex = self.regex.as_mut()?;
        let origin = match (&self.current, direction) {
            (Some(m), Direction::Left) => m.start().sub(term, Boundary::None, 1),
            (Some(m), Direction::Right) => m.end().add(term, Boundary::None, 1),
            (None, Direction::Left) => viewport_end(term),
            (None, Direction::Right) => viewport_start(term),
        };
        let side = if direction == Direction::Left {
            Side::Right
        } else {
            Side::Left
        };
        self.current = term.search_next(regex, origin, direction, side, None);
        self.current.clone()
    }

    /// The matches on screen, top to bottom.
    pub fn visible_matches<T>(&mut self, term: &Term<T>) -> Vec<Match> {
        let Some(regex) = self.regex.as_mut() else {
            return Vec::new();
        };
        let (start, end) = (viewport_start(term), viewport_end(term));
        RegexIter::new(start, end, Direction::Right, term, regex)
            .take(MAX_VISIBLE)
            .collect()
    }
}

fn viewport_start<T>(term: &Term<T>) -> Point {
    Point::new(Line(-(term.grid().display_offset() as i32)), Column(0))
}

fn viewport_end<T>(term: &Term<T>) -> Point {
    let line = term.screen_lines() as i32 - 1 - term.grid().display_offset() as i32;
    Point::new(Line(line), term.last_column())
}

/// The query as a regex that matches it literally.
fn escape(query: &str) -> String {
    let mut out = String::with_capacity(query.len());
    for c in query.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use alacritty_terminal::{
        event::VoidListener,
        term::{Config, test::TermSize},
        vte::ansi::Processor,
    };

    use super::*;

    fn term_with(text: &str) -> Term<VoidListener> {
        let mut term = Term::new(Config::default(), &TermSize::new(20, 5), VoidListener);
        let mut parser: Processor = Processor::new();
        parser.advance(&mut term, text.replace('\n', "\r\n").as_bytes());
        term
    }

    #[test]
    fn finds_literal_text_upwards_and_wraps() {
        let term = term_with("cargo build\nerror: a.b\nok\nerror: c\n");
        let mut search = Search::default();
        assert!(search.set_query("error:"));
        let first = search.find(&term, Direction::Left).unwrap();
        assert_eq!(first.start().line, Line(3));
        let second = search.find(&term, Direction::Left).unwrap();
        assert_eq!(second.start().line, Line(1));
        // Wraps back to the bottom one.
        assert_eq!(
            search.find(&term, Direction::Left).unwrap().start().line,
            Line(3)
        );
        // Regex characters are literal; smart case.
        assert!(search.set_query("A.B"));
        assert!(search.find(&term, Direction::Left).is_none());
        assert!(search.set_query("a.b"));
        assert_eq!(
            *search.find(&term, Direction::Left).unwrap().start(),
            Point::new(Line(1), Column(7))
        );
        assert_eq!(search.visible_matches(&term).len(), 1);
    }

    #[test]
    fn escapes_regex_syntax() {
        assert_eq!(escape("a.b*(c)"), "a\\.b\\*\\(c\\)");
    }
}
