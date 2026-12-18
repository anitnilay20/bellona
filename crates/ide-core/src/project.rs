//! The project's files: folder listings for the tree, every file for quick open (fuzzy
//! matched), and text search across files. All respect `.gitignore` (and `.ignore`,
//! global git excludes), and skip `.git`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use ignore::WalkBuilder;

/// Files bigger than this aren't searched.
pub const MAX_SEARCH_FILE: u64 = 2 * 1024 * 1024;

fn walker(path: &Path) -> WalkBuilder {
    let mut builder = WalkBuilder::new(path);
    builder
        .hidden(false)
        .parents(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        // Honor .gitignore outside git repositories too.
        .require_git(false)
        .filter_entry(|entry| entry.file_name() != ".git");
    builder
}

/// An entry of a folder listing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

/// A folder's entries that aren't ignored: folders first, then files, by name
/// (case-insensitively).
pub fn list_dir(dir: &Path) -> Vec<DirEntry> {
    let mut entries: Vec<DirEntry> = walker(dir)
        .max_depth(Some(1))
        .build()
        .filter_map(Result::ok)
        .filter(|e| e.depth() == 1)
        .map(|e| DirEntry {
            name: e.file_name().to_string_lossy().into_owned(),
            is_dir: e.file_type().is_some_and(|t| t.is_dir()),
            path: e.into_path(),
        })
        .collect();
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    entries
}

/// Every file under `root` that isn't ignored, relative to it, sorted; at most `limit`
/// (the bool says whether there were more).
pub fn list_files(root: &Path, limit: usize) -> (Vec<PathBuf>, bool) {
    let mut files = Vec::new();
    let mut truncated = false;
    for entry in walker(root).build().filter_map(Result::ok) {
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        if files.len() == limit {
            truncated = true;
            break;
        }
        if let Ok(rel) = entry.path().strip_prefix(root) {
            files.push(rel.to_path_buf());
        }
    }
    files.sort();
    (files, truncated)
}

/// How well `query` matches `candidate` (a relative path), with the matched character
/// indices; `None` when it doesn't (every query character must appear in order,
/// ignoring case). Matches in the file name, at word starts and in runs score higher;
/// longer paths score lower.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<(i64, Vec<usize>)> {
    let query: Vec<char> = query
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    let chars: Vec<char> = candidate.chars().collect();
    if query.is_empty() {
        return Some((-(chars.len() as i64), Vec::new()));
    }
    let lower: Vec<char> = chars
        .iter()
        .map(|c| c.to_lowercase().next().unwrap_or(*c))
        .collect();
    let name_start = candidate
        .rfind('/')
        .map(|i| candidate[..=i].chars().count())
        .unwrap_or(0);

    // Try each place the first character matches, matching the rest greedily from
    // there, and keep the best scoring.
    let mut best: Option<(i64, Vec<usize>)> = None;
    for start in (0..lower.len()).filter(|&i| lower[i] == query[0]).take(64) {
        let mut positions = vec![start];
        let mut ci = start + 1;
        for &q in &query[1..] {
            while ci < lower.len() && lower[ci] != q {
                ci += 1;
            }
            if ci == lower.len() {
                break;
            }
            positions.push(ci);
            ci += 1;
        }
        if positions.len() < query.len() {
            break; // Later starts can't match either.
        }
        let score = score_positions(&chars, name_start, &positions);
        if best.as_ref().is_none_or(|(b, _)| score > *b) {
            best = Some((score, positions));
        }
    }
    best
}

fn score_positions(chars: &[char], name_start: usize, positions: &[usize]) -> i64 {
    let mut score: i64 = 0;
    for (n, &pos) in positions.iter().enumerate() {
        score += 10;
        if pos >= name_start {
            score += 8;
        }
        let prev = pos.checked_sub(1).map(|p| chars[p]);
        let word_start = match prev {
            None => true,
            Some(p) => {
                matches!(p, '/' | '_' | '-' | '.' | ' ')
                    || (p.is_lowercase() && chars[pos].is_uppercase())
            }
        };
        if word_start {
            score += 12;
        }
        if n > 0 && positions[n - 1] + 1 == pos {
            score += 15;
        } else if n > 0 {
            // Gaps cost a little, so tight matches win.
            score -= ((pos - positions[n - 1]) as i64).min(10);
        }
    }
    if positions.first() == Some(&name_start) {
        score += 20;
    }
    score - chars.len() as i64
}

