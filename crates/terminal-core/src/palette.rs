//! Terminal colors: the 16 ANSI colors plus foreground, background and cursor, and how
//! cell colors (named, 256-color indexed, true color) map onto them.

use alacritty_terminal::{
    term::{cell::Flags, color::Colors},
    vte::ansi::{Color, NamedColor, Rgb},
};

/// The colors a terminal draws with. The UI builds one from the app's theme.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    /// Black, red, green, yellow, blue, magenta, cyan, white, then their bright versions.
    pub ansi: [Rgb; 16],
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
}

const fn rgb(hex: u32) -> Rgb {
    Rgb {
        r: (hex >> 16) as u8,
        g: (hex >> 8) as u8,
        b: hex as u8,
    }
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            ansi: [
                rgb(0x1d1f21),
                rgb(0xe5534b),
                rgb(0x57ab5a),
                rgb(0xc69026),
                rgb(0x539bf5),
                rgb(0xb083f0),
                rgb(0x39c5cf),
                rgb(0xadbac7),
                rgb(0x636e7b),
                rgb(0xff938a),
                rgb(0x6bc46d),
                rgb(0xdaaa3f),
                rgb(0x6cb6ff),
                rgb(0xdcbdfb),
                rgb(0x56d4dd),
                rgb(0xf0f6fc),
            ],
            foreground: rgb(0xd1d7e0),
            background: rgb(0x1c1c1e),
            cursor: rgb(0xd1d7e0),
        }
    }

    pub fn light() -> Self {
        Self {
            ansi: [
                rgb(0x24292f),
                rgb(0xcf222e),
                rgb(0x116329),
                rgb(0x9a6700),
                rgb(0x0969da),
                rgb(0x8250df),
                rgb(0x1b7c83),
                rgb(0x6e7781),
                rgb(0x57606a),
                rgb(0xa40e26),
                rgb(0x1a7f37),
                rgb(0x7d4e00),
                rgb(0x218bff),
                rgb(0xa475f9),
                rgb(0x3192aa),
                rgb(0x8c959f),
            ],
            foreground: rgb(0x1f2328),
            background: rgb(0xffffff),
            cursor: rgb(0x1f2328),
        }
    }

    /// The color for a palette index as programs number them: 0–15 ANSI, 16–231 the
    /// color cube, 232–255 the gray ramp, 256 foreground, 257 background, 258 cursor.
    pub fn indexed(&self, index: usize) -> Option<Rgb> {
        Some(match index {
            0..16 => self.ansi[index],
            16..232 => {
                let i = index - 16;
                let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
                Rgb {
                    r: level(i / 36),
                    g: level((i / 6) % 6),
                    b: level(i % 6),
                }
            }
            232..256 => {
                let v = (8 + (index - 232) * 10) as u8;
                Rgb { r: v, g: v, b: v }
            }
            256 => self.foreground,
            257 => self.background,
            258 => self.cursor,
            _ => return None,
        })
    }

    /// The color a cell is drawn in. `overrides` are colors programs set (OSC 4/10/11),
    /// which win over the palette.
    pub fn resolve(&self, color: Color, overrides: &Colors) -> Rgb {
        match color {
            Color::Spec(rgb) => rgb,
            Color::Indexed(index) => overrides[index as usize]
                .or_else(|| self.indexed(index as usize))
                .unwrap_or(self.foreground),
            Color::Named(named) => {
                let index = named as usize;
                if let Some(rgb) = overrides[index] {
                    return rgb;
                }
                match named {
                    NamedColor::Foreground | NamedColor::BrightForeground => self.foreground,
                    NamedColor::Background => self.background,
                    NamedColor::Cursor => self.cursor,
                    NamedColor::DimForeground => dim(self.foreground, self.background),
                    n if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize)
                        .contains(&(n as usize)) =>
                    {
                        dim(
                            self.ansi[n as usize - NamedColor::DimBlack as usize],
                            self.background,
                        )
                    }
                    _ => self.indexed(index).unwrap_or(self.foreground),
                }
            }
        }
    }

    /// Foreground and background for a cell, after bold-is-bright, dim and inverse.
    pub fn cell_colors(
        &self,
        fg: Color,
        bg: Color,
        flags: Flags,
        overrides: &Colors,
    ) -> (Rgb, Rgb) {
        // Bold text in one of the first eight colors uses its bright version.
        let fg = match fg {
            Color::Named(n) if flags.contains(Flags::BOLD) && (n as usize) < 8 => {
                Color::Indexed(n as u8 + 8)
            }
            Color::Indexed(i) if flags.contains(Flags::BOLD) && i < 8 => Color::Indexed(i + 8),
            other => other,
        };
        let mut fg = self.resolve(fg, overrides);
        let mut bg = self.resolve(bg, overrides);
        if flags.contains(Flags::DIM) {
            fg = dim(fg, bg);
        }
        if flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        (fg, bg)
    }
}

/// Faded toward the background, so dim text reads as dim on light and dark themes alike.
fn dim(c: Rgb, bg: Rgb) -> Rgb {
    let f = |v: u8, b: u8| (v as f32 * 0.6 + b as f32 * 0.4).round() as u8;
    Rgb {
        r: f(c.r, bg.r),
        g: f(c.g, bg.g),
        b: f(c.b, bg.b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_the_256_color_space() {
        let p = Palette::dark();
        assert_eq!(p.indexed(1), Some(p.ansi[1]));
        assert_eq!(p.indexed(16), Some(Rgb { r: 0, g: 0, b: 0 }));
        assert_eq!(
            p.indexed(231),
            Some(Rgb {
                r: 255,
                g: 255,
                b: 255
            })
        );
        assert_eq!(p.indexed(196), Some(Rgb { r: 255, g: 0, b: 0 }));
        assert_eq!(p.indexed(232), Some(Rgb { r: 8, g: 8, b: 8 }));
        assert_eq!(
            p.indexed(255),
            Some(Rgb {
                r: 238,
                g: 238,
                b: 238
            })
        );
        assert_eq!(p.indexed(257), Some(p.background));
        assert_eq!(p.indexed(300), None);
    }

    #[test]
    fn applies_bold_inverse_and_overrides() {
        let p = Palette::dark();
        let none = Colors::default();
        let (fg, _) = p.cell_colors(
            Color::Named(NamedColor::Red),
            Color::Named(NamedColor::Background),
            Flags::BOLD,
            &none,
        );
        assert_eq!(fg, p.ansi[9]);
        let (fg, bg) = p.cell_colors(
            Color::Named(NamedColor::Foreground),
            Color::Named(NamedColor::Background),
            Flags::INVERSE,
            &none,
        );
        assert_eq!((fg, bg), (p.background, p.foreground));
        let mut set = Colors::default();
        set[NamedColor::Background] = Some(Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(
            p.resolve(Color::Named(NamedColor::Background), &set),
            Rgb { r: 1, g: 2, b: 3 }
        );
        assert_eq!(
            p.resolve(Color::Spec(Rgb { r: 9, g: 9, b: 9 }), &none),
            Rgb { r: 9, g: 9, b: 9 }
        );
    }
}
