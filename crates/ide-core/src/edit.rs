//! Text edits for agents: find-and-replace edits, line diffs for the approval view,
//! numbered reads, and keeping paths inside a project.

use std::path::{Component, Path, PathBuf};

use similar::{ChangeTag, TextDiff};

use super::agent::tools::Edit;

/// Applies `edits` in order. Each `old_text` must be found exactly once (or at least
/// once with `replace_all`). A file with CRLF line ends accepts edits written with LF.
pub fn apply_edits(text: &str, edits: &[Edit]) -> Result<String, String> {
    let crlf = text.contains("\r\n");
    let mixed_endings = crlf
        && text
            .split_inclusive('\n')
            .any(|line| line.ends_with('\n') && !line.ends_with("\r\n"));
    let mut text = text.to_string();
    for (ix, edit) in edits.iter().enumerate() {
        let label = if edits.len() > 1 {
            format!("Edit {}: ", ix + 1)
        } else {
            String::new()
        };
        let exact_multiline =
            mixed_endings && edit.old_text.contains('\n') && text.contains(&edit.old_text);
        let adapt_match = crlf && !edit.old_text.contains("\r\n") && !exact_multiline;
        let old = if adapt_match {
            edit.old_text.replace('\n', "\r\n")
        } else {
            edit.old_text.clone()
        };
        // In mixed files, a match with explicit line endings requests a verbatim edit.
        let new = if adapt_match || (crlf && !mixed_endings) {
            edit.new_text.replace("\r\n", "\n").replace('\n', "\r\n")
        } else {
            edit.new_text.clone()
        };
        let count = text.matches(old.as_str()).count();
        match count {
            0 => {
                let hint = if text.contains(old.trim()) && !old.trim().is_empty() {
                    " (it does with different whitespace around it: copy the text exactly, indentation included)"
                } else {
                    " (read_file to see the current text)"
                };
                return Err(format!("{label}`old_text` isn't in the file{hint}."));
            }
            1 => text = text.replacen(old.as_str(), &new, 1),
            _ if edit.replace_all => text = text.replace(old.as_str(), &new),
            n => {
                return Err(format!(
                    "{label}`old_text` is in the file {n} times. Add surrounding lines to pick one, or set replace_all."
                ));
            }
        }
    }
    Ok(text)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
}

/// One line of a diff, with its 1-based numbers in the old and new text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old_line: Option<usize>,
    pub new_line: Option<usize>,
    /// Without its line end.
    pub text: String,
}

/// A line diff in hunks, with `context` unchanged lines around each change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileDiff {
    pub hunks: Vec<Vec<DiffLine>>,
    pub added: usize,
    pub removed: usize,
}

impl FileDiff {
    pub fn is_empty(&self) -> bool {
        self.added == 0 && self.removed == 0
    }

    /// `+3 −1`.
    pub fn summary(&self) -> String {
        format!("+{} −{}", self.added, self.removed)
    }
}

pub fn diff(old: &str, new: &str, context: usize) -> FileDiff {
    let diff = TextDiff::from_lines(old, new);
    let mut result = FileDiff::default();
    for group in diff.grouped_ops(context) {
        let mut hunk = Vec::new();
        for op in group {
            for change in diff.iter_changes(&op) {
                let kind = match change.tag() {
                    ChangeTag::Equal => LineKind::Context,
                    ChangeTag::Insert => {
                        result.added += 1;
                        LineKind::Added
                    }
                    ChangeTag::Delete => {
                        result.removed += 1;
                        LineKind::Removed
                    }
                };
                let text = change.value().trim_end_matches(['\n', '\r']).to_string();
                hunk.push(DiffLine {
                    kind,
                    old_line: change.old_index().map(|i| i + 1),
                    new_line: change.new_index().map(|i| i + 1),
                    text,
                });
            }
        }
        result.hunks.push(hunk);
    }
    result
}

/// Lines longer than this are cut in `numbered` replies.
const MAX_LINE_CHARS: usize = 2_000;

