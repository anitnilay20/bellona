//! What the Captain reads on each turn, after its skill: the conversation so far, what
//! Bellona knows, where Bots can run, what the user picked, and the message. It decides
//! what the message means; nothing here does.

use super::*;

/// Lines of conversation the Captain sees, so it can find work named earlier ("start
/// those 3 tasks").
const RECENT: usize = 30;
/// Tasks of the feed the Captain sees.
const FEED: usize = 20;

/// The Captain's briefing for `text` in `project`. `picks` describes what the user picked
/// in the input for this message, if anything ("run on sso-dev, with Codex").
pub fn captain_briefing(s: &Snapshot, project: Option<&str>, text: &str, picks: &str) -> String {
    let name = project
        .and_then(|p| s.project(p))
        .map_or("this workspace".to_string(), |p| p.name.clone());
    let found = find_quests(s, project, text);
    let facts = if found.is_empty() {
        overview(s, project)
    } else {
        found
            .iter()
            .map(|q| quest_story(s, q))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    let recent: Vec<String> = s
        .talk
        .iter()
        .filter(|l| !l.pending && l.coordinator.is_none())
        .filter(|l| project.is_none() || l.project.as_deref() == project)
        .rev()
        .take(RECENT)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .map(|l| {
            format!(
                "{}: {}",
                match l.from {
                    TalkFrom::User => "User",
                    TalkFrom::Orchestrator => "You",
                },
                l.text
            )
        })
        .collect();
    let mates: Vec<String> = s
        .coordinators
        .iter()
        .filter(|c| project.is_none_or(|p| c.project == p))
        .map(|c| {
            let owns = if c.scope.is_empty() {
                c.guards.keywords.join(", ")
            } else {
                c.scope.join(", ")
            };
            format!("- {} (id {}): {owns}", c.title, c.id)
        })
        .collect();
    let picks = if picks.trim().is_empty() {
        String::new()
    } else {
        format!(
            "\n\nFor this message the user picked: {picks}. start_task uses it unless you say otherwise."
        )
    };
    let feed = crate::record::feed_brief(&s.feed, project, None, FEED);
    let name = match s.words(project).briefing_line() {
        Some(line) => format!("{name}.\n\n{line}"),
        None => format!("{name}."),
    };
    format!(
        "## This turn\n\nProject: {name}\n\nMates:\n{}\n\nWhere Bots can run: {}.\n\n\
         What Bellona knows:\n{facts}\n\nThe feed (where each task stands, newest first):\n\
         {feed}\n\nConversation so far (oldest first):\n{}{picks}\n\n\
         The user says: {text}\n\nDecide what they want and act with your tools: answer, \
         start each piece of work with start_task, propose a plan with propose_plan only when \
         they explicitly ask for a plan before starting, set up what's missing first, or ask. \
         Then reply to the user in a few plain sentences: what you did or found, and anything \
         they need to decide.",
        if mates.is_empty() {
            "- none yet".to_string()
        } else {
            mates.join("\n")
        },
        environments_line(s),
        if recent.is_empty() {
            "(none)".to_string()
        } else {
            recent.join("\n")
        },
    )
}

/// Compact delta briefing for a warm or resumed Captain session that already holds its
/// skill instructions and prior conversation history in context: sends only current Mates,
/// environments, recent feed updates, user picks, and the new message.
pub fn captain_delta_briefing(
    s: &Snapshot,
    project: Option<&str>,
    text: &str,
    picks: &str,
) -> String {
    let mates: Vec<String> = s
        .coordinators
        .iter()
        .filter(|c| project.is_none_or(|p| c.project == p))
        .map(|c| {
            let owns = if c.scope.is_empty() {
                c.guards.keywords.join(", ")
            } else {
                c.scope.join(", ")
            };
            format!("- {} (id {}): {owns}", c.title, c.id)
        })
        .collect();
    let picks = if picks.trim().is_empty() {
        String::new()
    } else {
        format!(
            "\nFor this message the user picked: {picks}. start_task uses it unless you say otherwise."
        )
    };
    let feed = crate::record::feed_brief(&s.feed, project, None, 5);
    let found = find_quests(s, project, text);
    let facts = if found.is_empty() {
        overview(s, project)
    } else {
        found
            .iter()
            .map(|q| quest_story(s, q))
            .collect::<Vec<_>>()
            .join("\n\n")
    };
    format!(
        "## State delta\nMates:\n{}\nWhere Bots can run: {}.\nSnapshot: {facts}\nLatest feed:\n{feed}{picks}\n\n\
         The user says: {text}",
        if mates.is_empty() {
            "- none yet".to_string()
        } else {
            mates.join("\n")
        },
        environments_line(s),
    )
}

/// What the Captain is told when Mate `mate` passes a question up (its id `ask`).
pub fn mate_asks_message(
    mate: &str,
    ask: &str,
    question: &str,
    options: &[String],
    recommended: usize,
    context: &str,
) -> String {
    let options = match options.get(recommended) {
        Some(pick) => format!("\nOptions: {} (it recommends {pick}).", options.join(" · ")),
        None => String::new(),
    };
    let context = if context.trim().is_empty() {
        String::new()
    } else {
        format!("\nWhat it says: {}", context.trim())
    };
    format!(
        "(From the Mate {mate}) A question it couldn't answer: \"{}\"{options}{context}\n\
         Its id: {ask}.\n\nIf your settings, lessons or the conversation say what to do, answer \
         with answer_mate (ask \"{ask}\"). If only the user can decide, ask them with ask_user, \
         passing ask \"{ask}\" and the whole story (who asked, what they were doing, what was \
         tried, what you recommend); their answer comes back to you to pass down with \
         answer_mate. Then tell the user in a sentence what you did.",
        question.trim()
    )
}

/// One task several Mates share, for a roll-up turn: its id and title, its Mates, and
/// their posts about it since the last roll-up, oldest first (`(mate, status, text)`).
pub struct RollUp {
    pub quest: String,
    pub title: String,
    pub mates: Vec<String>,
    pub posts: Vec<(String, String, String)>,
}

/// What the Captain is told when Mates posted about tasks they share: write one post per
/// task that says where the whole task stands.
pub fn rollup_message(tasks: &[RollUp]) -> String {
    let mut out = String::from(
        "(Roll-up) Mates posted about tasks they share. For each task below, write one roll-up \
         with post_feed (task: its id) that says where the whole task stands, covering every \
         Mate's share, with the status of the task as a whole (it isn't done until every share \
         is). Replace your earlier roll-up of that task (`replaces`, from read_feed) instead of \
         adding another. Only post: don't start or change work for this.\n",
    );
    for t in tasks {
        out.push_str(&format!(
            "\n- Task {} ({}), Mates {}:\n",
            t.quest,
            t.title,
            t.mates.join(", ")
        ));
        for (mate, status, text) in &t.posts {
            out.push_str(&format!("  - {mate} [{status}]: {}\n", text.trim()));
        }
    }
    out
}

#[cfg(test)]
mod captain_tests {
    use super::*;
    use crate::fixtures::{Scenario, snapshot};

    #[test]
    fn the_captain_sees_the_conversation_its_mates_and_the_picks() {
        let mut s = snapshot(Scenario::Normal);
        let project = s.coordinators[0].project.clone();
        let mut said = |from, text: &str| {
            s.talk.push(TalkLine {
                id: format!("t{}", s.talk.len()),
                at: 1,
                from,
                text: text.into(),
                project: Some(project.clone()),
                quest: None,
                worker: None,
                pending: false,
                asked: None,
                coordinator: None,
                tasks: Vec::new(),
            });
        };
        said(
            TalkFrom::User,
            "Plan three tasks: dark mode, SSO, rate limits.",
        );
        said(TalkFrom::Orchestrator, "Here are the three tasks.");
        let b = captain_briefing(
            &s,
            Some(&project),
            "can you start those 3 tasks?",
            "run on devbox",
        );
        assert!(b.contains("User: Plan three tasks: dark mode, SSO, rate limits."));
        assert!(b.contains("You: Here are the three tasks."));
        assert!(b.contains(&format!("(id {})", s.coordinators[0].id)));
        assert!(b.contains("the user picked: run on devbox"));
        assert!(b.ends_with("anything they need to decide."));
        assert!(!b.contains("You only answer and route"));
    }
}
