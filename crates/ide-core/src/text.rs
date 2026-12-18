//! Small text conversions the LSP needs: file paths ↔ `file://` URIs, UTF-16 ↔
//! character columns, and snippets → plain text.

use std::path::{Path, PathBuf};
use std::str::FromStr as _;

use lsp_types::Uri;

/// A `file://` URI for an absolute path (percent-encoding what URIs don't allow).
pub fn path_to_uri(path: &Path) -> Uri {
    let mut out = String::from("file://");
    let path = path.to_string_lossy();
    #[cfg(windows)]
    let path = format!("/{}", path.replace('\\', "/"));
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    Uri::from_str(&out).expect("an encoded file path is a valid URI")
}

/// The path of a `file://` URI.
pub fn uri_to_path(uri: &Uri) -> Option<PathBuf> {
    let rest = uri.as_str().strip_prefix("file://")?;
    // Skip an authority ("file://localhost/x"): the path starts at the next slash.
    let rest = &rest[rest.find('/')?..];
    let rest = rest.split(['?', '#']).next().unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|hex| u8::from_str_radix(hex, 16).ok())
        {
            decoded.push(byte);
            i += 3;
        } else {
            decoded.push(bytes[i]);
            i += 1;
        }
    }
    let path = String::from_utf8(decoded).ok()?;
    #[cfg(windows)]
    let path = path.trim_start_matches('/').replace('/', "\\");
    Some(PathBuf::from(path))
}

/// A UTF-16 column in `line` as a character column.
pub fn utf16_to_char_column(line: &str, column: u32) -> u32 {
    let mut units = 0;
    let mut chars = 0;
    for ch in line.chars() {
        if units >= column as usize || ch == '\n' {
            break;
        }
        units += ch.len_utf16();
        chars += 1;
    }
    chars
}

/// A character column in `line` as a UTF-16 column.
pub fn char_to_utf16_column(line: &str, column: u32) -> u32 {
    line.chars()
        .take(column as usize)
        .map(|c| c.len_utf16() as u32)
        .sum()
}

