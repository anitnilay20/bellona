//! Creating coordinators and routing tasks to them.
//!
//! - [`CoordinatorDraft`] is what the New coordinator form, the orchestrator's
//!   `create_coordinator` tool and a request typed to the orchestrator all produce, and
//!   what [`crate::runtime::Runtime::save_coordinator`] takes.
//! - [`route`] picks the coordinator a task goes to: the one it names, the one that owns a
//!   path it mentions, or one of its keywords. When no coordinator owns the folder the
//!   task is about, it drafts one for it ([`Route::Create`]); when nothing says where the
//!   task belongs, it asks ([`Route::Ask`]).
//! - [`parse_request`] reads "make a payments coordinator for services/payments, never
//!   touch migrations, $20 budget" into a draft.
//!
//! Paths are relative to the project's folder. The host passes the project's folders
//! (a few levels deep) so routing can tell which one a task is about.

use crate::model::*;

/// A coordinator to create or change.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoordinatorDraft {
    pub project: ProjectId,
    /// The coordinator being changed; `None` for a new one (its id comes from the title).
    pub id: Option<CoordinatorId>,
    pub title: String,
    /// The folders it owns, as globs (`services/payments/**`).
    pub scope: Vec<String>,
    /// The agent its workers run; `None`: the project's routing decides.
    pub agent: Option<AgentId>,
    /// Standing instructions for every worker it starts.
    pub brief: String,
    pub guards: Guards,
}

impl CoordinatorDraft {
    /// A draft to edit `c`.
    pub fn of(c: &Coordinator) -> Self {
        Self {
            project: c.project.clone(),
            id: Some(c.id.clone()),
            title: c.title.clone(),
            scope: c.scope.clone(),
            agent: c.guards.agent.clone(),
            brief: c.memory.brief.clone(),
            guards: c.guards.clone(),
        }
    }

    /// Its id: the one it has, else one made from its title.
    pub fn id(&self) -> CoordinatorId {
        self.id.clone().unwrap_or_else(|| slug(&self.title))
    }

    /// What's wrong with it, in words for the user; `Ok` when it can be saved.
    pub fn validate(&self, s: &Snapshot) -> Result<(), String> {
        if self.project.trim().is_empty() {
            return Err("Pick the project it works in.".into());
        }
        if self.title.trim().is_empty() || slug(&self.title).is_empty() {
            return Err("Give it a name.".into());
        }
        let scope: Vec<&String> = self.scope.iter().filter(|g| !g.trim().is_empty()).collect();
        // Folders, or a topic: work that isn't one folder (SSO, onboarding) is found by
        // its words.
        if scope.is_empty() && self.guards.keywords.iter().all(|k| k.trim().is_empty()) {
            return Err(
                "Say which folders it owns (such as services/payments/**), or what it's about \
                 (words such as sso, saml) for work that isn't one folder."
                    .into(),
            );
        }
        for g in scope
            .into_iter()
            .chain(&self.guards.exclude)
            .chain(&self.guards.protected)
        {
            check_glob(g)?;
        }
        if self.id.is_none() {
            let id = self.id();
            if s.coordinators.iter().any(|c| c.id == id) {
                return Err(format!(
                    "There is already a coordinator called {id}. Pick another name."
                ));
            }
        }
        if self.guards.max_workers == Some(0) {
            return Err("Let it run at least one worker.".into());
        }
        if let Some(name) = self
            .guards
            .environment
            .as_deref()
            .map(str::trim)
            .filter(|e| !e.is_empty())
        {
            match find_environment(s, name) {
                None => {
                    return Err(format!(
                        "There's no environment called {name}. Add it first (Settings → \
                         Environments), or pick one of: {}.",
                        s.environments
                            .iter()
                            .map(|e| e.name.as_str())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ));
                }
                Some(e) if e.kind == RunEnvironmentKind::Cloud => {
                    return Err(
                        "Workers can't run in the cloud yet: their changes have to come back \
                         here for review. Pick this computer or an SSH machine."
                            .into(),
                    );
                }
                Some(_) => {}
            }
        }
        Ok(())
    }
}

