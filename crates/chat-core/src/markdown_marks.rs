//! Markdown marks for the message box: which byte ranges of what's being typed are
//! headings, bold, code and so on, so the box can style them as you type. A light,
//! line-based reading of Markdown, not a full parser: what matters is that it's fast
//! and never wrong in a confusing way.

use std::ops::Range;

/// What a range of the message is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    /// A `#` heading line (without its `#`s).
    Heading,
    Bold,
    Italic,
    Strike,
    /// Inline `code`.
    Code,
    /// A fenced code block, fences included.
    CodeBlock,
    /// A link's text.
    Link,
    /// A `>` quote line (without its `>`).
    Quote,
    /// Syntax: `**`, `` ` ``, `#`, list bullets, a link's `(url)` and the like.
    Syntax,
}

/// The marks in `text`, as byte ranges, in order (inner marks after the ones they're in).
pub fn marks(text: &str) -> Vec<(Range<usize>, Mark)> {
    let mut out = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut fence_start = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        let start = offset;
        offset += line.len();
        let body = line.trim_end_matches(['\n', '\r']);
        let end = start + body.len();
        let indent = body.len() - body.trim_start().len();
        let trimmed = &body[indent..];

        // Fenced code: ``` or ~~~, closed by a fence of the same kind at least as long.
        let run = |c: u8| trimmed.bytes().take_while(|&b| b == c).count();
        let fence_char = b"`~".iter().copied().find(|&c| run(c) >= 3);
        match (fence, fence_char) {
            (None, Some(c)) => {
                fence = Some((c, run(c)));
                fence_start = start;
                continue;
            }
            (Some((c, n)), Some(c2))
                if c == c2 && run(c) >= n && trimmed[run(c)..].trim().is_empty() =>
            {
                out.push((fence_start..end, Mark::CodeBlock));
                fence = None;
                continue;
            }
            (Some(_), _) => continue,
            _ => {}
        }

        let mut rest = start + indent;
        // Headings.
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            out.push((rest..rest + hashes, Mark::Syntax));
            if rest + hashes + 1 < end {
                out.push((rest + hashes + 1..end, Mark::Heading));
            }
            inline(text, rest + hashes + 1, end, &mut out);
            continue;
        }
        // Quotes.
        if trimmed.starts_with('>') {
            out.push((rest..rest + 1, Mark::Syntax));
            if rest + 1 < end {
                out.push((rest + 1..end, Mark::Quote));
            }
            rest += 1;
        }
        // List bullets: `-`, `*`, `+` or `1.` and a space.
        let after = &text[rest..end];
        let after_trim = after.trim_start();
        let pad = after.len() - after_trim.len();
        let digits = after_trim.bytes().take_while(u8::is_ascii_digit).count();
        let bullet = if after_trim.starts_with("- ")
            || after_trim.starts_with("* ")
            || after_trim.starts_with("+ ")
        {
            1
        } else if digits > 0 && after_trim[digits..].starts_with(". ") {
            digits + 1
        } else {
            0
        };
        if bullet > 0 {
            out.push((rest + pad..rest + pad + bullet, Mark::Syntax));
            rest += pad + bullet;
        }
        inline(text, rest, end, &mut out);
    }
    // An unclosed fence is code to the end (it's being typed).
    if fence.is_some() && fence_start < text.len() {
        out.push((fence_start..text.len(), Mark::CodeBlock));
    }
    out
}

