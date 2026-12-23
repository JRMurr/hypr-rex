//! Drags between the local terminal's window and other apps, by Kitty's protocol (OSC 72):
//! <https://sw.kovidgoyal.net/kitty/dnd-protocol/>. A terminal without it ignores what is sent.

use base64::{
    Engine, alphabet,
    engine::{
        DecodePaddingMode,
        general_purpose::{GeneralPurpose, GeneralPurposeConfig, STANDARD},
    },
};

/// Have the terminal tell when the user starts a drag in it.
pub const OFFER_DRAGS: &[u8] = b"\x1b]72;t=o:x=1\x1b\\";
/// Have the terminal tell of files dragged over it, in place of typing their paths.
pub const TAKE_DROPS: &[u8] = b"\x1b]72;t=a;text/uri-list\x1b\\";

const INTRODUCER: &[u8] = b"\x1b]72;";
/// The start of a message is held only from here: ESC and Alt+] are keys too.
const SURELY_MESSAGE: usize = b"\x1b]7".len();
const BEL: u8 = 0x07;
const ST: &[u8] = b"\x1b\\";
/// Longest message held; the protocol's payloads stay far under it.
const LONGEST: usize = 64 << 10;
/// Most bytes in one message's payload.
const CHUNK: usize = 4096;
/// Kitty leaves out the padding.
const PAYLOAD: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);
const FILE_LIST: &str = "text/uri-list";

const MOUSE_PRESS: &str = "\x1b[<0;";

/// A cell, counted from 0 at the top left.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell {
    pub x: u16,
    pub y: u16,
}

/// What the terminal tells of drags.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// The user starts to drag from here.
    Grabbed(Cell),
    /// The offered drag was refused, as when the button is already up.
    Refused,
    /// The drag from here is over.
    Ended(End),
    /// Another app's drag is over the window. `files` is `None` when that is as it was.
    Over {
        files: Option<Files>,
    },
    /// It left without a drop.
    Left,
    Dropped {
        at: Cell,
        files: Files,
    },
    /// Some of the dropped file list; empty at its end.
    Data(Vec<u8>),
    /// The dropped file list can't be had.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// The other app may still be reading the files.
    Dropped,
    Cancelled,
}

/// Whether a drag from another app has files, and where in its list of types: from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files {
    At(usize),
    None,
}

impl Files {
    fn of(types: &str) -> Self {
        let place = types.split_whitespace().position(|kind| kind == FILE_LIST);
        place.map_or(Self::None, |place| Self::At(place + 1))
    }
}

/// Takes the terminal's messages out of what is typed.
#[derive(Default)]
pub struct Splitter {
    /// The start of a message, until its end arrives.
    held: Vec<u8>,
}

impl Splitter {
    /// What of `read` was typed, and what the terminal tells.
    pub fn split(&mut self, read: &[u8]) -> (Vec<u8>, Vec<Event>) {
        self.held.extend_from_slice(read);
        let mut rest = self.held.as_slice();
        let (mut typed, mut events) = (Vec::new(), Vec::new());

        while let Some(start) = find(rest, INTRODUCER) {
            let (before, message) = rest.split_at(start);
            typed.extend_from_slice(before);
            rest = message;

            let Some((body, len)) = body(&message[INTRODUCER.len()..]) else {
                if message.len() > LONGEST {
                    rest = &[];
                }
                self.held = rest.to_vec();
                return (typed, events);
            };
            events.extend(event(body));
            rest = &message[INTRODUCER.len() + len..];
        }

        let starts = (SURELY_MESSAGE..INTRODUCER.len()).rev();
        let held = starts
            .map(|len| &INTRODUCER[..len])
            .find(|start| rest.ends_with(start));
        let held = held.unwrap_or_default().to_vec();
        typed.extend_from_slice(&rest[..rest.len() - held.len()]);
        self.held = held;
        (typed, events)
    }
}

fn find(bytes: &[u8], wanted: &[u8]) -> Option<usize> {
    bytes.windows(wanted.len()).position(|part| part == wanted)
}

/// A message's body, and its length with the terminator.
fn body(rest: &[u8]) -> Option<(&[u8], usize)> {
    let bell = rest
        .iter()
        .position(|&byte| byte == BEL)
        .map(|end| (end, 1));
    let string = find(rest, ST).map(|end| (end, ST.len()));
    let (end, terminator) = bell.into_iter().chain(string).min()?;
    Some((&rest[..end], end + terminator))
}