/// The coordinator that looks into things and reports back instead of changing code:
/// "look at all my open issues and see what can be done" goes to it, and the orchestrator
/// hands out what it finds.
pub const DISCOVERY: &str = "discovery";

/// Whether `id` is a discovery coordinator (`discovery`, or `discovery-<project>` when
/// another project's took the plain name).
pub fn is_discovery_id(id: &str) -> bool {
    id == DISCOVERY || id.starts_with("discovery-")
}

/// The coordinator that changes Bellona's own setup for a project: its coordinators,
/// the machines workers run on, and its settings. The orchestrator and the other
/// coordinators only answer and route; asking for such a change starts its worker,
/// which has the Command Center's tools that make it.
pub const SETUP: &str = "setup";

/// Whether `id` is a setup coordinator (`setup`, or `setup-<project>` when another
/// project's took the plain name).
pub fn is_setup_id(id: &str) -> bool {
    id == SETUP || id.starts_with("setup-")
}

/// The name every project's setup coordinator goes by.
pub const SETUP_TITLE: &str = "Bellona";

/// The setup coordinator for `project`, which every project has: Bellona-specific work
/// (its coordinators, the machines workers run on) goes to it. It owns Bellona's own
/// folder in the project and runs one worker at a time. Its id stays `setup` (or
/// `setup-<project>` when another project's took that), whatever its name.
pub fn setup_draft(s: &Snapshot, project: &str) -> CoordinatorDraft {
    let taken = s
        .coordinators
        .iter()
        .any(|c| c.id == SETUP && c.project != project);
    CoordinatorDraft {
        project: project.to_string(),
        id: Some(if taken {
            format!("{SETUP}-{}", slug(project))
        } else {
            SETUP.into()
        }),
        title: SETUP_TITLE.into(),
        scope: vec![".bellona/**".into()],
        agent: None,
        brief: "Change Bellona's own setup when the user asks: its coordinators and the \
                machines workers run on. Use Bellona's tools for it, never by editing \
                Bellona's files."
            .into(),
        guards: Guards {
            // It changes Bellona through its tools. No protected paths: Bellona applies
            // those to every tool call, its own included. Its folders are Bellona's own,
            // so writing anywhere else asks the user.
            max_workers: Some(1),
            ..Guards::default()
        },
    }
}

/// The environment called `name` (or with that id), ignoring case.
pub fn find_environment<'a>(s: &'a Snapshot, name: &str) -> Option<&'a RunEnvironment> {
    let name = name.trim();
    s.environments
        .iter()
        .find(|e| e.id == name || e.name.trim().eq_ignore_ascii_case(name))
}

/// Where a task asks to run.
#[derive(Clone, Debug, PartialEq)]
pub enum EnvironmentPick<'a> {
    /// It doesn't say: where its coordinator's workers usually run.
    Default,
    To(&'a RunEnvironment),
    /// "On SSH" with several set up: which one.
    Ask(Vec<&'a RunEnvironment>),
    /// It asks for a kind that isn't set up; the words say what to do.
    Missing(String),
}

/// Where `text` asks its worker to run: an environment it names ("on anit-dev"), a kind
/// ("over ssh", "in the cloud"), or [`EnvironmentPick::Default`].
pub fn pick_environment<'a>(s: &'a Snapshot, text: &str) -> EnvironmentPick<'a> {
    let lower = text.to_lowercase();
    // A name counts where the task says to run there ("on devbox", "use gpu-box"), not
    // where it's only mentioned ("fix the mobile-app login").
    let named = |name: &str| {
        let n = name.trim().to_lowercase();
        n.len() >= 2
            && ["on", "in", "via", "using", "use", "at", "to", "onto"]
                .iter()
                .flat_map(|p| [format!("{p} {n}"), format!("{p} the {n}")])
                .any(|said| {
                    lower.match_indices(&said).any(|(at, m)| {
                        let before = lower[..at].chars().next_back();
                        let after = lower[at + m.len()..].chars().next();
                        !before.is_some_and(char::is_alphanumeric)
                            && !after.is_some_and(|c| c.is_alphanumeric() || c == '-' || c == '_')
                    })
                })
    };
    if let Some(e) = s
        .environments
        .iter()
        .filter(|e| e.kind != RunEnvironmentKind::Local)
        .find(|e| named(&e.name) || named(&e.id))
    {
        return EnvironmentPick::To(e);
    }
    let asks = |phrases: &[&str]| phrases.iter().any(|p| lower.contains(p));
    let kind = if asks(&[
        "in the cloud",
        "on the cloud",
        "on cloud",
        "cloud env",
        "to the cloud",
    ]) {
        RunEnvironmentKind::Cloud
    } else if asks(&[
        "over ssh",
        "on ssh",
        "via ssh",
        "ssh env",
        "ssh machine",
        "ssh box",
        "ssh host",
        "remote machine",
        "remote box",
        "remote host",
        "on a remote",
    ]) {
        RunEnvironmentKind::Ssh
    } else {
        return EnvironmentPick::Default;
    };
    let fits: Vec<&RunEnvironment> = s.environments.iter().filter(|e| e.kind == kind).collect();
    match fits.as_slice() {
        [one] => EnvironmentPick::To(one),
        [] => EnvironmentPick::Missing(format!(
            "No {} environment is set up. Add one in Settings → Environments, then send \
             the task again.",
            kind.label()
        )),
        _ => EnvironmentPick::Ask(fits),
    }
}

