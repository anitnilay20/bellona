//! The project being set up: a draft, kept in personal settings (never in the repo) and
//! keyed by its folder, with the git remote to find it again after a move. Edits to its
//! Domains, routing and safety are plain functions here.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::identity::DOMAIN_PALETTE;
use crate::model::{
    AgentId, Autonomy, Domain, ProjectDraft, RoutingRule, RuleSource, ScanState, Timestamp,
};
use crate::scan;

// -------------------------------------------------------------------------- store

/// Drafts on disk (`<config>/onboarding/drafts.json`).
#[derive(Clone, Debug)]
pub struct DraftStore {
    path: PathBuf,
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    drafts: Vec<ProjectDraft>,
}

impl DraftStore {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The store under Bellona's config folder.
    pub fn in_config(config_root: &Path) -> Self {
        Self::new(config_root.join("onboarding").join("drafts.json"))
    }

    pub fn all(&self) -> Vec<ProjectDraft> {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|raw| serde_json::from_str::<File>(&raw).ok())
            .map(|f| f.drafts)
            .unwrap_or_default()
    }

    /// The newest draft (the resumed Welcome offers it).
    pub fn latest(&self) -> Option<ProjectDraft> {
        self.all().into_iter().max_by_key(|d| d.updated_at)
    }

    /// The draft for `path`, else one with the same git remote (the folder moved).
    pub fn find(&self, path: &Path, remote: Option<&str>) -> Option<ProjectDraft> {
        let all = self.all();
        all.iter()
            .find(|d| d.key.path == path)
            .or_else(|| {
                remote.and_then(|r| all.iter().find(|d| d.key.remote.as_deref() == Some(r)))
            })
            .cloned()
            .map(|mut d| {
                d.key.path = path.to_path_buf();
                d
            })
    }

    /// Saves (replacing the draft with the same folder or remote).
    pub fn save(&self, draft: &ProjectDraft, now: Timestamp) -> std::io::Result<()> {
        let mut all = self.all();
        all.retain(|d| !same(d, draft));
        let mut draft = draft.clone();
        draft.updated_at = now;
        all.push(draft);
        self.write(all)
    }

    pub fn remove(&self, draft: &ProjectDraft) -> std::io::Result<()> {
        let mut all = self.all();
        all.retain(|d| !same(d, draft));
        self.write(all)
    }

    fn write(&self, drafts: Vec<ProjectDraft>) -> std::io::Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let raw = serde_json::to_string_pretty(&File { drafts })?;
        let tmp = self.path.with_extension("json.tmp");
        std::fs::write(&tmp, raw)?;
        std::fs::rename(tmp, &self.path)
    }
}

fn same(a: &ProjectDraft, b: &ProjectDraft) -> bool {
    a.key.path == b.key.path || (a.key.remote.is_some() && a.key.remote == b.key.remote)
}

// ------------------------------------------------------------------------ domains

/// The lowest Domain palette slot not in use.
fn free_slot(domains: &[Domain]) -> u8 {
    (0..DOMAIN_PALETTE.len() as u8)
        .find(|s| !domains.iter().any(|d| d.colour_slot == *s))
        .unwrap_or((domains.len() % DOMAIN_PALETTE.len()) as u8)
}

/// Sets the Domains from a scan. An AI scan replaces them only if the user hasn't edited
/// them; otherwise it returns how many differ, for "scan finished · n changes".
pub fn apply_scan(draft: &mut ProjectDraft, domains: Vec<Domain>, ai: bool) -> Option<usize> {
    if ai && draft.domains_edited {
        return Some(changes(&draft.domains, &domains));
    }
    draft.domains = domains;
    if !ai {
        draft.domains_edited = false;
    }
    None
}

/// How many Domains differ between two lists (by name and globs).
pub fn changes(a: &[Domain], b: &[Domain]) -> usize {
    let key = |d: &Domain| (d.name.clone(), d.globs.clone());
    let only_a = a
        .iter()
        .filter(|d| !b.iter().any(|x| key(x) == key(d)))
        .count();
    let only_b = b
        .iter()
        .filter(|d| !a.iter().any(|x| key(x) == key(d)))
        .count();
    only_a.max(only_b)
}

