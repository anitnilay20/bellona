//! The project's files, for `@` mentions: listed with Git when the folder is a
//! repository (so ignored files stay out), else by walking it, and matched loosely
//! against what's typed.

use std::path::Path;
use std::process::Command;

/// Folders never worth listing.
const SKIP: [&str; 10] = [
    ".git",
    "node_modules",
    "target",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
    ".next",
    ".cache",
];
/// Enough for a large project; the rest wouldn't be scrolled to anyway.
const MAX_FILES: usize = 50_000;

/// The project's files (and the folders holding them, ending in `/`), relative to
/// `cwd`.
pub fn list(cwd: &Path) -> Vec<String> {
    let mut files = git_files(cwd).unwrap_or_else(|| walk(cwd));
    files.truncate(MAX_FILES);
    let mut dirs: Vec<String> = files
        .iter()
        .flat_map(|f| {
            let parts: Vec<&str> = f.split('/').collect();
            (1..parts.len()).map(move |n| format!("{}/", parts[..n].join("/")))
        })
        .collect();
    dirs.sort();
    dirs.dedup();
    files.extend(dirs);
    files
}

fn git_files(cwd: &Path) -> Option<Vec<String>> {
    let out = Command::new("git")
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .current_dir(cwd)
        .env("PATH", super::env::path_var())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut files: Vec<String> = out
        .stdout
        .split(|&b| b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    files.sort();
    files.dedup();
    Some(files)
}

fn walk(cwd: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(cwd.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(read) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in read.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') && name != ".github" || SKIP.contains(&name.as_str()) {
                continue;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < 12 {
                    stack.push((path, depth + 1));
                }
            } else if let Ok(rel) = path.strip_prefix(cwd) {
                out.push(rel.to_string_lossy().replace('\\', "/"));
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

/// The best `limit` matches for `query`: the file name starting with it first, then
/// containing it, then the path containing it, then its letters in order.
pub fn matches(files: &[String], query: &str, limit: usize) -> Vec<String> {
    let q = query.to_lowercase();
    let mut scored: Vec<(u32, usize, &String)> = files
        .iter()
        .filter_map(|f| {
            let lower = f.to_lowercase();
            let name = lower
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or(&lower);
            let score = if q.is_empty() {
                // Nothing typed: the top of the project.
                if f.trim_end_matches('/').contains('/') {
                    return None;
                } else {
                    0
                }
            } else if name.starts_with(&q) {
                0
            } else if name.contains(&q) {
                1
            } else if lower.contains(&q) {
                2
            } else if subsequence(&lower, &q) {
                3
            } else {
                return None;
            };
            Some((score, f.len(), f))
        })
        .collect();
    scored.sort();
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, f)| f.clone())
        .collect()
}

fn subsequence(text: &str, query: &str) -> bool {
    let mut chars = text.chars();
    query.chars().all(|q| chars.any(|c| c == q))
}

/// The `@…` being typed just before byte `cursor`: (where the `@` is, what follows it).
pub fn mention_at(text: &str, cursor: usize) -> Option<(usize, String)> {
    let before = text.get(..cursor)?;
    let at = before.rfind('@')?;
    let typed = &before[at + 1..];
    if typed.contains(char::is_whitespace) {
        return None;
    }
    // An `@` inside a word (an email address) isn't a mention.
    if before[..at]
        .chars()
        .next_back()
        .is_some_and(|c| !c.is_whitespace() && c != '(')
    {
        return None;
    }
    Some((at, typed.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_mentions() {
        assert_eq!(
            mention_at("look at @src/ma", 15),
            Some((8, "src/ma".into()))
        );
        assert_eq!(mention_at("@", 1), Some((0, String::new())));
        assert_eq!(mention_at("mail me@host", 12), None);
        assert_eq!(mention_at("@src done", 9), None);
    }

    #[test]
    fn ranks_matches() {
        let files: Vec<String> = [
            "src/main.rs",
            "src/domain.rs",
            "README.md",
            "src/",
            "docs/maintenance.md",
            "Cargo.toml",
        ]
        .map(String::from)
        .into();
        assert_eq!(
            matches(&files, "main", 3),
            vec!["src/main.rs", "docs/maintenance.md", "src/domain.rs"]
        );
        assert_eq!(matches(&files, "crgt", 3), vec!["Cargo.toml"]);
        assert_eq!(
            matches(&files, "", 10),
            vec!["src/", "README.md", "Cargo.toml"]
        );
    }

    #[test]
    fn lists_files() {
        let dir = std::env::temp_dir().join(format!("gpui-chat-files-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("src/node_modules")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "").unwrap();
        std::fs::write(dir.join("src/node_modules/x.js"), "").unwrap();
        let files = walk(&dir);
        assert_eq!(files, vec!["src/a.rs"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
