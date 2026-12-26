//! Speech bubbles on the map (Talking on the map, §3): whoever answers says it where
//! they stand. The Captain from its tower, a Mate from its piece, a Bot in a one-line
//! pill beside its dot. Bubbles are short and leave on their own; the drawer's Chat tab
//! keeps everything.
//!
//! This file holds the rules: which bubbles win the screen ([`pick`]) and where each
//! one goes ([`place`]). [`sources`] turns the snapshot into bubbles; [`view`] draws
//! them.

mod sources;
mod view;

use std::collections::{HashMap, HashSet};

use orchestrator_core::model::WorkerStatus;

use super::drawer::Who;

/// How much a bubble needs the user, least first. When too many want the screen, the
/// oldest of the least urgent goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(super) enum Urgency {
    Progress,
    Answer,
    Plan,
    Failure,
    NeedsYou,
}

/// What a bubble's buttons do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum BubbleAction {
    /// Start the plan in this conversation line.
    Go(String),
    /// Put the plan in the composer to change it.
    EditPlan(String),
    /// Take back the plan just started.
    Undo,
    OpenQuest(String),
    /// Open this Mate's drawer.
    OpenMate(String),
    /// The Live feed, narrowed to this Mate.
    SeeFeed(String),
    /// Focus the decision card on this waiting item (or the Inbox).
    Answer(String),
    /// Open this one's drawer on its Chat tab.
    OpenChat(Who),
}

/// How a bubble is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Look {
    /// A small pill with three thinking dots.
    Thinking,
    /// Up to three lines, a row of actions, open and dismiss.
    Card,
    /// A Bot's one line: its name in mono, then a few words.
    Pill,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Bubble {
    /// Stable while it's the same news: a dismissed key stays dismissed.
    pub key: String,
    pub who: Who,
    pub urgency: Urgency,
    pub look: Look,
    pub text: String,
    pub actions: Vec<BubbleAction>,
    /// Seconds it stays with no pointer over it; `None` while it needs the user.
    pub timeout: Option<f32>,
    /// When it first wanted the screen ([`bellona_components::motion::clock`]).
    pub born: f32,
    /// The Captain's halo plays once for it (an unprompted note).
    pub halo_once: bool,
}

/// Bubbles on screen at once.
pub(super) const MAX_SHOWN: usize = 3;
/// How long a Captain or Mate bubble stays with no pointer over it.
pub(super) const CARD_SECS: f32 = 12.0;
/// How long a Bot's pill stays.
pub(super) const BOT_SECS: f32 = 6.0;
/// A Bot speaks at most once in this many seconds.
pub(super) const BOT_GAP_SECS: f32 = 30.0;
/// Bubble widths: the Captain's, a Mate's; the thinking pill's.
pub(super) const CAPTAIN_W: f32 = 380.0;
pub(super) const MATE_W: f32 = 290.0;
pub(super) const THINKING_W: f32 = 68.0;
/// A Bot pill's height.
pub(super) const PILL_H: f32 = 28.0;

/// The bubbles that get the screen: one per speaker (its most urgent, then newest),
/// then at most [`MAX_SHOWN`], dropping the oldest of the least urgent. Oldest first,
/// so placement is steady.
pub(super) fn pick(mut all: Vec<Bubble>) -> Vec<Bubble> {
    all.sort_by(|a, b| b.urgency.cmp(&a.urgency).then(b.born.total_cmp(&a.born)));
    let mut speakers = HashSet::new();
    all.retain(|b| speakers.insert(b.who.clone()));
    all.truncate(MAX_SHOWN);
    all.sort_by(|a, b| a.born.total_cmp(&b.born));
    all
}

/// A rectangle in pixels from the map's top left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w, h }
    }

    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }

    pub fn center(&self) -> (f32, f32) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    pub fn overlaps(&self, o: &Rect) -> bool {
        self.x < o.right() && o.x < self.right() && self.y < o.bottom() && o.y < self.bottom()
    }

    fn inside(&self, view: &Rect) -> bool {
        self.x >= view.x
            && self.y >= view.y
            && self.right() <= view.right()
            && self.bottom() <= view.bottom()
    }
}

/// Where a bubble sits against its speaker; its tail points back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Side {
    Above,
    Left,
    Right,
    Below,
}

/// A placed bubble: its box, its side, and where along that edge its tail is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Placed {
    pub rect: Rect,
    pub side: Side,
    pub tail: f32,
}

