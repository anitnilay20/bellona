//! Reading a repo during setup: what the folder is (git, branch, files, stack, an existing
//! Bellona config), the manifest scan into candidate Domains (always first, under a
//! second), and the AI scan that refines them, with its fallback. Nothing is written.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::model::{Domain, ExistingState, FolderInfo, ImportFile, ImportPlan};
use crate::process::{self, Cancel, RunEnd};

/// More packages than this and the manifest scan groups them.
pub const GROUP_THRESHOLD: usize = 12;
/// Grouping makes at most this many Domains.
pub const MAX_GROUPS: usize = 8;
/// The AI scan's time limit.
pub const AI_TIMEOUT: Duration = Duration::from_secs(120);
/// Folders never counted or scanned.
const SKIP: [&str; 14] = [
    ".git",
    "node_modules",
    "target",
    "dist",
    "build",
    ".next",
    "vendor",
    ".bellona",
    ".venv",
    "__pycache__",
    ".turbo",
    ".cache",
    "out",
    "coverage",
];
/// Counting stops here (a huge tree still answers quickly).
const MAX_FILES: usize = 250_000;

// ------------------------------------------------------------------------- folder

/// What the folder is. Reads only.
pub fn folder_info(root: &Path) -> FolderInfo {
    let git = root.join(".git");
    let is_git = git.exists();
    FolderInfo {
        is_git,
        branch: is_git.then(|| branch(&git)).flatten(),
        remote: is_git.then(|| remote(&git)).flatten(),
        file_count: files(root).len(),
        stack_hints: stack_hints(root),
        existing: existing(root),
    }
}

fn branch(git: &Path) -> Option<String> {
    let head = std::fs::read_to_string(git.join("HEAD")).ok()?;
    head.trim()
        .strip_prefix("ref: refs/heads/")
        .map(str::to_string)
        .or_else(|| Some(head.trim().chars().take(7).collect()))
}

/// `origin`'s URL, else the first remote's, from `.git/config`.
fn remote(git: &Path) -> Option<String> {
    let config = std::fs::read_to_string(git.join("config")).ok()?;
    let mut current: Option<String> = None;
    let mut urls: Vec<(String, String)> = Vec::new();
    for line in config.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("[remote \"") {
            current = rest.strip_suffix("\"]").map(str::to_string);
        } else if line.starts_with('[') {
            current = None;
        } else if let (Some(name), Some(url)) = (&current, line.strip_prefix("url = ")) {
            urls.push((name.clone(), url.trim().to_string()));
        }
    }
    urls.iter()
        .find(|(n, _)| n == "origin")
        .or(urls.first())
        .map(|(_, u)| u.clone())
}

/// What `.bellona/project.json` says about the folder: nothing, already onboarded, or
/// a file that can't be read (Bellona won't write over it).
pub fn existing(root: &Path) -> ExistingState {
    let path = root.join(".bellona").join("project.json");
    let Ok(raw) = std::fs::read_to_string(&path) else {
        return ExistingState::None;
    };
    match serde_json::from_str::<Value>(&raw) {
        Ok(v) => ExistingState::Onboarded {
            domains: v["domains"].as_array().map_or(0, Vec::len),
            default_agent: v["initial_provider"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string),
        },
        Err(e) => ExistingState::BrokenJson {
            line: e.line(),
            msg: e.to_string(),
        },
    }
}

/// Renames a broken `.bellona/project.json` to `project.json.bak` (keeping an older one).
pub fn move_aside(root: &Path) -> std::io::Result<PathBuf> {
    let dir = root.join(".bellona");
    let mut bak = dir.join("project.json.bak");
    let mut n = 2;
    while bak.exists() {
        bak = dir.join(format!("project.json.bak{n}"));
        n += 1;
    }
    std::fs::rename(dir.join("project.json"), &bak)?;
    Ok(bak)
}

/// `git init` in the folder (the not-a-repo note's button).
pub fn git_init(root: &Path) -> Result<(), String> {
    let mut cmd = Command::new("git");
    cmd.arg("init").current_dir(root);
    let out = process::output(cmd, Duration::from_secs(20)).map_err(|e| e.to_string())?;
    if out.success() {
        Ok(())
    } else {
        Err(out.stderr.trim().to_string())
    }
}

/// Every file under `root` (relative, `/`-separated), skipping build and dependency
/// folders, up to a limit.
pub fn files(root: &Path) -> Vec<String> {
    if let Some(listed) = git_files(root) {
        return listed;
    }
    walk_files(root)
}