/// Lines `offset..offset + limit` (1-based) as `   12\ttext`, and the file's line count.
pub fn numbered(text: &str, offset: usize, limit: usize) -> (String, usize) {
    let lines: Vec<&str> = text.split('\n').collect();
    // A final line end doesn't start another line.
    let total = if text.is_empty() {
        0
    } else if text.ends_with('\n') {
        lines.len() - 1
    } else {
        lines.len()
    };
    let mut out = String::new();
    for (ix, line) in lines
        .iter()
        .enumerate()
        .take(total)
        .skip(offset.saturating_sub(1))
        .take(limit)
    {
        let line = line.trim_end_matches('\r');
        let line: String = if line.chars().count() > MAX_LINE_CHARS {
            format!(
                "{}… (line cut)",
                line.chars().take(MAX_LINE_CHARS).collect::<String>()
            )
        } else {
            line.to_string()
        };
        out.push_str(&format!("{:>6}\t{line}\n", ix + 1));
    }
    (out, total)
}

/// Removes `.` and resolves `..` without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Resolves an agent's path (relative to `root`, or absolute) to an absolute path inside
/// `root`, following symlinks of the parts that exist. `root` must be canonical.
pub fn resolve_in(root: &Path, path: &str) -> Result<PathBuf, String> {
    let given = Path::new(path);
    let joined = normalize(&if given.is_absolute() {
        given.to_path_buf()
    } else {
        root.join(given)
    });
    // Canonicalize the longest part that exists (a new file's folder may not yet).
    let mut existing = joined.as_path();
    let mut rest = Vec::new();
    let resolved = loop {
        match std::fs::canonicalize(existing) {
            Ok(real) => {
                break rest
                    .iter()
                    .rev()
                    .fold(real, |p: PathBuf, part| p.join(part));
            }
            Err(_) => match (existing.parent(), existing.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_owned());
                    existing = parent;
                }
                _ => break joined.clone(),
            },
        }
    };
    if !resolved.starts_with(root) {
        return Err(format!(
            "{path} is outside the project ({})",
            root.display()
        ));
    }
    Ok(resolved)
}

/// Whether a path is inside a `.git` folder (agents don't write there).
pub fn in_git_dir(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root)
        .is_ok_and(|rel| rel.components().any(|c| c.as_os_str() == ".git"))
}

#[cfg(test)]
mod tests {
    use super::{Edit, LineKind, apply_edits, diff, in_git_dir, numbered, resolve_in};

    fn edit(old: &str, new: &str, all: bool) -> Edit {
        Edit {
            old_text: old.into(),
            new_text: new.into(),
            replace_all: all,
        }
    }

    #[test]
    fn applies_edits_in_order() {
        let text = "fn a() {}\nfn b() {}\n";
        assert_eq!(
            apply_edits(
                text,
                &[
                    edit("fn a", "fn x", false),
                    edit("fn x() {}", "fn x() { 1 }", false)
                ]
            )
            .unwrap(),
            "fn x() { 1 }\nfn b() {}\n"
        );
        let err = apply_edits(text, &[edit("fn", "pub fn", false)]).unwrap_err();
        assert!(err.contains("2 times"), "{err}");
        assert_eq!(
            apply_edits(text, &[edit("fn", "pub fn", true)]).unwrap(),
            "pub fn a() {}\npub fn b() {}\n"
        );
        assert!(
            apply_edits(text, &[edit("fn c", "x", false)])
                .unwrap_err()
                .contains("isn't in the file")
        );
        assert!(
            apply_edits("    let a = 1;\n", &[edit("let a = 1;\n  ", "x", false)])
                .unwrap_err()
                .contains("whitespace")
        );
    }

    #[test]
    fn accepts_lf_edits_in_crlf_files() {
        let text = "a\r\nb\r\nc\r\n";
        assert_eq!(
            apply_edits(text, &[edit("a\nb", "a\nB", false)]).unwrap(),
            "a\r\nB\r\nc\r\n"
        );
    }

