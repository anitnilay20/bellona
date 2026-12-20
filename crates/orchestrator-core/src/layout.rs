//! Where things sit on the world map (§5.1), in world units with the orchestrator at the
//! origin. Pure geometry, so it is computed the same way on every render: projects and
//! coordinators are ordered by id, which keeps positions stable until one is added or
//! removed.

use std::f32::consts::{PI, TAU};

use crate::derive::MapNode;
use crate::model::*;

/// A point in world units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }
}

/// The orchestrator's circle.
pub const ORCHESTRATOR_SIZE: f32 = 52.0;
/// The dispatcher satellite.
pub const DISPATCHER_SIZE: f32 = 16.0;
/// A coordinator node's squircle.
pub const NODE_SIZE: f32 = 40.0;
/// A worker unit.
pub const UNIT_SIZE: f32 = 10.0;

/// One project's plate.
#[derive(Clone, Debug, PartialEq)]
pub struct Plate {
    pub project: ProjectId,
    pub center: Point,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MapLayout {
    pub plates: Vec<Plate>,
    /// Coordinator node centers.
    pub coordinators: Vec<(CoordinatorId, Point)>,
    pub dispatcher: Point,
}

/// A plate's size for `n` coordinators: 340 × 238 for up to two, growing so the nodes and
/// their labels keep apart.
pub fn plate_size(n: usize) -> (f32, f32) {
    let w = 340.0 + 90.0 * n.saturating_sub(2) as f32;
    (w, (w * 0.7).max(220.0))
}

/// Node centers relative to the plate center: one in the middle, two side by side at
/// ±0.26 × w, more on an ellipse (rx = 0.34 × w, ry = 0.36 × h) starting at the top.
pub fn node_offsets(n: usize, w: f32, h: f32) -> Vec<Point> {
    match n {
        0 => Vec::new(),
        1 => vec![Point::new(0.0, -0.06 * h)],
        2 => vec![
            Point::new(-0.26 * w, -0.06 * h),
            Point::new(0.26 * w, -0.06 * h),
        ],
        _ => (0..n)
            .map(|i| {
                let a = -PI / 2.0 + TAU * i as f32 / n as f32;
                Point::new(0.34 * w * a.cos(), 0.36 * h * a.sin() - 0.06 * h)
            })
            .collect(),
    }
}

/// Worker unit centers relative to their coordinator: a ring of radius 33 (40 with more
/// than 6 workers), starting at the top and going clockwise.
pub fn unit_offsets(n: usize) -> Vec<Point> {
    let r = if n > 6 { 40.0 } else { 33.0 };
    (0..n)
        .map(|i| {
            let a = -PI / 2.0 + TAU * i as f32 / n.max(1) as f32;
            Point::new(r * a.cos(), r * a.sin())
        })
        .collect()
}

impl MapLayout {
    /// Lays out every project, and the coordinators `show` keeps.
    pub fn new(s: &Snapshot, show: impl Fn(&Coordinator) -> bool) -> Self {
        let mut projects: Vec<&Project> = s.projects.iter().collect();
        projects.sort_by(|a, b| a.id.cmp(&b.id));
        let groups: Vec<(&Project, Vec<&Coordinator>)> = projects
            .into_iter()
            .map(|p| {
                let mut cs: Vec<&Coordinator> = s
                    .coordinators
                    .iter()
                    .filter(|c| c.project == p.id && show(c))
                    .collect();
                cs.sort_by(|a, b| a.id.cmp(&b.id));
                (p, cs)
            })
            .collect();

        let sizes: Vec<(f32, f32)> = groups.iter().map(|(_, cs)| plate_size(cs.len())).collect();
        let max_w = sizes.iter().map(|s| s.0).fold(0.0, f32::max);
        let max_h = sizes.iter().map(|s| s.1).fold(0.0, f32::max);
        let n = groups.len();
        // Far enough out that plates clear the orchestrator and each other.
        let ring = (n as f32 * max_w / TAU) * 1.15;
        let rx = (max_w / 2.0 + 120.0).max(ring);
        // Below the orchestrator there is its label too.
        let ry = (max_h / 2.0 + 150.0).max(ring * 0.7);

        let mut layout = MapLayout {
            dispatcher: Point::new(46.0, -42.0),
            ..Default::default()
        };
        for (i, ((project, cs), (w, h))) in groups.into_iter().zip(sizes).enumerate() {
            // Two plates sit left and right; one sits below.
            let a = if n == 1 {
                PI / 2.0
            } else {
                -PI / 2.0 + TAU * i as f32 / n as f32 + PI / n as f32
            };
            let center = Point::new(rx * a.cos(), ry * a.sin());
            for (c, off) in cs.iter().zip(node_offsets(cs.len(), w, h)) {
                layout
                    .coordinators
                    .push((c.id.clone(), Point::new(center.x + off.x, center.y + off.y)));
            }
            layout.plates.push(Plate {
                project: project.id.clone(),
                center,
                w,
                h,
            });
        }
        layout
    }

