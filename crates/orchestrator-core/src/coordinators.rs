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

/// The discovery coordinator for `project`, made the first time a task needs it. It
/// reads the whole project and writes none of it. Named for the project when another
/// project already has `discovery`.
pub fn discovery_draft(s: &Snapshot, project: &str) -> CoordinatorDraft {
    let taken = s.coordinators.iter().any(|c| c.id == DISCOVERY);
    CoordinatorDraft {
        project: project.to_string(),
        id: None,
        title: if taken {
            format!("Discovery {project}")
        } else {
            "Discovery".into()
        },
        scope: vec!["**".into()],
        agent: None,
        brief: "Look into what you're asked about (issues, the code, the browser) and \
                report back the work worth doing as a list of tasks. Never change files."
            .into(),
        guards: Guards {
            protected: vec!["**".into()],
            max_workers: Some(1),
            ..Guards::default()
        },
    }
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

/// `text` without where it asks to run ("… on devbox"), so the machine's name doesn't
/// steer which coordinator gets it.
pub fn without_environment(text: &str, name: &str) -> String {
    let n = name.trim().to_lowercase();
    if n.is_empty() {
        return text.to_string();
    }
    let mut out = text.to_string();
    for p in ["on", "in", "via", "using", "use", "at", "to", "onto"] {
        for said in [format!("{p} the {n}"), format!("{p} {n}")] {
            while let Some(at) = out.to_lowercase().find(&said) {
                // Lowercasing keeps byte offsets for ASCII names; skip anything else.
                if !out.is_char_boundary(at) || !out.is_char_boundary(at + said.len()) {
                    break;
                }
                out.replace_range(at..at + said.len(), "");
            }
        }
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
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
    /// The user sent it from the coordinator's own chat.
    Direct,
    /// The task asks to look into many things: discovery reports back what to do.
    Discovery,
    /// The task changes Bellona's own setup: the setup coordinator does that.
    Setup,
}

impl Reason {
    /// For the quest's dispatch event: "it owns services/payments".
    pub fn text(&self) -> String {
        match self {
            Self::Named => "the task names it".into(),
            Self::Path(p) => format!("it owns {p}"),
            Self::Keyword(k) => format!("the task is about {k}"),
            Self::Only => "it owns the whole project".into(),
            Self::Direct => "you sent it from its chat".into(),
            Self::Discovery => "it looks into things and reports back".into(),
            Self::Setup => "it changes Bellona's own setup".into(),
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

/// The orchestrator's answer to "make me a coordinator" when the request leaves out what
/// it needs (`missing`, from [`CoordinatorDraft::validate`]): it asks for the rest, with
/// an example from the project's own `folders`.
pub fn ask_for_missing(draft: &CoordinatorDraft, missing: &str, folders: &[String]) -> String {
    let example = folders
        .iter()
        .find(|f| f.contains('/'))
        .or(folders.first())
        .map(|f| {
            let glob = format!("{}/**", f.trim_end_matches('/'));
            format!(
                " For example: make a {} coordinator for {glob}.",
                name_for(&glob)
            )
        })
        .unwrap_or_default();
    let ask = if draft.title.trim().is_empty() && draft.scope.is_empty() {
        "Tell me its name and which folders it owns.".to_string()
    } else {
        missing.to_string()
    };
    format!(
        "I can make one. {ask}{example} Or use + New coordinator in the sidebar to fill it in yourself."
    )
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

/// A coordinator for the folder `path` (a reply such as `services/payments`), named after
/// it; `None` when `text` has no path in it.
pub fn draft_for_folder(project: &str, text: &str, folders: &[String]) -> Option<CoordinatorDraft> {
    let path = paths_in(text).into_iter().next().or_else(|| {
        let t = text.trim().trim_matches('`');
        (!t.is_empty() && !t.contains(char::is_whitespace) && check_glob(t).is_ok())
            .then(|| t.to_string())
    })?;
    let glob = folder_glob(&path, folders);
    let title = match name_for(&glob) {
        n if n.is_empty() => project.to_string(),
        n => n,
    };
    Some(CoordinatorDraft {
        project: project.into(),
        title,
        scope: vec![glob],
        guards: Guards {
            created_by: Some(ActorKind::User),
            ..Default::default()
        },
        ..Default::default()
    })
}

/// Renames `d` ("payments 2") until no coordinator has its id.
pub fn make_unique(s: &Snapshot, d: &mut CoordinatorDraft) {
    let base = d.title.clone();
    let mut n = 2;
    while d.id.is_none() && s.coordinators.iter().any(|c| c.id == slug(&d.title)) {
        d.title = format!("{base} {n}");
        n += 1;
    }
}

/// Whether `text` asks for a new coordinator ("create a coordinator…", "make a payments
/// coordinator…", "new coordinator for web/").
pub fn asks_for_one(text: &str) -> bool {
    let ws = words(text);
    let Some(at) = ws
        .iter()
        .position(|w| w == "coordinator" || w == "coordinators")
    else {
        return false;
    };
    const VERBS: &[&str] = &[
        "create", "make", "add", "new", "spin", "set", "start", "build",
    ];
    ws[..at].iter().any(|w| VERBS.contains(&w.as_str()))
}

/// Reads a request for a coordinator into a draft, or `None` when `text` doesn't ask for
/// one. The draft may still be incomplete; [`CoordinatorDraft::validate`] says what's
/// missing.
pub fn parse_request(
    s: &Snapshot,
    project: &str,
    text: &str,
    folders: &[String],
) -> Option<CoordinatorDraft> {
    if !asks_for_one(text) {
        return None;
    }
    let mut d = CoordinatorDraft {
        project: project.into(),
        guards: Guards {
            created_by: Some(ActorKind::User),
            ..Default::default()
        },
        ..Default::default()
    };
    // Standing instructions: everything after "brief:" (or "instructions:").
    let lower_all = text.to_ascii_lowercase();
    let (body, brief) = ["brief:", "instructions:", "rules:"]
        .iter()
        .find_map(|k| lower_all.find(k).map(|i| (i, k.len())))
        .map_or((text, ""), |(i, n)| (&text[..i], text[i + n..].trim()));
    d.brief = brief.to_string();

    let ws = words(body);
    // Its name: "called X" / "named X", else the word before "coordinator".
    let after = |key: &str| {
        let i = ws.iter().position(|w| w == key)?;
        ws.get(i + 1).cloned()
    };
    let before_coordinator = ws
        .iter()
        .position(|w| w == "coordinator")
        .and_then(|i| i.checked_sub(1))
        .map(|i| ws[i].clone())
        .filter(|w| {
            ![
                "a", "an", "the", "new", "one", "another", "create", "make", "add",
            ]
            .contains(&w.as_str())
        });
    if let Some(name) = after("called")
        .or_else(|| after("named"))
        .or(before_coordinator)
    {
        d.title = name;
    }

    // Clauses: what it owns, what it must not touch, what it skips.
    for clause in body
        .split([',', ';', '.', '\n'])
        .flat_map(|c| c.split(" and "))
    {
        let c = clause.to_lowercase();
        let paths: Vec<String> = paths_in(clause)
            .iter()
            .map(|p| folder_glob(p, folders))
            .collect();
        let protect = [
            "never touch",
            "never change",
            "never edit",
            "don't touch",
            "do not touch",
            "dont touch",
            "protect",
            "leave alone",
        ]
        .iter()
        .any(|k| c.contains(k));
        let exclude = ["except", "exclude", "but not", "skip", "not "]
            .iter()
            .any(|k| c.contains(k));
        if protect {
            // "never touch migrations": a folder named by its name.
            if paths.is_empty() {
                d.guards
                    .protected
                    .extend(named_folders(&c, folders).into_iter().take(1));
            } else {
                d.guards.protected.extend(paths);
            }
        } else if exclude {
            d.guards.exclude.extend(paths);
        } else {
            d.scope.extend(paths);
        }
        if let Some(n) = number_after(&c, '$') {
            d.guards.budget_usd = Some(n);
        } else if c.contains("budget")
            && let Some(n) = first_number(&c)
        {
            d.guards.budget_usd = Some(n);
        }
        if c.contains("worker")
            && let Some(n) = first_number(&c)
        {
            d.guards.max_workers = u8::try_from(n.min(32)).ok();
        }
        if c.contains("before merg") || c.contains("before it merg") {
            d.guards.ask_before_merge = true;
        }
    }
    // A scope from the name when no path was given ("a payments coordinator").
    if d.scope.is_empty() && !d.title.is_empty() {
        d.scope = named_folders(&d.title.to_lowercase(), folders);
        d.scope.truncate(1);
    }
    if d.title.is_empty()
        && let Some(g) = d.scope.first()
    {
        d.title = name_for(g);
    }
    let lower = body.to_lowercase();
    d.guards.autonomy_cap = if lower.contains("read-only") || lower.contains("read only") {
        Some(Autonomy::ReadOnlyPlan)
    } else if lower.contains("ask on write") || lower.contains("ask before writ") {
        Some(Autonomy::AskOnWrite)
    } else if lower.contains("auto-approve") || lower.contains("scoped auto") {
        Some(Autonomy::ScopedAutoApprove)
    } else if lower.contains("full access") {
        Some(Autonomy::FullAccess)
    } else {
        None
    };
    // An agent the user has onboarded, by its id ("use codex").
    let bws = words(body);
    d.agent = s
        .accounts
        .iter()
        .map(|a| a.agent.clone())
        .find(|agent| bws.iter().any(|w| w == agent));
    d.scope.dedup();
    Some(d)
}

/// The project folders whose own name is a word of `text`, shortest path first, as globs.
fn named_folders(text: &str, folders: &[String]) -> Vec<String> {
    let ws = words(text);
    let mut hits: Vec<&String> = folders
        .iter()
        .filter(|f| {
            let last = f.rsplit('/').next().unwrap_or(f).to_lowercase();
            last.len() >= 3 && ws.contains(&last)
        })
        .collect();
    hits.sort_by_key(|f| (f.matches('/').count(), f.len()));
    hits.into_iter().map(|f| format!("{f}/**")).collect()
}

fn first_number(text: &str) -> Option<u32> {
    text.split(|c: char| !c.is_ascii_digit())
        .find(|t| !t.is_empty())
        .and_then(|t| t.parse().ok())
}

fn number_after(text: &str, mark: char) -> Option<u32> {
    let i = text.find(mark)?;
    first_number(&text[i + 1..]).filter(|_| {
        text[i + 1..]
            .trim_start()
            .starts_with(|c: char| c.is_ascii_digit())
    })
}

#[cfg(test)]
mod tests {

    #[test]
    fn a_folder_split_between_coordinators_is_not_given_a_new_one() {
        let c = |id: &str, scope: &str| Coordinator {
            id: id.into(),
            title: id.into(),
            project: "p".into(),
            scope: vec![scope.into()],
            ..Default::default()
        };
        let s = Snapshot {
            coordinators: vec![
                c("web", "apps/web/public/**"),
                c("web-2", "apps/web/src/**"),
                c("api", "crates/api/**"),
            ],
            ..Default::default()
        };
        assert_eq!(
            route(&s, "p", "Fix the flaky login test in apps/web", &[]),
            Route::Ask
        );
        let s = Snapshot {
            coordinators: vec![c("web-2", "apps/web/src/**"), c("api", "crates/api/**")],
            ..Default::default()
        };
        assert!(matches!(
            route(&s, "p", "Tidy apps/web", &[]),
            Route::To(to, _) if to.id == "web-2"
        ));
    }

    #[test]
    fn a_ticket_link_suggests_the_coordinators_it_is_about() {
        let c = |id: &str, scope: &str| Coordinator {
            id: id.into(),
            title: id.into(),
            project: "p".into(),
            scope: vec![scope.into()],
            ..Default::default()
        };
        let s = Snapshot {
            coordinators: vec![
                c("billing", "services/billing/**"),
                c("api-keys", "services/api-keys/**"),
                c("auth-session", "apps/auth/**"),
                c("web", "apps/web/**"),
            ],
            ..Default::default()
        };
        let task = "https://linear.app/acme/issue/SEC-1/validate-api-key-lifecycle-after-logout \
                    need you help with this, what is the issue here";
        let ids: Vec<&str> = suggest(&s, "p", task, 5)
            .iter()
            .map(|c| c.id.as_str())
            .collect();
        assert_eq!(ids, vec!["api-keys"]);
        // Filler words alone suggest nothing.
        assert!(suggest(&s, "p", "need you help with this issue", 5).is_empty());
        // Another project's coordinators aren't offered.
        assert!(suggest(&s, "q", task, 5).is_empty());
    }

    use super::*;

    fn coordinator(id: &str, scope: &[&str]) -> Coordinator {
        Coordinator {
            id: id.into(),
            title: id.into(),
            project: "shop".into(),
            scope: scope.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        }
    }

    fn snapshot(coordinators: Vec<Coordinator>) -> Snapshot {
        Snapshot {
            coordinators,
            accounts: vec![AgentAccount {
                id: "codex-work".into(),
                agent: "codex".into(),
                label: "work".into(),
                window_pct: 0,
                window_hours: 5,
                resets_at: 0,
            }],
            ..Default::default()
        }
    }

    fn folders() -> Vec<String> {
        [
            "services",
            "services/payments",
            "services/payments/migrations",
            "services/search",
            "web",
            "web/src",
            "docs",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect()
    }

    #[test]
    fn slugs_and_glob_roots() {
        assert_eq!(slug("  Payments API! "), "payments-api");
        assert_eq!(glob_root("services/payments/**"), "services/payments");
        assert_eq!(glob_root("src/**/*.rs"), "src");
        assert_eq!(glob_root("**"), "");
        assert_eq!(glob_root("web/"), "web");
    }

    #[test]
    fn a_task_goes_to_the_coordinator_it_names_then_the_one_owning_its_path() {
        let mut web = coordinator("web", &["web/**"]);
        web.guards.exclude = vec!["web/vendor/**".into()];
        let s = snapshot(vec![coordinator("api", &["api/**"]), web]);
        let f = folders();
        assert_eq!(
            route(&s, "shop", "api: add rate limits", &f),
            Route::To(&s.coordinators[0], Reason::Named)
        );
        assert_eq!(
            route(&s, "shop", "Fix the button in `web/src/app.tsx`", &f),
            Route::To(&s.coordinators[1], Reason::Path("web/src/app.tsx".into()))
        );
        // A folder it took out of its scope isn't its.
        assert!(matches!(
            route(&s, "shop", "bump web/vendor/lib.js", &f),
            Route::Create(_)
        ));
    }

    #[test]
    fn an_unowned_path_gets_a_new_coordinator_and_nothing_at_all_asks() {
        let s = snapshot(vec![
            coordinator("api", &["api/**"]),
            coordinator("web", &["web/**"]),
        ]);
        let f = folders();
        let Route::Create(d) = route(&s, "shop", "Add refunds in services/payments/refund.rs", &f)
        else {
            panic!("expected a new coordinator");
        };
        assert_eq!(d.title, "payments");
        assert_eq!(d.scope, vec!["services/payments/**"]);
        assert_eq!(d.guards.created_by, Some(ActorKind::Orchestrator));
        assert!(d.validate(&s).is_ok());
        assert_eq!(route(&s, "shop", "Make it faster", &f), Route::Ask);
    }

    #[test]
    fn the_setup_coordinator_is_valid_and_never_takes_ordinary_work() {
        let s = snapshot(vec![coordinator("web", &["web/**"])]);
        let d = setup_draft(&s, "shop");
        assert!(d.validate(&s).is_ok(), "{:?}", d.validate(&s));
        assert_eq!((d.id().as_str(), d.title.as_str()), ("setup", "Bellona"));
        let mut setup = coordinator("setup", &[".bellona/**"]);
        setup.project = "other".into();
        let taken = snapshot(vec![setup]);
        let d = setup_draft(&taken, "shop");
        assert_eq!(d.id(), "setup-shop");
        assert!(is_setup_id(&d.id()));
        let mut setup = coordinator("setup", &[".bellona/**"]);
        setup.guards.protected = vec!["**".into()];
        let s = snapshot(vec![setup]);
        // Not "the only coordinator": a project with just it gets one for all of it.
        assert!(matches!(
            route(&s, "shop", "Make it faster", &[]),
            Route::Create(_)
        ));
    }

    #[test]
    fn a_coordinator_can_run_its_workers_on_a_machine_that_is_set_up() {
        let mut s = snapshot(vec![coordinator("web", &["web/**"])]);
        s.environments = vec![
            RunEnvironment {
                id: "e1".into(),
                name: "sso-dev".into(),
                kind: RunEnvironmentKind::Ssh,
            },
            RunEnvironment {
                id: "e2".into(),
                name: "cloud".into(),
                kind: RunEnvironmentKind::Cloud,
            },
        ];
        let mut d = CoordinatorDraft {
            project: "shop".into(),
            title: "sso".into(),
            ..Default::default()
        };
        d.guards.keywords = vec!["sso".into()];
        d.guards.environment = Some("SSO-Dev".into());
        assert!(d.validate(&s).is_ok(), "{:?}", d.validate(&s));
        d.guards.environment = Some("nope".into());
        let e = d.validate(&s).unwrap_err();
        assert!(
            e.contains("no environment called nope") && e.contains("sso-dev"),
            "{e}"
        );
        d.guards.environment = Some("cloud".into());
        assert!(d.validate(&s).unwrap_err().contains("cloud yet"));
    }

    #[test]
    fn a_coordinator_can_own_a_topic_instead_of_folders() {
        let s = snapshot(vec![coordinator("web", &["web/**"])]);
        let mut d = CoordinatorDraft {
            project: "shop".into(),
            title: "sso".into(),
            ..Default::default()
        };
        assert!(d.validate(&s).is_err(), "neither folders nor words");
        d.guards.keywords = vec!["sso".into(), "saml".into()];
        assert!(d.validate(&s).is_ok());
        let mut sso = coordinator("sso", &[]);
        sso.guards.keywords = vec!["sso".into(), "saml".into()];
        assert!(is_topic(&sso));
        assert_eq!(area(&sso), "tasks about sso, saml");
        let s = snapshot(vec![coordinator("web", &["web/**"]), sso]);
        // Its words send work to it; it owns no files.
        assert!(matches!(
            route(&s, "shop", "Fix the SAML login redirect", &[]),
            Route::To(c, Reason::Keyword(_)) if c.id == "sso"
        ));
        assert!(!owns(&s.coordinators[1], "web/login.ts"));
    }

    #[test]
    fn a_word_that_is_a_folders_name_asks_instead_of_creating() {
        // "sso" is scripts/sso's name, but SSO work isn't that folder's: the user says.
        let s = snapshot(vec![
            coordinator("api", &["api/**"]),
            coordinator("web", &["web/**"]),
        ]);
        let f = folders();
        let task = "Add refunds to the payments service";
        assert_eq!(route(&s, "shop", task, &f), Route::Ask);
        // The Inbox offers it as a choice.
        assert_eq!(
            named_folder(task, &f).as_deref(),
            Some("services/payments/**")
        );
        assert_eq!(named_folder("Fix services/payments/x.rs", &f), None);
    }

    #[test]
    fn keywords_and_the_folder_name_route_too() {
        let mut pay = coordinator("billing", &["services/payments/**"]);
        pay.guards.keywords = vec!["stripe".into()];
        let s = snapshot(vec![coordinator("api", &["api/**"]), pay]);
        let f = folders();
        assert_eq!(
            route(&s, "shop", "Upgrade the Stripe SDK", &f),
            Route::To(&s.coordinators[1], Reason::Keyword("stripe".into()))
        );
        assert_eq!(
            route(&s, "shop", "payments are slow", &f),
            Route::To(&s.coordinators[1], Reason::Keyword("payments".into()))
        );
    }

    #[test]
    fn an_empty_project_gets_one_coordinator_for_all_of_it() {
        let s = snapshot(vec![]);
        let Route::Create(d) = route(&s, "shop", "Make it faster", &[]) else {
            panic!("expected a new coordinator");
        };
        assert_eq!(
            (d.title.as_str(), d.scope.clone()),
            ("shop", vec!["**".into()])
        );
    }

    #[test]
    fn a_request_in_words_becomes_a_draft() {
        let s = snapshot(vec![coordinator("api", &["api/**"])]);
        let d = parse_request(
            &s,
            "shop",
            "Create a coordinator called payments for services/payments, never touch \
             services/payments/migrations, skip services/payments/fixtures, $20 budget, at \
             most 2 workers, ask before merging, use codex. Brief: keep the public API stable.",
            &folders(),
        )
        .unwrap();
        assert_eq!(d.title, "payments");
        assert_eq!(d.scope, vec!["services/payments/**"]);
        assert_eq!(d.guards.protected, vec!["services/payments/migrations/**"]);
        assert_eq!(d.guards.exclude, vec!["services/payments/fixtures/**"]);
        assert_eq!(d.guards.budget_usd, Some(20));
        assert_eq!(d.guards.max_workers, Some(2));
        assert!(d.guards.ask_before_merge);
        assert_eq!(d.agent.as_deref(), Some("codex"));
        assert_eq!(d.brief, "keep the public API stable.");
        assert_eq!(d.guards.created_by, Some(ActorKind::User));
        assert!(d.validate(&s).is_ok());

        // The name alone finds its folder; a protected folder by its name too.
        let d = parse_request(
            &s,
            "shop",
            "make a payments coordinator, never touch migrations",
            &folders(),
        )
        .unwrap();
        assert_eq!(d.scope, vec!["services/payments/**"]);
        assert_eq!(d.guards.protected, vec!["services/payments/migrations/**"]);

        assert!(
            parse_request(&s, "shop", "Ask the api coordinator to fix it", &folders()).is_none()
        );
    }

    #[test]
    fn a_folder_in_a_reply_becomes_a_draft_with_a_free_name() {
        let s = snapshot(vec![coordinator("payments", &["api/payments/**"])]);
        let mut d = draft_for_folder("shop", "services/payments", &folders()).unwrap();
        assert_eq!(d.scope, vec!["services/payments/**"]);
        make_unique(&s, &mut d);
        assert_eq!(d.title, "payments 2");
        assert!(d.validate(&s).is_ok());
        assert!(draft_for_folder("shop", "no idea, you pick", &folders()).is_none());
    }

    #[test]
    fn drafts_say_what_is_missing() {
        let s = snapshot(vec![coordinator("api", &["api/**"])]);
        let mut d = CoordinatorDraft {
            project: "shop".into(),
            title: "API".into(),
            scope: vec!["api/**".into()],
            ..Default::default()
        };
        assert!(d.validate(&s).unwrap_err().contains("already"));
        d.title = "Jobs".into();
        d.scope = vec!["/etc/**".into()];
        assert!(d.validate(&s).unwrap_err().contains("relative"));
        d.scope = vec!["../x/**".into()];
        assert!(d.validate(&s).unwrap_err().contains("outside"));
        d.scope.clear();
        assert!(d.validate(&s).unwrap_err().contains("folders"));
    }

    #[test]
    fn top_level_globs_dont_own_the_whole_project() {
        assert!(covers("**", ""));
        assert!(covers("**/*", "apps/web"));
        assert!(!covers("*", ""));
        assert!(covers("*", "README.md"));
        assert!(!covers("*", "apps/web"));
        assert!(covers(".*", ".gitignore"));
        assert!(!covers(".*", "README.md"));
        assert!(covers("_tmp_*/**", "_tmp_x/a.rs"));
        assert!(!covers("_tmp_*/**", "apps/x"));
        assert!(covers("packages/billing-*/**", "packages/billing-core/src"));
        // A coordinator with root files among its globs isn't the project's catch-all.
        let mut s = Snapshot::default();
        for (id, scope) in [
            ("shared-core", vec!["packages/common/**", "*", ".*"]),
            ("billing", vec!["billing/**"]),
        ] {
            s.coordinators.push(Coordinator {
                id: id.into(),
                title: id.into(),
                project: "p".into(),
                scope: scope.into_iter().map(String::from).collect(),
                ..Default::default()
            });
        }
        assert_eq!(
            route(&s, "p", "Look into the flaky deploys", &[]),
            Route::Ask
        );
    }

    #[test]
    fn a_task_says_where_it_runs() {
        let env = |id: &str, kind| RunEnvironment {
            id: id.into(),
            name: id.into(),
            kind,
        };
        let mut s = Snapshot {
            environments: vec![
                env("local", RunEnvironmentKind::Local),
                env("mobile-app", RunEnvironmentKind::Ssh),
                env("anit-cloud-dev", RunEnvironmentKind::Ssh),
            ],
            ..Default::default()
        };
        assert_eq!(
            pick_environment(&s, "Fix the login form"),
            EnvironmentPick::Default
        );
        // Mentioned, not asked for.
        assert_eq!(
            pick_environment(&s, "Fix the mobile-app login screen"),
            EnvironmentPick::Default
        );
        assert!(matches!(
            pick_environment(&s, "Fix the login screen, use mobile-app for it"),
            EnvironmentPick::To(e) if e.id == "mobile-app"
        ));
        assert!(matches!(
            pick_environment(&s, "Run the e2e suite on anit-cloud-dev"),
            EnvironmentPick::To(e) if e.id == "anit-cloud-dev"
        ));
        assert!(matches!(
            pick_environment(&s, "do this big refactor over ssh"),
            EnvironmentPick::Ask(v) if v.len() == 2
        ));
        assert!(matches!(
            pick_environment(&s, "run it in the cloud"),
            EnvironmentPick::Missing(m) if m.contains("No cloud environment")
        ));
        assert_eq!(
            without_environment("Run the mobile e2e suite on Mobile-App now", "mobile-app"),
            "Run the mobile e2e suite now"
        );
        s.environments.truncate(2);
        assert!(matches!(
            pick_environment(&s, "do this big refactor over ssh"),
            EnvironmentPick::To(e) if e.id == "mobile-app"
        ));
    }

    #[test]
    fn asks_for_what_a_coordinator_request_left_out() {
        let draft = CoordinatorDraft::default();
        let folders = vec!["apps".to_string(), "services/payments".to_string()];
        let reply = ask_for_missing(&draft, "Give it a name.", &folders);
        assert!(reply.contains("its name and which folders it owns"));
        assert!(reply.contains("make a payments coordinator for services/payments/**"));
        let named = CoordinatorDraft {
            title: "sso".into(),
            ..Default::default()
        };
        let reply = ask_for_missing(&named, "Say which folders it owns.", &[]);
        assert!(reply.starts_with("I can make one. Say which folders it owns."));
    }

    #[test]
    fn a_bare_request_for_a_coordinator_names_nothing() {
        let s = Snapshot::default();
        let folders = vec!["apps/web".to_string(), "services/payments".to_string()];
        let d = parse_request(&s, "p", "can you create a coordinator for me?", &folders)
            .expect("asks for one");
        assert_eq!((d.title.as_str(), d.scope.len()), ("", 0), "{d:?}");
        assert!(d.validate(&s).is_err());
    }
}