/// A coordinator id from a name: lowercase words joined by `-`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_alphanumeric() {
            out.extend(ch.to_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// A glob relative to the project, or why not.
fn check_glob(glob: &str) -> Result<(), String> {
    let g = glob.trim();
    if g.is_empty() {
        return Ok(());
    }
    if g.starts_with('/') || g.starts_with('~') || g.contains(':') {
        return Err(format!(
            "`{g}` should be relative to the project's folder, such as src/**."
        ));
    }
    if g.split('/').any(|part| part == "..") {
        return Err(format!("`{g}` reaches outside the project."));
    }
    let balanced = |open: char, close: char| {
        g.chars().filter(|c| *c == open).count() == g.chars().filter(|c| *c == close).count()
    };
    if !balanced('[', ']') || !balanced('{', '}') {
        return Err(format!("`{g}` isn't a glob Bellona can read."));
    }
    Ok(())
}

/// The folder part of a glob, before its first wildcard (`services/payments/**` →
/// `services/payments`); `""` for one that matches anywhere.
pub fn glob_root(glob: &str) -> &str {
    let g = glob.trim().trim_start_matches("./");
    let wild = g.find(['*', '?', '[', '{']).unwrap_or(g.len());
    let head = &g[..wild];
    match head.rfind('/') {
        Some(i) if wild < g.len() => &head[..i],
        _ if wild < g.len() => "",
        _ => head.trim_end_matches('/'),
    }
}

/// Whether `path` is under `glob`'s folder (or is the file it names). Good enough to
/// route a task; the merge gate checks the real glob.
fn covers(glob: &str, path: &str) -> bool {
    let glob = glob.trim().trim_start_matches("./");
    let root = glob_root(glob);
    let path = path.trim_matches('/');
    if root.is_empty() {
        // Only `**` owns the whole project. A wildcard in the first folder (`*`, `.*`,
        // `_tmp_*/**`) owns what that folder pattern matches: `*` is the files at the top.
        if glob.starts_with("**") {
            return true;
        }
        let (first, rest) = glob.split_once('/').unwrap_or((glob, ""));
        let (head, tail) = path.split_once('/').unwrap_or((path, ""));
        return !path.is_empty()
            && wildcard(first, head)
            && (if rest.is_empty() {
                tail.is_empty()
            } else {
                true
            });
    }
    path == root || path.starts_with(&format!("{root}/"))
}

/// `*` and `?` matching within one path segment.
fn wildcard(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    // Positions to resume from after the last `*`.
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// What `c` is called on the map and its cards: its id, except the setup coordinator,
/// which goes by its name (Bellona).
pub fn display_name(c: &Coordinator) -> &str {
    if is_setup_id(&c.id) { &c.title } else { &c.id }
}

/// What `c` looks after, in words: its folders, else the topic its words name ("tasks
/// about sso, saml").
pub fn area(c: &Coordinator) -> String {
    let folders: Vec<&str> = c
        .scope
        .iter()
        .map(|g| g.trim())
        .filter(|g| !g.is_empty())
        .collect();
    match (folders.is_empty(), c.guards.keywords.is_empty()) {
        (false, _) => folders.join(", "),
        (true, false) => format!("tasks about {}", c.guards.keywords.join(", ")),
        (true, true) => "nothing yet".into(),
    }
}

/// Whether `c` looks after a topic rather than folders.
pub fn is_topic(c: &Coordinator) -> bool {
    c.scope.iter().all(|g| g.trim().is_empty())
}

/// Whether `c` owns `path`: inside its scope and not taken out of it.
pub fn owns(c: &Coordinator, path: &str) -> bool {
    c.scope.iter().any(|g| covers(g, path))
        && !c
            .guards
            .exclude
            .iter()
            .chain(&c.guards.protected)
            .any(|g| covers(g, path))
}

/// Coordinators that own folders inside `root` (`apps/web` split into `apps/web/src/**` and
/// `apps/web/tests/**`): the one, or ask between several. `None` when none do, so a new
/// coordinator isn't made for a folder that's already looked after.
fn split_folder<'a>(here: &[&'a Coordinator], root: &str) -> Option<Route<'a>> {
    let root = root.trim_end_matches('/');
    if root.is_empty() {
        return None;
    }
    let inside: Vec<&&Coordinator> = here
        .iter()
        .filter(|c| {
            c.scope.iter().any(|g| {
                let r = glob_root(g).trim_end_matches('/');
                r.strip_prefix(root)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        })
        .collect();
    match inside.as_slice() {
        [] => None,
        [only] => Some(Route::To(only, Reason::Path(root.to_string()))),
        _ => Some(Route::Ask),
    }
}

/// How specific `c`'s claim on `path` is: the length of its longest scope root that covers
/// it.
fn claim(c: &Coordinator, path: &str) -> usize {
    c.scope
        .iter()
        .filter(|g| covers(g, path))
        .map(|g| glob_root(g).len())
        .max()
        .unwrap_or(0)
}

/// Folder names too generic to route on.
const GENERIC: &[&str] = &[
    "src", "lib", "libs", "app", "apps", "crates", "packages", "services", "pkg", "cmd",
    "internal", "test", "tests", "docs", "scripts", "bin", "main", "core", "common", "shared",
    "utils", "util", "config", "assets", "public", "build", "dist", "target", "vendor", "the",
    "and", "for", "new", "add", "fix",
];

/// Why a task goes to a coordinator.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reason {
    /// The task names it.
    Named,
    /// It owns a path the task mentions, or the folder the task is about.
    Path(String),
    /// The task uses one of its words.
    Keyword(String),
    /// It's the project's only coordinator, or owns all of it.
    Only,
}