    pub fn coordinator(&self, id: &str) -> Option<Point> {
        self.coordinators
            .iter()
            .find(|(c, _)| c == id)
            .map(|(_, p)| *p)
    }

    pub fn point(&self, node: &MapNode) -> Option<Point> {
        match node {
            MapNode::Orchestrator => Some(Point::default()),
            MapNode::Dispatcher => Some(self.dispatcher),
            MapNode::Coordinator(id) => self.coordinator(id),
        }
    }

    /// The smallest box holding every plate and the orchestrator: (top left, bottom right).
    pub fn bounds(&self) -> (Point, Point) {
        let half = ORCHESTRATOR_SIZE;
        let mut min = Point::new(-half, -half);
        let mut max = Point::new(half, half);
        for p in &self.plates {
            min.x = min.x.min(p.center.x - p.w / 2.0);
            min.y = min.y.min(p.center.y - p.h / 2.0);
            max.x = max.x.max(p.center.x + p.w / 2.0);
            // Room for the title under the plate.
            max.y = max.y.max(p.center.y + p.h / 2.0 + 36.0);
        }
        (min, max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{Scenario, snapshot};

    fn overlaps(a: &Plate, b: &Plate) -> bool {
        (a.center.x - b.center.x).abs() < (a.w + b.w) / 2.0
            && (a.center.y - b.center.y).abs() < (a.h + b.h) / 2.0
    }

    #[test]
    fn plates_clear_each_other_and_the_orchestrator() {
        for scenario in Scenario::ALL {
            let s = snapshot(scenario);
            let l = MapLayout::new(&s, |_| true);
            assert_eq!(l.plates.len(), s.projects.len());
            assert_eq!(l.coordinators.len(), s.coordinators.len());
            for (i, a) in l.plates.iter().enumerate() {
                assert!(
                    a.center.x.abs() > a.w / 2.0 + ORCHESTRATOR_SIZE / 2.0
                        || a.center.y.abs() > a.h / 2.0 + ORCHESTRATOR_SIZE / 2.0,
                    "{scenario:?}: {} covers the orchestrator",
                    a.project
                );
                for b in &l.plates[i + 1..] {
                    assert!(
                        !overlaps(a, b),
                        "{scenario:?}: {} / {}",
                        a.project,
                        b.project
                    );
                }
            }
        }
    }

    #[test]
    fn positions_are_stable_and_nodes_stay_on_their_plate() {
        let s = snapshot(Scenario::Fire);
        let a = MapLayout::new(&s, |_| true);
        let mut shuffled = s.clone();
        shuffled.coordinators.reverse();
        shuffled.projects.reverse();
        assert_eq!(a, MapLayout::new(&shuffled, |_| true));
        for c in &s.coordinators {
            let p = a.coordinator(&c.id).unwrap();
            let plate = a.plates.iter().find(|pl| pl.project == c.project).unwrap();
            assert!((p.x - plate.center.x).abs() <= plate.w / 2.0);
            assert!((p.y - plate.center.y).abs() <= plate.h / 2.0);
        }
        // Nodes on one plate keep at least a label's width apart.
        for (i, (_, p)) in a.coordinators.iter().enumerate() {
            for (_, q) in &a.coordinators[i + 1..] {
                let d = ((p.x - q.x).powi(2) + (p.y - q.y).powi(2)).sqrt();
                assert!(d > 90.0, "nodes {d} apart");
            }
        }
    }

    #[test]
    fn unit_ring_grows_past_six() {
        let six = unit_offsets(6);
        let seven = unit_offsets(7);
        assert!((six[0].y + 33.0).abs() < 0.01);
        assert!((seven[0].y + 40.0).abs() < 0.01);
        assert!(node_offsets(2, 300.0, 200.0)[0].x == -78.0);
        assert_eq!(plate_size(2).0, 340.0);
    }
}