/// Room between the speaker and its bubble (the tail sits in it).
pub(super) const GAP: f32 = 10.0;

/// Places a `size` bubble beside `speaker`: the first side in `order` that stays in
/// `view` and covers neither the speaker nor anything in `avoid`. When none fits, the
/// first that stays in view; else above, held inside the view.
pub(super) fn place(
    speaker: Rect,
    size: (f32, f32),
    order: &[Side],
    view: Rect,
    avoid: &[Rect],
) -> Placed {
    let (w, h) = size;
    let (cx, cy) = speaker.center();
    let at = |side: Side| -> Placed {
        let (x, y) = match side {
            Side::Above => (cx - w / 2.0, speaker.y - GAP - h),
            Side::Below => (cx - w / 2.0, speaker.bottom() + GAP),
            Side::Left => (speaker.x - GAP - w, cy - h / 2.0),
            Side::Right => (speaker.right() + GAP, cy - h / 2.0),
        };
        // Slide along the edge to stay in view, the tail still on the speaker.
        let (x, y) = match side {
            Side::Above | Side::Below => (x.clamp(view.x, (view.right() - w).max(view.x)), y),
            Side::Left | Side::Right => (x, y.clamp(view.y, (view.bottom() - h).max(view.y))),
        };
        let rect = Rect::new(x, y, w, h);
        let tail = match side {
            Side::Above | Side::Below => {
                (cx - x).clamp(14.0_f32.min(w / 2.0), (w - 14.0).max(w / 2.0))
            }
            Side::Left | Side::Right => {
                (cy - y).clamp(12.0_f32.min(h / 2.0), (h - 12.0).max(h / 2.0))
            }
        };
        Placed { rect, side, tail }
    };
    let candidates: Vec<Placed> = order.iter().map(|s| at(*s)).collect();
    let fits = |p: &Placed| {
        p.rect.inside(&view)
            && !p.rect.overlaps(&speaker)
            && avoid.iter().all(|a| !p.rect.overlaps(a))
    };
    if let Some(p) = candidates.iter().find(|p| fits(p)) {
        return *p;
    }
    if let Some(p) = candidates.iter().find(|p| p.rect.inside(&view)) {
        return *p;
    }
    let mut p = at(Side::Above);
    p.rect.y = p.rect.y.max(view.y);
    p
}

/// The sides to try for a speaker: above first; a Bot's pill goes beside its dot, on
/// the side away from its Mate's piece.
pub(super) fn order_for(who: &Who, speaker: Rect, mate: Option<Rect>) -> Vec<Side> {
    match (who, mate) {
        (Who::Bot { .. }, Some(m)) if speaker.center().0 >= m.center().0 => {
            vec![Side::Right, Side::Left, Side::Above, Side::Below]
        }
        (Who::Bot { .. }, _) => vec![Side::Left, Side::Right, Side::Above, Side::Below],
        _ => vec![Side::Above, Side::Left, Side::Right, Side::Below],
    }
}

/// What the bubbles remember between frames.
#[derive(Default)]
pub(super) struct BubbleState {
    /// The keys there at the first look: history, not news.
    pub old: Option<HashSet<String>>,
    /// When each key first wanted the screen.
    pub born: HashMap<String, f32>,
    /// Dismissed, timed out, or seen in the open drawer: never shown again.
    pub dismissed: HashSet<String>,
    /// The bubble under the pointer: its time doesn't run.
    pub hovered: Option<String>,
    /// When the pointer last left each bubble; its time starts again from there.
    pub left: HashMap<String, f32>,
    /// Each worker's status at the last look, to notice milestones.
    pub statuses: Option<HashMap<(String, String), WorkerStatus>>,
    /// Bot milestones still on their way out.
    pub bot: Vec<Bubble>,
    /// When each Bot last spoke.
    pub bot_last: HashMap<(String, String), f32>,
    pub bot_seq: u64,
    /// What showed last frame, and where, for the exit fade.
    pub shown: Vec<(Bubble, Placed)>,
    /// Leaving: fading out from where they were.
    pub leaving: Vec<(Bubble, Placed, f32)>,
    /// A redraw is booked for this time.
    pub tick_at: Option<f32>,
}

