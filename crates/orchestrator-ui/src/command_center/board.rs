//! The Quest board (§5.2): a filter row, then five lanes of quest cards, and a card for
//! each task the agents post about that no quest stands for.

use bellona_components::DesignButton as _;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Duration;

use bellona_components::motion;

use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Selectable as _, Theme,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    popover::Popover,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_core::{
    board_move,
    derive::{self, Lane},
    model::{Quest, Snapshot, SourceKind, Stage},
    record::{self, BoardPost},
    runtime::DispatchRequest,
    text,
};

use super::CommandCenter;
use crate::components::{Gates, PostCard, QuestCard};

/// Room the lanes leave at the bottom for the dock floating over them.
const BOARD_DOCK_ROOM: f32 = 176.;

/// The board's filters; `None` shows everything.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BoardFilter {
    pub project: Option<String>,
    pub coordinator: Option<String>,
    pub agent: Option<String>,
    /// Only quests that failed or hit a conflict (the title bar's red pill).
    pub failing: bool,
}

impl BoardFilter {
    pub fn keeps(&self, s: &Snapshot, q: &Quest) -> bool {
        self.project.as_ref().is_none_or(|p| q.projects.contains(p))
            && self
                .coordinator
                .as_ref()
                .is_none_or(|c| q.coordinators.contains(c))
            && self.agent.as_ref().is_none_or(|agent| {
                s.workers()
                    .any(|(_, w)| w.quest.as_deref() == Some(q.id.as_str()) && &w.agent == agent)
            })
            && (!self.failing || derive::quest_border(q) == orchestrator_core::derive::Token::Bad)
    }

    /// Whether a post card shows: it has no workers or agent of its own, so the agent and
    /// failing filters leave it out.
    pub fn keeps_post(&self, p: &BoardPost) -> bool {
        self.project
            .as_ref()
            .is_none_or(|want| p.project.is_empty() || &p.project == want)
            && self
                .coordinator
                .as_ref()
                .is_none_or(|c| p.author.as_ref() == Some(c))
            && self.agent.is_none()
            && !self.failing
    }
}

/// Lanes stay at least this tall, so an empty one is still a drop target.
const LANE_MIN_H: f32 = 260.;
/// How long a moved card waits in its new lane for the orchestrator to follow.
const MOVE_WAIT: Duration = Duration::from_secs(120);
/// How often a moved card checks whether the orchestrator followed or refused.
const MOVE_POLL: Duration = Duration::from_millis(500);

/// The board's drag and drop and keyboard moves.
#[derive(Default)]
pub(super) struct BoardDnd {
    /// The quest being dragged (set when its drag starts).
    dragging: Rc<RefCell<Option<String>>>,
    /// The lane under the pointer while dragging.
    target: Option<Lane>,
    /// Cards the user moved, shown in their new lane until the orchestrator moves the
    /// quest (or gives up): quest id → (lane, the stage it had when moved).
    moved: HashMap<String, (Lane, Stage)>,
    /// When each moved card started settling ([`motion::clock`]).
    settle: HashMap<String, f32>,
    /// A focus handle per card, for `[` / `]` and Enter.
    focus: RefCell<HashMap<String, FocusHandle>>,
}

/// A quest card on its way to another lane: what follows the pointer.
#[derive(Clone)]
pub(super) struct QuestDrag {
    id: String,
    title: String,
}

impl Render for QuestDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        bellona_components::drag_card::tilted_card(&self.title, cx)
    }
}

/// The stage a lane stands for, for the card's pips.
fn lane_index(lane: Lane) -> usize {
    Lane::ALL.iter().position(|l| *l == lane).unwrap_or(0)
}

#[derive(Clone, Copy)]
enum Field {
    Project,
    Coordinator,
    Agent,
}

/// The settle's scale at progress `p`: 1.04 down to 0.995 at 60 %, then up to 1,
/// on the soft spring.
fn settle_scale(p: f32) -> f32 {
    if p < 0.6 {
        1.04 - 0.045 * motion::e_spring(p / 0.6)
    } else {
        0.995 + 0.005 * motion::e_out((p - 0.6) / 0.4)
    }
}

