//! Keys, pastes and mouse events as the bytes terminal programs expect (xterm style).

/// Modifier keys held during a key press or mouse event.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub alt: bool,
    pub ctrl: bool,
    /// ⌘ on macOS. Keys with it are app shortcuts, never sent to the program.
    pub cmd: bool,
}

impl Mods {
    /// The xterm modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    fn param(self) -> u8 {
        1 + self.shift as u8 + 2 * self.alt as u8 + 4 * self.ctrl as u8
    }

    fn any(self) -> bool {
        self.shift || self.alt || self.ctrl
    }
}

/// The bytes for a key press, or `None` when the key is plain text (sent through text
/// input, so dead keys and input methods work) or an app shortcut.
///
/// `key` is the key's name (`"a"`, `"enter"`, `"up"`, `"f5"`); `app_cursor` is the
/// terminal's application-cursor mode; with `option_as_meta`, ⌥ sends ESC before the key
/// (readline's ⌥B / ⌥F word moves) instead of typing a special character.
pub fn encode_key(
    key: &str,
    mods: Mods,
    app_cursor: bool,
    option_as_meta: bool,
) -> Option<Vec<u8>> {
    if mods.cmd {
        return None;
    }
    let esc_prefix = |mut bytes: Vec<u8>| {
        if mods.alt {
            bytes.insert(0, 0x1b);
        }
        Some(bytes)
    };
    // Cursor keys: CSI or SS3 (application mode), with a modifier parameter when held.
    let cursor = |letter: u8| {
        Some(if mods.any() {
            format!("\x1b[1;{}{}", mods.param(), letter as char).into_bytes()
        } else if app_cursor {
            vec![0x1b, b'O', letter]
        } else {
            vec![0x1b, b'[', letter]
        })
    };
    let tilde = |code: u8| {
        Some(
            if mods.any() {
                format!("\x1b[{code};{}~", mods.param())
            } else {
                format!("\x1b[{code}~")
            }
            .into_bytes(),
        )
    };
    let function = |letter: u8| {
        Some(if mods.any() {
            format!("\x1b[1;{}{}", mods.param(), letter as char).into_bytes()
        } else {
            vec![0x1b, b'O', letter]
        })
    };
    match key {
        "enter" => esc_prefix(vec![b'\r']),
        "tab" if mods.shift => Some(b"\x1b[Z".to_vec()),
        "tab" => esc_prefix(vec![b'\t']),
        "backspace" if mods.ctrl => esc_prefix(vec![0x08]),
        "backspace" => esc_prefix(vec![0x7f]),
        "escape" => Some(vec![0x1b]),
        "space" if mods.ctrl => esc_prefix(vec![0]),
        "space" if mods.alt && option_as_meta => Some(b"\x1b ".to_vec()),
        "up" => cursor(b'A'),
        "down" => cursor(b'B'),
        "right" => cursor(b'C'),
        "left" => cursor(b'D'),
        "home" => cursor(b'H'),
        "end" => cursor(b'F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => function(b'P'),
        "f2" => function(b'Q'),
        "f3" => function(b'R'),
        "f4" => function(b'S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        _ => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return None;
            };
            if mods.ctrl {
                let byte = match c.to_ascii_lowercase() {
                    c @ 'a'..='z' => c as u8 & 0x1f,
                    '@' | '2' | ' ' => 0,
                    '[' | '3' => 0x1b,
                    '\\' | '4' => 0x1c,
                    ']' | '5' => 0x1d,
                    '^' | '6' => 0x1e,
                    '_' | '-' | '7' | '/' => 0x1f,
                    '8' | '?' => 0x7f,
                    _ => return None,
                };
                return esc_prefix(vec![byte]);
            }
            if mods.alt && option_as_meta && c.is_ascii() {
                let c = if mods.shift {
                    c.to_ascii_uppercase()
                } else {
                    c
                };
                return Some(vec![0x1b, c as u8]);
            }
            None
        }
    }
}

/// Pasted text. With bracketed paste on, programs see it marked as a paste (so a shell
/// doesn't run pasted lines); escape characters are dropped so the paste can't end the
/// bracket early. Otherwise newlines become carriage returns, as typed.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    if bracketed {
        let clean: String = text.chars().filter(|&c| c != '\x1b').collect();
        format!("\x1b[200~{clean}\x1b[201~").into_bytes()
    } else {
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

/// A mouse button or wheel direction for mouse reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    /// Motion with no button held.
    None,
    WheelUp,
    WheelDown,
}

