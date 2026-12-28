//! The live board preview: the Orchestrator piece, one Coordinator piece per Domain in its
//! identity colour, and a few Workers, on a small iso board. Uses the same pieces as the
//! Command Center's tabletop (or the project's own icons).

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orchestrator_ui::pieces::{Piece, builtin_svg};

/// A piece to draw: built-in in a colour, or the project's own SVG file.
#[derive(Clone, Debug, PartialEq)]
pub enum BoardPiece {
    Builtin(u32),
    File(PathBuf),
}

#[derive(IntoElement)]
pub struct BoardPreview {
    id: SharedString,
    orchestrator: (String, BoardPiece),
    coordinators: Vec<(String, BoardPiece)>,
    worker: BoardPiece,
    workers: usize,
    height: f32,
    caption: Option<SharedString>,
}

thread_local! {
    static IMAGES: RefCell<HashMap<String, Arc<Image>>> = RefCell::new(HashMap::new());
}

/// One piece on its own (the Units tiles).
pub fn piece_image(kind: Piece, piece: &BoardPiece) -> AnyElement {
    match image(kind, piece) {
        Some(img) => gpui_kit::img(img)
            .size_full()
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        None => div().into_any_element(),
    }
}

fn image(kind: Piece, piece: &BoardPiece) -> Option<Arc<Image>> {
    let key = match piece {
        BoardPiece::Builtin(c) => format!("{kind:?}:{c:06x}"),
        BoardPiece::File(p) => {
            let mtime = std::fs::metadata(p).and_then(|m| m.modified()).ok();
            format!("file:{}:{mtime:?}", p.display())
        }
    };
    IMAGES.with(|cache| {
        if let Some(img) = cache.borrow().get(&key) {
            return Some(img.clone());
        }
        let svg = match piece {
            BoardPiece::Builtin(c) => builtin_svg(kind, *c),
            BoardPiece::File(p) => std::fs::read_to_string(p).ok()?,
        };
        let img = Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
        cache.borrow_mut().insert(key, img.clone());
        Some(img)
    })
}

impl BoardPreview {
    pub fn new(id: impl Into<SharedString>, orchestrator: (String, BoardPiece)) -> Self {
        Self {
            id: id.into(),
            orchestrator,
            coordinators: Vec::new(),
            worker: BoardPiece::Builtin(0xa8a29e),
            workers: 0,
            height: 220.,
            caption: None,
        }
    }

    pub fn coordinators(mut self, c: Vec<(String, BoardPiece)>) -> Self {
        self.coordinators = c;
        self
    }

    pub fn workers(mut self, piece: BoardPiece, n: usize) -> Self {
        self.worker = piece;
        self.workers = n;
        self
    }

    pub fn height(mut self, h: f32) -> Self {
        self.height = h;
        self
    }

    pub fn caption(mut self, c: impl Into<SharedString>) -> Self {
        self.caption = Some(c.into());
        self
    }
}

/// Spots on an ellipse around the centre (the iso ring), as fractions of the board.
fn ring(n: usize) -> Vec<(f32, f32)> {
    (0..n)
        .map(|i| {
            let a = std::f32::consts::TAU * (i as f32 + 0.5) / n.max(1) as f32
                - std::f32::consts::FRAC_PI_2;
            (0.5 + 0.36 * a.cos(), 0.56 + 0.26 * a.sin())
        })
        .collect()
}

impl RenderOnce for BoardPreview {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme().clone();
        let h = self.height;
        let board_fill = theme.muted;
        let board_edge = theme.border;
        let piece = 44.0_f32.min(h / 4.0);
        let spots = ring(self.coordinators.len());
        let id = self.id.clone();
        let label = |text: String| {
            div()
                .px_1p5()
                .rounded(px(6.))
                .bg(theme.popover.opacity(0.94))
                .border_1()
                .border_color(theme.border)
                .text_size(px(10.))
                .whitespace_nowrap()
                .child(text)
        };
        let place = |key: String,
                     img: Option<Arc<Image>>,
                     size: f32,
                     at: (f32, f32),
                     name: Option<String>| {
            div()
                .id(SharedString::from(key))
                .absolute()
                .left(relative(at.0))
                .top(relative(at.1))
                .child(
                    div()
                        .absolute()
                        .left(px(-size / 2.))
                        .top(px(-size * 0.9))
                        .size(px(size))
                        .when_some(img, |el, img| {
                            el.child(
                                gpui_kit::img(img)
                                    .size_full()
                                    .object_fit(ObjectFit::Contain),
                            )
                        }),
                )
                .when_some(name, |el, n| {
                    el.child(
                        div()
                            .absolute()
                            .left(px(-60.))
                            .w(px(120.))
                            .top(px(4.))
                            .flex()
                            .justify_center()
                            .child(label(n)),
                    )
                })
        };
        let workers: Vec<(f32, f32)> = (0..self.workers.min(4))
            .map(|i| (0.36 + 0.09 * i as f32, 0.84))
            .collect();
        div()
            .id(self.id)
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .relative()
                    .w_full()
                    .h(px(h))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                let x: f32 = bounds.origin.x.into();
                                let y: f32 = bounds.origin.y.into();
                                let w: f32 = bounds.size.width.into();
                                let hh: f32 = bounds.size.height.into();
                                let (cx_, cy_) = (x + w / 2., y + hh * 0.56);
                                let (rx, ry) =
                                    ((w * 0.46).min(hh * 0.9), (w * 0.46).min(hh * 0.9) / 2.);
                                for (lift, color) in [(6.0, board_edge), (0.0, board_fill)] {
                                    let mut pb = PathBuilder::fill();
                                    pb.move_to(point(px(cx_), px(cy_ - ry + lift)));
                                    pb.line_to(point(px(cx_ + rx), px(cy_ + lift)));
                                    pb.line_to(point(px(cx_), px(cy_ + ry + lift)));
                                    pb.line_to(point(px(cx_ - rx), px(cy_ + lift)));
                                    pb.close();
                                    if let Ok(path) = pb.build() {
                                        window.paint_path(path, color);
                                    }
                                }
                            },
                        )
                        .absolute()
                        .inset_0()
                        .size_full(),
                    )
                    .child(place(
                        format!("{id}-orch"),
                        image(Piece::Orchestrator, &self.orchestrator.1),
                        piece * 1.25,
                        (0.5, 0.5),
                        Some(self.orchestrator.0.clone()),
                    ))
                    .children(self.coordinators.iter().zip(spots).enumerate().map(
                        |(i, ((name, p), at))| {
                            place(
                                format!("{id}-c{i}"),
                                image(Piece::Coordinator, p),
                                piece,
                                at,
                                Some(name.clone()),
                            )
                        },
                    ))
                    .children(workers.into_iter().enumerate().map(|(i, at)| {
                        place(
                            format!("{id}-w{i}"),
                            image(Piece::Worker, &self.worker),
                            piece * 0.7,
                            at,
                            None,
                        )
                    })),
            )
            .when_some(self.caption, |el, c| {
                el.child(div().text_xs().text_color(theme.muted_foreground).child(c))
            })
    }
}
