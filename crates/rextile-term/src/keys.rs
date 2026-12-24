//! Keys the window keeps for itself, as Ghostty does.

use gpui::Keystroke;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    Copy,
    Paste,
    /// Paste what was selected last.
    PasteSelection,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

pub fn shortcut(key: &Keystroke) -> Option<Shortcut> {
    let held = key.modifiers;
    if held.alt || held.platform || !held.shift {
        return None;
    }
    match (held.control, key.key.as_str()) {
        (true, "c") => Some(Shortcut::Copy),
        (true, "v") => Some(Shortcut::Paste),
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
    fn pages_with_shift_only() {
        assert_eq!(pressed("shift-pageup"), Some(Shortcut::PageUp));
        assert_eq!(pressed("shift-end"), Some(Shortcut::Bottom));
        assert_eq!(pressed("pageup"), None);
        assert_eq!(pressed("ctrl-shift-home"), None);
    }
}
