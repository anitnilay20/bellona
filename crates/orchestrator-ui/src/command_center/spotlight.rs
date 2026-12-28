//! What the map lights up while someone talks (Talking on the map, §3.2, §4, §5.2): an
//! answer about one Mate dims the rest to 30 %, rings it and draws a line to it from the
//! tower; a plan lights its Mates; an open drawer spotlights its Mate. "Show on the map"
//! on a chat turn puts that turn's highlight back.

use orchestrator_core::model::{Snapshot, TalkFrom, TalkLine};

use super::CommandCenter;
use super::bubbles::{Bubble, Look};
use super::drawer::Who;

/// The Mate a message is about: the one its Bot belongs to, else the only Mate it names.
pub(super) fn subject(s: &Snapshot, l: &TalkLine) -> Option<String> {
    if let Some((c, _)) = &l.worker
        && s.coordinator(c).is_some()
    {
        return Some(c.clone());
    }
    if l.from != TalkFrom::Orchestrator || l.pending {
        return None;
    }
    let mut found = None;
    for c in &s.coordinators {
        if mentions(&l.text, &c.id) {
            if found.is_some() {
                return None;
            }
            found = Some(c.id.clone());
        }
    }
    found
}

/// `word` stands on its own in `text` (not inside a longer name).
fn mentions(text: &str, word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    let part = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    text.match_indices(word).any(|(i, _)| {
        let before = text[..i].chars().next_back();
        let after = text[i + word.len()..].chars().next();
        !before.is_some_and(part) && !after.is_some_and(part)
    })
}

/// What the map shows lit this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Focus {
    /// Mates left at full strength; the others dim to 30 %. Empty: nothing dims.
    pub lit: Vec<String>,
    /// A breathing accent ring around each.
    pub ring: Vec<String>,
    /// A solid accent line from the tower to each.
    pub line: Vec<String>,
    /// The conversation line whose plan is drawn.
    pub plan: Option<String>,
}

impl Focus {
    /// `id` dims: something else is lit.
    pub fn dims(&self, id: &str) -> bool {
        !self.lit.is_empty() && !self.lit.iter().any(|l| l == id)
    }

    /// Changes when what's lit changes, to start the dimming again.
    pub fn key(&self) -> String {
        self.lit.join(",")
    }

    fn about(s: &Snapshot, l: &TalkLine) -> Self {
        if !l.tasks.is_empty() {
            return Self {
                lit: plan_mates(s, l),
                plan: Some(l.id.clone()),
                ..Self::default()
            };
        }
        match subject(s, l) {
            Some(c) => Self {
                lit: vec![c.clone()],
                ring: vec![c.clone()],
                line: vec![c],
                plan: None,
            },
            None => Self::default(),
        }
    }
}

/// The Mates a plan's parts go to that are on the map.
pub(super) fn plan_mates(s: &Snapshot, l: &TalkLine) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in &l.tasks {
        if let Some(c) = t
            .coordinator
            .as_ref()
            .filter(|c| s.coordinator(c).is_some())
            && !out.contains(c)
        {
            out.push(c.clone());
        }
    }
    out
}

impl CommandCenter {
    /// What to light: a turn put back on the map, else the open drawer's Mate, else the
    /// plan being offered or just started, else the Captain's answer about one Mate.
    pub(super) fn map_focus(&self, s: &Snapshot, bubbles: &[Bubble], open: bool) -> Focus {
        if open && let Some(d) = &self.drawer {
            if let Some(l) = d
                .shown_turn
                .as_deref()
                .and_then(|id| s.talk.iter().find(|l| l.id == id))
            {
                return Focus::about(s, l);
            }
            if let Some(c) = d.who.mate() {
                return Focus {
                    lit: vec![c.to_string()],
                    ring: vec![c.to_string()],
                    ..Focus::default()
                };
            }
        }
        if let Some(l) = self
            .plans
            .drawn()
            .and_then(|id| s.talk.iter().find(|l| l.id == id))
        {
            return Focus::about(s, l);
        }
        bubbles
            .iter()
            .filter(|b| b.who == Who::Captain && b.look == Look::Card)
            .find_map(|b| {
                let id = b.key.strip_prefix("talk:")?;
                let l = s.talk.iter().find(|l| l.id == id)?;
                let f = Focus::about(s, l);
                (!f.lit.is_empty() && f.plan.is_none()).then_some(f)
            })
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_counts_only_on_its_own() {
        assert!(mentions("api is merging now", "api"));
        assert!(mentions("Ask `api`.", "api"));
        assert!(!mentions("the rapid fix", "api"));
        assert!(!mentions("api-gateway is up", "api"));
        assert!(!mentions("anything", ""));
    }

    #[test]
    fn dims_only_what_isnt_lit() {
        let f = Focus {
            lit: vec!["web".into()],
            ..Focus::default()
        };
        assert!(f.dims("api"));
        assert!(!f.dims("web"));
        assert!(!Focus::default().dims("api"));
    }
}
