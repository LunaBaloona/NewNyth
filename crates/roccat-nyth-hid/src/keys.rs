//! USB HID keyboard keys a shortcut button can send.
//!
//! The mouse stores a shortcut as a modifier bitmask plus one HID usage
//! ID (see [`crate::protocol::Button`]). Each key has a fixed `name`, the
//! identifier used in exported profile files and on the command line
//! (lower case, never containing `+`, stable across releases), and a
//! `label` for display in the GUI.

/// One keyboard key: HID usage ID, stable name and display label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Key {
    pub id: u8,
    pub name: &'static str,
    pub label: &'static str,
}

const fn key(id: u8, name: &'static str, label: &'static str) -> Key {
    Key { id, name, label }
}

/// Every key the GUI offers, in display order. `0x00` is "no key".
pub const KEYS: &[Key] = &[
    key(0x00, "none", "(none)"),
    key(0x04, "a", "A"),
    key(0x05, "b", "B"),
    key(0x06, "c", "C"),
    key(0x07, "d", "D"),
    key(0x08, "e", "E"),
    key(0x09, "f", "F"),
    key(0x0A, "g", "G"),
    key(0x0B, "h", "H"),
    key(0x0C, "i", "I"),
    key(0x0D, "j", "J"),
    key(0x0E, "k", "K"),
    key(0x0F, "l", "L"),
    key(0x10, "m", "M"),
    key(0x11, "n", "N"),
    key(0x12, "o", "O"),
    key(0x13, "p", "P"),
    key(0x14, "q", "Q"),
    key(0x15, "r", "R"),
    key(0x16, "s", "S"),
    key(0x17, "t", "T"),
    key(0x18, "u", "U"),
    key(0x19, "v", "V"),
    key(0x1A, "w", "W"),
    key(0x1B, "x", "X"),
    key(0x1C, "y", "Y"),
    key(0x1D, "z", "Z"),
    key(0x1E, "1", "1"),
    key(0x1F, "2", "2"),
    key(0x20, "3", "3"),
    key(0x21, "4", "4"),
    key(0x22, "5", "5"),
    key(0x23, "6", "6"),
    key(0x24, "7", "7"),
    key(0x25, "8", "8"),
    key(0x26, "9", "9"),
    key(0x27, "0", "0"),
    key(0x28, "enter", "Enter"),
    key(0x29, "escape", "Escape"),
    key(0x2A, "backspace", "Backspace"),
    key(0x2B, "tab", "Tab"),
    key(0x2C, "space", "Space"),
    key(0x2D, "minus", "- (minus)"),
    key(0x2E, "equals", "= (equals)"),
    key(0x2F, "left_bracket", "[ (left bracket)"),
    key(0x30, "right_bracket", "] (right bracket)"),
    key(0x31, "backslash", "\\ (backslash)"),
    key(0x33, "semicolon", "; (semicolon)"),
    key(0x34, "apostrophe", "' (apostrophe)"),
    key(0x35, "grave", "` (grave)"),
    key(0x36, "comma", ", (comma)"),
    key(0x37, "period", ". (period)"),
    key(0x38, "slash", "/ (slash)"),
    key(0x39, "caps_lock", "Caps Lock"),
    key(0x3A, "f1", "F1"),
    key(0x3B, "f2", "F2"),
    key(0x3C, "f3", "F3"),
    key(0x3D, "f4", "F4"),
    key(0x3E, "f5", "F5"),
    key(0x3F, "f6", "F6"),
    key(0x40, "f7", "F7"),
    key(0x41, "f8", "F8"),
    key(0x42, "f9", "F9"),
    key(0x43, "f10", "F10"),
    key(0x44, "f11", "F11"),
    key(0x45, "f12", "F12"),
    key(0x46, "print_screen", "Print Screen"),
    key(0x47, "scroll_lock", "Scroll Lock"),
    key(0x48, "pause", "Pause"),
    key(0x49, "insert", "Insert"),
    key(0x4A, "home", "Home"),
    key(0x4B, "page_up", "Page Up"),
    key(0x4C, "delete", "Delete"),
    key(0x4D, "end", "End"),
    key(0x4E, "page_down", "Page Down"),
    key(0x4F, "right_arrow", "Right Arrow"),
    key(0x50, "left_arrow", "Left Arrow"),
    key(0x51, "down_arrow", "Down Arrow"),
    key(0x52, "up_arrow", "Up Arrow"),
    key(0x53, "num_lock", "Num Lock"),
    key(0x54, "numpad_slash", "Numpad /"),
    key(0x55, "numpad_asterisk", "Numpad *"),
    key(0x56, "numpad_minus", "Numpad -"),
    key(0x57, "numpad_plus", "Numpad +"),
    key(0x58, "numpad_enter", "Numpad Enter"),
    key(0x59, "numpad_1", "Numpad 1"),
    key(0x5A, "numpad_2", "Numpad 2"),
    key(0x5B, "numpad_3", "Numpad 3"),
    key(0x5C, "numpad_4", "Numpad 4"),
    key(0x5D, "numpad_5", "Numpad 5"),
    key(0x5E, "numpad_6", "Numpad 6"),
    key(0x5F, "numpad_7", "Numpad 7"),
    key(0x60, "numpad_8", "Numpad 8"),
    key(0x61, "numpad_9", "Numpad 9"),
    key(0x62, "numpad_0", "Numpad 0"),
    key(0x63, "numpad_period", "Numpad ."),
    key(0x65, "menu", "Menu / Application"),
    key(0x68, "f13", "F13"),
    key(0x69, "f14", "F14"),
    key(0x6A, "f15", "F15"),
    key(0x6B, "f16", "F16"),
    key(0x6C, "f17", "F17"),
    key(0x6D, "f18", "F18"),
    key(0x6E, "f19", "F19"),
    key(0x6F, "f20", "F20"),
    key(0x70, "f21", "F21"),
    key(0x71, "f22", "F22"),
    key(0x72, "f23", "F23"),
    key(0x73, "f24", "F24"),
];