fn event(body: &[u8]) -> Option<Event> {
    let body = std::str::from_utf8(body).ok()?;
    let (keys, payload) = body.split_once(';').unwrap_or((body, ""));
    let key = |wanted: &str| {
        let mut pairs = keys.split(':').filter_map(|pair| pair.split_once('='));
        pairs
            .find(|(key, _)| *key == wanted)
            .map(|(_, value)| value)
    };
    let cell = || {
        Some(Cell {
            x: key("x")?.parse().ok()?,
            y: key("y")?.parse().ok()?,
        })
    };

    match key("t")? {
        "o" => cell().map(Event::Grabbed),
        // It has begun.
        "E" if payload == "OK" => None,
        "E" => Some(Event::Refused),
        "e" if key("x") == Some("4") => Some(Event::Ended(match key("y") {
            Some("1") => End::Cancelled,
            _ => End::Dropped,
        })),
        "m" if key("x") == Some("-1") => Some(Event::Left),
        "m" => Some(Event::Over {
            files: (!payload.is_empty()).then(|| Files::of(payload)),
        }),
        "M" => Some(Event::Dropped {
            at: cell()?,
            files: Files::of(payload),
        }),
        "r" => Some(PAYLOAD.decode(payload).map_or(Event::Failed, Event::Data)),
        "R" => Some(Event::Failed),
        _ => None,
    }
}

/// Where `typed` last presses the left button, as programs are told of it.
pub fn pressed(typed: &str) -> Option<Cell> {
    let mut presses = typed.rmatch_indices(MOUSE_PRESS);
    presses.find_map(|(start, _)| {
        let rest = &typed[start + MOUSE_PRESS.len()..];
        let (column, rest) = rest.split_once(';')?;
        let digits = rest.find(|c: char| !c.is_ascii_digit())?;
        let (row, end) = rest.split_at(digits);
        // `m` lets it go.
        if !end.starts_with('M') {
            return None;
        }
        let from_zero = |number: &str| number.parse::<u16>().ok()?.checked_sub(1);
        Some(Cell {
            x: from_zero(column)?,
            y: from_zero(row)?,
        })
    })
}

/// Start the drag the user began, with this file list. Other apps may only copy.
pub fn offer(files: &str) -> Vec<u8> {
    let mut out = format!("\x1b]72;t=o:o=1;{FILE_LIST}\x1b\\");
    // Divisible by 3, so that only the last has padding.
    for chunk in files.as_bytes().chunks(CHUNK / 4 * 3) {
        let data = STANDARD.encode(chunk);
        out += &format!("\x1b]72;t=p:x=0:m=1;{data}\x1b\\");
    }
    out += "\x1b]72;t=p:x=0:m=0;\x1b\\";
    out += "\x1b]72;t=P:x=-1\x1b\\";
    out.into_bytes()
}

/// Whether the drag over the window may drop here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Copy,
    Refuse,
}

/// Answer [`Event::Over`].
pub fn judge(verdict: Verdict) -> Vec<u8> {
    match verdict {
        Verdict::Copy => format!("\x1b]72;t=m:o=1;{FILE_LIST}\x1b\\").into_bytes(),
        Verdict::Refuse => b"\x1b]72;t=m:o=0\x1b\\".to_vec(),
    }
}

/// Ask for the dropped file list, which is at `place` among the types.
pub fn ask(place: usize) -> Vec<u8> {
    format!("\x1b]72;t=r:x={place}\x1b\\").into_bytes()
}

/// End the drop.
pub fn finish(verdict: Verdict) -> Vec<u8> {
    let copied = u8::from(verdict == Verdict::Copy);
    format!("\x1b]72;t=r:o={copied}\x1b\\").into_bytes()
}

#[cfg(test)]
mod tests {
    use hegel::generators::{binary, integers, sampled_from, text, vecs};

    use super::*;

    const MESSAGES: [&str; 5] = [
        "\x1b]72;t=o:x=15:y=3:X=139:Y=60\x1b\\",
        "\x1b]72;t=E:m=0;OK\x1b\\",
        "\x1b]72;t=m:x=1:y=2:o=3;text/plain text/uri-list\x07",
        "\x1b]72;t=M:x=1:y=2:o=1;text/uri-list\x1b\\",
        "\x1b]72;t=r:x=1:m=0;ZmlsZTovLy9hDQo\x1b\\",
    ];

    fn told(message: &str) -> Vec<Event> {
        let (typed, events) = Splitter::default().split(message.as_bytes());
        assert_eq!(typed, b"");
        events
    }

