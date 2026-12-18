//! Naming downloads without clobbering existing files.

use std::path::{Path, PathBuf};

/// Picks a path in `dir` for a download of `url`, preferring the engine's suggested name.
pub fn target_path(dir: &Path, url: &str, suggested: &Path) -> PathBuf {
    let name = suggested
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| !n.is_empty())
        .or_else(|| {
            url::Url::parse(url).ok().and_then(|u| {
                u.path_segments()
                    .and_then(|mut s| s.next_back().map(str::to_string))
                    .filter(|s| !s.is_empty())
            })
        })
        .map(|n| sanitize(&n))
        .unwrap_or_else(|| "download".into());

    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    let mut candidate = dir.join(&name);
    let mut n = 1;
    while candidate.exists() {
        candidate = dir.join(format!("{stem} ({n}){ext}"));
        n += 1;
    }
    candidate
}

/// Strips path separators and control characters so a name can't escape `dir`.
fn sanitize(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c == '/' || c == '\\' || c.is_control() {
                '_'
            } else {
                c
            }
        })
        .collect();
    let trimmed = cleaned.trim_start_matches('.').trim();
    if trimmed.is_empty() {
        "download".into()
    } else {
        trimmed.to_string()
    }
}

pub fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_escapes_the_directory() {
        let dir = std::env::temp_dir().join("gpui-browser-dl-test");
        let p = target_path(&dir, "https://x.test/a", Path::new("../../etc/passwd"));
        assert!(p.starts_with(&dir));
        let p = target_path(&dir, "https://x.test/files/report.pdf", Path::new(""));
        assert_eq!(p.file_name().unwrap(), "report.pdf");
    }
}
