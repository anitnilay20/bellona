//! An agent's monogram and colour. The identity palette leaves out the four status hues
//! (success, warning, danger, info, ±25°), so an agent's colour never reads as a state.

use crate::providers;

/// Twelve identity colours (RGB). Slot 0, violet, is for providers not named yet.
pub const IDENTITY_PALETTE: [u32; 12] = [
    0xa78bfa, // violet
    0x8a84f6, // indigo
    0xc084fc, // purple
    0xe879f9, // fuchsia
    0xf472b6, // pink
    0x2dd4bf, // teal
    0xa3e635, // lime
    0xe4e4e7, // zinc
    0xa8a29e, // stone
    0x5eead4, // light teal
    0xf0abfc, // light fuchsia
    0xc4b5fd, // light violet
];

/// The Domain palette (index = `Domain::colour_slot`).
pub const DOMAIN_PALETTE: [u32; 8] = [
    0xd946ef, 0x14b8a6, 0xa78bfa, 0xec4899, 0x78716c, 0x84cc16, 0xfdba74, 0xf9a8d4,
];

/// Two letters: the first letters of the first two words, else the first two letters.
/// A provider's own monogram wins when the registry gives one.
pub fn monogram(display_name: &str, provider: Option<&str>) -> String {
    if let Some(mono) = provider
        .and_then(providers::get)
        .and_then(|p| p.mono.clone())
    {
        return mono;
    }
    let words: Vec<&str> = display_name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let letters: String = match words.as_slice() {
        [] => "?".into(),
        [one] => one.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
    };
    letters.to_uppercase()
}

/// FNV-1a: stable across runs and builds.
fn hash(s: &str) -> u64 {
    s.bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The slot for a new agent: `hash(provider or agent id) % 12`, or the next free one if
/// another agent in the workspace has it. Unknown providers get violet (slot 0) until named.
pub fn color_slot(provider: Option<&str>, agent_id: &str, taken: &[u8]) -> u8 {
    let n = IDENTITY_PALETTE.len() as u8;
    let start = match provider {
        Some(p) if !p.is_empty() => (hash(p) % u64::from(n)) as u8,
        _ if agent_id.is_empty() => 0,
        _ => (hash(agent_id) % u64::from(n)) as u8,
    };
    (0..n)
        .map(|i| (start + i) % n)
        .find(|slot| !taken.contains(slot))
        .unwrap_or(start)
}

/// The colour for a slot.
pub fn color(slot: u8) -> u32 {
    IDENTITY_PALETTE[usize::from(slot) % IDENTITY_PALETTE.len()]
}

pub fn domain_color(slot: u8) -> u32 {
    DOMAIN_PALETTE[usize::from(slot) % DOMAIN_PALETTE.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monograms() {
        assert_eq!(monogram("Team gateway", None), "TG");
        assert_eq!(monogram("my agent", None), "MA");
        assert_eq!(monogram("ollama", None), "OL");
        assert_eq!(monogram("Codex CLI", Some("codex")), "CX");
        assert_eq!(monogram("", None), "?");
    }

    #[test]
    fn slots_are_stable_and_avoid_collisions() {
        let a = color_slot(Some("codex"), "x", &[]);
        assert_eq!(a, color_slot(Some("codex"), "y", &[]));
        let b = color_slot(Some("codex"), "y", &[a]);
        assert_ne!(a, b);
        assert_eq!(color_slot(None, "", &[]), 0);
    }

    #[test]
    fn the_palette_avoids_status_hues() {
        // Hue of an RGB colour, in degrees, and its saturation.
        fn hue_sat(rgb: u32) -> (f32, f32) {
            let (r, g, b) = (
                ((rgb >> 16) & 0xff) as f32 / 255.0,
                ((rgb >> 8) & 0xff) as f32 / 255.0,
                (rgb & 0xff) as f32 / 255.0,
            );
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let d = max - min;
            if d < 0.08 {
                return (0.0, 0.0);
            }
            let h = if max == r {
                60.0 * (((g - b) / d) % 6.0)
            } else if max == g {
                60.0 * ((b - r) / d + 2.0)
            } else {
                60.0 * ((r - g) / d + 4.0)
            };
            ((h + 360.0) % 360.0, d)
        }
        // danger 0°, warning 40°, success 140°, info 210°.
        for c in IDENTITY_PALETTE {
            let (h, s) = hue_sat(c);
            if s == 0.0 {
                continue;
            }
            for status in [0.0f32, 40.0, 140.0, 210.0] {
                let d = (h - status).abs().min(360.0 - (h - status).abs());
                assert!(d >= 25.0, "{c:06x} at {h}° is within 25° of {status}°");
            }
        }
    }
}