pub fn rename_domain(draft: &mut ProjectDraft, ix: usize, name: &str) {
    let name = name.trim().to_lowercase().replace(char::is_whitespace, "-");
    if let Some(d) = draft.domains.get_mut(ix)
        && !name.is_empty()
        && d.name != name
    {
        d.name = name;
        draft.domains_edited = true;
    }
}

/// Sets a Domain's globs from the comma-separated field; recounts its files.
pub fn set_globs(
    draft: &mut ProjectDraft,
    ix: usize,
    raw: &str,
    files: &[String],
) -> Result<(), String> {
    let globs = scan::parse_globs(raw)?;
    if let Some(d) = draft.domains.get_mut(ix)
        && d.globs != globs
    {
        d.file_count = scan::count_matching(files, &globs);
        d.globs = globs;
        draft.domains_edited = true;
    }
    Ok(())
}

/// Merges the selected Domains (two or more) into one at the first one's place: names
/// joined with `-`, globs concatenated, counts summed.
pub fn merge_domains(draft: &mut ProjectDraft, selected: &[usize]) -> bool {
    let mut ix: Vec<usize> = selected
        .iter()
        .copied()
        .filter(|i| *i < draft.domains.len())
        .collect();
    ix.sort_unstable();
    ix.dedup();
    if ix.len() < 2 {
        return false;
    }
    let first = draft.domains[ix[0]].clone();
    let merged = Domain {
        name: ix
            .iter()
            .map(|i| draft.domains[*i].name.as_str())
            .collect::<Vec<_>>()
            .join("-"),
        globs: ix
            .iter()
            .flat_map(|i| draft.domains[*i].globs.clone())
            .fold(Vec::new(), |mut acc, g| {
                if !acc.contains(&g) {
                    acc.push(g);
                }
                acc
            }),
        file_count: ix.iter().map(|i| draft.domains[*i].file_count).sum(),
        ..first
    };
    for i in ix.iter().rev() {
        draft.domains.remove(*i);
    }
    draft.domains.insert(ix[0], merged);
    draft.domains_edited = true;
    true
}

/// Splits Domain `ix` in two. `pieces` replace its globs (see [`scan::split_pieces`]);
/// the ones in `moved` go to a new Domain named `name` right after it, the rest stay. The
/// original keeps its name, so its Coordinator and that Coordinator's history stay; the
/// new one copies its limits. Returns the new Domain's index.
pub fn split_domain(
    draft: &mut ProjectDraft,
    ix: usize,
    pieces: &[String],
    moved: &[String],
    name: &str,
    files: &[String],
) -> Result<usize, String> {
    let name = name.trim().to_lowercase().replace(char::is_whitespace, "-");
    let original = draft.domains.get(ix).ok_or("That Domain is gone.")?.clone();
    if name.is_empty() {
        return Err("Name the new Domain.".into());
    }
    if draft.domains.iter().any(|d| d.name == name) {
        return Err(format!("There's already a Domain called {name}."));
    }
    let (go, stay): (Vec<String>, Vec<String>) =
        pieces.iter().cloned().partition(|p| moved.contains(p));
    if go.is_empty() {
        return Err("Pick what moves to the new Domain.".into());
    }
    if stay.is_empty() {
        return Err(format!(
            "Leave something with {}; to move all of it, rename it instead.",
            original.name
        ));
    }
    let colour_slot = free_slot(&draft.domains);
    let new = Domain {
        name,
        file_count: scan::count_matching(files, &go),
        globs: go,
        colour_slot,
        ..original.clone()
    };
    let d = &mut draft.domains[ix];
    d.file_count = scan::count_matching(files, &stay);
    d.globs = stay;
    draft.domains.insert(ix + 1, new);
    draft.domains_edited = true;
    Ok(ix + 1)
}

/// Adds `new-domain` (`path/**`, no files).
pub fn add_domain(draft: &mut ProjectDraft) {
    let mut name = "new-domain".to_string();
    let mut n = 2;
    while draft.domains.iter().any(|d| d.name == name) {
        name = format!("new-domain-{n}");
        n += 1;
    }
    let colour_slot = free_slot(&draft.domains);
    draft.domains.push(Domain {
        name,
        globs: vec!["path/**".into()],
        file_count: 0,
        colour_slot,
        ..Default::default()
    });
    draft.domains_edited = true;
}

