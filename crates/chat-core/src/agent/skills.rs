//! Skills on disk (`<dir>/<skill>/SKILL.md` with `name` and `description` in its YAML
//! front matter), offered as slash commands for agents that read them but don't list
//! them over their protocol.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::event::SlashCommand;

/// A skill found on disk.
#[derive(Clone, Debug)]
pub(super) struct Skill {
    pub command: SlashCommand,
    /// Its folder (with `SKILL.md`).
    pub dir: PathBuf,
}

/// The skills in `dirs`, the first of each name winning. A folder whose name starts with
/// `.` (Codex keeps its own skills in `.system`) is looked into too.
pub(super) fn scan(dirs: &[PathBuf]) -> Vec<Skill> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for dir in dirs {
        let mut add = |path: &Path| {
            if let Some(command) = read(path)
                && seen.insert(command.name.clone())
            {
                found.push(Skill {
                    command,
                    dir: path.to_path_buf(),
                });
            }
        };
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        let mut entries: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        entries.sort();
        for path in entries {
            if path.join("SKILL.md").is_file() {
                add(&path);
            } else if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
                && let Ok(inner) = fs::read_dir(&path)
            {
                let mut inner: Vec<PathBuf> = inner.flatten().map(|e| e.path()).collect();
                inner.sort();
                for path in inner {
                    add(&path);
                }
            }
        }
    }
    found
}

/// A skill folder's command: its front matter's name (else the folder's) and description.
fn read(dir: &Path) -> Option<SlashCommand> {
    let text = fs::read_to_string(dir.join("SKILL.md")).ok()?;
    let (name, description) = front_matter(&text);
    let name = name
        .or_else(|| dir.file_name().map(|n| n.to_string_lossy().into_owned()))
        .filter(|n| !n.is_empty() && !n.contains(char::is_whitespace))?;
    Some(SlashCommand {
        name,
        description: description.unwrap_or_default(),
        argument_hint: String::new(),
    })
}

/// A skill's instructions: its `SKILL.md` without the front matter.
pub(super) fn instructions(dir: &Path) -> Option<String> {
    let text = fs::read_to_string(dir.join("SKILL.md")).ok()?;
    let body = text
        .strip_prefix("---")
        .and_then(|rest| rest.split_once("\n---"))
        .map(|(_, body)| body.split_once('\n').map_or("", |(_, b)| b))
        .unwrap_or(&text);
    Some(body.trim().to_string())
}

/// `name` and `description` from the YAML front matter: plain or quoted values, and
/// folded (`>`) or literal (`|`) blocks.
fn front_matter(text: &str) -> (Option<String>, Option<String>) {
    let mut lines = text.lines();
    if lines.next().map(str::trim) != Some("---") {
        return (None, None);
    }
    let (mut name, mut description) = (None, None);
    let mut block: Option<(&str, Vec<String>)> = None;
    let finish = |block: &mut Option<(&str, Vec<String>)>,
                  name: &mut Option<String>,
                  description: &mut Option<String>| {
        if let Some((key, parts)) = block.take() {
            let value = parts.join(" ").trim().to_string();
            match key {
                "name" => *name = Some(value),
                _ => *description = Some(value),
            }
        }
    };
    for line in lines {
        if line.trim() == "---" {
            break;
        }
        if block.is_some() && (line.starts_with(' ') || line.starts_with('\t')) {
            if let Some((_, parts)) = &mut block {
                parts.push(line.trim().to_string());
            }
            continue;
        }
        finish(&mut block, &mut name, &mut description);
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = match key.trim() {
            "name" => "name",
            "description" => "description",
            _ => continue,
        };
        let value = value.trim();
        if value.starts_with('>') || value.starts_with('|') {
            block = Some((key, Vec::new()));
            continue;
        }
        let value = unquote(value);
        match key {
            "name" => name = Some(value),
            _ => description = Some(value),
        }
    }
    finish(&mut block, &mut name, &mut description);
    (name, description)
}

fn unquote(value: &str) -> String {
    for q in ['"', '\''] {
        if let Some(inner) = value.strip_prefix(q).and_then(|v| v.strip_suffix(q)) {
            return inner.replace("\\\"", "\"");
        }
    }
    value.to_string()
}

/// `folder` and the folders above it up to the Git repository's root (or the top).
pub(super) fn up_to_repo(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut at = Some(folder);
    while let Some(dir) = at {
        found.push(dir.to_path_buf());
        if dir.join(".git").exists() {
            break;
        }
        at = dir.parent();
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_front_matter() {
        let (n, d) = front_matter("---\nname: \"imagegen\"\ndescription: Makes images.\n---\n# x");
        assert_eq!(n.as_deref(), Some("imagegen"));
        assert_eq!(d.as_deref(), Some("Makes images."));
        let (n, d) = front_matter("---\nname: fix\ndescription: >\n  Fixes\n  bugs.\n---\n");
        assert_eq!(n.as_deref(), Some("fix"));
        assert_eq!(d.as_deref(), Some("Fixes bugs."));
        assert_eq!(front_matter("# no front matter"), (None, None));
    }

    #[test]
    fn scans_skill_folders() {
        let root = std::env::temp_dir().join(format!("chat-skills-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for (dir, text) in [
            ("a/one", "---\nname: one\ndescription: First.\n---\n"),
            ("a/.system/two", "---\nname: two\n---\n"),
            ("b/one", "---\nname: one\ndescription: Shadowed.\n---\n"),
            ("b/three", "no front matter"),
        ] {
            fs::create_dir_all(root.join(dir)).unwrap();
            fs::write(root.join(dir).join("SKILL.md"), text).unwrap();
        }
        let found = scan(&[root.join("a"), root.join("b"), root.join("missing")]);
        let mut names: Vec<_> = found
            .iter()
            .map(|s| (s.command.name.as_str(), s.command.description.as_str()))
            .collect();
        names.sort();
        assert_eq!(
            names,
            [("one", "First."), ("three", ""), ("two", "")],
            "project skills win; the folder names a skill without front matter"
        );
        let one = found.iter().find(|s| s.command.name == "one").unwrap();
        assert_eq!(instructions(&one.dir).as_deref(), Some(""));
        fs::write(
            one.dir.join("SKILL.md"),
            "---\nname: one\n---\n# One\nDo it.\n",
        )
        .unwrap();
        assert_eq!(instructions(&one.dir).as_deref(), Some("# One\nDo it."));
        let _ = fs::remove_dir_all(&root);
    }
}