/// A git that runs without asking to install anything: on macOS `/usr/bin/git` is a stub
/// that offers the developer tools when they're missing.
fn real_git() -> Option<PathBuf> {
    let git = crate::path::which("git")?;
    if git != Path::new("/usr/bin/git") {
        return Some(git);
    }
    let tools = [
        "/Library/Developer/CommandLineTools/usr/bin/git",
        "/Applications/Xcode.app/Contents/Developer/usr/bin/git",
    ];
    tools.iter().any(|t| Path::new(t).exists()).then_some(git)
}

/// What git sees in a repo: tracked files and untracked ones it doesn't ignore, so build
/// output and dependencies don't count. `None` when `root` isn't a repo or git can't run.
fn git_files(root: &Path) -> Option<Vec<String>> {
    if !root.join(".git").exists() {
        return None;
    }
    let mut cmd = Command::new(real_git()?);
    cmd.arg("-C").arg(root).args([
        "ls-files",
        "-z",
        "--cached",
        "--others",
        "--exclude-standard",
    ]);
    let out = process::output(cmd, Duration::from_secs(20)).ok()?;
    if !out.success() {
        return None;
    }
    let mut seen = std::collections::HashSet::new();
    let listed: Vec<String> = out
        .stdout
        .split('\0')
        .map(|l| l.trim_end_matches('\n'))
        .filter(|l| !l.is_empty() && !l.ends_with('/'))
        .filter(|l| !l.split('/').any(|part| SKIP.contains(&part)))
        // A file staged for deletion and still listed shows up twice.
        .filter(|l| seen.insert(l.to_string()))
        .take(MAX_FILES)
        .map(str::to_string)
        .collect();
    Some(listed)
}

/// Every file under `root`, skipping [`SKIP`] folders.
fn walk_files(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !SKIP.contains(&name.as_ref()) {
                    stack.push(entry.path());
                }
            } else if kind.is_file()
                && let Ok(rel) = entry.path().strip_prefix(root)
            {
                out.push(rel.to_string_lossy().replace('\\', "/"));
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out
}

/// The stack, from what's at the top of the repo.
pub fn stack_hints(root: &Path) -> Vec<String> {
    let has = |p: &str| root.join(p).exists();
    let mut hints = Vec::new();
    let cargo = std::fs::read_to_string(root.join("Cargo.toml")).unwrap_or_default();
    let node = has("package.json");
    if !cargo.is_empty() && (node || has("tsconfig.json")) {
        hints.push("Rust + TS".into());
    } else if !cargo.is_empty() {
        hints.push("Rust".into());
    } else if has("tsconfig.json") {
        hints.push("TypeScript".into());
    } else if node {
        hints.push("Node".into());
    }
    if cargo.contains("[workspace]") {
        hints.push("Cargo workspace".into());
    }
    if has("pnpm-workspace.yaml") {
        hints.push("pnpm workspaces".into());
    } else if has("pnpm-lock.yaml") {
        hints.push("pnpm".into());
    }
    if has("go.mod") {
        hints.push("Go".into());
    }
    if has("pyproject.toml") || has("requirements.txt") || has("setup.py") {
        hints.push("Python".into());
    }
    if has("Gemfile") {
        hints.push("Ruby".into());
    }
    if has("terraform") || has("main.tf") || has("infra/main.tf") {
        hints.push("Terraform".into());
    }
    if has("Package.swift") {
        hints.push("Swift".into());
    }
    hints
}

/// Files setup can bring in: agent instructions become the brief and rules; MCP config is
/// offered but left unticked (review it first).
pub fn import_candidates(root: &Path) -> ImportPlan {
    let mut files = Vec::new();
    let mut push = |rel: &str, what: &str, ticked: bool| {
        if root.join(rel).is_file() {
            files.push(ImportFile {
                path: PathBuf::from(rel),
                what: what.into(),
                ticked,
            });
        }
    };
    push("CLAUDE.md", "brief", true);
    push("AGENTS.md", "rules", true);
    push("GEMINI.md", "rules", true);
    push(".cursorrules", "rules", true);
    push(".github/copilot-instructions.md", "rules", true);
    if let Ok(entries) = std::fs::read_dir(root.join(".cursor").join("rules")) {
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|e| e.path().is_file())
            .map(|e| format!(".cursor/rules/{}", e.file_name().to_string_lossy()))
            .collect();
        names.sort();
        for n in names {
            push(&n, "rules", true);
        }
    }
    if let Ok(raw) = std::fs::read_to_string(root.join(".mcp.json")) {
        let servers = serde_json::from_str::<Value>(&raw)
            .ok()
            .and_then(|v| v["mcpServers"].as_object().map(|o| o.len()))
            .unwrap_or(0);
        push(
            ".mcp.json",
            &format!(
                "{servers} MCP server{} (review first)",
                if servers == 1 { "" } else { "s" }
            ),
            false,
        );
    }
    ImportPlan { files }
}