/// Removes a Domain; its files simply have no Coordinator (the Orchestrator keeps them).
pub fn remove_domain(draft: &mut ProjectDraft, ix: usize) {
    if ix < draft.domains.len() {
        draft.domains.remove(ix);
        draft.domains_edited = true;
    }
}

// ------------------------------------------------------------------------ routing

/// Allows or disallows an agent. A disallowed default falls back to the first allowed
/// agent that may be one.
pub fn set_allowed(
    draft: &mut ProjectDraft,
    agent: &str,
    allowed: bool,
    can_be_default: impl Fn(&str) -> bool,
) {
    draft.allowed_agents.retain(|a| a != agent);
    if allowed {
        draft.allowed_agents.push(agent.to_string());
    } else {
        draft.rules.retain(|r| r.agent != agent);
        if draft.default_agent.as_deref() == Some(agent) {
            draft.default_agent = draft
                .allowed_agents
                .iter()
                .find(|a| can_be_default(a))
                .cloned();
        }
    }
}

/// Makes `agent` the default, if it may be one (it must chat and run workers, and be
/// verified) and is allowed.
pub fn set_default(draft: &mut ProjectDraft, agent: &str, eligible: bool) -> bool {
    if !eligible {
        return false;
    }
    if !draft.allowed_agents.iter().any(|a| a == agent) {
        draft.allowed_agents.push(agent.to_string());
    }
    draft.default_agent = Some(agent.to_string());
    true
}

pub fn add_rule(draft: &mut ProjectDraft, when: &str, agent: &str) -> bool {
    let when = when.trim();
    if when.is_empty() || agent.is_empty() {
        return false;
    }
    draft.rules.push(RoutingRule {
        when: when.to_string(),
        agent: agent.to_string(),
        source: RuleSource::User,
    });
    true
}

pub fn remove_rule(draft: &mut ProjectDraft, ix: usize) {
    if ix < draft.rules.len() {
        draft.rules.remove(ix);
    }
}

/// Accepts a suggestion: it becomes a rule (still marked as suggested, with its reason).
pub fn accept_suggestion(draft: &mut ProjectDraft, ix: usize) {
    if ix < draft.suggestions.len() {
        let s = draft.suggestions.remove(ix);
        draft.rules.push(s);
    }
}

pub fn dismiss_suggestion(draft: &mut ProjectDraft, ix: usize) {
    if ix < draft.suggestions.len() {
        draft.suggestions.remove(ix);
    }
}

pub fn accept_all(draft: &mut ProjectDraft) {
    let all = std::mem::take(&mut draft.suggestions);
    draft.rules.extend(all);
}

// ------------------------------------------------------------------------- safety

/// Protected paths suggested for this repo: secrets always, then what's there of CI,
/// migrations and production infra.
pub fn suggest_protected(root: &Path) -> Vec<String> {
    let mut out = vec!["**/.env*".to_string(), "**/*.pem".to_string()];
    for (dir, glob) in [
        (".github/workflows", ".github/workflows/**"),
        ("migrations", "migrations/**"),
        ("db/migrations", "db/migrations/**"),
        ("infra/prod", "infra/prod/**"),
        ("terraform/prod", "terraform/prod/**"),
    ] {
        if root.join(dir).is_dir() {
            out.push(glob.to_string());
        }
    }
    out
}

/// Suggested per-Domain overrides: data and infra start read-only and ask before merge;
/// money and auth ask before writing. Only Domains with no override yet change.
pub fn suggest_overrides(domains: &mut [Domain]) {
    for d in domains {
        if d.autonomy_override.is_some() {
            continue;
        }
        let n = d.name.as_str();
        let any = |words: &[&str]| words.iter().any(|w| n.contains(w));
        if any(&["db", "migration", "infra", "deploy", "terraform", "ops"]) {
            d.autonomy_override = Some(Autonomy::ReadOnlyPlan);
            d.ask_before_merge = true;
        } else if any(&["billing", "payment", "ledger", "auth", "security"]) {
            d.autonomy_override = Some(Autonomy::AskOnWrite);
            d.ask_before_merge = true;
        }
    }
}