/// The best `limit` matches of `query` among `files`: (index into `files`, matched
/// character indices), best first.
pub fn fuzzy_filter(query: &str, files: &[String], limit: usize) -> Vec<(usize, Vec<usize>)> {
    let mut scored: Vec<(i64, usize, Vec<usize>)> = files
        .iter()
        .enumerate()
        .filter_map(|(ix, file)| {
            fuzzy_match(query, file).map(|(score, positions)| (score, ix, positions))
        })
        .collect();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| files[a.1].len().cmp(&files[b.1].len()))
            .then(a.1.cmp(&b.1))
    });
    scored.truncate(limit);
    scored
        .into_iter()
        .map(|(_, ix, positions)| (ix, positions))
        .collect()
}

/// A line that matched a search.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchMatch {
    /// Relative to the searched folder.
    pub path: PathBuf,
    /// 0-based.
    pub line: usize,
    /// The line (up to 400 bytes around the match, without the line break).
    pub text: String,
    /// Where the match is in `text`, in bytes.
    pub range: Range<usize>,
    /// The match's column in the whole line, in characters.
    pub column: usize,
}

#[derive(Clone, Debug, Default)]
pub struct SearchResults {
    pub matches: Vec<SearchMatch>,
    pub files_searched: usize,
    /// Stopped at the limit.
    pub truncated: bool,
}

/// Every line under `root` containing `query` (ignoring case unless `case_sensitive`),
/// up to `limit` matches. Skips big and binary files. Stops early when `cancel` is set.
///
/// `unsaved` maps absolute paths to text that replaces what's on disk: editors' unsaved
/// changes, so a search finds what you see.
pub fn search(
    root: &Path,
    query: &str,
    case_sensitive: bool,
    limit: usize,
    unsaved: &HashMap<PathBuf, String>,
    cancel: &AtomicBool,
) -> SearchResults {
    let mut results = SearchResults::default();
    if query.is_empty() {
        return results;
    }
    let needle = if case_sensitive {
        query.to_string()
    } else {
        query.to_lowercase()
    };
    // By name, so results come grouped and in a stable order.
    for entry in walker(root)
        .sort_by_file_name(|a, b| a.cmp(b))
        .build()
        .filter_map(Result::ok)
    {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        let text = match unsaved.get(entry.path()) {
            Some(text) => Cow::Borrowed(text.as_str()),
            None => {
                if entry
                    .metadata()
                    .map(|m| m.len() > MAX_SEARCH_FILE)
                    .unwrap_or(true)
                {
                    continue;
                }
                let Ok(bytes) = std::fs::read(entry.path()) else {
                    continue;
                };
                if bytes[..bytes.len().min(8192)].contains(&0) {
                    continue;
                }
                let Ok(text) = String::from_utf8(bytes) else {
                    continue;
                };
                Cow::Owned(text)
            }
        };
        results.files_searched += 1;
        let rel = entry
            .path()
            .strip_prefix(root)
            .unwrap_or(entry.path())
            .to_path_buf();
        for (line_ix, line) in text.lines().enumerate() {
            let found = if case_sensitive {
                line.find(&needle)
            } else {
                find_ignoring_case(line, &needle)
            };
            let Some(start) = found else { continue };
            if results.matches.len() == limit {
                results.truncated = true;
                return results;
            }
            let end = (start + query.len()).min(line.len());
            let end = (end..=line.len())
                .find(|&i| line.is_char_boundary(i))
                .unwrap_or(line.len());
            results
                .matches
                .push(excerpt(rel.clone(), line_ix, line, start..end));
        }
    }
    results
}

/// The byte offset of `needle` (already lowercase) in `line`, ignoring case. Lowercasing
/// can change byte lengths, so offsets are mapped back to the original line.
fn find_ignoring_case(line: &str, needle: &str) -> Option<usize> {
    if line.is_ascii() && needle.is_ascii() {
        return line.to_ascii_lowercase().find(needle);
    }
    let mut lower = String::with_capacity(line.len());
    let mut map = Vec::with_capacity(line.len());
    for (offset, ch) in line.char_indices() {
        for l in ch.to_lowercase() {
            for _ in 0..l.len_utf8() {
                map.push(offset);
            }
            lower.push(l);
        }
    }
    lower.find(needle).map(|i| map[i])
}

