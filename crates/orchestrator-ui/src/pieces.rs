//! The built-in board pieces as SVG, for other screens that draw them (setup's board
//! preview). The tabletop map draws the same files.

const ORCHESTRATOR_SVG: &str = include_str!("../assets/pieces/orchestrator.svg");
const COORDINATOR_SVG: &str = include_str!("../assets/pieces/coordinator.svg");
const WORKER_SVG: &str = include_str!("../assets/pieces/worker.svg");

/// Which of the three pieces.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Piece {
    Orchestrator,
    Coordinator,
    Worker,
}

/// The built-in piece in `accent` (`0xRRGGBB`), lighter and darker tones mixed from it.
pub fn builtin_svg(piece: Piece, accent: u32) -> String {
    let svg = match piece {
        Piece::Orchestrator => ORCHESTRATOR_SVG,
        Piece::Coordinator => COORDINATOR_SVG,
        Piece::Worker => WORKER_SVG,
    };
    svg.replace("{{accent_light}}", &hex(mix(accent, 0xffffff, 0.4)))
        .replace("{{accent_dark}}", &hex(mix(accent, 0x000000, 0.35)))
        .replace("{{accent}}", &hex(accent))
}

fn mix(a: u32, b: u32, t: f32) -> u32 {
    let ch = |v: u32, shift: u32| ((v >> shift) & 0xff) as f32;
    [16, 8, 0].iter().fold(0, |acc, &shift| {
        let v = ch(a, shift) + (ch(b, shift) - ch(a, shift)) * t;
        acc | ((v.round().clamp(0.0, 255.0) as u32) << shift)
    })
}

fn hex(c: u32) -> String {
    format!("#{c:06x}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_placeholder_is_filled() {
        for piece in [Piece::Orchestrator, Piece::Coordinator, Piece::Worker] {
            let svg = builtin_svg(piece, 0x8a84f6);
            assert!(!svg.contains("{{"), "{piece:?}");
            assert!(svg.contains("#8a84f6"));
        }
        assert_eq!(mix(0x000000, 0xffffff, 0.5), 0x808080);
    }
}