impl CommandCenter {
    /// The user moved a quest to `lane`. A manual move is an instruction: the
    /// orchestrator hears "user moved quest X to lane Y" and reconciles (it may pause
    /// or re-plan workers). The card waits in the new lane; if the orchestrator says it
    /// can't move, the card settles back with the reason, and if nothing happens after
    /// a while, it goes back with a note.
    pub(super) fn move_quest(&mut self, id: &str, lane: Lane, cx: &mut Context<Self>) {
        let Some(store) = Self::store(cx) else {
            return;
        };
        let Some((title, stage)) = store
            .read()
            .quests
            .iter()
            .find(|q| q.id == id)
            .map(|q| (q.title.clone(), q.stage))
        else {
            return;
        };
        let shown = self
            .board_dnd
            .moved
            .get(id)
            .filter(|(_, at)| *at == stage)
            .map(|(l, _)| *l)
            .unwrap_or(derive::lane(stage));
        if shown == lane {
            return;
        }
        let request = DispatchRequest {
            text: board_move::request_text(&title, id, shown, lane),
            attachments: Vec::new(),
            source_kind: SourceKind::Text,
            picks: Default::default(),
        };
        if !self.run(cx, |rt| rt.ask(request)) {
            return;
        }
        self.board_dnd.moved.insert(id.to_string(), (lane, stage));
        self.board_dnd
            .settle
            .insert(id.to_string(), motion::clock());
        self.show_toast(
            format!("Moved to {}; the orchestrator is on it", lane.label()),
            cx,
        );
        let id = id.to_string();
        let since = store.now();
        let started = std::time::Instant::now();
        // The card waits in its new lane until the quest follows it, the orchestrator
        // says it can't move (the card goes back with its reason), or MOVE_WAIT passes.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(MOVE_POLL).await;
                let done = this
                    .update(cx, |this, cx| {
                        let Some((lane, at)) = this.board_dnd.moved.get(&id).copied() else {
                            return true;
                        };
                        let Some(store) = Self::store(cx) else {
                            return true;
                        };
                        let (now, refusal) = {
                            let s = store.read();
                            let now = s.quests.iter().find(|q| q.id == id).map(|q| q.stage);
                            (now, board_move::refusal_since(&s.talk, since))
                        };
                        if now != Some(at) {
                            // The quest moved (or is gone): its own stage takes over.
                            this.board_dnd.moved.remove(&id);
                            cx.notify();
                            return true;
                        }
                        if refusal.is_none() && started.elapsed() < MOVE_WAIT {
                            return false;
                        }
                        this.board_dnd.moved.remove(&id);
                        let home = derive::lane(at);
                        if home != lane {
                            this.board_dnd.settle.insert(id.clone(), motion::clock());
                            let note = match refusal {
                                Some(why) => format!("Back in {}: {why}", home.label()),
                                None => format!("The orchestrator kept it in {}", home.label()),
                            };
                            this.show_toast(note, cx);
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(true);
                if done {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    pub(super) fn board(
        &self,
        s: &Snapshot,
        gates: Gates,
        narrow: bool,
        theme: &Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        // Narrow windows fold Done into PR / CI: four lanes.
        let lanes: Vec<Lane> = Lane::ALL
            .into_iter()
            .filter(|l| !narrow || *l != Lane::Merged)
            .collect();
        let moved = &self.board_dnd.moved;
        let lane_of = move |q: &Quest| {
            let lane = moved
                .get(&q.id)
                .filter(|(_, at)| *at == q.stage)
                .map(|(l, _)| *l)
                .unwrap_or(derive::lane(q.stage));
            match lane {
                Lane::Merged if narrow => Lane::PrCi,
                lane => lane,
            }
        };
        if !cx.has_active_drag() {
            self.board_dnd.dragging.borrow_mut().take();
        }
        let dragging = self.board_dnd.dragging.borrow().clone();
        let target = self.board_dnd.target.filter(|_| dragging.is_some());
        let ring = theme.ring;
        let lane_fill = theme.sidebar;
        let quests: Vec<&Quest> = s
            .quests
            .iter()
            .filter(|q| self.board_filter.keeps(s, q))
            .collect();
        let posts: Vec<BoardPost> = record::board_posts(s)
            .into_iter()
            .filter(|p| self.board_filter.keeps_post(p))
            .collect();
        let post_lane = |p: &BoardPost| match derive::lane(p.stage) {
            Lane::Merged if narrow => Lane::PrCi,
            lane => lane,
        };
        let projects: Vec<(String, String)> = s
            .projects
            .iter()
            .map(|p| (p.id.clone(), p.name.clone()))
            .collect();
        let coordinators: Vec<(String, String)> = s
            .coordinators
            .iter()
            .map(|c| (c.id.clone(), c.id.clone()))
            .collect();
        let agents: Vec<(String, String)> = s
            .workers()
            .map(|(_, w)| w.agent.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .map(|a| (a.clone(), text::agent_name(&a).to_string()))
            .collect();
        let f = &self.board_filter;
        // One project in view: no project chip on every card.
        let several_projects = f.project.is_none() && s.projects.len() > 1;
        let open = quests
            .iter()
            .filter(|q| derive::lane(q.stage) != Lane::Merged)
            .count();

        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .px_3()
                    .pt_2()
                    .gap_1()
                    .items_center()
                    .child(self.filter_menu(
                        Field::Project,
                        "All projects",
                        f.project.clone(),
                        projects,
                        cx,
                    ))
                    .child(self.filter_menu(
                        Field::Coordinator,
                        &crate::words::words().mate,
                        f.coordinator.clone(),
                        coordinators,
                        cx,
                    ))
                    .child(self.filter_menu(Field::Agent, "Agent", f.agent.clone(), agents, cx))
                    .when(f.failing, |el| {
                        el.child(
                            Button::new("filter-failing")
                                .sm()
                                .quiet()
                                .ghost()
                                .selected(true)
                                .icon(IconName::Close)
                                .label("Failing")
                                .tooltip("Show everything again")
                                .cursor_pointer()
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.board_filter.failing = false;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(format!(
                                "{open} {} · done when every linked PR is merged",
                                if open == 1 { "quest" } else { "quests" }
                            )),
                    ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap(px(10.))
                    .p_3()
                    // The dock floats over the bottom: cards stop above it.
                    .pb(px(BOARD_DOCK_ROOM))
                    .items_start()
                    .children(lanes.into_iter().enumerate().map(|(lane_ix, lane)| {
                        let cards: Vec<&Quest> = quests
                            .iter()
                            .copied()
                            .filter(|q| lane_of(q) == lane)
                            .collect();
                        let post_cards: Vec<&BoardPost> =
                            posts.iter().filter(|p| post_lane(p) == lane).collect();
                        let count = cards.len() + post_cards.len();
                        let targeted = target == Some(lane);
                        let lane_el = v_flex()
                            .id(SharedString::from(format!("lane-{}", lane.label())))
                            .flex_1()
                            .min_w(px(150.))
                            .min_h(px(LANE_MIN_H))
                            .h_full()
                            .gap_2()
                            .p_1()
                            .rounded(px(12.))
                            .overflow_y_scroll()
                            .relative()
                            // While dragging: the lane under the pointer gets the s1 fill
                            // and an accent ring, fading in behind the cards, and a
                            // "Drop here" slot rises in at its end.
                            .when(targeted, |el| {
                                el.child(motion::fade(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .rounded(px(12.))
                                        .bg(lane_fill)
                                        .border(px(1.5))
                                        .border_color(ring),
                                    SharedString::from(format!("lane-target-{}", lane.label())),
                                    cx,
                                ))
                            })
                            .on_drag_move::<QuestDrag>(cx.listener(
                                move |this, e: &DragMoveEvent<QuestDrag>, _, cx| {
                                    if e.bounds.contains(&e.event.position)
                                        && this.board_dnd.target != Some(lane)
                                    {
                                        this.board_dnd.target = Some(lane);
                                        cx.notify();
                                    }
                                },
                            ))
                            .on_drop(cx.listener(move |this, d: &QuestDrag, _, cx| {
                                this.board_dnd.target = None;
                                this.board_dnd.dragging.borrow_mut().take();
                                this.move_quest(&d.id, lane, cx);
                            }))
                            .child(
                                h_flex()
                                    .gap_1()
                                    .items_center()
                                    .text_xs()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(theme.muted_foreground)
                                    .child(if narrow && lane == Lane::PrCi {
                                        "PR / CI · Done"
                                    } else {
                                        lane.label()
                                    })
                                    // A count only when there's something to count.
                                    .when(count > 0, |el| {
                                        el.child(
                                            div()
                                                .px_1p5()
                                                .rounded(px(6.))
                                                .bg(theme.muted)
                                                .text_size(px(10.5))
                                                .child(bellona_components::motion::rolling_count(
                                                    &format!("lane-count-{}", lane.label()),
                                                    count,
                                                    px(14.),
                                                    cx,
                                                )),
                                        )
                                    }),
                            )
                            .children({
                                let repeated = |q: &Quest| {
                                    cards.iter().filter(|o| o.title == q.title).count() > 1
                                };
                                let slugs = |q: &Quest| {
                                    let slugs: Vec<&str> = s
                                        .workers()
                                        .filter(|(_, w)| w.quest.as_deref() == Some(q.id.as_str()))
                                        .map(|(_, w)| w.slug.as_str())
                                        .collect();
                                    (!slugs.is_empty()).then(|| slugs.join(", "))
                                };
                                cards
                                    .iter()
                                    .map(|q| {
                                        let id = q.id.clone();
                                        let this = cx.entity().downgrade();
                                        let card = QuestCard::new(q, gates)
                                            .show_project(several_projects)
                                            .slug(repeated(q).then(|| slugs(q)).flatten())
                                            .stage_index(lane_index(lane))
                                            .on_click(Rc::new(move |_, cx| {
                                                let id = id.clone();
                                                let _ = this
                                                    .update(cx, |this, cx| this.open_quest(id, cx));
                                            }));
                                        self.board_card(
                                            q,
                                            lane,
                                            card,
                                            dragging.as_deref(),
                                            window,
                                            cx,
                                        )
                                    })
                                    .collect::<Vec<_>>()
                            })
                            .children(post_cards.into_iter().map(|p| {
                                let id = p.id.clone();
                                let this = cx.entity().downgrade();
                                let project = several_projects
                                    .then(|| s.project(&p.project).map(|x| x.name.clone()))
                                    .flatten();
                                PostCard::new(p).project(project).on_click(Rc::new(
                                    move |window, cx| {
                                        let id = id.clone();
                                        let _ = this.update(cx, |this, cx| {
                                            this.open_live_post(id, window, cx)
                                        });
                                    },
                                ))
                            }))
                            .when(targeted, |el| {
                                el.child(motion::appear(
                                    div()
                                        .h(px(44.))
                                        .flex_none()
                                        .rounded(px(10.))
                                        .border_1()
                                        .border_dashed()
                                        .border_color(ring.opacity(0.6))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .text_xs()
                                        .text_color(ring)
                                        .child("Drop here"),
                                    SharedString::from(format!("lane-slot-{}", lane.label())),
                                    cx,
                                ))
                            });
                        // Board shown: lanes fade in and rise, 50 ms apart left to right.
                        motion::arrive(
                            lane_el,
                            SharedString::from(format!("lane-in-{}", lane.label())),
                            8.0,
                            motion::T_ARRIVE,
                            Duration::from_millis(50 * lane_ix as u64),
                            motion::e_spring,
                            cx,
                        )
                    })),
            )
    }

    /// A card on the board: draggable to another lane, focusable, `]` and `[` move it
    /// one lane right or left, Enter opens it. A dragged card stays behind at 35 %; a
    /// moved one settles into place.
    fn board_card(
        &self,
        q: &Quest,
        lane: Lane,
        card: QuestCard,
        dragging: Option<&str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = q.id.clone();
        let focus = self
            .board_dnd
            .focus
            .borrow_mut()
            .entry(id.clone())
            .or_insert_with(|| cx.focus_handle().tab_stop(true))
            .clone();
        let picked = dragging == Some(id.as_str());
        // Drop or keyboard move: the card starts at 1.04 with the floating shadow,
        // dips to 0.995 at 60 %, and settles to 1 with no shadow (520 ms, `e-spring`).
        let settling = self
            .board_dnd
            .settle
            .get(&id)
            .map(|&at| motion::once(window, cx, at, Duration::from_millis(520)))
            .filter(|p| *p < 1.0);
        let card = match settling {
            Some(p) => card.scale(settle_scale(p)).floating(p < 0.6),
            // Left behind while it is dragged: 35 % and 0.98.
            None if picked => card.scale(bellona_components::scale::DRAGGED),
            None => card,
        };
        let drag = QuestDrag {
            id: id.clone(),
            title: q.title.clone(),
        };
        let dragging_slot = self.board_dnd.dragging.clone();
        let key_id = id.clone();
        let el = div()
            .id(SharedString::from(format!("board-card-{id}")))
            .track_focus(&focus);
        // Keyboard focus: a 2 px accent-text ring, 2 px outside the card.
        let el = bellona_components::focus_ring(el, px(12.), cx)
            .when(picked, |el| el.opacity(0.35))
            .on_drag(drag, move |d, _, _, cx| {
                dragging_slot.borrow_mut().replace(d.id.clone());
                cx.new(|_| d.clone())
            })
            .on_key_down(cx.listener(move |this, e: &KeyDownEvent, _, cx| {
                let at = lane_index(lane);
                let to = match e.keystroke.key.as_str() {
                    "]" => Lane::ALL.get(at + 1).copied(),
                    "[" => at.checked_sub(1).and_then(|i| Lane::ALL.get(i).copied()),
                    "enter" => {
                        this.open_quest(key_id.clone(), cx);
                        None
                    }
                    _ => None,
                };
                if let Some(to) = to {
                    cx.stop_propagation();
                    this.move_quest(&key_id, to, cx);
                }
            }))
            .child(card);
        el.into_any_element()
    }

    /// A dropdown: "<all label> ▾", or the chosen value, with a list to pick from.
    fn filter_menu(
        &self,
        field: Field,
        all: &str,
        current: Option<String>,
        options: Vec<(String, String)>,
        cx: &mut Context<Self>,
    ) -> Popover {
        let all = all.to_string();
        let label = current
            .as_ref()
            .and_then(|id| options.iter().find(|(o, _)| o == id))
            .map_or(all.clone(), |(_, name)| name.clone());
        let this = cx.entity().downgrade();
        let key = match field {
            Field::Project => "project",
            Field::Coordinator => "coordinator",
            Field::Agent => "agent",
        };
        Popover::new(SharedString::from(format!("filter-{key}")))
            .p(px(4.))
            .anchor(Anchor::TopLeft)
            .trigger(
                Button::new(SharedString::from(format!("filter-{key}-button")))
                    .sm()
                    .quiet()
                    .ghost()
                    .selected(current.is_some())
                    .label(label)
                    .dropdown_caret(true),
            )
            .content(bellona_components::motion::menu_content(
                "filter-{key}-in",
                false,
                move |_, _, cx| {
                    let popover = cx.entity();
                    let choices: Vec<(Option<String>, String)> =
                        std::iter::once((None, all.to_string()))
                            .chain(
                                options
                                    .iter()
                                    .map(|(id, name)| (Some(id.clone()), name.clone())),
                            )
                            .collect();
                    v_flex()
                        .min_w(px(180.))
                        .children(choices.into_iter().enumerate().map(|(ix, (value, name))| {
                            let this = this.clone();
                            let popover = popover.clone();
                            ListItem::new(SharedString::from(format!("filter-{key}-{ix}")))
                                .cursor_pointer()
                                .px_2()
                                .py_1()
                                .selected(value == current)
                                .on_click(move |_, window, cx| {
                                    popover.update(cx, |p, cx| p.dismiss(window, cx));
                                    let value = value.clone();
                                    let _ = this.update(cx, |this, cx| {
                                        let f = &mut this.board_filter;
                                        match field {
                                            Field::Project => f.project = value,
                                            Field::Coordinator => f.coordinator = value,
                                            Field::Agent => f.agent = value,
                                        }
                                        cx.notify();
                                    });
                                })
                                .child(div().text_sm().child(name))
                        }))
                },
            ))
    }
}

#[cfg(test)]
mod settle_tests {
    use super::settle_scale;

    #[test]
    fn a_dropped_card_starts_big_dips_and_lands_at_full_size() {
        assert!((settle_scale(0.0) - 1.04).abs() < 1e-4);
        assert!((settle_scale(0.6) - 0.995).abs() < 1e-3);
        assert!((settle_scale(1.0) - 1.0).abs() < 1e-4);
    }
}
