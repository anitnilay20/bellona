//! Identity colors for coordinators and agents (spec §3), as `0xRRGGBB`.
//!
//! None of them is amber, red, green or blue: each is at least ΔE 30 (CIE76) from every
//! status color in both themes, so identity never reads as status. Identity colors only mark
//! identity (avatar border, initial, a coordinator's map line, an agent's inner dot); they
//! never fill a status element. Agents also get a vendor glyph, so color is never the only
//! cue. Ids not listed here get a color from the UI.

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Theme {
    /// Bellona Dark.
    Dark,
    /// Catppuccin Latte.
    Latte,
}

/// `(id, dark, latte)`.
pub const COORDINATORS: &[(&str, u32, u32)] = &[
    ("api", 0xe07bd0, 0xa21caf),
    ("web", 0x7f8cff, 0x0f766e),
    ("billing", 0xc08a52, 0x6d28d9),
    ("auth", 0xa860e0, 0x8e1f5a),
    ("infra", 0x8e8a84, 0x57534e),
    ("ios", 0x84cc16, 0x556b2f),
    ("android", 0xe38a5c, 0x8b4513),
    ("docs", 0xf9a8d4, 0xc2537f),
    ("db", 0xf2a0b8, 0xb0476a),
];

/// `(agent id, dark, latte)`.
pub const AGENTS: &[(&str, u32, u32)] = &[
    ("claude", 0xd97757, 0xae5630),
    ("codex", 0xe4e4e7, 0x52525b),
    ("gemini", 0xc0e4f0, 0x0369a1),
    ("coderabbit", 0xf97316, 0xd9480f),
];

pub fn coordinator_color(id: &str, theme: Theme) -> Option<u32> {
    pick(COORDINATORS, id, theme)
}

pub fn agent_color(id: &str, theme: Theme) -> Option<u32> {
    pick(AGENTS, id, theme)
}

fn pick(table: &[(&str, u32, u32)], id: &str, theme: Theme) -> Option<u32> {
    table
        .iter()
        .find(|(k, ..)| *k == id)
        .map(|&(_, dark, latte)| match theme {
            Theme::Dark => dark,
            Theme::Latte => latte,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ok, warn, bad, info.
    const STATUS_DARK: [u32; 4] = [0x56e0c8, 0xffd166, 0xff5c8a, 0x6cb6ff];
    const STATUS_LATTE: [u32; 4] = [0x40a02b, 0xdf8e1d, 0xd20f39, 0x1e66f5];
    const LATTE_SURFACE: u32 = 0xeff1f5;

    fn linear(c: u32, shift: u32) -> f64 {
        let v = ((c >> shift) & 0xff) as f64 / 255.0;
        if v > 0.04045 {
            ((v + 0.055) / 1.055).powf(2.4)
        } else {
            v / 12.92
        }
    }

    fn lab(c: u32) -> [f64; 3] {
        let (r, g, b) = (linear(c, 16), linear(c, 8), linear(c, 0));
        let x = (r * 0.4124 + g * 0.3576 + b * 0.1805) / 0.95047;
        let y = r * 0.2126 + g * 0.7152 + b * 0.0722;
        let z = (r * 0.0193 + g * 0.1192 + b * 0.9505) / 1.08883;
        let f = |t: f64| {
            if t > 0.008856 {
                t.cbrt()
            } else {
                7.787 * t + 16.0 / 116.0
            }
        };
        [
            116.0 * f(y) - 16.0,
            500.0 * (f(x) - f(y)),
            200.0 * (f(y) - f(z)),
        ]
    }

    fn delta_e(a: u32, b: u32) -> f64 {
        let (a, b) = (lab(a), lab(b));
        ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    }

    fn contrast(a: u32, b: u32) -> f64 {
        let lum = |c| 0.2126 * linear(c, 16) + 0.7152 * linear(c, 8) + 0.0722 * linear(c, 0);
        let (hi, lo) = if lum(a) > lum(b) {
            (lum(a), lum(b))
        } else {
            (lum(b), lum(a))
        };
        (hi + 0.05) / (lo + 0.05)
    }

    fn all() -> impl Iterator<Item = (&'static str, u32, u32)> {
        COORDINATORS.iter().chain(AGENTS).copied()
    }

    #[test]
    fn identity_colors_stay_clear_of_status_colors_in_both_themes() {
        for (id, dark, latte) in all() {
            for s in STATUS_DARK {
                assert!(delta_e(dark, s) >= 30.0, "{id} dark too close to {s:06x}");
            }
            for s in STATUS_LATTE {
                assert!(delta_e(latte, s) >= 30.0, "{id} latte too close to {s:06x}");
            }
        }
    }

    #[test]
    fn latte_variants_are_readable() {
        for (id, _, latte) in all() {
            assert!(contrast(latte, LATTE_SURFACE) >= 3.0, "{id} latte contrast");
        }
    }

    #[test]
    fn coordinators_in_one_project_are_distinct() {
        let platform = ["api", "web", "billing", "auth", "infra"];
        let mobile = ["ios", "android"];
        for theme in [Theme::Dark, Theme::Latte] {
            for group in [&platform[..], &mobile[..]] {
                for (i, a) in group.iter().enumerate() {
                    for b in &group[i + 1..] {
                        let (ca, cb) = (
                            coordinator_color(a, theme).unwrap(),
                            coordinator_color(b, theme).unwrap(),
                        );
                        assert!(delta_e(ca, cb) >= 25.0, "{a}/{b} {theme:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn unknown_ids_have_no_color() {
        assert_eq!(coordinator_color("payments", Theme::Dark), None);
        assert_eq!(agent_color("claude", Theme::Latte), Some(0xae5630));
    }
}
