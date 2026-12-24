//! Keys as Rex takes them: the bytes a terminal in the block's state sends for them.

use anyhow::Result;
pub use ghostty_vt::key::{Action, Mods};
use ghostty_vt::{
    Terminal,
    key::{Encoder, Event, Key},
};

const SPACE: &str = "space";

/// The keys that have names, by what the window calls them.
const NAMED: &[(&str, Key)] = &[
    (SPACE, Key::Space),
    ("enter", Key::Enter),
    ("tab", Key::Tab),
    ("escape", Key::Escape),
    ("backspace", Key::Backspace),
    ("delete", Key::Delete),
    ("insert", Key::Insert),
    ("up", Key::ArrowUp),
    ("down", Key::ArrowDown),
    ("left", Key::ArrowLeft),
    ("right", Key::ArrowRight),
    ("home", Key::Home),
    ("end", Key::End),
    ("pageup", Key::PageUp),
    ("pagedown", Key::PageDown),
    ("f1", Key::F1),
    ("f2", Key::F2),
    ("f3", Key::F3),
    ("f4", Key::F4),
    ("f5", Key::F5),
    ("f6", Key::F6),
    ("f7", Key::F7),
    ("f8", Key::F8),
    ("f9", Key::F9),
    ("f10", Key::F10),
    ("f11", Key::F11),
    ("f12", Key::F12),
    ("f13", Key::F13),
    ("f14", Key::F14),
    ("f15", Key::F15),
    ("f16", Key::F16),
    ("f17", Key::F17),
    ("f18", Key::F18),
    ("f19", Key::F19),
    ("f20", Key::F20),
    ("f21", Key::F21),
    ("f22", Key::F22),
    ("f23", Key::F23),
    ("f24", Key::F24),
    ("f25", Key::F25),
    ("a", Key::A),
    ("b", Key::B),
    ("c", Key::C),
    ("d", Key::D),
    ("e", Key::E),
    ("f", Key::F),
    ("g", Key::G),
    ("h", Key::H),
    ("i", Key::I),
    ("j", Key::J),
    ("k", Key::K),
    ("l", Key::L),
    ("m", Key::M),
    ("n", Key::N),
    ("o", Key::O),
    ("p", Key::P),
    ("q", Key::Q),
    ("r", Key::R),
    ("s", Key::S),
    ("t", Key::T),
    ("u", Key::U),
    ("v", Key::V),
    ("w", Key::W),
    ("x", Key::X),
    ("y", Key::Y),
    ("z", Key::Z),
    ("0", Key::Digit0),
    ("1", Key::Digit1),
    ("2", Key::Digit2),
    ("3", Key::Digit3),
    ("4", Key::Digit4),
    ("5", Key::Digit5),
    ("6", Key::Digit6),
    ("7", Key::Digit7),
    ("8", Key::Digit8),
    ("9", Key::Digit9),
    ("-", Key::Minus),
    ("=", Key::Equal),
    ("[", Key::BracketLeft),
    ("]", Key::BracketRight),
    ("\\", Key::Backslash),
    (";", Key::Semicolon),
    ("'", Key::Quote),
    ("`", Key::Backquote),
    (",", Key::Comma),
    (".", Key::Period),
    ("/", Key::Slash),
];

/// A key press or release, as a window tells of it.
#[derive(Clone, Debug)]
pub struct Stroke<'a> {
    pub action: Action,
    /// The key's name, such as `enter`, or the character on it.
    pub name: &'a str,
    /// The text it types, if any.
    pub text: Option<&'a str>,
    pub mods: Mods,
}

/// Turns keys into what the block's program reads.
pub struct Keyboard {
    encoder: Encoder,
    event: Event,
}

impl Keyboard {
    pub fn new() -> Result<Self> {
        Ok(Self {
            encoder: Encoder::new()?,
            event: Event::new()?,
        })
    }

    /// What `stroke` sends to a program on `terminal`; empty if nothing.
    pub fn encode(&mut self, terminal: &Terminal, stroke: &Stroke) -> Result<String> {
        let text = stroke.text.or_else(|| typed(stroke));
        let mut consumed = Mods::empty();
        if stroke.text.is_some() && stroke.mods.contains(Mods::SHIFT) {
            consumed |= Mods::SHIFT;
        }

        self.event
            .set_action(stroke.action)
            .set_key(key(stroke.name))
            .set_mods(stroke.mods)
            .set_consumed_mods(consumed)
            .set_utf8(text)
            .set_unshifted_codepoint(character(stroke.name).unwrap_or_default());
        self.encoder.set_options_from_terminal(terminal);

        let mut sent = Vec::new();
        self.encoder.encode_to_vec(&self.event, &mut sent)?;
        Ok(String::from_utf8(sent)?)
    }
}

