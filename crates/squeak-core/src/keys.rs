//! Names for things a mouse button can do.

use serde::{Deserialize, Serialize};

const KEYBOARD: u8 = 0x51;
const MEDIA: u8 = 0x61;
const MAX_KEYS: usize = 4;

/// Actions that need no key codes. `dpi` switches to the next DPI level.
pub const SIMPLE: &[(&str, u8)] = &[
    ("left", 1),
    ("right", 2),
    ("middle", 3),
    ("back", 4),
    ("forward", 5),
    ("mouse6", 6),
    ("mouse7", 7),
    ("mouse8", 8),
    ("scroll_up", 0x31),
    ("scroll_down", 0x32),
    ("scroll_left", 0x33),
    ("scroll_right", 0x34),
    ("dpi", 0x30),
    ("disabled", 0x00),
];

/// USB consumer-control codes.
pub const MEDIA_KEYS: &[(&str, u8)] = &[
    ("play_pause", 0xcd),
    ("next_track", 0xb5),
    ("previous_track", 0xb6),
    ("stop", 0xb7),
    ("mute", 0xe2),
    ("volume_up", 0xe9),
    ("volume_down", 0xea),
];

/// USB keyboard codes, besides letters, digits and F-keys. Symbols are named
/// after their US-layout position. The first name for a code is the main one.
const KEYS: &[(&str, u8)] = &[
    ("-", 0x2d),
    ("=", 0x2e),
    ("plus", 0x2e),
    ("[", 0x2f),
    ("]", 0x30),
    ("\\", 0x31),
    (";", 0x33),
    ("'", 0x34),
    ("`", 0x35),
    (",", 0x36),
    (".", 0x37),
    ("/", 0x38),
    ("enter", 0x28),
    ("escape", 0x29),
    ("esc", 0x29),
    ("backspace", 0x2a),
    ("tab", 0x2b),
    ("space", 0x2c),
    ("caps_lock", 0x39),
    ("print_screen", 0x46),
    ("scroll_lock", 0x47),
    ("pause", 0x48),
    ("insert", 0x49),
    ("home", 0x4a),
    ("page_up", 0x4b),
    ("delete", 0x4c),
    ("end", 0x4d),
    ("page_down", 0x4e),
    ("arrow_right", 0x4f),
    ("arrow_left", 0x50),
    ("arrow_down", 0x51),
    ("arrow_up", 0x52),
    ("num_lock", 0x53),
    ("num_divide", 0x54),
    ("num_multiply", 0x55),
    ("num_minus", 0x56),
    ("num_plus", 0x57),
    ("num_enter", 0x58),
    ("num1", 0x59),
    ("num2", 0x5a),
    ("num3", 0x5b),
    ("num4", 0x5c),
    ("num5", 0x5d),
    ("num6", 0x5e),
    ("num7", 0x5f),
    ("num8", 0x60),
    ("num9", 0x61),
    ("num0", 0x62),
    ("num_period", 0x63),
    ("iso_backslash", 0x64),
    ("menu", 0x65),
    ("ctrl", 0xe0),
    ("shift", 0xe1),
    ("alt", 0xe2),
    ("super", 0xe3),
    ("win", 0xe3),
    ("right_ctrl", 0xe4),
    ("right_shift", 0xe5),
    ("right_alt", 0xe6),
    ("right_super", 0xe7),
];

fn code_of(table: &[(&str, u8)], name: &str) -> Option<u8> {
    table.iter().find(|(n, _)| *n == name).map(|&(_, code)| code)
}

