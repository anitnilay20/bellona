//! What a Mate reads on each turn, after its skill: who it is, its tasks and Bots, where
//! Bots can run, its chat so far, and the message (from the user, the Captain, or
//! Bellona when one of its Bots ended). It decides what to do; nothing here does.

use std::fmt::Write as _;

use super::*;

/// Lines of its chat a Mate sees.
const RECENT: usize = 20;

/// Mate `c`'s briefing for `text`.
pub fn mate_briefing(s: &Snapshot, c: &Coordinator, text: &str) -> String {
    let recent: Vec<String> = s
        .talk
        .iter()
        .filter(|l| in_chat(l, Some(&c.id)) && !l.pending)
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
    let mut bots = String::new();
    for w in &c.workers {
        let _ = writeln!(
            bots,
            "- {} · {}{}{}",
            w.slug,
            crate::derive::effective_status(s, c, w).label(),
            w.quest
                .as_deref()
                .map(|q| format!(" · task {q}"))
                .unwrap_or_default(),
            w.progress
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| format!(" · last said: {p}"))
                .unwrap_or_default(),
        );
    }
    // What its Bots are waiting on it for: questions, and runs that stopped.
    for n in s.needs.iter().filter(|n| {
        n.coordinator == c.id
            && n.state != NeedState::Answered
            && (n.id.starts_with("gate:") || n.id.starts_with("failed:"))
    }) {
        let _ = writeln!(
            bots,
            "- {} is waiting on you: {}",
            n.asker.worker.as_deref().unwrap_or("A Bot"),
            first_line(&n.question)
        );
    }
    let memory = c.memory.brief.trim();
    format!(
        "## This turn\n\nYou are the Mate {id} in project {project}.\n\n{names}{story}\n\n\
         Your Bots:\n{bots}\nYour posts in the feed (newest first; pass an id as replaces to \
         update one):\n{feed}\n\nWhere Bots can run: {places}.\n\nWhat you remember:\n{memory}\n\n\
         Your chat so far (oldest first):\n{recent}\n\nThe message: {text}\n\nDecide what to do \
         and act with your tools: answer, start Bots for the work (start_bot), steer, stop, \
         merge or remove them, or ask the user. Then reply in a few plain sentences: what you \
         did or found, and anything the user needs to decide.",
        id = c.id,
        project = s
            .project(&c.project)
            .map_or(c.project.as_str(), |p| p.name.as_str()),
        names = s
            .words(Some(&c.project))
            .briefing_line()
            .map(|l| format!("{l}\n\n"))
            .unwrap_or_default(),
        story = coordinator_story(s, c),
        bots = if bots.is_empty() {
            "- none yet\n".to_string()
        } else {
            bots
        },
        feed = crate::record::feed_brief(&s.feed, Some(&c.project), Some(&c.id), RECENT),
        places = environments_line(s),
        memory = if memory.is_empty() {
            "(nothing yet)"
        } else {
            memory
        },
        recent = if recent.is_empty() {
            "(none)".to_string()
        } else {
            recent.join("\n")
        },
    )
}

/// Compact delta briefing for a warm or resumed Mate session that already has its skill
/// instructions and chat history in context: sends live Bot state, waiting asks, latest
/// feed updates, memory brief, and the new message.
pub fn mate_delta_briefing(s: &Snapshot, c: &Coordinator, text: &str) -> String {
    let mut bots = String::new();
    for w in &c.workers {
        let _ = writeln!(
            bots,
            "- {} · {}{}{}",
            w.slug,
            crate::derive::effective_status(s, c, w).label(),
            w.quest
                .as_deref()
                .map(|q| format!(" · task {q}"))
                .unwrap_or_default(),
            w.progress
                .as_deref()
                .map(str::trim)
                .filter(|p| !p.is_empty())
                .map(|p| format!(" · last said: {p}"))
                .unwrap_or_default(),
        );
    }
    for n in s.needs.iter().filter(|n| {
        n.coordinator == c.id
            && n.state != NeedState::Answered
            && (n.id.starts_with("gate:") || n.id.starts_with("failed:"))
    }) {
        let _ = writeln!(
            bots,
            "- {} is waiting on you: {}",
            n.asker.worker.as_deref().unwrap_or("A Bot"),
            first_line(&n.question)
        );
    }
    let memory = c.memory.brief.trim();
    format!(
        "## State delta (Mate {id})\nYour Bots:\n{bots}Latest feed:\n{feed}\nWhere Bots can run: {places}.\n\
         Memory: {memory}\n\nThe message: {text}",
        id = c.id,
        bots = if bots.is_empty() {
            "- none yet\n".to_string()
        } else {
            bots
        },
        feed = crate::record::feed_brief(&s.feed, Some(&c.project), Some(&c.id), 5),
        places = environments_line(s),
        memory = if memory.is_empty() {
            "(nothing yet)"
        } else {
            memory
        },
    )
}