/// A snippet (`foo(${1:x}, $2)$0`) as the text it inserts (`foo(x, )`): the editor
/// has no snippet sessions, so placeholders keep their default text.
pub fn snippet_to_text(snippet: &str) -> String {
    let mut out = String::with_capacity(snippet.len());
    let mut chars = snippet.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => {
                if let Some(next) = chars.next() {
                    out.push(next);
                }
            }
            '$' => match chars.peek() {
                Some(c) if c.is_ascii_digit() => {
                    while chars.peek().is_some_and(char::is_ascii_digit) {
                        chars.next();
                    }
                }
                Some('{') => {
                    chars.next();
                    // `${1:default}`, `${1|a,b|}`, `${1}`, `${name:default}`.
                    let mut head = String::new();
                    while let Some(&c) = chars.peek() {
                        if c == ':' || c == '}' || c == '|' {
                            break;
                        }
                        head.push(c);
                        chars.next();
                    }
                    match chars.next() {
                        Some(':') => {
                            // The default can hold nested placeholders.
                            let mut depth = 1;
                            let mut inner = String::new();
                            while let Some(c) = chars.next() {
                                match c {
                                    '\\' => {
                                        inner.push(c);
                                        if let Some(n) = chars.next() {
                                            inner.push(n);
                                        }
                                        continue;
                                    }
                                    '{' if inner.ends_with('$') => depth += 1,
                                    '}' => {
                                        depth -= 1;
                                        if depth == 0 {
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                                inner.push(c);
                            }
                            out.push_str(&snippet_to_text(&inner));
                        }
                        Some('|') => {
                            let mut choices = String::new();
                            for c in chars.by_ref() {
                                if c == '|' {
                                    break;
                                }
                                choices.push(c);
                            }
                            chars.next(); // '}'
                            out.push_str(choices.split(',').next().unwrap_or(""));
                        }
                        _ => {}
                    }
                }
                _ => out.push('$'),
            },
            _ => out.push(ch),
        }
    }
    out
}

/// The line at `line` (0-based) in `text`, without its line break; empty past the end.
pub fn line_at(text: &str, line: u32) -> &str {
    text.split('\n')
        .nth(line as usize)
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .unwrap_or("")
}

/// A byte offset in `text` as an LSP position (UTF-16 or character columns).
pub fn offset_to_position(text: &str, offset: usize, utf16: bool) -> lsp_types::Position {
    let offset = offset.min(text.len());
    let offset = (0..=offset)
        .rev()
        .find(|&i| text.is_char_boundary(i))
        .unwrap_or(0);
    let before = &text[..offset];
    let line = before.matches('\n').count() as u32;
    let line_start = before.rfind('\n').map(|i| i + 1).unwrap_or(0);
    let column = &text[line_start..offset];
    let character = if utf16 {
        column.encode_utf16().count()
    } else {
        column.chars().count()
    };
    lsp_types::Position::new(line, character as u32)
}

/// A position from a server (UTF-16 columns when `utf16`) as character columns, the way
/// the editor counts.
pub fn to_char_position(
    text: &str,
    position: lsp_types::Position,
    utf16: bool,
) -> lsp_types::Position {
    if !utf16 {
        return position;
    }
    let character = utf16_to_char_column(line_at(text, position.line), position.character);
    lsp_types::Position::new(position.line, character)
}

/// The one replacement that turns `old` into `new`: the byte range in `old` and the text
/// put there. `None` when they're equal.
pub fn diff<'a>(old: &str, new: &'a str) -> Option<(std::ops::Range<usize>, &'a str)> {
    if old == new {
        return None;
    }
    let (a, b) = (old.as_bytes(), new.as_bytes());
    let mut start = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    while !old.is_char_boundary(start) || !new.is_char_boundary(start) {
        start -= 1;
    }
    let max_suffix = a.len().min(b.len()) - start;
    let mut suffix = a
        .iter()
        .rev()
        .zip(b.iter().rev())
        .take(max_suffix)
        .take_while(|(x, y)| x == y)
        .count();
    while !old.is_char_boundary(a.len() - suffix) || !new.is_char_boundary(b.len() - suffix) {
        suffix -= 1;
    }
    Some((start..a.len() - suffix, &new[start..b.len() - suffix]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn converts_paths_and_uris() {
        let path = Path::new("/Users/me/My Project/src/ünï#1.rs");
        let uri = path_to_uri(path);
        assert_eq!(
            uri.as_str(),
            "file:///Users/me/My%20Project/src/%C3%BCn%C3%AF%231.rs"
        );
        assert_eq!(uri_to_path(&uri).as_deref(), Some(path));
        let host = Uri::from_str("file://localhost/tmp/a%2Bb").unwrap();
        assert_eq!(uri_to_path(&host), Some(PathBuf::from("/tmp/a+b")));
        assert_eq!(
            uri_to_path(&Uri::from_str("https://example.com/x").unwrap()),
            None
        );
    }

    #[test]
    fn converts_columns() {
        let line = "a😀b√c";
        // 😀 is two UTF-16 units, one character.
        assert_eq!(utf16_to_char_column(line, 3), 2);
        assert_eq!(char_to_utf16_column(line, 2), 3);
        assert_eq!(char_to_utf16_column(line, 4), 5);
        assert_eq!(utf16_to_char_column(line, 99), 5);
        assert_eq!(utf16_to_char_column("ab\n", 9), 2);
    }

    #[test]
    fn turns_snippets_into_text() {
        assert_eq!(snippet_to_text("println!($0)"), "println!()");
        assert_eq!(snippet_to_text("foo(${1:x}, ${2:y})$0"), "foo(x, y)");
        assert_eq!(snippet_to_text("${1|one,two|} \\$5 ${2}"), "one $5 ");
        assert_eq!(snippet_to_text("if ${1:${2:a} == b} {}"), "if a == b {}");
        assert_eq!(snippet_to_text("cost: $"), "cost: $");
    }

    #[test]
    fn finds_positions_and_diffs() {
        let text = "fn a() {}\n  let 😀x = 1;\r\nend";
        let x = text.find('x').unwrap();
        assert_eq!(
            offset_to_position(text, x, true),
            lsp_types::Position::new(1, 8)
        );
        assert_eq!(
            offset_to_position(text, x, false),
            lsp_types::Position::new(1, 7)
        );
        assert_eq!(
            to_char_position(text, lsp_types::Position::new(1, 8), true),
            lsp_types::Position::new(1, 7)
        );
        assert_eq!(line_at(text, 1), "  let 😀x = 1;");
        assert_eq!(line_at(text, 9), "");

        assert_eq!(diff("hello", "hello"), None);
        assert_eq!(
            diff("hello world", "hello brave world"),
            Some((6..6, "brave "))
        );
        assert_eq!(diff("abcabc", "abc"), Some((3..6, "")));
        assert_eq!(diff("aaa", "aaaa"), Some((3..3, "a")));
        // Never splits a character.
        assert_eq!(diff("é", "è"), Some((0..2, "è")));
        assert_eq!(diff("", "x"), Some((0..0, "x")));
    }
}
