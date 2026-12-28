//! The words the shared components show, computed once so every screen says the same
//! thing (health line, digest, waiting-item card, quest card, coordinator node and unit,
//! context header, rule row). Times are shown as `HH:MM` UTC; the host can format
//! [`UnixSecs`] itself where local time matters.

use crate::derive::{Emote, Token, effective_status};
use crate::model::*;

/// `s` cut to at most `max` characters, ending in "…" when cut.
pub fn clip(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let cut: String = s.chars().take(max.saturating_sub(1)).collect();
    format!("{}…", cut.trim_end())
}

/// A waiting item's question on one line: its first line, with `…` when there's more
/// (a multi-line shell command, say).
pub fn question_title(question: &str) -> String {
    let question = question.trim();
    let mut lines = question.lines();
    let first = lines.next().unwrap_or_default().trim_end();
    if lines.next().is_some() {
        format!("{first} …")
    } else {
        first.to_string()
    }
}

/// The whole question, when it's longer than its [`question_title`].
pub fn question_detail(question: &str) -> Option<&str> {
    let question = question.trim();
    question.contains('\n').then_some(question)
}

/// An agent's display name (`"claude"` → `"Claude"`); unknown ids are shown as given.
pub fn agent_name(agent: &str) -> &str {
    match agent {
        "claude" => "Claude",
        "codex" => "Codex",
        "gemini" => "Gemini",
        "coderabbit" => "CodeRabbit",
        other => other,
    }
}

/// `"09:40"`.
/// The user's offset from UTC in seconds, which [`clock`] shows times in. The host sets it
/// once; until then times are UTC.
static UTC_OFFSET: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Sets the offset [`clock`] uses (the host reads it from the system).
pub fn set_utc_offset(secs: i64) {
    UTC_OFFSET.store(secs, std::sync::atomic::Ordering::Relaxed);
}

