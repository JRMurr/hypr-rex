//! Keys the window keeps for itself, as Ghostty does.

use gpui::Keystroke;

/// How much a key changes the font's size.
const FONT_STEP: f32 = 1.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shortcut {
    Copy,
    Paste,
    /// Paste what was selected last.
    PasteSelection,
    PageUp,
    PageDown,
    Top,
    Bottom,
    Find,
    /// The font, by so much.
    Resize(f32),
    UsualSize,
}

pub fn shortcut(key: &Keystroke) -> Option<Shortcut> {
    let held = key.modifiers;
    if held.alt || held.platform {
        return None;
    }
    // Which of these need Shift depends on the keyboard's layout.
    match key.key.as_str() {
        "=" | "+" if held.control => return Some(Shortcut::Resize(FONT_STEP)),
        "-" if held.control => return Some(Shortcut::Resize(-FONT_STEP)),
        "0" if held.control => return Some(Shortcut::UsualSize),
        _ if !held.shift => return None,
        _ => {}
    }
    match (held.control, key.key.as_str()) {
        (true, "c") => Some(Shortcut::Copy),
        (true, "v") => Some(Shortcut::Paste),
        (true, "f") => Some(Shortcut::Find),
        (false, "insert") => Some(Shortcut::PasteSelection),
        (false, "pageup") => Some(Shortcut::PageUp),
        (false, "pagedown") => Some(Shortcut::PageDown),
        (false, "home") => Some(Shortcut::Top),
        (false, "end") => Some(Shortcut::Bottom),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pressed(keys: &'static str) -> Option<Shortcut> {
        shortcut(&Keystroke::parse(keys).unwrap())
    }

    #[test]
    fn copies_and_pastes_with_shift_only() {
        assert_eq!(pressed("ctrl-shift-c"), Some(Shortcut::Copy));
        assert_eq!(pressed("ctrl-shift-v"), Some(Shortcut::Paste));
        assert_eq!(pressed("shift-insert"), Some(Shortcut::PasteSelection));
        // The program's own.
        assert_eq!(pressed("ctrl-c"), None);
        assert_eq!(pressed("ctrl-v"), None);
        assert_eq!(pressed("ctrl-alt-shift-v"), None);
    }

    #[test]
    fn sizes_the_font_with_control() {
        assert_eq!(pressed("ctrl-="), Some(Shortcut::Resize(1.)));
        assert_eq!(pressed("ctrl-shift-+"), Some(Shortcut::Resize(1.)));
        assert_eq!(pressed("ctrl--"), Some(Shortcut::Resize(-1.)));
        assert_eq!(pressed("ctrl-0"), Some(Shortcut::UsualSize));
        assert_eq!(pressed("="), None);
        assert_eq!(pressed("ctrl-alt-0"), None);
    }

    #[test]
    fn finds_with_shift_only() {
        assert_eq!(pressed("ctrl-shift-f"), Some(Shortcut::Find));
        assert_eq!(pressed("ctrl-f"), None);
    }

    #[test]
    fn pages_with_shift_only() {
        assert_eq!(pressed("shift-pageup"), Some(Shortcut::PageUp));
        assert_eq!(pressed("shift-end"), Some(Shortcut::Bottom));
        assert_eq!(pressed("pageup"), None);
        assert_eq!(pressed("ctrl-shift-home"), None);
    }
}