impl Reason {
    /// For the quest's dispatch event: "it owns services/payments".
    pub fn text(&self) -> String {
        match self {
            Self::Named => "the task names it".into(),
            Self::Path(p) => format!("it owns {p}"),
            Self::Keyword(k) => format!("the task is about {k}"),
            Self::Only => "it owns the whole project".into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Route<'a> {
    To(&'a Coordinator, Reason),
    /// No coordinator owns the folder the task is about: this one would.
    Create(Box<CoordinatorDraft>),
    /// Nothing says where the task belongs.
    Ask,
}

/// The words of `text`, lowercased.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|ch: char| !ch.is_alphanumeric() && ch != '-' && ch != '_')
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// Path-like tokens in `text` (`services/payments/charge.rs`, `web/`), without quotes or
/// trailing punctuation.
pub fn paths_in(text: &str) -> Vec<String> {
    text.split_whitespace()
        .map(|t| {
            t.trim_matches(|c: char| {
                matches!(
                    c,
                    '`' | '"' | '\'' | '(' | ')' | ',' | ';' | ':' | '.' | '!' | '?'
                )
            })
        })
        .filter(|t| t.contains('/') && !t.contains("://") && !t.starts_with('@'))
        .map(|t| t.trim_start_matches("./").to_string())
        .filter(|t| !t.is_empty() && check_glob(t).is_ok())
        .collect()
}

/// `path` as a folder glob: a folder becomes `folder/**`, a file its folder's.
fn folder_glob(path: &str, folders: &[String]) -> String {
    let p = path.trim_end_matches('/');
    if p.contains(['*', '?', '[', '{']) {
        return p.to_string();
    }
    let last = p.rsplit('/').next().unwrap_or(p);
    let is_file = !folders.iter().any(|f| f == p) && last.contains('.');
    let dir = if is_file {
        p.rsplit_once('/').map_or("", |(d, _)| d)
    } else {
        p
    };
    if dir.is_empty() {
        "**".into()
    } else {
        format!("{dir}/**")
    }
}

/// A name for a coordinator of `glob`'s folder: its last part (`services/payments/**` →
/// `payments`).
fn name_for(glob: &str) -> String {
    glob_root(glob)
        .rsplit('/')
        .find(|p| !p.is_empty())
        .unwrap_or("")
        .to_string()
}

/// The coordinator a task in `project` goes to (see the module docs). `folders` are the
/// project's folders, relative and a few levels deep.
pub fn route<'a>(s: &'a Snapshot, project: &str, text: &str, folders: &[String]) -> Route<'a> {
    // Discovery owns no work of its own: it only takes the tasks sent to it as such.
    let here: Vec<&Coordinator> = s
        .coordinators
        .iter()
        .filter(|c| c.project == project && !is_discovery_id(&c.id) && !is_setup_id(&c.id))
        .collect();
    let paths = paths_in(text);
    // Words outside the paths: `web/vendor/lib.js` doesn't name the web coordinator.
    let prose: String = text
        .split_whitespace()
        .filter(|t| !t.contains('/'))
        .collect::<Vec<_>>()
        .join(" ");
    let lower = prose.to_lowercase();
    let ws = words(&prose);
    let named = |name: &str| {
        let name = name.trim().to_lowercase();
        !name.is_empty()
            && if name.contains(' ') {
                lower.contains(&name)
            } else {
                ws.contains(&name)
            }
    };
    // 1. The task names it.
    if let Some(c) = here.iter().find(|c| named(&c.title) || named(&c.id)) {
        return Route::To(c, Reason::Named);
    }
    // 2. It owns a path the task mentions (the most specific claim wins). A folder split
    //    between coordinators under it goes to the one there, or asks which.
    for p in &paths {
        let root = glob_root(p);
        let best = here
            .iter()
            .filter(|c| owns(c, root))
            .max_by_key(|c| claim(c, root));
        if let Some(c) = best {
            return Route::To(c, Reason::Path(root.to_string()));
        }
        if let Some(route) = split_folder(&here, root) {
            return route;
        }
    }
    // 3. One of its words: its keywords, or its folder's own name.
    for c in &here {
        let own = c
            .scope
            .iter()
            .map(|g| name_for(g))
            .filter(|n| n.len() >= 3 && !GENERIC.contains(&n.to_lowercase().as_str()));
        if let Some(k) = c
            .guards
            .keywords
            .iter()
            .cloned()
            .chain(own)
            .find(|k| named(k))
        {
            return Route::To(c, Reason::Keyword(k));
        }
    }
    // 4. The folder the task is about: a path it mentions, else a folder it names. Only
    //    a path makes a new coordinator: a word that happens to be a folder's name
    //    ("sso" for scripts/sso) may be about something else entirely, so with no owner
    //    it falls through and the user says.
    let path_folder = paths.first().map(|p| folder_glob(p, folders));
    let from_path = path_folder.is_some();
    let folder = path_folder.or_else(|| named_folder(text, folders));
    if let Some(glob) = folder {
        let root = glob_root(&glob).to_string();
        if let Some(c) = here
            .iter()
            .filter(|c| owns(c, &root))
            .max_by_key(|c| claim(c, &root))
        {
            return Route::To(c, Reason::Path(root));
        }
        if let Some(route) = split_folder(&here, &root) {
            return route;
        }
        if !from_path {
            return fallback(&here, project);
        }
        let title = match name_for(&glob) {
            n if n.is_empty() => project.to_string(),
            n => n,
        };
        return Route::Create(Box::new(CoordinatorDraft {
            project: project.into(),
            title,
            scope: vec![glob],
            guards: Guards {
                created_by: Some(ActorKind::Orchestrator),
                ..Default::default()
            },
            ..Default::default()
        }));
    }
    // 5. The only coordinator, or one that owns the whole project.
    fallback(&here, project)
}

/// The folder whose own name is a word of `text` (`scripts/sso` for "sso work"), as a
/// glob: the shallowest when several match. Paths in the text don't count.
pub fn named_folder(text: &str, folders: &[String]) -> Option<String> {
    let prose: String = text
        .split_whitespace()
        .filter(|t| !t.contains('/'))
        .collect::<Vec<_>>()
        .join(" ");
    let ws = words(&prose);
    folders
        .iter()
        .filter(|f| {
            let last = f.rsplit('/').next().unwrap_or(f).to_lowercase();
            last.len() >= 3 && !GENERIC.contains(&last.as_str()) && ws.contains(&last)
        })
        .min_by_key(|f| (f.matches('/').count(), f.len()))
        .map(|f| format!("{f}/**"))
}

/// Where a task that names no coordinator and no path goes: the only coordinator, one
/// that owns the whole project, a new one for the whole project when there are none,
/// else the user says.
fn fallback<'a>(here: &[&'a Coordinator], project: &str) -> Route<'a> {
    match here {
        [only] => Route::To(only, Reason::Only),
        [] => Route::Create(Box::new(CoordinatorDraft {
            project: project.into(),
            title: project.into(),
            scope: vec!["**".into()],
            guards: Guards {
                created_by: Some(ActorKind::Orchestrator),
                ..Default::default()
            },
            ..Default::default()
        })),
        many => many
            .iter()
            .find(|c| c.scope.iter().any(|g| covers(g, "")))
            .map_or(Route::Ask, |c| Route::To(c, Reason::Only)),
    }
}

