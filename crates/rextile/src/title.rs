//! The pane's window title: `session · tab · block — program title`. The pane sets it, so
//! the program's own title sequences are kept out of the local terminal.

const ESC: u8 = 0x1b;
const BEL: u8 = 0x07;
const OSC: u8 = b']';
const ST_FINAL: u8 = b'\\';
const SEPARATOR: u8 = b';';
/// OSC 0, 1 and 2 set the icon name and window title.
const TITLE_COMMANDS: [&[u8]; 3] = [b"0", b"1", b"2"];
/// Longest OSC command number held while deciding whether it sets a title.
const LONGEST_COMMAND: usize = 4;

/// Starts the title of a pane that isn't live.
pub const DISCONNECTED: &str = "[disconnected] ";

/// The window title for a block's labels and its program's title.
pub fn compose(session: &str, tab: &str, block: &str, program: &str) -> String {
    let mut title = [session, tab, block]
        .map(clean)
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ");
    let program = clean(program);
    if !program.is_empty() && program != clean(block) {
        title.push_str(" — ");
        title.push_str(&program);
    }
    title
}

/// OSC 2, which sets the window title to `title`.
pub fn sequence(title: &str) -> Vec<u8> {
    format!("\x1b]2;{}\x1b\\", clean(title)).into_bytes()
}

/// `text` without control characters, which could end the sequence early.
fn clean(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_string()
}

/// Removes title sequences from program output, chunk by chunk.
#[derive(Default)]
pub struct Filter {
    state: State,
    /// Bytes that may start a title sequence, held until it is settled.
    held: Vec<u8>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Ground,
    /// After ESC.
    Escape,
    /// After ESC ], reading the command number.
    Command,
    /// Inside a title sequence, dropping it.
    Dropping,
    /// After ESC inside a title sequence: ST, or a new sequence.
    DroppingEscape,
}

impl Filter {
    /// `chunk` without title sequences. Bytes that may start one wait for the next chunk.
    pub fn filter(&mut self, chunk: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(chunk.len());
        for &byte in chunk {
            self.step(byte, &mut out);
        }
        out
    }

    fn step(&mut self, byte: u8, out: &mut Vec<u8>) {
        match self.state {
            State::Ground if byte == ESC => {
                self.held.push(byte);
                self.state = State::Escape;
            }
            State::Ground => out.push(byte),

            State::Escape if byte == OSC => {
                self.held.push(byte);
                self.state = State::Command;
            }
            State::Escape => self.release(byte, out),

            State::Command if byte.is_ascii_digit() && self.held.len() < 2 + LONGEST_COMMAND => {
                self.held.push(byte);
            }
            State::Command if byte == SEPARATOR && TITLE_COMMANDS.contains(&&self.held[2..]) => {
                self.held.clear();
                self.state = State::Dropping;
            }
            State::Command => self.release(byte, out),

            State::Dropping if byte == BEL => self.state = State::Ground,
            State::Dropping if byte == ESC => self.state = State::DroppingEscape,
            State::Dropping => {}

            State::DroppingEscape if byte == ST_FINAL => self.state = State::Ground,
            // ESC ends the sequence and starts another.
            State::DroppingEscape => {
                self.held.push(ESC);
                self.state = State::Escape;
                self.step(byte, out);
            }
        }
    }

    /// Not a title sequence: let the held bytes out, then read `byte` afresh.
    fn release(&mut self, byte: u8, out: &mut Vec<u8>) {
        out.append(&mut self.held);
        self.state = State::Ground;
        self.step(byte, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hegel::generators::{binary, booleans, from_regex, integers, sampled_from, vecs};

    fn filter_all(stream: &[u8], cuts: &[usize]) -> Vec<u8> {
        let mut bounds: Vec<usize> = cuts.iter().map(|cut| cut % (stream.len() + 1)).collect();
        bounds.extend([0, stream.len()]);
        bounds.sort();

        let mut filter = Filter::default();
        bounds
            .windows(2)
            .flat_map(|w| filter.filter(&stream[w[0]..w[1]]))
            .collect()
    }

    /// A title sequence, ended by BEL or ST.
    fn draw_title(tc: &hegel::TestCase) -> Vec<u8> {
        let command = tc.draw(sampled_from(vec!["0", "1", "2"]));
        let text = tc.draw(from_regex("[ -~]{0,20}").fullmatch(true));
        let end: &str = if tc.draw(booleans()) {
            "\x07"
        } else {
            "\x1b\\"
        };
        format!("\x1b]{command};{text}{end}").into_bytes()
    }

    /// Output that holds no title sequence and doesn't end inside one.
    fn draw_output(tc: &hegel::TestCase) -> Vec<u8> {
        match tc.draw(integers::<u8>().max_value(3)) {
            0 => tc
                .draw(from_regex("[^\x1b]{0,16}").fullmatch(true))
                .into_bytes(),
            1 => b"\x1b]7;file://host/home\x07".to_vec(),
            2 => b"\x1b[1;31mred\x1b[0m".to_vec(),
            _ => b"\x1b]133;A\x1b\\".to_vec(),
        }
    }

    /// Titles come out and everything else stays, wherever the stream is cut.
    #[hegel::test]
    fn filter_drops_only_titles(tc: hegel::TestCase) {
        let mut stream: Vec<u8> = Vec::new();
        let mut expected: Vec<u8> = Vec::new();
        for _ in 0..tc.draw(integers::<usize>().max_value(8)) {
            let output = draw_output(&tc);
            stream.extend(&output);
            expected.extend(&output);
            if tc.draw(booleans()) {
                stream.extend(draw_title(&tc));
            }
        }

        let cuts = tc.draw(vecs(integers::<usize>()).max_size(10));
        assert_eq!(filter_all(&stream, &cuts), expected);
    }

    /// Any bytes filter the same whole or cut into chunks.
    #[hegel::test]
    fn filter_ignores_chunking(tc: hegel::TestCase) {
        let stream = tc.draw(binary().max_size(64));
        let cuts = tc.draw(vecs(integers::<usize>()).max_size(10));
        assert_eq!(filter_all(&stream, &cuts), filter_all(&stream, &[]));
    }

    /// Without ESC ], nothing is dropped, once a final byte settles any ESC at the end.
    #[hegel::test]
    fn filter_passes_other_bytes(tc: hegel::TestCase) {
        let mut stream = tc.draw(binary().max_size(64));
        tc.assume(!stream.windows(2).any(|w| w == [ESC, OSC]));
        stream.push(b'!');
        assert_eq!(filter_all(&stream, &[]), stream);
    }

    #[test]
    fn composes_titles() {
        assert_eq!(
            compose("work", "editor", "shell", "vim a.rs"),
            "work · editor · shell — vim a.rs"
        );
        assert_eq!(
            compose("work", "editor", "shell", "shell"),
            "work · editor · shell"
        );
        assert_eq!(compose("work", "", "shell", ""), "work · shell");
        assert_eq!(compose("w\x1b]x\x07", "t", "b", "p\n"), "w]x · t · b — p");
    }

    #[test]
    fn sequence_is_osc_2() {
        assert_eq!(sequence("a\x07b"), b"\x1b]2;ab\x1b\\");
    }
}