/// Cuts very long lines to the part around the match.
fn excerpt(path: PathBuf, line_ix: usize, line: &str, range: Range<usize>) -> SearchMatch {
    const MAX: usize = 400;
    let column = line[..range.start].chars().count();
    let line = line.trim_end_matches('\r');
    if line.len() <= MAX {
        return SearchMatch {
            path,
            line: line_ix,
            text: line.to_string(),
            range,
            column,
        };
    }
    let mut start = range.start.saturating_sub(MAX / 4);
    while !line.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + MAX).min(line.len()).max(range.end);
    while !line.is_char_boundary(end) {
        end += 1;
    }
    SearchMatch {
        path,
        line: line_ix,
        text: line[start..end].to_string(),
        range: range.start - start..range.end - start,
        column,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gpui-ide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src/ui")).unwrap();
        std::fs::create_dir_all(dir.join("target/debug")).unwrap();
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::write(dir.join(".gitignore"), "target/\n*.log\n").unwrap();
        std::fs::write(
            dir.join("src/main.rs"),
            "fn main() {\n    println!(\"Hello, World\");\n}\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("src/ui/panel.rs"),
            "// hello again\nlet ünïcode = \"HELLO\";\n",
        )
        .unwrap();
        std::fs::write(dir.join("target/debug/out.rs"), "hello from the build").unwrap();
        std::fs::write(dir.join("build.log"), "hello log").unwrap();
        std::fs::write(dir.join(".git/config"), "hello git").unwrap();
        std::fs::write(dir.join("blob.bin"), b"hello\0binary").unwrap();
        dir
    }

    #[test]
    fn lists_files_without_ignored_ones() {
        let dir = scratch("list");
        let (files, truncated) = list_files(&dir, 100);
        let files: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(
            files,
            [".gitignore", "blob.bin", "src/main.rs", "src/ui/panel.rs"]
        );
        assert!(!truncated);
        assert!(list_files(&dir, 2).1);

        let top: Vec<(String, bool)> = list_dir(&dir)
            .into_iter()
            .map(|e| (e.name, e.is_dir))
            .collect();
        assert_eq!(
            top,
            [
                ("src".into(), true),
                (".gitignore".into(), false),
                ("blob.bin".into(), false)
            ]
        );
        // A subfolder still honors the root's .gitignore.
        std::fs::write(dir.join("src/ui/trace.log"), "x").unwrap();
        assert_eq!(list_dir(&dir.join("src/ui")).len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn searches_text() {
        let dir = scratch("search");
        let cancel = AtomicBool::new(false);
        let none = HashMap::new();
        let results = search(&dir, "hello", false, 100, &none, &cancel);
        let found: Vec<(String, usize, &str)> = results
            .matches
            .iter()
            .map(|m| {
                (
                    m.path.display().to_string(),
                    m.line,
                    &m.text[m.range.clone()],
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("src/main.rs".into(), 1, "Hello"),
                ("src/ui/panel.rs".into(), 0, "hello"),
                ("src/ui/panel.rs".into(), 1, "HELLO")
            ]
        );
        assert_eq!(results.matches[2].column, 15);
        assert_eq!(
            search(&dir, "Hello", true, 100, &none, &cancel)
                .matches
                .len(),
            1
        );
        assert!(search(&dir, "hello", false, 2, &none, &cancel).truncated);

        // Unsaved editor text replaces the file on disk.
        let unsaved = HashMap::from([(
            dir.join("src/main.rs"),
            "fn main() {}\n// hello, unsaved\n".to_string(),
        )]);
        let results = search(&dir, "hello", false, 100, &unsaved, &cancel);
        let found: Vec<(String, usize)> = results
            .matches
            .iter()
            .map(|m| (m.path.display().to_string(), m.line))
            .collect();
        assert_eq!(
            found,
            [
                ("src/main.rs".into(), 1),
                ("src/ui/panel.rs".into(), 0),
                ("src/ui/panel.rs".into(), 1)
            ]
        );
        assert_eq!(results.matches[0].text, "// hello, unsaved");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn finds_ignoring_case_with_unicode() {
        assert_eq!(find_ignoring_case("aİb ünÏcode", "ünïcode"), Some(5));
        assert_eq!(find_ignoring_case("ABC", "bc"), Some(1));
    }

    #[test]
    fn fuzzy_matching_prefers_file_names_and_word_starts() {
        let files: Vec<String> = [
            "src/ui/panel.rs",
            "src/project.rs",
            "crates/app/src/main.rs",
            "src/ui/settings_view.rs",
            "README.md",
        ]
        .map(String::from)
        .to_vec();
        let best = |q: &str| {
            fuzzy_filter(q, &files, 5)
                .first()
                .map(|(ix, _)| files[*ix].clone())
        };
        assert_eq!(best("panel").as_deref(), Some("src/ui/panel.rs"));
        assert_eq!(best("sv").as_deref(), Some("src/ui/settings_view.rs"));
        assert_eq!(best("main").as_deref(), Some("crates/app/src/main.rs"));
        assert_eq!(best("readme").as_deref(), Some("README.md"));
        assert!(fuzzy_match("xyz", "src/main.rs").is_none());
        let (_, positions) = fuzzy_match("pr", "src/project.rs").unwrap();
        assert_eq!(positions, [4, 5]);
        assert_eq!(fuzzy_filter("", &files, 10).len(), 5);
    }
}