// ---------------------------------------------------------------------- manifests

/// A workspace package the manifests list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Package {
    pub name: String,
    /// Relative folder.
    pub dir: String,
    pub file_count: usize,
}

/// The manifest scan's result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ManifestScan {
    pub domains: Vec<Domain>,
    pub packages: Vec<Package>,
    /// More than [`GROUP_THRESHOLD`] packages were grouped into Domains.
    pub grouped: bool,
    pub elapsed_ms: u128,
}

/// Reads Cargo, pnpm and npm workspaces and `apps|packages|services|crates/*` into
/// candidate Domains, with file counts. A repo with none of those gets its top-level
/// source folders.
pub fn manifest_scan(root: &Path) -> ManifestScan {
    let started = Instant::now();
    let all = files(root);
    let mut dirs: Vec<String> = Vec::new();
    let mut add = |d: String| {
        let d = d.trim_matches('/').to_string();
        if !d.is_empty() && root.join(&d).is_dir() && !dirs.contains(&d) {
            dirs.push(d);
        }
    };
    for pattern in workspace_patterns(root) {
        for d in expand_dir_pattern(root, &pattern) {
            add(d);
        }
    }
    for parent in ["apps", "packages", "services", "crates", "libs"] {
        for d in expand_dir_pattern(root, &format!("{parent}/*")) {
            add(d);
        }
    }
    let packages: Vec<Package> = dirs
        .iter()
        .map(|d| Package {
            name: d.rsplit('/').next().unwrap_or(d).to_string(),
            dir: d.clone(),
            file_count: all.iter().filter(|f| under(f, d)).count(),
        })
        .collect();
    let (domains, grouped) = if packages.len() > GROUP_THRESHOLD {
        (group(&packages, &all), true)
    } else if packages.is_empty() {
        (top_level(root, &all), false)
    } else {
        let mut ds: Vec<Domain> = packages
            .iter()
            .map(|p| Domain {
                name: p.name.clone(),
                globs: vec![format!("{}/**", p.dir)],
                file_count: p.file_count,
                ..Default::default()
            })
            .collect();
        dedupe_names(&mut ds);
        (ds, false)
    };
    let mut domains = domains;
    for (i, d) in domains.iter_mut().enumerate() {
        d.colour_slot = (i % crate::identity::DOMAIN_PALETTE.len()) as u8;
    }
    ManifestScan {
        domains,
        packages,
        grouped,
        elapsed_ms: started.elapsed().as_millis(),
    }
}

fn under(file: &str, dir: &str) -> bool {
    file.strip_prefix(dir)
        .is_some_and(|rest| rest.starts_with('/'))
}

/// Workspace member patterns from Cargo.toml, pnpm-workspace.yaml and package.json.
fn workspace_patterns(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(raw) = std::fs::read_to_string(root.join("Cargo.toml"))
        && let Ok(v) = raw.parse::<toml::Table>()
        && let Some(members) = v
            .get("workspace")
            .and_then(|w| w.get("members"))
            .and_then(|m| m.as_array())
    {
        out.extend(
            members
                .iter()
                .filter_map(|m| m.as_str().map(str::to_string)),
        );
    }
    if let Ok(raw) = std::fs::read_to_string(root.join("pnpm-workspace.yaml")) {
        // `packages:` then `- 'apps/*'` lines; no YAML parser needed for this shape.
        let mut inside = false;
        for line in raw.lines() {
            let t = line.trim();
            if t.starts_with("packages:") {
                inside = true;
            } else if inside && let Some(item) = t.strip_prefix('-') {
                let item = item.trim().trim_matches(|c| c == '\'' || c == '"');
                if !item.starts_with('!') {
                    out.push(item.to_string());
                }
            } else if inside && !t.is_empty() && !t.starts_with('#') {
                inside = false;
            }
        }
    }
    if let Ok(raw) = std::fs::read_to_string(root.join("package.json"))
        && let Ok(v) = serde_json::from_str::<Value>(&raw)
    {
        let list = v["workspaces"]
            .as_array()
            .or_else(|| v["workspaces"]["packages"].as_array());
        if let Some(list) = list {
            out.extend(list.iter().filter_map(|m| m.as_str().map(str::to_string)));
        }
    }
    out
}