fn name_of(table: &[(&'static str, u8)], code: u8) -> Option<&'static str> {
    table.iter().find(|&&(_, c)| c == code).map(|&(name, _)| name)
}

/// Names of all keys on a keyboard, letters first.
pub fn all_keys() -> Vec<String> {
    (0..=u8::MAX).filter_map(key_name).collect()
}

/// The PC scan code of a USB keyboard code, and whether it has the E0 prefix.
pub(crate) fn scan_code(key: u8) -> Option<(u8, bool)> {
    /// For USB codes 4 (A) to 0x38 (/).
    const MAIN: [u8; 53] = [
        0x1e, 0x30, 0x2e, 0x20, 0x12, 0x21, 0x22, 0x23, 0x17, 0x24, 0x25, 0x26, 0x32, 0x31, 0x18, 0x19, 0x10, 0x13,
        0x1f, 0x14, 0x16, 0x2f, 0x11, 0x2d, 0x15, 0x2c, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0a, 0x0b,
        0x1c, 0x01, 0x0e, 0x0f, 0x39, 0x0c, 0x0d, 0x1a, 0x1b, 0x2b, 0x2b, 0x27, 0x28, 0x29, 0x33, 0x34, 0x35,
    ];
    /// For the number pad, 1 to 9, 0 and the period.
    const PAD: [u8; 11] = [0x4f, 0x50, 0x51, 0x4b, 0x4c, 0x4d, 0x47, 0x48, 0x49, 0x52, 0x53];
    Some(match key {
        0x04..=0x38 => (MAIN[usize::from(key) - 4], false),
        0x39 => (0x3a, false),
        0x3a..=0x43 => (0x3b + key - 0x3a, false),
        0x44 | 0x45 => (0x57 + key - 0x44, false),
        0x46 => (0x37, true),
        0x47 => (0x46, false),
        0x49 => (0x52, true),
        0x4a => (0x47, true),
        0x4b => (0x49, true),
        0x4c => (0x53, true),
        0x4d => (0x4f, true),
        0x4e => (0x51, true),
        0x4f => (0x4d, true),
        0x50 => (0x4b, true),
        0x51 => (0x50, true),
        0x52 => (0x48, true),
        0x53 => (0x45, true),
        0x54 => (0x35, true),
        0x55 => (0x37, false),
        0x56 => (0x4a, false),
        0x57 => (0x4e, false),
        0x58 => (0x1c, true),
        0x59..=0x63 => (PAD[usize::from(key) - 0x59], false),
        0x64 => (0x56, false),
        0x65 => (0x5d, true),
        0x68..=0x72 => (0x64 + key - 0x68, false),
        0x73 => (0x76, false),
        0xe0 => (0x1d, false),
        0xe1 => (0x2a, false),
        0xe2 => (0x38, false),
        0xe3 => (0x5b, true),
        0xe4 => (0x1d, true),
        0xe5 => (0x36, false),
        0xe6 => (0x38, true),
        0xe7 => (0x5c, true),
        _ => return None,
    })
}

/// What a button does. Parsed from text such as `"back"`, `"dpi"` or `"ctrl+shift+t"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Action {
    text: String,
    pub function: u8,
    pub keys: Vec<u8>,
}

impl Action {
    pub const LEFT_CLICK: u8 = 1;
    pub(crate) const KEYBOARD: u8 = KEYBOARD;
    pub(crate) const MEDIA: u8 = MEDIA;

    /// The text this action was written as.
    pub fn as_str(&self) -> &str {
        &self.text
    }

    /// Names an action from the codes the mouse uses, if we know them.
    pub fn from_codes(function: u8, keys: &[u8]) -> Option<Self> {
        let keys = &keys[..keys.iter().rposition(|&k| k != 0).map_or(0, |i| i + 1)];
        let text = match function {
            KEYBOARD => keys.iter().map(|&k| key_name(k)).collect::<Option<Vec<_>>>()?.join("+"),
            MEDIA => name_of(MEDIA_KEYS, *keys.first()?)?.into(),
            _ => name_of(SIMPLE, function)?.into(),
        };
        Self::try_from(text).ok()
    }

    /// The action a button has out of the box.
    pub fn factory(button: usize) -> Self {
        let name = match button {
            1 => "left",
            2 => "right",
            3 => "middle",
            4 => "back",
            5 => "forward",
            6 => "dpi",
            7 => "f1",
            8 => "f2",
            9 => "f3",
            _ => "disabled",
        };
        Self::try_from(name.to_owned()).expect("built-in names are valid")
    }
}

impl From<Action> for String {
    fn from(action: Action) -> Self {
        action.text
    }
}

impl TryFrom<String> for Action {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        let name = text.trim().to_ascii_lowercase();
        if let Some(function) = code_of(SIMPLE, &name) {
            return Ok(Action { text, function, keys: vec![] });
        }
        if let Some(code) = code_of(MEDIA_KEYS, &name) {
            return Ok(Action { text, function: MEDIA, keys: vec![code] });
        }
        let keys: Vec<u8> = name
            .split('+')
            .map(|k| key(k.trim()).ok_or_else(|| format!("unknown action or key \"{}\"", k.trim())))
            .collect::<Result<_, _>>()?;
        if keys.len() > MAX_KEYS {
            return Err(format!("\"{text}\" has more than {MAX_KEYS} keys"));
        }
        Ok(Action { text, function: KEYBOARD, keys })
    }
}

pub(crate) fn key(name: &str) -> Option<u8> {
    match name.as_bytes() {
        [c @ b'a'..=b'z'] => return Some(0x04 + c - b'a'),
        [c @ b'1'..=b'9'] => return Some(0x1e + c - b'1'),
        b"0" => return Some(0x27),
        _ => {}
    }
    match name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
        Some(n @ 1..=12) => Some(0x3a + n - 1),
        Some(n @ 13..=24) => Some(0x68 + n - 13),
        _ => code_of(KEYS, name),
    }
}