/// Text for the autonomy levels' explanation.
pub fn autonomy_explainer(level: Autonomy) -> &'static str {
    match level {
        Autonomy::ReadOnlyPlan => {
            "Agents read and propose; every write and shell command asks you. Slowest, safest."
        }
        Autonomy::AskOnWrite => {
            "Agents edit inside their worktree after you approve the plan; shell commands and \
             anything outside the Domain ask you."
        }
        Autonomy::ScopedAutoApprove => {
            "Recommended. Agents write and run tests inside their Domain without asking. \
             Protected paths, merges and anything outside the Domain still ask."
        }
        Autonomy::FullAccess => {
            "No questions except protected paths and merges. Only for repos you can throw away."
        }
    }
}

// ------------------------------------------------------------------------ helpers

/// Whether the draft may move past its current step.
pub fn can_continue(draft: &ProjectDraft) -> Result<(), &'static str> {
    use crate::model::{ExistingState, ProjectStep};
    match draft.step {
        ProjectStep::Folder => match draft.folder.as_ref().map(|f| &f.existing) {
            None => Err("Choose a folder to continue"),
            Some(ExistingState::BrokenJson { .. }) => {
                Err("Fix or move aside .bellona/project.json to continue")
            }
            Some(ExistingState::Onboarded { .. }) => {
                Err("Open the existing project or re-configure it")
            }
            Some(ExistingState::None) => Ok(()),
        },
        ProjectStep::Domains if draft.domains.is_empty() => Err("Add at least one Domain"),
        _ => Ok(()),
    }
}

