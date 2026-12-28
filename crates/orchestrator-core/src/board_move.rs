//! A manual board move (handoff 4.1) as an instruction to the orchestrator: what the
//! orchestrator is told, and how its refusal is read back so the card can return to
//! its lane with the reason.

use crate::derive::Lane;
use crate::model::{TalkFrom, TalkLine, UnixSecs};
use crate::text;

/// How the orchestrator starts a reply that refuses a board move.
pub const REFUSAL: &str = "Can't move:";

/// What the orchestrator hears when the user drags quest `id` from `from` to `to`.
pub fn request_text(title: &str, id: &str, from: Lane, to: Lane) -> String {
    format!(
        "The user moved the quest \"{title}\" ({id}) from {} to {} on the board. \
         Treat it as an instruction: move the quest there, pausing or re-planning its \
         workers if needed. If it can't move, start your reply with \"{REFUSAL}\" and \
         give the reason in one sentence.",
        from.label(),
        to.label()
    )
}

/// The reason in the orchestrator's first finished reply at or after `since` that
/// refuses a board move ("Can't move: …"), as one short line.
pub fn refusal_since(talk: &[TalkLine], since: UnixSecs) -> Option<String> {
    talk.iter()
        .filter(|l| l.from == TalkFrom::Orchestrator && !l.pending && l.at >= since)
        .find_map(|l| {
            // Agents often write a curly apostrophe.
            let t = l.text.trim_start().replace('\u{2019}', "'");
            if !t.get(..REFUSAL.len())?.eq_ignore_ascii_case(REFUSAL) {
                return None;
            }
            let why = t[REFUSAL.len()..]
                .trim()
                .lines()
                .next()
                .unwrap_or("")
                .trim();
            let why = if why.is_empty() {
                "no reason given"
            } else {
                why
            };
            Some(text::clip(why, 140))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(from: TalkFrom, at: i64, text: &str, pending: bool) -> TalkLine {
        TalkLine {
            id: format!("l{at}"),
            at,
            from,
            text: text.into(),
            project: None,
            quest: None,
            worker: None,
            pending,
            asked: None,
            coordinator: None,
            tasks: Vec::new(),
        }
    }

    #[test]
    fn a_refusal_after_the_move_gives_its_reason() {
        let talk = vec![
            line(
                TalkFrom::Orchestrator,
                5,
                "Can't move: an old refusal",
                false,
            ),
            line(TalkFrom::User, 10, "Can't move: the user typed this", false),
            line(
                TalkFrom::Orchestrator,
                11,
                "Can\u{2019}t move: still writing",
                true,
            ),
            line(
                TalkFrom::Orchestrator,
                12,
                "can\u{2019}t move:  its tests are still running.\nMore detail.",
                false,
            ),
        ];
        assert_eq!(
            refusal_since(&talk, 10).as_deref(),
            Some("its tests are still running.")
        );
    }

    #[test]
    fn other_replies_are_not_refusals() {
        let talk = vec![
            line(TalkFrom::Orchestrator, 12, "Moved it to Review.", false),
            line(TalkFrom::Orchestrator, 13, "Can't", false),
        ];
        assert_eq!(refusal_since(&talk, 10), None);
        let empty = vec![line(TalkFrom::Orchestrator, 12, "Can't move:", false)];
        assert_eq!(
            refusal_since(&empty, 10).as_deref(),
            Some("no reason given")
        );
    }

    #[test]
    fn the_request_names_both_lanes_and_the_refusal_marker() {
        let t = request_text("Fix login", "q1", Lane::Planning, Lane::Review);
        assert!(t.contains("from Planning to Review"));
        assert!(t.contains(REFUSAL));
    }
}