/// Marks inside one line, `text[from..to]`.
fn inline(text: &str, from: usize, to: usize, out: &mut Vec<(Range<usize>, Mark)>) {
    let b = text.as_bytes();
    let mut i = from;
    let word = |i: usize| i >= from && i < to && (b[i].is_ascii_alphanumeric());
    while i < to {
        let c = b[i];
        match c {
            b'`' => {
                let n = b[i..to].iter().take_while(|&&x| x == b'`').count();
                if let Some(j) = find_run(b, i + n, to, b'`', n) {
                    out.push((i..i + n, Mark::Syntax));
                    if i + n < j {
                        out.push((i + n..j, Mark::Code));
                    }
                    out.push((j..j + n, Mark::Syntax));
                    i = j + n;
                } else {
                    i += n;
                }
            }
            b'*' | b'_' | b'~'
                if i + 1 < to && b[i + 1] == c && (c != b'_' || !word(i.wrapping_sub(1))) =>
            {
                let mark = if c == b'~' { Mark::Strike } else { Mark::Bold };
                match find_pair(b, i + 2, to, c) {
                    Some(j) if j > i + 2 && b[i + 2] != b' ' => {
                        out.push((i..i + 2, Mark::Syntax));
                        out.push((i + 2..j, mark));
                        inline(text, i + 2, j, out);
                        out.push((j..j + 2, Mark::Syntax));
                        i = j + 2;
                    }
                    _ => i += 2,
                }
            }
            b'*' | b'_' if c != b'_' || !word(i.wrapping_sub(1)) => {
                let close = (i + 1..to).find(|&j| {
                    b[j] == c
                        && (j + 1 >= to || b[j + 1] != c)
                        && b[j - 1] != b' '
                        && (c != b'_' || !word(j + 1))
                });
                match close {
                    Some(j) if j > i + 1 && b[i + 1] != b' ' => {
                        out.push((i..i + 1, Mark::Syntax));
                        out.push((i + 1..j, Mark::Italic));
                        inline(text, i + 1, j, out);
                        out.push((j..j + 1, Mark::Syntax));
                        i = j + 1;
                    }
                    _ => i += 1,
                }
            }
            b'[' => {
                let close = (i + 1..to).find(|&j| b[j] == b']');
                match close {
                    Some(j) if j + 1 < to && b[j + 1] == b'(' => {
                        match (j + 2..to).find(|&k| b[k] == b')') {
                            Some(k) => {
                                out.push((i..i + 1, Mark::Syntax));
                                if i + 1 < j {
                                    out.push((i + 1..j, Mark::Link));
                                }
                                out.push((j..k + 1, Mark::Syntax));
                                i = k + 1;
                            }
                            None => i += 1,
                        }
                    }
                    _ => i += 1,
                }
            }
            _ => i += 1,
        }
    }
}

/// The start of the next run of exactly `n` `c`s in `b[from..to]`.
fn find_run(b: &[u8], from: usize, to: usize, c: u8, n: usize) -> Option<usize> {
    let mut i = from;
    while i < to {
        if b[i] == c {
            let len = b[i..to].iter().take_while(|&&x| x == c).count();
            if len == n {
                return Some(i);
            }
            i += len;
        } else {
            i += 1;
        }
    }
    None
}

/// The next `cc` in `b[from..to]` not preceded by a space.
fn find_pair(b: &[u8], from: usize, to: usize, c: u8) -> Option<usize> {
    (from..to.saturating_sub(1)).find(|&j| b[j] == c && b[j + 1] == c && b[j - 1] != b' ')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show(text: &str) -> Vec<(String, Mark)> {
        marks(text)
            .into_iter()
            .map(|(r, m)| (text[r].to_string(), m))
            .collect()
    }

    #[test]
    fn reads_inline_marks() {
        let got = show("Use **bold** and *it* with `x = 1`, ~~old~~ and [docs](https://x.dev).");
        let has = |s: &str, m: Mark| got.iter().any(|(t, k)| t == s && *k == m);
        assert!(has("bold", Mark::Bold));
        assert!(has("**", Mark::Syntax));
        assert!(has("it", Mark::Italic));
        assert!(has("x = 1", Mark::Code));
        assert!(has("old", Mark::Strike));
        assert!(has("docs", Mark::Link));
        assert!(has("](https://x.dev)", Mark::Syntax));
    }

    #[test]
    fn reads_lines_and_fences() {
        let text = "# Title\n> quoted\n- item\n12. step\n```rust\nlet a = *b*;\n```\nafter";
        let got = show(text);
        let has = |s: &str, m: Mark| got.iter().any(|(t, k)| t == s && *k == m);
        assert!(has("#", Mark::Syntax));
        assert!(has("Title", Mark::Heading));
        assert!(has(" quoted", Mark::Quote));
        assert!(has("-", Mark::Syntax));
        assert!(has("12.", Mark::Syntax));
        assert!(has("```rust\nlet a = *b*;\n```", Mark::CodeBlock));
        // Nothing inside the fence is read as markdown.
        assert!(!got.iter().any(|(t, k)| t == "b" && *k == Mark::Italic));
    }

    #[test]
    fn leaves_plain_text_alone() {
        assert!(marks("snake_case_name and 2 * 3 * 4, a_b").is_empty());
        // An unclosed fence is code to the end, so typing one looks right.
        assert_eq!(
            show("```\nfn x"),
            vec![("```\nfn x".to_string(), Mark::CodeBlock)]
        );
        // Multi-byte text around marks keeps byte ranges on char boundaries.
        assert_eq!(
            show("héllo **wörld**")[1],
            ("wörld".to_string(), Mark::Bold)
        );
    }
}