impl BubbleState {
    /// When `b` leaves on its own (never while the pointer is over it).
    pub fn expires(&self, b: &Bubble) -> Option<f32> {
        let secs = b.timeout?;
        if self.hovered.as_deref() == Some(b.key.as_str()) {
            return None;
        }
        let from = self.left.get(&b.key).copied().unwrap_or(b.born).max(b.born);
        Some(from + secs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(key: &str, who: Who, urgency: Urgency, born: f32) -> Bubble {
        Bubble {
            key: key.into(),
            who,
            urgency,
            look: Look::Card,
            text: String::new(),
            actions: Vec::new(),
            timeout: Some(CARD_SECS),
            born,
            halo_once: false,
        }
    }

    fn mate(id: &str) -> Who {
        Who::Mate(id.into())
    }

    #[test]
    fn one_bubble_per_speaker_the_most_urgent() {
        let shown = pick(vec![
            b("a", mate("api"), Urgency::Answer, 1.0),
            b("b", mate("api"), Urgency::NeedsYou, 0.5),
            b("c", Who::Captain, Urgency::Answer, 2.0),
        ]);
        let keys: Vec<&str> = shown.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys, ["b", "c"]);
    }

    #[test]
    fn at_most_three_dropping_the_oldest_least_urgent() {
        let shown = pick(vec![
            b("old-note", mate("a"), Urgency::Progress, 1.0),
            b("new-note", mate("b"), Urgency::Progress, 5.0),
            b("need", mate("c"), Urgency::NeedsYou, 0.0),
            b("answer", Who::Captain, Urgency::Answer, 2.0),
        ]);
        let keys: Vec<&str> = shown.iter().map(|b| b.key.as_str()).collect();
        assert_eq!(keys, ["need", "answer", "new-note"]);
    }

    #[test]
    fn goes_above_its_speaker_first() {
        let view = Rect::new(0.0, 0.0, 1000.0, 700.0);
        let speaker = Rect::new(480.0, 300.0, 40.0, 60.0);
        let p = place(
            speaker,
            (290.0, 80.0),
            &order_for(&mate("a"), speaker, None),
            view,
            &[],
        );
        assert_eq!(p.side, Side::Above);
        assert!(p.rect.bottom() <= speaker.y);
        assert!(
            (p.rect.x + p.tail - 500.0).abs() < 0.5,
            "the tail points at the speaker"
        );
    }

    #[test]
    fn flips_when_above_leaves_the_view_or_covers_something() {
        let view = Rect::new(0.0, 0.0, 1000.0, 700.0);
        let near_top = Rect::new(480.0, 20.0, 40.0, 60.0);
        let p = place(
            near_top,
            (290.0, 80.0),
            &order_for(&mate("a"), near_top, None),
            view,
            &[],
        );
        assert_ne!(p.side, Side::Above);
        assert!(p.rect.inside(&view));

        let speaker = Rect::new(480.0, 300.0, 40.0, 60.0);
        let card = Rect::new(300.0, 150.0, 500.0, 150.0);
        let p = place(
            speaker,
            (290.0, 80.0),
            &order_for(&mate("a"), speaker, None),
            view,
            &[card],
        );
        assert!(!p.rect.overlaps(&card));
        assert!(!p.rect.overlaps(&speaker));
    }

    #[test]
    fn a_bots_pill_goes_away_from_its_mate() {
        let mate_piece = Rect::new(400.0, 300.0, 60.0, 60.0);
        let dot = Rect::new(480.0, 320.0, 20.0, 20.0);
        let bot = Who::Bot {
            mate: "api".into(),
            bot: "fix-login".into(),
        };
        assert_eq!(order_for(&bot, dot, Some(mate_piece))[0], Side::Right);
        let dot = Rect::new(360.0, 320.0, 20.0, 20.0);
        assert_eq!(order_for(&bot, dot, Some(mate_piece))[0], Side::Left);
    }

    #[test]
    fn time_stops_under_the_pointer_and_restarts_after() {
        let mut state = BubbleState::default();
        let bubble = b("a", mate("a"), Urgency::Answer, 10.0);
        assert_eq!(state.expires(&bubble), Some(10.0 + CARD_SECS));
        state.hovered = Some("a".into());
        assert_eq!(state.expires(&bubble), None);
        state.hovered = None;
        state.left.insert("a".into(), 30.0);
        assert_eq!(state.expires(&bubble), Some(30.0 + CARD_SECS));
        let mut need = bubble.clone();
        need.timeout = None;
        assert_eq!(state.expires(&need), None);
    }
}