/// A line an agent wrote, for the feed: a UI directive some agents print for their own
/// app (`::browser-complete{title="Checked the settings"}`) reads as its title.
pub fn agent_line(text: &str) -> String {
    text.lines()
        .map(|l| directive_title(l).unwrap_or_else(|| l.to_string()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn directive_title(line: &str) -> Option<String> {
    let rest = line.trim().strip_prefix("::")?;
    let open = rest.find('{')?;
    let name = &rest[..open];
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return None;
    }
    let body = rest[open + 1..].strip_suffix('}')?;
    let title = body
        .find("title=\"")
        .map(|at| &body[at + 7..])
        .and_then(|t| t.find('"').map(|end| t[..end].to_string()))
        .unwrap_or_else(|| name.replace(['-', '_'], " "));
    Some(title)
}

/// `text` as plain words for a one-line preview: an agent's directives read as their
/// titles, and markdown's `**`, `__` and backticks are dropped.
pub fn plain(text: &str) -> String {
    agent_line(text)
        .replace("**", "")
        .replace("__", "")
        .replace('`', "")
}

/// Which day `at` falls on in the user's time (days since 1970), to tell today from
/// yesterday.
pub fn local_day(at: UnixSecs) -> i64 {
    (at + UTC_OFFSET.load(std::sync::atomic::Ordering::Relaxed)).div_euclid(86_400)
}

/// A chat's day separator: "Today", "Yesterday", else the month and day ("Dec 23").
pub fn day_label(at: UnixSecs, now: UnixSecs) -> String {
    let day = local_day(at);
    match local_day(now) - day {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => {
            // Days since 1970 to a civil date (Howard Hinnant's days_from_civil, reversed).
            let z = day + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let d = doy - (153 * mp + 2) / 5 + 1;
            let m = if mp < 10 { mp + 3 } else { mp - 9 };
            const MONTHS: [&str; 12] = [
                "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
            ];
            format!("{} {d}", MONTHS[(m - 1) as usize])
        }
    }
}

pub fn clock(at: UnixSecs) -> String {
    let secs = (at + UTC_OFFSET.load(std::sync::atomic::Ordering::Relaxed)).rem_euclid(86_400);
    format!("{:02}:{:02}", secs / 3600, secs % 3600 / 60)
}

/// `"14 min"`, `"2 h 5 min"`.
pub fn minutes(secs: i64) -> String {
    let m = (secs.max(0) + 59) / 60;
    if m < 60 {
        format!("{m} min")
    } else if m % 60 == 0 {
        format!("{} h", m / 60)
    } else {
        format!("{} h {} min", m / 60, m % 60)
    }
}

/// `"412 MB"`, `"1.2 GB"`.
pub fn bytes(n: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    let mb = n as f64 / MB;
    if mb >= 1024.0 {
        format!("{:.1} GB", mb / 1024.0)
    } else if mb >= 1.0 {
        format!("{mb:.0} MB")
    } else {
        format!("{} KB", n.div_ceil(1024))
    }
}

/// The position of a stage on the 7-pip track, 0–6.
pub fn stage_index(stage: Stage) -> usize {
    if stage == Stage::Closed {
        return Stage::ALL.len() - 1;
    }
    Stage::ALL.iter().position(|s| *s == stage).unwrap_or(0)
}

// ------------------------------------------------------------------------ digest

/// `Since you left (09:40) · 4 PRs merged · 2 new questions · 1 CI failure`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Digest {
    pub since: UnixSecs,
    pub merged: usize,
    pub questions: usize,
    pub ci_failures: usize,
    /// Every event after `since`, counted or not.
    pub events: usize,
}

impl Digest {
    pub fn is_empty(&self) -> bool {
        self.events == 0
    }

    pub fn text(&self) -> String {
        let plural =
            |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
        let mut parts = vec![format!("Since you left ({})", clock(self.since))];
        if self.merged > 0 {
            parts.push(plural(self.merged, "PR merged", "PRs merged"));
        }
        if self.questions > 0 {
            parts.push(plural(self.questions, "new question", "new questions"));
        }
        if self.ci_failures > 0 {
            parts.push(plural(self.ci_failures, "CI failure", "CI failures"));
        }
        if parts.len() == 1 {
            parts.push(if self.events == 0 {
                "nothing new".to_string()
            } else {
                plural(self.events, "update", "updates")
            });
        }
        parts.join(" · ")
    }
}

/// What happened after `since`, from the quests' events.
pub fn digest(s: &Snapshot, since: UnixSecs) -> Digest {
    let mut d = Digest {
        since,
        merged: 0,
        questions: 0,
        ci_failures: 0,
        events: 0,
    };
    for e in s.quests.iter().flat_map(|q| &q.events) {
        if e.at <= since {
            continue;
        }
        d.events += 1;
        match e.kind {
            EventKind::Merged => d.merged += 1,
            EventKind::Question => d.questions += 1,
            EventKind::Ci if e.verb.to_lowercase().contains("fail") => d.ci_failures += 1,
            _ => {}
        }
    }
    d
}

// ------------------------------------------------------------------ waiting items

/// `project › coord › worker`.
/// An account's name: `"Claude work"`, or the label alone when it already names the
/// agent (`"Claude Code"`, not `"Claude Claude Code"`).
pub fn account_name(agent_name: &str, label: &str) -> String {
    let label = label.trim();
    if label.is_empty() {
        agent_name.to_string()
    } else if label.to_lowercase().starts_with(&agent_name.to_lowercase()) {
        label.to_string()
    } else {
        format!("{agent_name} {label}")
    }
}

pub fn asker_path(need: &Need) -> String {
    let a = &need.asker;
    [
        Some(a.project.as_str()),
        Some(a.coordinator.as_str()),
        a.worker.as_deref(),
    ]
    .into_iter()
    .flatten()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" › ")
}

/// The age chip: `blocked 14 min`, `blocked 14 min · reminded`, or a rule's countdown.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NeedAge {
    Waiting {
        minutes: String,
        reminded: bool,
    },
    /// A rule will answer it: `answers "Rotate it" in 8 min · rule …`.
    AutoAnswer {
        option: String,
        minutes: String,
        rule: Option<String>,
    },
}

impl NeedAge {
    /// The rail's wording (`blocked …`).
    pub fn rail_text(&self) -> String {
        match self {
            Self::Waiting { minutes, reminded } => {
                format!(
                    "blocked {minutes}{}",
                    if *reminded { " · reminded" } else { "" }
                )
            }
            Self::AutoAnswer {
                option, minutes, ..
            } => format!("answers \"{option}\" in {minutes}"),
        }
    }

