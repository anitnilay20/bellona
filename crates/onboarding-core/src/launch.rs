//! What Launch writes, in order: `.bellona/project.json`, the brief and rules imported,
//! the unit icons, and `.bellona/worktrees/` in `.git/info/exclude`. Each file is written
//! atomically (temp file, then rename). Tracked source files are never touched, and a
//! `project.json` that can't be read is never written over.

use std::path::{Path, PathBuf};

use crate::model::{ExistingState, ProjectDraft, UnitIcon};
use crate::scan;

/// The line Launch makes sure `.git/info/exclude` has.
pub const EXCLUDE_LINE: &str = ".bellona/worktrees/";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteMode {
    /// The whole file.
    Replace,
    /// One line at the end, unless the file has it already.
    EnsureLine,
}

/// One file Launch writes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileWrite {
    /// Relative to the repo.
    pub path: PathBuf,
    pub contents: Vec<u8>,
    pub mode: WriteMode,
    /// For the "What Launch writes" list.
    pub why: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum LaunchError {
    /// `.bellona/project.json` exists and can't be read: Bellona won't write over it.
    BrokenJson {
        line: usize,
        msg: String,
    },
    NoDomains,
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BrokenJson { line, msg } => write!(
                f,
                ".bellona/project.json can't be read (line {line}: {msg}). Bellona won't write \
                 over it: fix it, or move it aside."
            ),
            Self::NoDomains => write!(f, "Add at least one Domain before launching."),
        }
    }
}

/// The files for `draft`. `project_json` is the project config the host built (in its
/// own schema) from the draft.
pub fn files(draft: &ProjectDraft, project_json: String) -> Result<Vec<FileWrite>, LaunchError> {
    let root = &draft.key.path;
    if let ExistingState::BrokenJson { line, msg } = scan::existing(root) {
        return Err(LaunchError::BrokenJson { line, msg });
    }
    if draft.domains.is_empty() {
        return Err(LaunchError::NoDomains);
    }
    let mut out = vec![FileWrite {
        path: PathBuf::from(".bellona/project.json"),
        contents: project_json.into_bytes(),
        mode: WriteMode::Replace,
        why: format!(
            "{} Domains, {} routing rules, {} protected paths; safe to commit",
            draft.domains.len(),
            draft.rules.len(),
            draft.safety.protected_paths.len()
        ),
    }];
    // Imported instructions: the first brief becomes brief.md, the rest go to rules/.
    let mut brief_done = false;
    for f in draft.import.files.iter().filter(|f| f.ticked) {
        let Ok(contents) = std::fs::read(root.join(&f.path)) else {
            continue;
        };
        let name = f
            .path
            .file_name()
            .map(|n| n.to_string_lossy().trim_start_matches('.').to_string())
            .unwrap_or_default();
        let (path, why) = if f.what == "brief" && !brief_done {
            brief_done = true;
            (
                PathBuf::from(".bellona/brief.md"),
                format!("from {}", f.path.display()),
            )
        } else if f.path.extension().is_some_and(|e| e == "json") {
            // MCP config stays for Settings › Tools; it's copied for review only.
            (
                PathBuf::from(".bellona/imported").join(&name),
                format!("from {}, for review in Settings › Tools", f.path.display()),
            )
        } else {
            let stem = name.trim_end_matches(".md").trim_end_matches(".mdc");
            (
                PathBuf::from(".bellona/rules").join(format!("{stem}.md")),
                format!("from {}", f.path.display()),
            )
        };
        out.push(FileWrite {
            path,
            contents,
            mode: WriteMode::Replace,
            why,
        });
    }
    for unit in &draft.units {
        let stem = unit.tier.file_stem();
        let mut push = |src: &Path, suffix: &str| {
            if let Ok(contents) = std::fs::read(src) {
                out.push(FileWrite {
                    path: PathBuf::from(format!(".bellona/icons/{stem}{suffix}.svg")),
                    contents,
                    mode: WriteMode::Replace,
                    why: format!("{} icon", unit.tier.label()),
                });
            }
        };
        match &unit.icon {
            UnitIcon::Default => {}
            UnitIcon::Uploaded { path } => push(path, ""),
            UnitIcon::Restyled {
                original, restyled, ..
            } => {
                push(original, "");
                push(restyled, ".restyled");
            }
        }
    }
    if root.join(".git").is_dir() {
        out.push(FileWrite {
            path: PathBuf::from(".git/info/exclude"),
            contents: EXCLUDE_LINE.as_bytes().to_vec(),
            mode: WriteMode::EnsureLine,
            why: "keeps Workers' worktrees out of git status".into(),
        });
    }
    Ok(out)
}

/// The icon path a unit gets in the repo once launched (`.bellona/icons/…`), relative.
pub fn icon_path(draft: &ProjectDraft, tier: crate::model::UnitTier) -> Option<PathBuf> {
    let unit = draft.units.iter().find(|u| u.tier == tier)?;
    let stem = tier.file_stem();
    match &unit.icon {
        UnitIcon::Default => None,
        UnitIcon::Uploaded { .. } => Some(PathBuf::from(format!(".bellona/icons/{stem}.svg"))),
        UnitIcon::Restyled { use_original, .. } => Some(PathBuf::from(if *use_original {
            format!(".bellona/icons/{stem}.svg")
        } else {
            format!(".bellona/icons/{stem}.restyled.svg")
        })),
    }
}