/// The character that Ctrl keeps a key from typing, which its control character is made from.
fn typed<'a>(stroke: &Stroke<'a>) -> Option<&'a str> {
    let ctrl = stroke.mods.contains(Mods::CTRL);
    character(stroke.name)
        .filter(|_| ctrl && stroke.action != Action::Release)
        .and(Some(stroke.name))
        .filter(|name| *name != SPACE)
}

/// The character a key is named for, if it is.
fn character(name: &str) -> Option<char> {
    if name == SPACE {
        return Some(' ');
    }
    let mut characters = name.chars();
    characters.next().filter(|_| characters.next().is_none())
}

fn key(name: &str) -> Key {
    let named = NAMED.iter().find(|(named, _)| *named == name);
    named.map_or(Key::Unidentified, |&(_, key)| key)
}

#[cfg(test)]
mod tests {
    use ghostty_vt::terminal::Options;
    use hegel::generators::characters;

    use super::*;

    const NONE: Mods = Mods::empty();

    fn terminal(output: &str) -> Terminal {
        let mut terminal = Terminal::new(Options::default()).unwrap();
        terminal.vt_write(output.as_bytes());
        terminal
    }

    fn press(output: &str, name: &str, text: Option<&str>, mods: Mods) -> String {
        let stroke = Stroke {
            action: Action::Press,
            name,
            text,
            mods,
        };
        Keyboard::new()
            .unwrap()
            .encode(&terminal(output), &stroke)
            .unwrap()
    }

    #[test]
    fn named_keys() {
        for (name, sent) in [
            ("enter", "\r"),
            ("tab", "\t"),
            ("escape", "\x1b"),
            ("backspace", "\x7f"),
            ("up", "\x1b[A"),
            ("home", "\x1b[H"),
            ("delete", "\x1b[3~"),
            ("pageup", "\x1b[5~"),
            ("f1", "\x1bOP"),
            ("f12", "\x1b[24~"),
        ] {
            assert_eq!(press("", name, None, NONE), sent, "{name}");
        }
        assert_eq!(press("", "space", Some(" "), NONE), " ");
        assert_eq!(press("", "tab", None, Mods::SHIFT), "\x1b[Z");
        assert_eq!(press("", "right", None, Mods::CTRL), "\x1b[1;5C");
    }

    /// The window gives no text with these: Ctrl makes it a control character.
    #[test]
    fn control_and_alt() {
        assert_eq!(press("", "c", None, Mods::CTRL), "\x03");
        assert_eq!(press("", "space", None, Mods::CTRL), "\0");
        // As in Ghostty, a key of its own and not Escape.
        assert_eq!(press("", "[", None, Mods::CTRL), "\x1b[91;5u");
        assert_eq!(press("", "_", None, Mods::CTRL), "\x1f");
        assert_eq!(press("", "b", Some("b"), Mods::ALT), "\x1bb");
        assert_eq!(press("", "b", Some("B"), Mods::ALT | Mods::SHIFT), "\x1bB");
    }

    #[test]
    fn the_program_s_modes_count() {
        assert_eq!(press("\x1b[?1h", "up", None, NONE), "\x1bOA");
        assert_eq!(press("\x1b[>1u", "escape", None, NONE), "\x1b[27u");
        assert_eq!(press("\x1b[>1u", "c", None, Mods::CTRL), "\x1b[99;5u");
    }

    #[test]
    fn a_release_is_sent_only_to_a_program_that_asks() {
        let stroke = Stroke {
            action: Action::Release,
            name: "a",
            text: None,
            mods: NONE,
        };
        let sent = |output| {
            let mut keyboard = Keyboard::new().unwrap();
            keyboard.encode(&terminal(output), &stroke).unwrap()
        };
        assert_eq!(sent(""), "");
        assert_eq!(sent("\x1b[>11u"), "\x1b[97;1:3u");
    }

    /// Whatever the layout, what is typed arrives.
    #[hegel::test]
    fn typed_text_arrives_as_it_is(tc: hegel::TestCase) {
        let typed = tc.draw(characters());
        tc.assume(!typed.is_control());
        let text = typed.to_string();
        assert_eq!(press("", &text.to_lowercase(), Some(&text), NONE), text);
        assert_eq!(
            press("\x1b[>1u", &text.to_lowercase(), Some(&text), NONE),
            text
        );
    }
}