/// A mouse event for programs that asked for mouse reports (vim, htop, tmux). `column`
/// and `row` start at 0. `sgr` is the terminal's SGR mouse mode; without it the legacy
/// encoding is used, which can't report past column or row 222.
pub fn encode_mouse(
    button: MouseButton,
    pressed: bool,
    motion: bool,
    column: usize,
    row: usize,
    mods: Mods,
    sgr: bool,
) -> Option<Vec<u8>> {
    let mut code: u8 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::None => 3,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };
    if motion {
        code += 32;
    }
    code += 4 * mods.shift as u8 + 8 * mods.alt as u8 + 16 * mods.ctrl as u8;
    if sgr {
        let end = if pressed { 'M' } else { 'm' };
        return Some(format!("\x1b[<{code};{};{}{end}", column + 1, row + 1).into_bytes());
    }
    if column > 222 || row > 222 {
        return None;
    }
    let code = if pressed { code } else { 3 + (code & !3) };
    Some(vec![
        0x1b,
        b'[',
        b'M',
        32 + code,
        33 + column as u8,
        33 + row as u8,
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Mods = Mods {
        shift: false,
        alt: false,
        ctrl: false,
        cmd: false,
    };

    fn key(k: &str, mods: Mods) -> Option<Vec<u8>> {
        encode_key(k, mods, false, true)
    }

    #[test]
    fn encodes_special_keys() {
        assert_eq!(key("enter", NONE), Some(b"\r".to_vec()));
        assert_eq!(key("backspace", NONE), Some(vec![0x7f]));
        assert_eq!(key("up", NONE), Some(b"\x1b[A".to_vec()));
        assert_eq!(encode_key("up", NONE, true, true), Some(b"\x1bOA".to_vec()));
        assert_eq!(
            key("right", Mods { ctrl: true, ..NONE }),
            Some(b"\x1b[1;5C".to_vec())
        );
        assert_eq!(
            key(
                "tab",
                Mods {
                    shift: true,
                    ..NONE
                }
            ),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(key("pageup", NONE), Some(b"\x1b[5~".to_vec()));
        assert_eq!(key("f1", NONE), Some(b"\x1bOP".to_vec()));
        assert_eq!(
            key(
                "f5",
                Mods {
                    shift: true,
                    ..NONE
                }
            ),
            Some(b"\x1b[15;2~".to_vec())
        );
    }

    #[test]
    fn encodes_control_and_meta() {
        assert_eq!(key("c", Mods { ctrl: true, ..NONE }), Some(vec![3]));
        assert_eq!(key("[", Mods { ctrl: true, ..NONE }), Some(vec![0x1b]));
        assert_eq!(
            key("b", Mods { alt: true, ..NONE }),
            Some(b"\x1bb".to_vec())
        );
        assert_eq!(
            encode_key("b", Mods { alt: true, ..NONE }, false, false),
            None
        );
        // Plain text and ⌘ shortcuts are not encoded here.
        assert_eq!(key("a", NONE), None);
        assert_eq!(key("c", Mods { cmd: true, ..NONE }), None);
    }

    #[test]
    fn encodes_pastes() {
        assert_eq!(encode_paste("a\nb", false), b"a\rb".to_vec());
        assert_eq!(
            encode_paste("a\x1b[201~b", true),
            b"\x1b[200~a[201~b\x1b[201~".to_vec()
        );
    }

    #[test]
    fn encodes_mouse_reports() {
        assert_eq!(
            encode_mouse(MouseButton::Left, true, false, 4, 9, NONE, true),
            Some(b"\x1b[<0;5;10M".to_vec())
        );
        assert_eq!(
            encode_mouse(MouseButton::WheelUp, true, false, 0, 0, NONE, true),
            Some(b"\x1b[<64;1;1M".to_vec())
        );
        assert_eq!(
            encode_mouse(MouseButton::Left, false, false, 0, 0, NONE, false),
            Some(vec![0x1b, b'[', b'M', 35, 33, 33])
        );
    }
}