    /// The Inbox's wording (`waiting …`).
    pub fn inbox_text(&self) -> String {
        match self {
            Self::Waiting { minutes, reminded } => {
                format!(
                    "waiting {minutes}{}",
                    if *reminded { " · reminded" } else { "" }
                )
            }
            Self::AutoAnswer {
                option,
                minutes,
                rule,
            } => match rule {
                Some(rule) => format!("answers \"{option}\" in {minutes} · rule {rule}"),
                None => format!("answers \"{option}\" in {minutes}"),
            },
        }
    }
}

pub fn need_age(need: &Need, now: UnixSecs) -> NeedAge {
    if let Some(at) = need.auto_answer_at.filter(|at| *at > now) {
        return NeedAge::AutoAnswer {
            option: need
                .options
                .get(need.recommended)
                .cloned()
                .unwrap_or_default(),
            minutes: minutes(at - now),
            rule: need.why.rule.clone(),
        };
    }
    NeedAge::Waiting {
        minutes: minutes(now - need.created_at),
        reminded: need.reminded_at.is_some_and(|at| at <= now),
    }
}

/// `Reached you because: ask before session changes · fired 3× this week`, or the free
/// text when no rule sent it.
pub fn why_line(s: &Snapshot, need: &Need) -> String {
    let rule = need.why.rule.as_deref().map(|id| match s.rule(id) {
        Some(r) => format!("{} · {}", r.sentence, fired(r.fired_this_week)),
        None => id.replace('-', " "),
    });
    let reason = match (rule, need.why.text.as_deref()) {
        (Some(rule), Some(text)) => format!("{rule} ({text})"),
        (Some(rule), None) => rule,
        (None, Some(text)) => text.to_string(),
        (None, None) => "no rule allowed the agent to decide".to_string(),
    };
    format!("Reached you because: {reason}")
}

fn fired(n: u32) -> String {
    match n {
        0 => "never fired".into(),
        n => format!("fired {n}× this week"),
    }
}

// ------------------------------------------------------------------------ quests

/// The project chip: the first project, or `first +n`.
pub fn quest_projects(q: &Quest) -> String {
    match q.projects.as_slice() {
        [] => String::new(),
        [one] => one.clone(),
        [first, rest @ ..] => format!("{first} +{}", rest.len()),
    }
}

/// The `boss` badge: three or more coordinators on one quest.
pub fn is_boss(q: &Quest) -> bool {
    q.coordinators.len() >= 3
}

/// `#1842 CI ✓ · CR ✓`, or `#1839 merged`.
pub fn pr_text(pr: &PullRequest) -> String {
    if pr.merged {
        return format!("#{} merged", pr.num);
    }
    let ci = match pr.ci {
        CiState::Green => "✓",
        CiState::Failing => "✗",
        CiState::Pending => "…",
    };
    let cr = match pr.review {
        ReviewState::Approved => "✓",
        ReviewState::ChangesRequested => "✗",
        ReviewState::Pending => "…",
    };
    format!("#{} CI {ci} · CR {cr}", pr.num)
}

// ------------------------------------------------------------- coordinators, units

/// The pill under a node: `auth · 2 workers` (plus `· Lv 3` when levels are shown).
pub fn coordinator_label(c: &Coordinator, show_level: bool) -> String {
    let n = c.workers.len();
    let workers = crate::agent::shown().n_bots(n);
    if show_level {
        format!(
            "{} · {workers} · Lv {}",
            crate::coordinators::display_name(c),
            c.level
        )
    } else {
        format!("{} · {workers}", crate::coordinators::display_name(c))
    }
}

/// The Lv badge's tooltip, the XP definition.
pub const XP_DEFINITION: &str = "XP is earned for each quest merged without rework: no \
    \"changes requested\" from CodeRabbit and no CI failure after the PR opened.";

/// `Lv 5 · 15% to Lv 6`.
pub fn level_text(c: &Coordinator) -> String {
    format!(
        "Lv {} · {}% to Lv {}",
        c.level,
        c.xp_pct,
        c.level.saturating_add(1)
    )
}

