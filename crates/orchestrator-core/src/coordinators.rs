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
        if scope.is_empty() {
            return Err("Say which folders it owns, such as services/payments/**.".into());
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
        Ok(())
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
    let root = glob_root(glob);
    let path = path.trim_matches('/');
    if root.is_empty() {
        return matches!(glob.trim(), "**" | "**/*" | "*");
    }
    path == root || path.starts_with(&format!("{root}/"))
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
    let here: Vec<&Coordinator> = s
        .coordinators
        .iter()
        .filter(|c| c.project == project)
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
    // 2. It owns a path the task mentions (the most specific claim wins).
    for p in &paths {
        let root = glob_root(p);
        let best = here
            .iter()
            .filter(|c| owns(c, root))
            .max_by_key(|c| claim(c, root));
        if let Some(c) = best {
            return Route::To(c, Reason::Path(root.to_string()));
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
    // 4. The folder the task is about: a path it mentions, else a folder it names.
    let folder = paths.first().map(|p| folder_glob(p, folders)).or_else(|| {
        folders
            .iter()
            .filter(|f| {
                let last = f.rsplit('/').next().unwrap_or(f).to_lowercase();
                last.len() >= 3 && !GENERIC.contains(&last.as_str()) && named(&last)
            })
            .min_by_key(|f| (f.matches('/').count(), f.len()))
            .map(|f| format!("{f}/**"))
    });
    if let Some(glob) = folder {
        let root = glob_root(&glob).to_string();
        if let Some(c) = here
            .iter()
            .filter(|c| owns(c, &root))
            .max_by_key(|c| claim(c, &root))
        {
            return Route::To(c, Reason::Path(root));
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
    match here.as_slice() {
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
    fn an_unowned_folder_gets_a_new_coordinator_and_nothing_at_all_asks() {
        let s = snapshot(vec![
            coordinator("api", &["api/**"]),
            coordinator("web", &["web/**"]),
        ]);
        let f = folders();
        let Route::Create(d) = route(&s, "shop", "Add refunds to the payments service", &f) else {
            panic!("expected a new coordinator");
        };
        assert_eq!(d.title, "payments");
        assert_eq!(d.scope, vec!["services/payments/**"]);
        assert_eq!(d.guards.created_by, Some(ActorKind::Orchestrator));
        assert!(d.validate(&s).is_ok());
        assert_eq!(route(&s, "shop", "Make it faster", &f), Route::Ask);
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
}