/// Words too common in task text to suggest a coordinator on.
const FILLER: &[&str] = &[
    "about", "after", "before", "need", "needs", "help", "with", "this", "that", "what", "when",
    "where", "which", "issue", "issues", "here", "lets", "let", "get", "got", "fixed", "make",
    "please", "you", "your", "our", "from", "into", "https", "http", "www", "com", "app", "issue",
    "critical", "high", "low", "bug", "task", "ticket", "linear", "github", "jira", "pull",
];

/// Up to `n` of `project`'s coordinators a task that names none of them may still be
/// about, best first: those sharing the most words with it, links included
/// (`…/validate-api-key-lifecycle` counts `api` and `key`). None when nothing matches.
pub fn suggest<'a>(s: &'a Snapshot, project: &str, text: &str, n: usize) -> Vec<&'a Coordinator> {
    let keep = |w: &&str| w.len() >= 3 && !GENERIC.contains(w) && !FILLER.contains(w);
    let lower = text.to_lowercase();
    let task: std::collections::BTreeSet<&str> = lower
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(keep)
        .collect();
    let mut scored: Vec<(usize, &Coordinator)> = s
        .coordinators
        .iter()
        .filter(|c| c.project == project)
        .filter_map(|c| {
            let own = format!(
                "{} {} {} {}",
                c.title,
                c.id,
                c.scope
                    .iter()
                    .map(|g| glob_root(g))
                    .collect::<Vec<_>>()
                    .join(" "),
                c.guards.keywords.join(" ")
            )
            .to_lowercase();
            let own: std::collections::BTreeSet<&str> = own
                .split(|ch: char| !ch.is_alphanumeric())
                .filter(keep)
                .collect();
            let hits = own.iter().filter(|w| task.contains(*w)).count();
            (hits > 0).then_some((hits, c))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.cmp(&b.1.title)));
    scored.into_iter().take(n).map(|(_, c)| c).collect()
}

#[cfg(test)]
mod tests;