pub(crate) fn key_name(code: u8) -> Option<String> {
    Some(match code {
        0x04..=0x1d => char::from(b'a' + code - 0x04).into(),
        0x1e..=0x26 => char::from(b'1' + code - 0x1e).into(),
        0x27 => "0".into(),
        0x3a..=0x45 => format!("f{}", code - 0x3a + 1),
        0x68..=0x73 => format!("f{}", code - 0x68 + 13),
        _ => name_of(KEYS, code)?.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> Result<(u8, Vec<u8>), String> {
        Action::try_from(text.to_owned()).map(|a| (a.function, a.keys))
    }

    #[test]
    fn parses_actions() {
        assert_eq!(parse("back").unwrap(), (4, vec![]));
        assert_eq!(parse("Ctrl + Shift+T").unwrap(), (0x51, vec![0xe0, 0xe1, 0x17]));
        assert_eq!(parse("f13").unwrap(), (0x51, vec![0x68]));
        assert_eq!(parse("0").unwrap(), (0x51, vec![0x27]));
        assert_eq!(parse("volume_up").unwrap(), (0x61, vec![0xe9]));
    }

    #[test]
    fn codes_and_names_agree() {
        for code in 1..=u8::MAX {
            if let Some(name) = key_name(code) {
                assert_eq!(key(&name), Some(code), "{name}");
                // Pause has a scan code unlike any other.
                assert_eq!(scan_code(code).is_some(), code != 0x48, "{name}");
            }
        }
        assert_eq!(all_keys()[..2], ["a", "b"]);
        // A few from the far ends of the tables.
        let scan = |name| scan_code(key(name).unwrap()).unwrap();
        assert_eq!([scan("a"), scan("z"), scan("0"), scan("/")].map(|(code, _)| code), [0x1e, 0x2c, 0x0b, 0x35]);
        assert_eq!(
            [scan("f10"), scan("f12"), scan("f24"), scan("num7")].map(|(code, _)| code),
            [0x44, 0x58, 0x76, 0x47]
        );
        let named = |function, keys: &[u8]| Action::from_codes(function, keys).map(String::from);
        assert_eq!(named(0x51, &[0xe0, 0x06, 0, 0]).as_deref(), Some("ctrl+c"));
        assert_eq!(named(0x51, &[0x33, 0, 0, 0]).as_deref(), Some(";"));
        assert_eq!(named(0x61, &[0xcd]).as_deref(), Some("play_pause"));
        assert_eq!(named(0x30, &[0; 4]).as_deref(), Some("dpi"));
        assert_eq!(named(0x51, &[]), None);
        assert_eq!(named(0x71, &[1]), None);
    }

    #[test]
    fn rejects_unknown_and_long_combos() {
        for bad in ["", "ctrl+", "warp", "f0", "f25", "a+b+c+d+e"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }
}