/// `apps/*` → the folders it names; `crates/api` → itself; `**` patterns go one level.
fn expand_dir_pattern(root: &Path, pattern: &str) -> Vec<String> {
    let pattern = pattern.trim().trim_end_matches("/**").trim_end_matches('/');
    let Some((parent, last)) = pattern.rsplit_once('/').or(Some(("", pattern))) else {
        return Vec::new();
    };
    if !last.contains('*') {
        return vec![pattern.to_string()];
    }
    let base = if parent.is_empty() {
        root.to_path_buf()
    } else {
        root.join(parent)
    };
    let Ok(entries) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut out: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.') && glob_match(last, n))
        .map(|n| {
            if parent.is_empty() {
                n
            } else {
                format!("{parent}/{n}")
            }
        })
        .collect();
    out.sort();
    out
}

/// Too many packages: group by top-level folder, then by name prefix inside the biggest
/// folders, into at most [`MAX_GROUPS`] Domains.
fn group(packages: &[Package], all: &[String]) -> Vec<Domain> {
    let mut by_top: BTreeMap<String, Vec<&Package>> = BTreeMap::new();
    for p in packages {
        let top = p.dir.split('/').next().unwrap_or(&p.dir).to_string();
        by_top.entry(top).or_default().push(p);
    }
    // Split a top folder by the packages' name prefix (`core-*`) while there's room.
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    let room = MAX_GROUPS.saturating_sub(by_top.len());
    let mut spare = room;
    for (top, ps) in &by_top {
        let mut prefixes: BTreeMap<String, Vec<&Package>> = BTreeMap::new();
        for p in ps {
            let prefix = p
                .name
                .split(['-', '_'])
                .next()
                .unwrap_or(&p.name)
                .to_string();
            prefixes.entry(prefix).or_default().push(p);
        }
        let multi: Vec<_> = prefixes.iter().filter(|(_, v)| v.len() > 1).collect();
        if !multi.is_empty() && multi.len() <= spare && multi.len() < prefixes.len() {
            spare -= multi.len();
            let mut rest = Vec::new();
            for (prefix, v) in &prefixes {
                if v.len() > 1 {
                    groups.push((
                        format!("{top}-{prefix}"),
                        vec![format!("{top}/{prefix}-*/**")],
                    ));
                } else {
                    rest.extend(v.iter().map(|p| format!("{}/**", p.dir)));
                }
            }
            if !rest.is_empty() {
                groups.push((top.clone(), rest));
            }
        } else {
            groups.push((top.clone(), vec![format!("{top}/**")]));
        }
    }
    groups.truncate(MAX_GROUPS);
    let mut ds: Vec<Domain> = groups
        .into_iter()
        .map(|(name, globs)| Domain {
            file_count: count_matching(all, &globs),
            name,
            globs,
            ..Default::default()
        })
        .collect();
    dedupe_names(&mut ds);
    ds
}

/// A repo without workspaces: its top-level source folders.
fn top_level(root: &Path, all: &[String]) -> Vec<Domain> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| !n.starts_with('.') && !SKIP.contains(&n.as_str()))
        .collect();
    names.sort();
    names
        .into_iter()
        .map(|n| {
            let globs = vec![format!("{n}/**")];
            Domain {
                file_count: count_matching(all, &globs),
                name: n,
                globs,
                ..Default::default()
            }
        })
        .filter(|d| d.file_count > 0)
        .take(MAX_GROUPS)
        .collect()
}

fn dedupe_names(ds: &mut [Domain]) {
    let mut seen: Vec<String> = Vec::new();
    for d in ds.iter_mut() {
        let base = d.name.clone();
        let mut n = 2;
        while seen.contains(&d.name) {
            d.name = format!("{base}-{n}");
            n += 1;
        }
        seen.push(d.name.clone());
    }
}

// --------------------------------------------------------------------------- globs

/// Matches a `/`-separated path against a glob with `**`, `*` and `?`.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    fn seg(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(b'*'), _) => seg(&p[1..], s) || (!s.is_empty() && seg(p, &s[1..])),
            (Some(b'?'), Some(_)) => seg(&p[1..], &s[1..]),
            (Some(a), Some(b)) if a == b => seg(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn parts(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => parts(&p[1..], s) || (!s.is_empty() && parts(p, &s[1..])),
            (Some(a), Some(b)) if seg(a.as_bytes(), b.as_bytes()) => parts(&p[1..], &s[1..]),
            _ => false,
        }
    }
    let p: Vec<&str> = pattern.trim().trim_start_matches("./").split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    parts(&p, &s)
}

/// How many of `files` any of `globs` matches.
pub fn count_matching(files: &[String], globs: &[String]) -> usize {
    files
        .iter()
        .filter(|f| globs.iter().any(|g| glob_match(g, f)))
        .count()
}