/// A unit's tooltip: `csv-ui · Codex · Running`.
pub fn worker_tooltip(s: &Snapshot, c: &Coordinator, w: &Worker) -> String {
    format!(
        "{} · {} · {}",
        w.slug,
        agent_name(&w.agent),
        effective_status(s, c, w).label()
    )
}

/// What the emote means, for its tooltip.
pub fn emote_label(e: Emote) -> String {
    match e {
        Emote::NeedsYou => "Waiting on you".into(),
        Emote::Failing => "CI failing".into(),
        Emote::Waiting => {
            let a_bot = crate::agent::shown().a_bot();
            format!(
                "{}{} is waiting on it",
                a_bot[..1].to_uppercase(),
                &a_bot[1..]
            )
        }
        Emote::Working => "Working".into(),
        Emote::Done => "Merged today".into(),
        Emote::Idle => "Idle".into(),
    }
}

/// The context header's path for a worker: `project › coordinator › quest`.
pub fn worker_path(s: &Snapshot, c: &Coordinator, w: &Worker) -> Vec<String> {
    let quest = w
        .quest
        .as_deref()
        .map(|id| s.quest(id).map_or(id.to_string(), |q| q.title.clone()));
    [Some(c.project.clone()), Some(c.id.clone()), quest]
        .into_iter()
        .flatten()
        .collect()
}

// ------------------------------------------------------------------------- rules

/// The structured form: `when task.size ≥ large → agent: claude`.
pub fn rule_form(rule: &Rule) -> String {
    match (rule.when.is_empty(), rule.then.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("when {}", rule.when),
        (true, false) => format!("→ {}", rule.then),
        (false, false) => format!("when {} → {}", rule.when, rule.then),
    }
}

/// `used 12× this week` or `never fired`.
pub fn rule_usage(rule: &Rule) -> String {
    match rule.fired_this_week {
        0 => "never fired".into(),
        n => format!("used {n}× this week"),
    }
}

/// The sentence split around its target (the value after `:` in `then`), which is shown
/// in bold: `("Send heavy tasks to ", "Claude", "")`.
pub fn rule_sentence_parts(rule: &Rule) -> (String, String, String) {
    let target = rule
        .then
        .rsplit(':')
        .next()
        .map(str::trim)
        .unwrap_or_default();
    if !target.is_empty()
        && let Some(at) = rule.sentence.to_lowercase().find(&target.to_lowercase())
    {
        let end = at + target.len();
        if rule.sentence.is_char_boundary(at) && rule.sentence.is_char_boundary(end) {
            return (
                rule.sentence[..at].to_string(),
                rule.sentence[at..end].to_string(),
                rule.sentence[end..].to_string(),
            );
        }
    }
    (rule.sentence.clone(), String::new(), String::new())
}

// ---------------------------------------------------------------------------- feed

/// The Mission feed's filter (§5.3).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FeedFilter {
    #[default]
    All,
    NeedsYou,
    Merged,
    Decisions,
    SinceLooked,
}

impl FeedFilter {
    pub const ALL: [FeedFilter; 5] = [
        Self::All,
        Self::NeedsYou,
        Self::Merged,
        Self::Decisions,
        Self::SinceLooked,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::NeedsYou => "Needs you",
            Self::Merged => "Merged",
            Self::Decisions => "Decisions",
            Self::SinceLooked => "Since you looked",
        }
    }

    fn keeps(self, s: &Snapshot, e: &QuestEvent) -> bool {
        match self {
            Self::All => true,
            Self::NeedsYou => e.kind == EventKind::Question,
            Self::Merged => e.kind == EventKind::Merged,
            Self::Decisions => e.kind == EventKind::Decision,
            Self::SinceLooked => e.at > s.workspace.last_looked_at,
        }
    }
}

/// One card per quest with matching activity, newest first; its events newest first.
pub fn feed(s: &Snapshot, filter: FeedFilter) -> Vec<(&Quest, Vec<&QuestEvent>)> {
    let mut cards: Vec<(&Quest, Vec<&QuestEvent>)> = s
        .quests
        .iter()
        .map(|q| {
            let mut events: Vec<&QuestEvent> =
                q.events.iter().filter(|e| filter.keeps(s, e)).collect();
            events.sort_by_key(|e| std::cmp::Reverse(e.at));
            (q, events)
        })
        .filter(|(_, events)| !events.is_empty())
        .collect();
    cards.sort_by_key(|(_, events)| std::cmp::Reverse(events[0].at));
    cards
}

