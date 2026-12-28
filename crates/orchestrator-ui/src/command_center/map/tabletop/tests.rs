use super::{Iso, sized, worker_spots};

#[test]
fn a_small_svg_is_drawn_at_192_px_and_keeps_its_drawing() {
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64" viewBox="0 0 64 64"><path stroke-width="2" d="M0 0"/></svg>"#;
    let out = sized(svg).unwrap();
    assert!(out.contains(r#"width="192" height="192""#), "{out}");
    assert!(out.contains(r#"viewBox="0 0 64 64""#));
    assert!(out.contains(r#"stroke-width="2""#));
    assert!(!out.contains(r#"width="64""#));
}

#[test]
fn an_svg_without_a_view_box_gets_one_from_its_size() {
    let out = sized(r#"<svg width="32px" height="16px"><g/></svg>"#).unwrap();
    assert!(out.contains(r#"viewBox="0 0 32 16""#), "{out}");
    assert!(out.contains(r#"width="192" height="96""#), "{out}");
}

#[test]
fn what_is_not_an_svg_is_not_a_piece() {
    assert!(sized("<html></html>").is_none());
    assert!(sized("<svg width='1'>").is_none());
}

#[test]
fn many_workers_stand_in_more_than_one_ring() {
    let spots = worker_spots(16);
    assert_eq!(spots.len(), 16);
    let r = |p: &(f32, f32)| (p.0 * p.0 + p.1 * p.1).sqrt();
    assert!(spots[..8].iter().all(|p| (r(p) - 50.0).abs() < 0.01));
    assert!(spots[8..].iter().all(|p| (r(p) - 78.0).abs() < 0.01));
    assert!(worker_spots(0).is_empty());
}

#[test]
fn the_board_turns_the_layout_45_degrees_at_2_to_1() {
    let iso = Iso {
        zoom: 1.0,
        origin: (0.0, 0.0),
    };
    let (x, y) = iso.at(100.0, 0.0);
    assert!((x - 70.71).abs() < 0.1 && (y - 35.36).abs() < 0.1);
    let (x, y) = iso.at(0.0, 100.0);
    assert!((x + 70.71).abs() < 0.1 && (y - 35.36).abs() < 0.1);
}