/// The folders a `dir/**` glob can be cut into: one `dir/child/**` per child folder with
/// files, and `dir/*` for files sitting in `dir` itself, with their file counts, largest
/// first. `None` when the glob isn't a plain `dir/**` (or `**`) or there's nothing to cut.
pub fn break_up(glob: &str, files: &[String]) -> Option<Vec<(String, usize)>> {
    let glob = glob.trim().trim_start_matches("./");
    let dir = if glob == "**" {
        ""
    } else {
        glob.strip_suffix("/**")?
    };
    if dir.contains(['*', '?', '[', '{']) {
        return None;
    }
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let mut children: BTreeMap<String, usize> = BTreeMap::new();
    let mut loose = 0usize;
    for f in files {
        let Some(rest) = f.strip_prefix(&prefix) else {
            continue;
        };
        match rest.split_once('/') {
            Some((child, _)) => *children.entry(child.to_string()).or_default() += 1,
            None => loose += 1,
        }
    }
    let mut pieces: Vec<(String, usize)> = children
        .into_iter()
        .map(|(child, n)| (format!("{prefix}{child}/**"), n))
        .collect();
    if loose > 0 {
        pieces.push((format!("{prefix}*"), loose));
    }
    if pieces.len() < 2 {
        return None;
    }
    pieces.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    Some(pieces)
}

/// What a Domain can be split into: its globs, or, when it has a single `dir/**` glob,
/// that folder's pieces ([`break_up`]).
pub fn split_pieces(globs: &[String], files: &[String]) -> Vec<(String, usize)> {
    if let [only] = globs
        && let Some(pieces) = break_up(only, files)
    {
        return pieces;
    }
    globs
        .iter()
        .map(|g| (g.clone(), count_matching(files, std::slice::from_ref(g))))
        .collect()
}

/// Splits a comma-separated globs field; `Err` names what's wrong.
pub fn parse_globs(raw: &str) -> Result<Vec<String>, String> {
    let globs: Vec<String> = raw
        .split(',')
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty())
        .collect();
    if globs.is_empty() {
        return Err("Give at least one glob, like apps/web/**".into());
    }
    if let Some(bad) = globs
        .iter()
        .find(|g| g.starts_with('/') || g.contains("..") || g.contains(' '))
    {
        return Err(format!(
            "\u{201c}{bad}\u{201d} isn't a glob inside the repo (no leading /, .. or spaces)"
        ));
    }
    Ok(globs)
}

// ------------------------------------------------------------------------- AI scan

/// What the AI scan reports as it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScanEvent {
    /// Phase `index` (of [`PHASES`]) started.
    Phase(usize),
    Stdout(String),
    /// What the agent prints on stderr: most CLIs report progress there.
    Stderr(String),
    Done(Vec<Domain>),
    Failed(String),
}

/// The AI scan's phases, in order.
pub const PHASES: [&str; 4] = [
    "read manifests",
    "list files",
    "group by ownership",
    "write domains",
];

/// The phase a stdout line shows the agent is in, if it says.
pub fn phase_of(line: &str) -> Option<usize> {
    let l = line.to_lowercase();
    if l.contains("\"domains\"") || l.contains("domains.json") || l.contains("writing") {
        Some(3)
    } else if l.contains("group") || l.contains("ownership") || l.contains("candidate") {
        Some(2)
    } else if l.contains("files") || l.contains(" ls ") || l.contains("find ") || l.contains("tree")
    {
        Some(1)
    } else if l.contains("manifest")
        || l.contains("cargo.toml")
        || l.contains("package.json")
        || l.contains("pnpm-workspace")
    {
        Some(0)
    } else {
        None
    }
}