/// A feed row's dot: question amber, CI red or green, merged green, dispatch / PR /
/// contract info, decision (and the rest) `sidebar.foreground`.
pub fn event_tone(e: &QuestEvent) -> Token {
    match e.kind {
        EventKind::Question => Token::Warn,
        EventKind::Ci if e.verb.to_lowercase().contains("fail") => Token::Bad,
        EventKind::Ci | EventKind::Merged => Token::Ok,
        EventKind::Dispatch | EventKind::Pr | EventKind::Contract => Token::Info,
        EventKind::Decision | EventKind::Review => Token::SidebarForeground,
    }
}

/// Who did it, for the right end of a feed row: `by web`, `by you`.
pub fn actor_text(s: &Snapshot, a: &Actor) -> String {
    let who = match (a.kind, a.id.as_deref()) {
        (ActorKind::User, _) => "you".to_string(),
        (ActorKind::Orchestrator, _) | (_, None) => crate::agent::shown().captain,
        (ActorKind::Dispatcher, _) => "dispatcher".to_string(),
        (ActorKind::Rule, Some(id)) => s.rule(id).map_or_else(
            || format!("rule {id}"),
            |r| format!("rule \u{201c}{}\u{201d}", r.sentence),
        ),
        (ActorKind::Reviewer, Some(id)) => agent_name(id).to_string(),
        (_, Some(id)) => id.to_string(),
    };
    format!("by {who}")
}

/// Words that say nothing about what a worker does, left out of its name.
const NAME_FILLER: &[&str] = &[
    "a", "an", "the", "to", "of", "for", "in", "on", "at", "by", "with", "and", "or", "is", "are",
    "be", "it", "this", "that", "these", "those", "please", "can", "could", "would", "you", "we",
    "me", "my", "our", "us", "i", "make", "sure", "so", "as", "from", "into", "https", "http",
    "www", "com", "app", "issue", "issues", "browse", "ticket", "task", "low", "medium", "high",
    "urgent", "critical", "p0", "p1", "p2", "p3", "linear", "jira", "github", "pull", "tree",
    "blob", "main",
];

/// A ticket key such as `VULN-506` (capital letters, a dash, digits).
fn ticket_key(token: &str) -> Option<String> {
    let (letters, digits) = token.split_once('-')?;
    let key = (2..=10).contains(&letters.len())
        && letters.chars().all(|c| c.is_ascii_uppercase())
        && !digits.is_empty()
        && digits.len() <= 6
        && digits.chars().all(|c| c.is_ascii_digit());
    key.then(|| format!("{}-{digits}", letters.to_ascii_lowercase()))
}

/// A short, readable name for a worker from the task it was given: the ticket key, if
/// there is one, and its first few telling words, in lowercase with dashes
/// (`"https://linear.app/acme/issue/VULN-506/low-validate-billing-admin"` →
/// `"vuln-506-validate-billing-admin"`). `cut` says the task was shortened, so its last
/// word may be part of one. `"worker"` when nothing is left.
pub fn worker_name(task: &str, cut: bool) -> String {
    let tokens: Vec<&str> = task
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
        .filter(|t| !t.is_empty())
        .collect();
    let at = tokens.iter().position(|t| ticket_key(t).is_some());
    let key = at.and_then(|i| ticket_key(tokens[i]));
    // In a ticket's address the title follows its key; what comes before is the site.
    let from = match at {
        Some(i) if i + 1 < tokens.len() => i + 1,
        _ => 0,
    };
    let mut words: Vec<String> = tokens[from..]
        .iter()
        .filter(|t| ticket_key(t).is_none())
        .flat_map(|t| t.split('-'))
        .filter(|w| !w.is_empty())
        .map(str::to_ascii_lowercase)
        .collect();
    if cut {
        words.pop();
    }
    let mut parts: Vec<String> = key.into_iter().collect();
    let room = if parts.is_empty() { 4 } else { 3 };
    let mut taken = 0;
    for w in words {
        if taken == room {
            break;
        }
        let telling = w.len() >= 2
            && !w.chars().all(|c| c.is_ascii_digit())
            && !NAME_FILLER.contains(&w.as_str());
        if telling && !parts.contains(&w) {
            let len: usize = parts.iter().map(|p| p.len() + 1).sum();
            if len + w.len() > 36 {
                break;
            }
            parts.push(w);
            taken += 1;
        }
    }
    if parts.is_empty() {
        "worker".into()
    } else {
        parts.join("-")
    }
}