    /// Cut anywhere but in the keys it starts like, a message is kept from the program, and
    /// what is typed around it isn't.
    #[hegel::test]
    fn messages_are_told_from_typing(tc: hegel::TestCase) {
        let before = tc.draw(text().max_size(8));
        let after = tc.draw(text().max_size(8));
        let message = tc.draw(sampled_from(MESSAGES.to_vec()));
        let stream = format!("{before}{message}{after}").into_bytes();

        let cuts = tc.draw(vecs(integers::<usize>().max_value(stream.len())).max_size(6));
        let keys = before.len() + 1..before.len() + SURELY_MESSAGE;
        let mut cuts: Vec<usize> = cuts.into_iter().filter(|cut| !keys.contains(cut)).collect();
        cuts.extend([0, stream.len()]);
        cuts.sort();

        let mut splitter = Splitter::default();
        let (mut typed, mut events) = (Vec::new(), Vec::new());
        for pair in cuts.windows(2) {
            let (some, told) = splitter.split(&stream[pair[0]..pair[1]]);
            typed.extend(some);
            events.extend(told);
        }
        assert_eq!(String::from_utf8(typed).unwrap(), before + &after);
        assert_eq!(events, told(message));
    }

    /// Keys reach the program at once, even those a message starts like.
    #[hegel::test]
    fn typing_is_never_held(tc: hegel::TestCase) {
        let mut typed = tc.draw(binary().max_size(20));
        typed.extend(tc.draw(sampled_from(vec![&b""[..], b"\x1b", b"\x1b]"])));
        tc.assume(find(&typed, &INTRODUCER[..SURELY_MESSAGE]).is_none());
        assert_eq!(Splitter::default().split(&typed), (typed, vec![]));
    }

    /// As kitty 0.51 sent them.
    #[test]
    fn the_terminal_tells_of_drags() {
        let at = Cell { x: 1, y: 2 };
        assert_eq!(told(MESSAGES[0]), [Event::Grabbed(Cell { x: 15, y: 3 })]);
        assert_eq!(told(MESSAGES[1]), []);
        assert_eq!(told("\x1b]72;t=E;EPERM:late\x1b\\"), [Event::Refused]);
        let ended = |end| [Event::Ended(end)];
        assert_eq!(told("\x1b]72;t=e:x=4:y=1\x1b\\"), ended(End::Cancelled));
        assert_eq!(told("\x1b]72;t=e:x=4:y=0\x1b\\"), ended(End::Dropped));

        let files = Files::At(2);
        assert_eq!(told(MESSAGES[2]), [Event::Over { files: Some(files) }]);
        assert_eq!(
            told("\x1b]72;t=m:x=1:y=2\x1b\\"),
            [Event::Over { files: None }]
        );
        assert_eq!(told("\x1b]72;t=m:x=-1:y=-1\x1b\\"), [Event::Left]);
        let files = Files::At(1);
        assert_eq!(told(MESSAGES[3]), [Event::Dropped { at, files }]);
        assert_eq!(told(MESSAGES[4]), [Event::Data(b"file:///a\r\n".to_vec())]);
        assert_eq!(told("\x1b]72;t=r:x=1:m=0;\x1b\\"), [Event::Data(vec![])]);
        assert_eq!(told("\x1b]72;t=R:x=1;EIO\x1b\\"), [Event::Failed]);
    }

    #[test]
    fn the_last_press_is_where_a_drag_began() {
        let press = "\x1b[<0;3;7M";
        assert_eq!(pressed(press), Some(Cell { x: 2, y: 6 }));
        assert_eq!(
            pressed(&format!("{press}\x1b[<0;9;9mq")),
            Some(Cell { x: 2, y: 6 })
        );
        assert_eq!(pressed("\x1b[<2;3;7Mls"), None);
    }

    /// A list of any length arrives whole.
    #[hegel::test]
    fn an_offer_carries_its_files(tc: hegel::TestCase) {
        let files = "a".repeat(tc.draw(integers::<usize>().max_value(3 * CHUNK)));
        let offer = String::from_utf8(offer(&files)).unwrap();
        let data = offer
            .split("\x1b\\")
            .filter_map(|part| part.strip_prefix("\x1b]72;t=p:x=0:m=1;"));
        let carried: Vec<u8> = data
            .inspect(|data| assert!(data.len() <= CHUNK))
            .flat_map(|data| STANDARD.decode(data).unwrap())
            .collect();
        assert_eq!(carried, files.as_bytes());
    }
}