/// The agents a rule or default refers to that aren't allowed any more.
pub fn dangling_agents(draft: &ProjectDraft) -> Vec<AgentId> {
    let mut out: Vec<AgentId> = draft
        .rules
        .iter()
        .map(|r| r.agent.clone())
        .chain(draft.default_agent.clone())
        .filter(|a| !draft.allowed_agents.contains(a))
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The scan's state in a word, for the sidebar.
pub fn scan_label(draft: &ProjectDraft) -> String {
    match &draft.scan {
        ScanState::NotRun => String::new(),
        ScanState::Running { .. } => "scanning".into(),
        ScanState::Done { .. } | ScanState::FellBack { .. } => draft.domains.len().to_string(),
        ScanState::Failed { .. } => "add by hand".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    #[test]
    fn merging_api_and_db_sums_and_keeps_the_first_place() {
        let mut d = fixtures::draft();
        let before = d.domains.len();
        let api = d.domains.iter().position(|x| x.name == "api").unwrap();
        let db = d.domains.iter().position(|x| x.name == "db").unwrap();
        let files = d.domains[api].file_count + d.domains[db].file_count;
        assert!(merge_domains(&mut d, &[db, api]));
        assert_eq!(d.domains.len(), before - 1);
        assert_eq!(d.domains[api].name, "api-db");
        assert_eq!(d.domains[api].file_count, files);
        assert!(d.domains_edited);
        assert!(!merge_domains(&mut d, &[0]));
    }

    #[test]
    fn an_ai_scan_does_not_replace_edited_domains() {
        let mut d = fixtures::draft();
        rename_domain(&mut d, 0, "API Server");
        assert_eq!(d.domains[0].name, "api-server");
        let mut fresh = fixtures::domains();
        fresh.pop();
        let pending = apply_scan(&mut d, fresh.clone(), true);
        assert_eq!(pending, Some(2));
        assert_eq!(d.domains[0].name, "api-server");
        let mut clean = fixtures::draft();
        assert_eq!(apply_scan(&mut clean, fresh.clone(), true), None);
        assert_eq!(clean.domains.len(), fresh.len());
    }

    #[test]
    fn splitting_keeps_the_original_and_its_name() {
        let mut d = fixtures::draft();
        d.domains[0].globs = vec!["apps/**".into()];
        d.domains[0].cap_override = Some(7);
        let name = d.domains[0].name.clone();
        let files: Vec<String> = ["apps/web/a.ts", "apps/web/b.ts", "apps/api/x.rs"]
            .map(String::from)
            .to_vec();
        let pieces: Vec<String> = scan::split_pieces(&d.domains[0].globs, &files)
            .into_iter()
            .map(|(g, _)| g)
            .collect();
        assert_eq!(pieces, ["apps/web/**", "apps/api/**"]);
        let moved = vec!["apps/api/**".to_string()];
        assert!(split_domain(&mut d, 0, &pieces, &[], "x", &files).is_err());
        assert!(split_domain(&mut d, 0, &pieces, &pieces, "x", &files).is_err());
        assert!(split_domain(&mut d, 0, &pieces, &moved, &name, &files).is_err());
        let before = d.domains.len();
        let ix = split_domain(&mut d, 0, &pieces, &moved, "API Gateway", &files).unwrap();
        assert_eq!((ix, d.domains.len()), (1, before + 1));
        assert_eq!(d.domains[0].name, name);
        assert_eq!(d.domains[0].globs, ["apps/web/**"]);
        assert_eq!(d.domains[0].file_count, 2);
        assert_eq!(d.domains[1].name, "api-gateway");
        assert_eq!(d.domains[1].globs, ["apps/api/**"]);
        assert_eq!(d.domains[1].file_count, 1);
        assert_eq!(d.domains[1].cap_override, Some(7));
        assert_ne!(d.domains[1].colour_slot, d.domains[0].colour_slot);
        assert!(d.domains_edited);
    }

    #[test]
    fn add_and_remove() {
        let mut d = fixtures::draft();
        add_domain(&mut d);
        add_domain(&mut d);
        let names: Vec<&str> = d
            .domains
            .iter()
            .rev()
            .take(2)
            .map(|x| x.name.as_str())
            .collect();
        assert_eq!(names, ["new-domain-2", "new-domain"]);
        let n = d.domains.len();
        remove_domain(&mut d, n - 1);
        assert_eq!(d.domains.len(), n - 1);
        let files = vec!["apps/web/a.ts".to_string()];
        assert!(set_globs(&mut d, 0, "apps/web/**", &files).is_ok());
        assert_eq!(d.domains[0].file_count, 1);
        assert!(set_globs(&mut d, 0, " ", &files).is_err());
    }

    #[test]
    fn default_rules() {
        let mut d = fixtures::draft();
        d.allowed_agents = vec!["codex".into(), "claude".into()];
        assert!(!set_default(&mut d, "coderabbit", false));
        assert!(set_default(&mut d, "claude", true));
        add_rule(&mut d, "Small fixes", "codex");
        set_allowed(&mut d, "claude", false, |a| a == "codex");
        assert_eq!(d.default_agent.as_deref(), Some("codex"));
        set_allowed(&mut d, "codex", false, |_| false);
        assert!(d.rules.is_empty());
        assert_eq!(d.default_agent, None);
    }

    #[test]
    fn drafts_resume_by_folder_or_remote() {
        let dir = tempfile::tempdir().unwrap();
        let store = DraftStore::in_config(dir.path());
        let mut d = fixtures::draft();
        d.key.remote = Some("git@example.com:acme/shop.git".into());
        store.save(&d, 10).unwrap();
        assert_eq!(store.find(&d.key.path, None).unwrap().name, d.name);
        let moved = store
            .find(
                Path::new("/elsewhere/shop"),
                Some("git@example.com:acme/shop.git"),
            )
            .unwrap();
        assert_eq!(moved.key.path, PathBuf::from("/elsewhere/shop"));
        store.save(&moved, 20).unwrap();
        assert_eq!(store.all().len(), 1);
        assert_eq!(store.latest().unwrap().updated_at, 20);
        store.remove(&moved).unwrap();
        assert!(store.all().is_empty());
    }

    #[test]
    fn suggested_overrides() {
        let mut ds = fixtures::domains();
        suggest_overrides(&mut ds);
        let get = |n: &str| ds.iter().find(|d| d.name == n).unwrap().clone();
        assert_eq!(get("db").autonomy_override, Some(Autonomy::ReadOnlyPlan));
        assert_eq!(get("billing").autonomy_override, Some(Autonomy::AskOnWrite));
        assert_eq!(get("web").autonomy_override, None);
    }
}