/// The key with HID usage ID `id`, if it is in the table.
pub fn by_id(id: u8) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.id == id)
}

/// The key named `name` (case-insensitive), if any.
pub fn by_name(name: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.name.eq_ignore_ascii_case(name))
}

/// Display label for a key ID, or `"Unknown"`.
pub fn label(id: u8) -> &'static str {
    by_id(id).map_or("Unknown", |k| k.label)
}

/// Shortcut modifier bits in [`crate::protocol::Button::modifier`], with
/// their stable names. Bit 0 has no known meaning.
pub const MODIFIERS: &[(u8, &str)] = &[
    (1 << 2, "ctrl"),
    (1 << 1, "shift"),
    (1 << 3, "alt"),
    (1 << 4, "super"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_names_are_unique() {
        for (i, a) in KEYS.iter().enumerate() {
            for b in &KEYS[i + 1..] {
                assert_ne!(a.id, b.id, "duplicate id {:#04x}", a.id);
                assert_ne!(a.name, b.name, "duplicate name {}", a.name);
            }
        }
    }

    #[test]
    fn names_are_plain_identifiers() {
        for k in KEYS {
            assert!(
                !k.name.is_empty()
                    && k.name
                        .bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
                "{:?}",
                k
            );
        }
    }

    #[test]
    fn lookups_round_trip() {
        assert_eq!(by_name("A").map(|k| k.id), Some(0x04));
        assert_eq!(by_name("numpad_plus").map(|k| k.id), Some(0x57));
        assert_eq!(by_name("minus").map(|k| k.label), Some("- (minus)"));
        assert_eq!(label(0x28), "Enter");
        assert_eq!(label(0xEE), "Unknown");
        for k in KEYS {
            assert_eq!(by_name(k.name), Some(k));
            assert_eq!(by_id(k.id), Some(k));
        }
    }
}