/// Whether `code` is the id-like name a worker was given when it started
/// (`worker-96ba5e2f`), so [`worker_name`] can stand in for it.
pub fn is_generated_worker_code(code: &str) -> bool {
    let code = code.trim();
    code.is_empty()
        || code
            .strip_prefix("worker-")
            .is_some_and(|rest| rest.len() == 8 && rest.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    #[test]
    fn day_labels_read_as_today_yesterday_or_the_date() {
        // Noon UTC, so the user's offset (under ±12 h) keeps the same days.
        let now = 1_798_200_000; // 2026-12-25 12:00 UTC
        assert_eq!(super::day_label(now - 3_600, now), "Today");
        assert_eq!(super::day_label(now - 86_400, now), "Yesterday");
        assert_eq!(super::day_label(1_798_027_200, now), "Dec 23");
        assert_eq!(super::day_label(1_709_208_000, now), "Feb 29");
    }

    #[test]
    fn agent_lines_read_plainly() {
        assert_eq!(
            agent_line("::browser-complete{title=\"Couldn't verify the live picker\"}"),
            "Couldn't verify the live picker"
        );
        assert_eq!(agent_line("::done{}"), "done");
        assert_eq!(agent_line("a :: b {c}"), "a :: b {c}");
        assert_eq!(
            plain("Created **`sso-dev`** and added it."),
            "Created sso-dev and added it."
        );
    }

    use super::*;
    use crate::derive::{emote, open_needs};
    use crate::fixtures::{NOW, Scenario, snapshot};

    #[test]
    fn a_multi_line_question_reads_as_its_first_line() {
        let q = "Allow shell: chmod +x a.sh\nd=$(mktemp -d)\nrm -rf $d";
        assert_eq!(question_title(q), "Allow shell: chmod +x a.sh …");
        assert_eq!(question_detail(q), Some(q));
        assert_eq!(question_title("Allow write: a.sh?"), "Allow write: a.sh?");
        assert_eq!(question_detail("Allow write: a.sh?"), None);
    }

    #[test]
    fn formats() {
        assert_eq!(clock(NOW), "10:26");
        assert_eq!(account_name("Claude", "work"), "Claude work");
        assert_eq!(account_name("Claude", "Claude Code"), "Claude Code");
        assert_eq!(account_name("Codex", ""), "Codex");
        assert_eq!(minutes(14 * 60), "14 min");
        assert_eq!(minutes(125 * 60), "2 h 5 min");
        assert_eq!(minutes(120 * 60), "2 h");
        assert_eq!(bytes(412 * 1024 * 1024), "412 MB");
        assert_eq!(bytes(1229 * 1024 * 1024), "1.2 GB");
        assert_eq!(bytes(412 * 1024), "412 KB");
        assert_eq!(agent_name("coderabbit"), "CodeRabbit");
        assert_eq!(stage_index(Stage::Merged), 6);
    }

    #[test]
    fn digest_counts_events_since() {
        let s = snapshot(Scenario::Normal);
        let d = digest(&s, s.workspace.last_looked_at);
        assert_eq!(d.events, crate::derive::since_looked(&s));
        assert!(d.text().starts_with("Since you left (09:40)"));
        assert!(d.questions >= 1 && d.ci_failures == 1, "{d:?}");
        let empty = digest(&s, NOW + 60);
        assert!(empty.is_empty());
        assert_eq!(empty.text(), "Since you left (10:27) · nothing new");
    }

    #[test]
    fn rail_card_words() {
        let s = snapshot(Scenario::Normal);
        let needs = open_needs(&s, NOW);
        let question = needs.iter().find(|n| n.kind == NeedKind::Question).unwrap();
        assert!(need_age(question, NOW).rail_text().ends_with("· reminded"));
        assert_eq!(asker_path(question), "acme-platform › auth › fix-sso-loop");
        assert!(why_line(&s, question).starts_with(
            "Reached you because: Ask me before changing how sessions work · fired 1×"
        ));
        let conflict = needs[0];
        assert_eq!(
            why_line(&s, conflict),
            "Reached you because: the ios and android coordinators disagree"
        );
    }

    #[test]
    fn auto_answer_countdown() {
        let s = snapshot(Scenario::Normal);
        let mut n = open_needs(&s, NOW)[1].clone();
        n.auto_answer_at = Some(NOW + 8 * 60);
        let age = need_age(&n, NOW);
        assert_eq!(age.rail_text(), "answers \"Rotate it\" in 8 min");
        assert!(
            age.inbox_text()
                .ends_with("· rule ask-before-session-changes")
        );
    }

    #[test]
    fn quest_card_words() {
        let s = snapshot(Scenario::Normal);
        let csv = s.quest("q-csv").unwrap();
        assert_eq!(quest_projects(csv), "acme-platform +1");
        assert!(is_boss(csv));
        assert_eq!(pr_text(&csv.prs[0]), "#1842 CI ✓ · CR ✓");
        assert_eq!(pr_text(&csv.prs[1]), "#1843 CI ✗ · CR …");
    }

    #[test]
    fn coordinator_words() {
        let s = snapshot(Scenario::Normal);
        let auth = s.coordinator("auth").unwrap();
        assert!(coordinator_label(auth, false).starts_with("auth · "));
        assert!(coordinator_label(auth, true).contains("· Lv "));
        assert_eq!(emote_label(emote(&s, auth, NOW)), "Waiting on you");
        let w = &auth.workers[0];
        assert!(worker_tooltip(&s, auth, w).starts_with(&format!("{} · ", w.slug)));
        assert_eq!(worker_path(&s, auth, w)[..2], ["acme-platform", "auth"]);
    }

    #[test]
    fn rule_row_words() {
        let s = snapshot(Scenario::Normal);
        let heavy = s.rule("heavy-to-claude").unwrap();
        assert_eq!(rule_form(heavy), "when task.size ≥ large → agent: claude");
        assert_eq!(rule_usage(heavy), "used 12× this week");
        let (before, target, after) = rule_sentence_parts(heavy);
        assert_eq!(target.to_lowercase(), "claude");
        assert_eq!(format!("{before}{target}{after}"), heavy.sentence);
        let mut quiet = heavy.clone();
        quiet.fired_this_week = 0;
        assert_eq!(rule_usage(&quiet), "never fired");
    }

    #[test]
    fn feed_filters() {
        let s = snapshot(Scenario::Normal);
        let all = feed(&s, FeedFilter::All);
        assert!(!all.is_empty());
        let newest: Vec<UnixSecs> = all.iter().map(|(_, e)| e[0].at).collect();
        assert!(newest.windows(2).all(|w| w[0] >= w[1]), "newest card first");
        for (_, events) in feed(&s, FeedFilter::Merged) {
            assert!(events.iter().all(|e| e.kind == EventKind::Merged));
        }
        let since = feed(&s, FeedFilter::SinceLooked);
        let n: usize = since.iter().map(|(_, e)| e.len()).sum();
        assert_eq!(n, crate::derive::since_looked(&s));
        assert_eq!(actor_text(&s, &Actor::user()), "by you");
    }

    #[test]
    fn workers_are_named_after_their_task() {
        assert_eq!(
            worker_name(
                "https://linear.app/acme/issue/VULN-506/low-validate-billing-admin-unarchi",
                true
            ),
            "vuln-506-validate-billing-admin"
        );
        assert_eq!(
            worker_name("Please fix the flaky login test in the web app", false),
            "fix-flaky-login-test"
        );
        assert_eq!(worker_name("ENG-12", false), "eng-12");
        assert_eq!(worker_name("?!", false), "worker");
        assert!(is_generated_worker_code("worker-96ba5e2f"));
        assert!(!is_generated_worker_code("w-t1"));
        assert!(!is_generated_worker_code("vuln-506-billing"));
    }
}