/// The scan prompt: what the agent should do, and the exact output shape. `agents` (id,
/// name) are the ones allowed in the project: the agent may suggest routing rules for them.
pub fn scan_prompt(root: &Path, manifest: &ManifestScan, agents: &[(String, String)]) -> String {
    let candidates = manifest
        .domains
        .iter()
        .map(|d| format!("- {}: {}", d.name, d.globs.join(", ")))
        .collect::<Vec<_>>()
        .join("\n");
    let agent_list = agents
        .iter()
        .map(|(id, name)| format!("- {id} ({name})"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "Map the repository at {} into Domains: areas of code that one owner would plan and \
         change together (an API, a web app, billing, the database, infra). Read the \
         manifests, list the files, group by ownership and imports. Aim for 3 to 8 Domains; \
         every source file should fall in one. Do not change any file.\n\n\
         A quick manifest scan proposed:\n{}\n\n\
         Agents that may work here:\n{}\n\n\
         Answer with a single JSON object and nothing after it:\n\
         {{\"domains\": [{{\"name\": \"api\", \"globs\": [\"crates/api/**\", \"api/**\"]}}], \
         \"rules\": [{{\"when\": \"UI work in web\", \"agent\": \"<agent id>\", \"why\": \"what in \
         the repo suggests it\"}}]}}\n\
         Names are short, lowercase, hyphenated. Globs are relative to the repo root. Rules are \
         optional: suggest one only when something in the repo supports it, using the agent ids \
         above.",
        root.display(),
        if candidates.is_empty() {
            "(nothing)".into()
        } else {
            candidates
        },
        if agent_list.is_empty() {
            "(none yet)".into()
        } else {
            agent_list
        }
    )
}

/// The Domains in an agent's answer: the last JSON object with a `domains` list.
pub fn parse_ai_domains(output: &str, files: &[String]) -> Option<Vec<Domain>> {
    let bytes = output.as_bytes();
    let mut found: Option<Vec<Domain>> = None;
    for (start, _) in output.match_indices('{') {
        let mut depth = 0i32;
        let mut in_str = false;
        let mut esc = false;
        for (i, &b) in bytes[start..].iter().enumerate() {
            match b {
                _ if esc => esc = false,
                b'\\' if in_str => esc = true,
                b'"' => in_str = !in_str,
                b'{' if !in_str => depth += 1,
                b'}' if !in_str => {
                    depth -= 1;
                    if depth == 0 {
                        let candidate = &output[start..start + i + 1];
                        if let Ok(v) = serde_json::from_str::<Value>(candidate)
                            && let Some(list) = v["domains"].as_array()
                        {
                            let ds = domains_from_json(list, files);
                            if !ds.is_empty() {
                                found = Some(ds);
                            }
                        }
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    found
}

/// Routing rules the agent suggested, for agents in `agents` (id, name) only.
pub fn parse_ai_suggestions(
    output: &str,
    agents: &[(String, String)],
    by: &str,
) -> Vec<crate::model::RoutingRule> {
    let mut out = Vec::new();
    for (start, _) in output.match_indices("{\"domains\"") {
        let Some(v) = serde_json::Deserializer::from_str(&output[start..])
            .into_iter::<Value>()
            .next()
            .and_then(Result::ok)
        else {
            continue;
        };
        out = v["rules"]
            .as_array()
            .map(|rules| {
                rules
                    .iter()
                    .filter_map(|r| {
                        let when = r["when"].as_str()?.trim().to_string();
                        let wanted = r["agent"].as_str()?.trim().to_lowercase();
                        let (id, _) = agents.iter().find(|(id, name)| {
                            id.to_lowercase() == wanted || name.to_lowercase() == wanted
                        })?;
                        (!when.is_empty()).then(|| crate::model::RoutingRule {
                            when,
                            agent: id.clone(),
                            source: crate::model::RuleSource::Suggested {
                                by: by.to_string(),
                                why: r["why"].as_str().unwrap_or("").trim().to_string(),
                            },
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
    }
    out
}

fn domains_from_json(list: &[Value], files: &[String]) -> Vec<Domain> {
    let mut ds: Vec<Domain> = list
        .iter()
        .filter_map(|d| {
            let name = d["name"].as_str()?.trim().to_lowercase().replace(' ', "-");
            let globs: Vec<String> = match &d["globs"] {
                Value::Array(a) => a
                    .iter()
                    .filter_map(|g| g.as_str().map(str::to_string))
                    .collect(),
                Value::String(s) => parse_globs(s).ok()?,
                _ => d["glob"].as_str().and_then(|s| parse_globs(s).ok())?,
            };
            (!name.is_empty() && !globs.is_empty()).then(|| Domain {
                file_count: count_matching(files, &globs),
                name,
                globs,
                ..Default::default()
            })
        })
        .collect();
    dedupe_names(&mut ds);
    for (i, d) in ds.iter_mut().enumerate() {
        d.colour_slot = (i % crate::identity::DOMAIN_PALETTE.len()) as u8;
    }
    ds
}

/// Runs the AI scan: `cmd` is the agent's command with the scan prompt (the host builds
/// it from the agent's settings). Streams stdout, maps it to phases, and parses the
/// Domains from the answer.
pub fn ai_scan(
    cmd: Command,
    root: &Path,
    timeout: Duration,
    cancel: &Cancel,
    mut on: impl FnMut(ScanEvent),
) -> Result<Vec<Domain>, String> {
    let mut phase = 0usize;
    on(ScanEvent::Phase(0));
    let out = process::run_streams(cmd, timeout, cancel, |stream, line| {
        if let Some(p) = phase_of(line)
            && p > phase
        {
            phase = p;
            on(ScanEvent::Phase(p));
        }
        on(match stream {
            process::Stream::Stdout => ScanEvent::Stdout(line.to_string()),
            process::Stream::Stderr => ScanEvent::Stderr(line.to_string()),
        });
    })
    .map_err(|e| format!("Couldn't start the agent: {e}"))?;
    let result = match out.end {
        RunEnd::Cancelled => Err("Cancelled.".to_string()),
        RunEnd::TimedOut => Err(format!("No answer within {} s.", timeout.as_secs())),
        RunEnd::Exited { code } if code != Some(0) => {
            let why = out
                .stderr
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .chars()
                .take(160)
                .collect::<String>();
            Err(format!(
                "The agent exited with code {}{}",
                code.unwrap_or(-1),
                if why.is_empty() {
                    String::new()
                } else {
                    format!(" ({why})")
                }
            ))
        }
        _ => parse_ai_domains(&out.stdout, &files(root))
            .ok_or_else(|| "The agent's answer had no Domains in it.".to_string()),
    };
    match &result {
        Ok(ds) => on(ScanEvent::Done(ds.clone())),
        Err(e) => on(ScanEvent::Failed(e.clone())),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(root: &Path, rel: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "x").unwrap();
    }

    #[test]
    fn breaks_a_folder_into_its_children() {
        let files: Vec<String> = [
            "apps/web/a.ts",
            "apps/web/b/c.ts",
            "apps/api/x.rs",
            "apps/README.md",
            "lib/z.ts",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            break_up("apps/**", &files).unwrap(),
            [
                ("apps/web/**".to_string(), 2),
                ("apps/*".to_string(), 1),
                ("apps/api/**".to_string(), 1)
            ]
        );
        assert!(
            break_up("apps/web/b/**", &files).is_none(),
            "one child: nothing to cut"
        );
        assert!(break_up("apps/*.ts", &files).is_none());
        assert_eq!(break_up("**", &files).unwrap().len(), 2);
        // Two globs: the globs themselves are the pieces.
        let pieces = split_pieces(&["apps/**".into(), "lib/**".into()], &files);
        assert_eq!(
            pieces,
            [("apps/**".to_string(), 4), ("lib/**".to_string(), 1)]
        );
        assert_eq!(split_pieces(&["apps/**".into()], &files).len(), 3);
    }

    #[test]
    fn git_lists_what_it_does_not_ignore() {
        if real_git().is_none() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            std::process::Command::new(real_git().unwrap())
                .arg("-C")
                .arg(root)
                .args(args)
                .output()
                .unwrap()
        };
        git(&["init", "-q"]);
        std::fs::write(root.join(".gitignore"), "gen/\n").unwrap();
        touch(root, "src/a.rs");
        touch(root, "gen/big.js");
        touch(root, ".bellona/worktrees/x/file");
        let mut listed = files(root);
        listed.sort();
        assert_eq!(listed, [".gitignore", "src/a.rs"]);
    }

    #[test]
    fn globs() {
        assert!(glob_match("apps/web/**", "apps/web/src/main.ts"));
        assert!(glob_match("crates/*/src/**", "crates/api/src/lib.rs"));
        assert!(glob_match("**/*.pem", "a/b/key.pem"));
        assert!(glob_match(".env*", ".env.local"));
        assert!(!glob_match("apps/web/**", "apps/webby/x"));
        assert!(parse_globs("a/**, b/**").unwrap().len() == 2);
        assert!(parse_globs(" , ").is_err());
        assert!(parse_globs("/etc/**").is_err());
    }

    #[test]
    fn cargo_and_pnpm_workspaces_become_domains() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"crates/*\"]\n",
        )
        .unwrap();
        std::fs::write(
            root.join("pnpm-workspace.yaml"),
            "packages:\n  - 'apps/*'\n",
        )
        .unwrap();
        std::fs::write(root.join("package.json"), "{}").unwrap();
        touch(root, "crates/api/src/lib.rs");
        touch(root, "crates/api/Cargo.toml");
        touch(root, "crates/db/src/lib.rs");
        touch(root, "apps/web/src/main.ts");
        touch(root, "node_modules/x/index.js");
        let scan = manifest_scan(root);
        let names: Vec<&str> = scan.domains.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["api", "db", "web"]);
        assert_eq!(scan.domains[0].file_count, 2);
        assert_eq!(scan.domains[0].globs, ["crates/api/**"]);
        assert!(!scan.grouped);
        let hints = stack_hints(root);
        assert!(hints.contains(&"Rust + TS".to_string()));
        assert!(hints.contains(&"Cargo workspace".to_string()));
    }

    #[test]
    fn a_huge_monorepo_is_grouped_into_at_most_eight() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        for i in 0..20 {
            touch(root, &format!("packages/core-{i}/index.ts"));
        }
        for i in 0..12 {
            touch(root, &format!("services/svc{i}/main.go"));
        }
        for i in 0..6 {
            touch(root, &format!("apps/app{i}/main.ts"));
        }
        let scan = manifest_scan(root);
        assert_eq!(scan.packages.len(), 38);
        assert!(scan.grouped);
        assert!(scan.domains.len() <= MAX_GROUPS);
        let total: usize = scan.domains.iter().map(|d| d.file_count).sum();
        assert_eq!(total, 38);
    }

    #[test]
    fn a_plain_repo_gets_its_top_level_folders() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "src/main.py");
        touch(dir.path(), "tests/test_main.py");
        touch(dir.path(), "README.md");
        let scan = manifest_scan(dir.path());
        let names: Vec<&str> = scan.domains.iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["src", "tests"]);
    }

    #[test]
    fn existing_config_states() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(existing(dir.path()), ExistingState::None);
        std::fs::create_dir_all(dir.path().join(".bellona")).unwrap();
        std::fs::write(
            dir.path().join(".bellona/project.json"),
            "{\n \"domains\": [}\n",
        )
        .unwrap();
        assert!(matches!(
            existing(dir.path()),
            ExistingState::BrokenJson { line: 2, .. }
        ));
        let bak = move_aside(dir.path()).unwrap();
        assert!(bak.ends_with("project.json.bak"));
        std::fs::write(
            dir.path().join(".bellona/project.json"),
            r#"{"domains":[{},{}],"initial_provider":"codex"}"#,
        )
        .unwrap();
        assert_eq!(
            existing(dir.path()),
            ExistingState::Onboarded {
                domains: 2,
                default_agent: Some("codex".into())
            }
        );
    }

    #[test]
    fn ai_answers_are_parsed_from_noisy_output() {
        let files = vec![
            "crates/api/lib.rs".to_string(),
            "api/x.rs".into(),
            "apps/web/a.ts".into(),
        ];
        let out = "> reading Cargo.toml\n{\"note\": 1}\nHere you go:\n```json\n{\"domains\": [{\"name\": \"API\", \"globs\": [\"crates/api/**\", \"api/**\"]}, {\"name\": \"web\", \"glob\": \"apps/web/**\"}]}\n```\n";
        let ds = parse_ai_domains(out, &files).unwrap();
        assert_eq!(ds.len(), 2);
        assert_eq!(ds[0].name, "api");
        assert_eq!(ds[0].file_count, 2);
        assert_eq!(ds[1].globs, ["apps/web/**"]);
        assert_eq!(
            phase_of("> reading Cargo.toml, pnpm-workspace.yaml"),
            Some(0)
        );
        assert_eq!(phase_of("> grouping by ownership"), Some(2));
        let agents = vec![("codex".to_string(), "Codex CLI".to_string())];
        let with_rules = "{\"domains\":[{\"name\":\"web\",\"globs\":[\"apps/web/**\"]}],\"rules\":[{\"when\":\"UI work in web\",\"agent\":\"Codex CLI\",\"why\":\"TypeScript\"},{\"when\":\"x\",\"agent\":\"unknown\"}]}";
        let rules = parse_ai_suggestions(with_rules, &agents, "Codex CLI");
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].agent, "codex");
    }

    #[cfg(unix)]
    #[test]
    fn the_ai_scan_streams_phases_and_falls_back_on_failure() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "crates/api/lib.rs");
        let mut ok = Command::new("/bin/sh");
        ok.args([
            "-c",
            "echo '> reading Cargo.toml'; echo '> grouping by ownership'; echo '{\"domains\":[{\"name\":\"api\",\"globs\":[\"crates/api/**\"]}]}'",
        ]);
        let mut events = Vec::new();
        let ds = ai_scan(
            ok,
            dir.path(),
            Duration::from_secs(5),
            &Cancel::new(),
            |e| events.push(e),
        )
        .unwrap();
        assert_eq!(ds[0].file_count, 1);
        assert!(events.contains(&ScanEvent::Phase(2)));
        assert!(events.iter().any(|e| matches!(e, ScanEvent::Stdout(_))));
        let mut bad = Command::new("/bin/sh");
        bad.args(["-c", "echo 'context limit' >&2; exit 1"]);
        let err = ai_scan(
            bad,
            dir.path(),
            Duration::from_secs(5),
            &Cancel::new(),
            |_| {},
        )
        .unwrap_err();
        assert!(
            err.contains("code 1") && err.contains("context limit"),
            "{err}"
        );
    }
}