/// What a Mate is told when one of its Bots ended: what it was doing, how it ended, and
/// the cleanup it decides.
pub fn bot_ended_message(task: &str, ended: &str) -> String {
    format!(
        "(From Bellona) Your Bot working on this has ended: \"{}\". How it ended: {}\n\nCheck it \
         with mate_brief. If there's more to do, message_bot it. When it's done, follow your \
         settings: merge_bot when the project's merge rules and your guards let you merge on \
         your own (otherwise ask_user first), then remove_bot as your cleanup settings say (or \
         ask_user whether to remove it and its worktree). If it stopped on an error, decide \
         what fixes it: message_bot it to try again (saying what to change), ask_up when only \
         the Captain or the user can fix it (a sign-in, a missing tool), or stop_bot or \
         remove_bot it. Post where the task stands with post_feed.",
        first_line(task),
        ended.trim()
    )
}

/// What a Mate is told now and then while its Bots work: what they reported since it last
/// heard (`reports`, one line each) and which have gone quiet (`quiet`).
pub fn bots_report_message(reports: &[String], quiet: &[String]) -> String {
    let list = |lines: &[String]| {
        lines
            .iter()
            .map(|l| format!("- {}", first_line(l)))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let mut text = String::from("(From Bellona) An update on your Bots.");
    if !reports.is_empty() {
        text.push_str(&format!("\n\nWhat they reported:\n{}", list(reports)));
    }
    if !quiet.is_empty() {
        text.push_str(&format!(
            "\n\nQuiet for a while (no report lately):\n{}",
            list(quiet)
        ));
    }
    text.push_str(
        "\n\nPost where each task stands with post_feed, passing replaces with your last post \
         for that task so the feed keeps one card per task. If a Bot needs steering, \
         message_bot it; if it's stuck, stop_bot it or ask_user. Keep your reply short: the \
         feed is where the Captain and the user look.",
    );
    text
}

/// What a Mate is told when its Bot `bot` asks something and waits for the answer.
pub fn bot_asks_message(bot: &str, question: &str, options: &[String]) -> String {
    let options = if options.is_empty() {
        String::new()
    } else {
        format!("\nIts options: {}.", options.join(" · "))
    };
    format!(
        "(From Bellona) Your Bot {bot} asks, and waits for the answer: \"{}\"{options}\n\n\
         If your settings, lessons or the task say what to do, answer it with answer_bot. If \
         not, pass it up to the Captain with ask_up (adding what {bot} was doing and what you \
         recommend), or ask the user with ask_user when your settings say to. Once you hear \
         back, answer_bot it and save a lesson with remember if the same kind of question \
         could come again.",
        question.trim()
    )
}

/// What a Mate is told when the Captain answers the question it passed up.
pub fn captain_answer_message(question: &str, answer: &str) -> String {
    format!(
        "(Answer from the Captain) You asked: \"{}\". The answer: {}\n\nPass it on (answer_bot \
         if a Bot is waiting on it) and act on it. Save a lesson with remember if the same kind \
         of question could come again.",
        question.trim(),
        answer.trim()
    )
}

/// What a Mate is told when the Captain writes to it (`message_mate`).
pub fn captain_note_message(text: &str) -> String {
    format!(
        "(From the Captain) {}\n\nAct on it: steer your Bots (message_bot, start_bot, \
         stop_bot) or answer it. If it changes where a task stands, update your post with \
         post_feed.",
        text.trim()
    )
}

/// What a Mate is told when its share of a task other Mates also work on is handed to it.
pub fn shared_task_message(from: &str, quest: &str, others: &[String], text: &str) -> String {
    format!(
        "(From {from}) Your share of task {quest}, which {} also {} on:\n\n{}\n\nPlan your \
         share and start your Bots for it with start_bot (pass quest {quest}). Post about it \
         with post_feed (task {quest}): say what your share is, so the Captain can roll the \
         Mates' posts up into one.",
        others.join(", "),
        if others.len() == 1 { "works" } else { "work" },
        text.trim()
    )
}

fn first_line(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    match line.char_indices().nth(120) {
        Some((i, _)) => format!("{}…", &line[..i]),
        None => line.to_string(),
    }
}

#[cfg(test)]
mod mate_tests {
    use super::*;
    use crate::fixtures::{Scenario, snapshot};

    #[test]
    fn a_mate_sees_its_bots_and_the_message() {
        let s = snapshot(Scenario::Normal);
        let c = s
            .coordinators
            .iter()
            .find(|c| !c.workers.is_empty())
            .unwrap();
        let b = mate_briefing(&s, c, "how is it going?");
        assert!(b.contains(&format!("You are the Mate {}", c.id)));
        assert!(b.contains(&format!("- {} · ", c.workers[0].slug)));
        assert!(b.contains("The message: how is it going?"));
        assert!(!b.contains("You only answer and route"));
        let m = bot_ended_message("Add rate limits\n\nmore", "it finished.");
        assert!(m.contains("\"Add rate limits\""));
        assert!(m.contains("merge_bot") && m.contains("remove_bot"));
        let r = bots_report_message(&["api-1: tests written".into()], &[]);
        assert!(r.contains("- api-1: tests written") && r.contains("replaces"));
        assert!(!r.contains("Quiet"));
        let q = bot_asks_message("api-1", "Which port?", &["8080".into(), "3000".into()]);
        assert!(q.contains("api-1 asks") && q.contains("8080 · 3000") && q.contains("answer_bot"));
        assert!(captain_answer_message("Which port?", "8080").contains("The answer: 8080"));
    }
}