/// Where Launch writes, so tests can watch it.
pub trait Fs {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>>;
    fn write(&self, path: &Path, contents: &[u8]) -> std::io::Result<()>;
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()>;
    fn create_dir_all(&self, path: &Path) -> std::io::Result<()>;
}

/// The real file system.
pub struct RealFs;

impl Fs for RealFs {
    fn read(&self, path: &Path) -> std::io::Result<Vec<u8>> {
        std::fs::read(path)
    }
    fn write(&self, path: &Path, contents: &[u8]) -> std::io::Result<()> {
        std::fs::write(path, contents)
    }
    fn rename(&self, from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::rename(from, to)
    }
    fn create_dir_all(&self, path: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(path)
    }
}

/// What was written, or where it stopped.
#[derive(Debug, Default)]
pub struct WriteReport {
    pub written: Vec<PathBuf>,
    pub failed: Option<(PathBuf, String)>,
}

/// Writes `files` under `root` in order, each atomically; stops at the first failure.
pub fn write(root: &Path, files: &[FileWrite], fs: &dyn Fs) -> WriteReport {
    let mut report = WriteReport::default();
    for f in files {
        let path = root.join(&f.path);
        let result = (|| -> std::io::Result<()> {
            if let Some(dir) = path.parent() {
                fs.create_dir_all(dir)?;
            }
            let contents = match f.mode {
                WriteMode::Replace => f.contents.clone(),
                WriteMode::EnsureLine => {
                    let line = String::from_utf8_lossy(&f.contents).to_string();
                    let mut current = fs
                        .read(&path)
                        .map(|b| String::from_utf8_lossy(&b).to_string())
                        .unwrap_or_default();
                    if current.lines().any(|l| l.trim() == line.trim()) {
                        return Ok(());
                    }
                    if !current.is_empty() && !current.ends_with('\n') {
                        current.push('\n');
                    }
                    current.push_str(&line);
                    current.push('\n');
                    current.into_bytes()
                }
            };
            let tmp = path.with_file_name(format!(
                ".{}.bellona-tmp",
                path.file_name()
                    .map(|n| n.to_string_lossy())
                    .unwrap_or_default()
            ));
            fs.write(&tmp, &contents)?;
            fs.rename(&tmp, &path)
        })();
        match result {
            Ok(()) => report.written.push(f.path.clone()),
            Err(e) => {
                report.failed = Some((f.path.clone(), e.to_string()));
                break;
            }
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;
    use crate::model::{ImportFile, UnitTier};

    #[test]
    fn launch_writes_config_imports_icons_and_the_exclude_line() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join(".git/info")).unwrap();
        std::fs::write(root.join(".git/info/exclude"), "# git ls-files --others\n").unwrap();
        std::fs::write(root.join("CLAUDE.md"), "# Brief").unwrap();
        std::fs::write(root.join("AGENTS.md"), "# Rules").unwrap();
        std::fs::write(root.join("src.rs"), "fn main() {}").unwrap();
        let icon = root.join("my-icon.svg");
        std::fs::write(&icon, "<svg viewBox=\"0 0 24 24\"/>").unwrap();
        let mut d = fixtures::draft();
        d.key.path = root.to_path_buf();
        d.import.files = vec![
            ImportFile {
                path: "CLAUDE.md".into(),
                what: "brief".into(),
                ticked: true,
            },
            ImportFile {
                path: "AGENTS.md".into(),
                what: "rules".into(),
                ticked: true,
            },
            ImportFile {
                path: ".mcp.json".into(),
                what: "mcp".into(),
                ticked: false,
            },
        ];
        d.units[0].icon = UnitIcon::Uploaded { path: icon };
        let plan = files(&d, "{\"domains\": []}".into()).unwrap();
        let paths: Vec<String> = plan.iter().map(|f| f.path.display().to_string()).collect();
        assert_eq!(
            paths,
            [
                ".bellona/project.json",
                ".bellona/brief.md",
                ".bellona/rules/AGENTS.md",
                ".bellona/icons/orchestrator.svg",
                ".git/info/exclude"
            ]
        );
        let report = write(root, &plan, &RealFs);
        assert!(report.failed.is_none());
        // Twice: the exclude line is there once.
        write(root, &plan, &RealFs);
        let exclude = std::fs::read_to_string(root.join(".git/info/exclude")).unwrap();
        assert_eq!(exclude.matches(EXCLUDE_LINE).count(), 1);
        assert_eq!(
            std::fs::read_to_string(root.join("src.rs")).unwrap(),
            "fn main() {}"
        );
        assert_eq!(
            icon_path(&d, UnitTier::Orchestrator),
            Some(PathBuf::from(".bellona/icons/orchestrator.svg"))
        );
        // No temp files left behind.
        let leftovers = std::fs::read_dir(root.join(".bellona"))
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".bellona-tmp"));
        assert!(!leftovers);
    }

    #[test]
    fn a_broken_project_json_is_never_written_over() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".bellona")).unwrap();
        std::fs::write(dir.path().join(".bellona/project.json"), "{ nope").unwrap();
        let mut d = fixtures::draft();
        d.key.path = dir.path().to_path_buf();
        assert!(matches!(
            files(&d, "{}".into()),
            Err(LaunchError::BrokenJson { .. })
        ));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".bellona/project.json")).unwrap(),
            "{ nope"
        );
    }
}