    #[test]
    fn preserves_crlf_replacements_for_single_line_matches() {
        assert_eq!(
            apply_edits("a\r\nb\r\n", &[edit("b", "B\r\nC", false)]).unwrap(),
            "a\r\nB\r\nC\r\n"
        );
    }

    #[test]
    fn accepts_lf_replacements_for_explicit_crlf_matches() {
        assert_eq!(
            apply_edits("a\r\nb\r\n", &[edit("a\r\nb", "A\nB\r\nC", false)]).unwrap(),
            "A\r\nB\r\nC\r\n"
        );
    }

    #[test]
    fn keeps_explicit_edits_verbatim_in_a_mixed_ending_file() {
        let original = "unix\nwindows\r\nmore\r\n";
        let edited = apply_edits(original, &[edit("windows\r\nmore", "first\nsecond", false)]);
        assert_eq!(edited.unwrap(), "unix\nfirst\nsecond\r\n");
    }

    #[test]
    fn mixed_endings_prefer_exact_multiline_matches_before_adapting() {
        let mixed = "a\nb\nseparator\r\na\r\nb";
        assert_eq!(
            apply_edits(mixed, &[edit("a\nb", "x\ny", false)]).unwrap(),
            "x\ny\nseparator\r\na\r\nb"
        );
        let repeated = "a\nb\na\nb\na\r\nb";
        assert!(apply_edits(repeated, &[edit("a\nb", "x", false)]).is_err());
        assert_eq!(
            apply_edits(repeated, &[edit("a\nb", "x", true)]).unwrap(),
            "x\nx\na\r\nb"
        );
        assert_eq!(
            apply_edits("prefix\nx\r\ny", &[edit("x\ny", "p\nq", false)]).unwrap(),
            "prefix\np\r\nq"
        );
    }

    #[test]
    fn diffs_lines_with_numbers() {
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";
        let new = "1\n2\n3\n4\nfive\n6\n7\n8\n9\n";
        let d = diff(old, new, 1);
        assert_eq!((d.added, d.removed, d.hunks.len()), (1, 1, 1));
        let kinds: Vec<_> = d.hunks[0]
            .iter()
            .map(|l| (l.kind, l.old_line, l.new_line, l.text.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (LineKind::Context, Some(4), Some(4), "4"),
                (LineKind::Removed, Some(5), None, "5"),
                (LineKind::Added, None, Some(5), "five"),
                (LineKind::Context, Some(6), Some(6), "6"),
            ]
        );
        assert_eq!(d.summary(), "+1 −1");
        assert!(diff("same\n", "same\n", 3).is_empty());
    }

    #[test]
    fn numbers_lines() {
        let (out, total) = numbered("a\nb\nc\n", 2, 5);
        assert_eq!(total, 3);
        assert_eq!(out, "     2\tb\n     3\tc\n");
        assert_eq!(numbered("no end", 1, 1), ("     1\tno end\n".into(), 1));
        assert_eq!(numbered("", 1, 10).1, 0);
    }

    #[test]
    fn keeps_paths_inside_the_project() {
        let root = std::env::temp_dir().join(format!("gpui-ide-resolve-{}", std::process::id()));
        std::fs::create_dir_all(root.join("src")).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        assert_eq!(
            resolve_in(&root, "src/../src/lib.rs").unwrap(),
            root.join("src/lib.rs")
        );
        assert_eq!(
            resolve_in(&root, "new/dir/file.rs").unwrap(),
            root.join("new/dir/file.rs")
        );
        assert_eq!(
            resolve_in(&root, root.join("src").to_str().unwrap()).unwrap(),
            root.join("src")
        );
        assert!(resolve_in(&root, "../escape.txt").is_err());
        assert!(resolve_in(&root, "/etc/passwd").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/tmp", root.join("link")).unwrap();
            assert!(resolve_in(&root, "link/x").is_err());
        }
        assert!(in_git_dir(&root, &root.join(".git/config")));
        assert!(!in_git_dir(&root, &root.join("src/git.rs")));
        let _ = std::fs::remove_dir_all(root);
    }
}
