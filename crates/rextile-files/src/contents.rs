//! What a file holds, as lines of text or of hex.

use std::fmt::Write;
use std::io::Read;
use std::ops::Range;
use std::path::Path;

use anyhow::{Context, Result, ensure};

/// How much of a file is read.
const LONGEST: u64 = 8 << 20;
/// How much of a line is shown: a longer one takes too long to lay out.
const LONGEST_LINE: usize = 4096;
const HEX_COLUMNS: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Form {
    Text,
    Hex,
}

pub struct Contents {
    bytes: Vec<u8>,
    /// Each line of text, without its end; `None` if the file isn't text.
    lines: Option<Vec<Range<usize>>>,
    /// Whether the file goes on.
    pub cut: bool,
}

impl Contents {
    /// Read a file of this machine.
    pub fn read(path: &Path) -> Result<Self> {
        let shown = path.display();
        // Before it is opened: a pipe would wait for a writer.
        let metadata = path
            .metadata()
            .with_context(|| format!("reading {shown}"))?;
        ensure!(metadata.is_file(), "{shown} isn't a regular file");

        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|file| file.take(LONGEST + 1).read_to_end(&mut bytes))
            .with_context(|| format!("reading {shown}"))?;
        let cut = bytes.len() as u64 > LONGEST;
        bytes.truncate(LONGEST as usize);
        Ok(Self::new(bytes, cut))
    }

    fn new(bytes: Vec<u8>, cut: bool) -> Self {
        let lines = is_text(&bytes, cut).then(|| lines(&bytes));
        Self { bytes, lines, cut }
    }

    /// The form that suits it.
    pub fn form(&self) -> Form {
        if self.lines.is_some() {
            Form::Text
        } else {
            Form::Hex
        }
    }

    pub fn count(&self, form: Form) -> usize {
        match (form, &self.lines) {
            (Form::Text, Some(lines)) => lines.len(),
            (Form::Text, None) => 0,
            (Form::Hex, _) => self.bytes.len().div_ceil(HEX_COLUMNS),
        }
    }

    pub fn line(&self, form: Form, index: usize) -> String {
        match form {
            Form::Text => self.text(index),
            Form::Hex => self.hex(index),
        }
    }

    fn text(&self, index: usize) -> String {
        let Some(range) = self.lines.as_ref().and_then(|lines| lines.get(index)) else {
            return String::new();
        };
        let line = &self.bytes[range.clone()];
        let shown = &line[..line.len().min(LONGEST_LINE)];
        let more = if shown.len() < line.len() { "…" } else { "" };
        // A character may be cut at either end.
        let text = String::from_utf8_lossy(shown);
        format!("{}{more}", text.trim_end_matches('\u{fffd}')).replace('\t', "    ")
    }

    /// The bytes in hex, and as ASCII.
    fn hex(&self, index: usize) -> String {
        let row = self
            .bytes
            .chunks(HEX_COLUMNS)
            .nth(index)
            .unwrap_or_default();
        let mut line = String::new();
        for column in 0..HEX_COLUMNS {
            // Writing to a string can't fail.
            let _ = match row.get(column) {
                Some(byte) => write!(line, "{byte:02x} "),
                None => write!(line, "   "),
            };
            if column == HEX_COLUMNS / 2 - 1 {
                line.push(' ');
            }
        }
        line.push(' ');
        line.extend(row.iter().map(|&byte| match byte {
            b' '..=b'~' => byte as char,
            _ => '.',
        }));
        line
    }

    /// What stands before a line: its number, or where its bytes start.
    pub fn margin(form: Form, index: usize) -> String {
        match form {
            Form::Text => (index + 1).to_string(),
            Form::Hex => format!("{:08x}", index * HEX_COLUMNS),
        }
    }
}

fn is_text(bytes: &[u8], cut: bool) -> bool {
    if bytes.contains(&0) {
        return false;
    }
    match std::str::from_utf8(bytes) {
        Ok(_) => true,
        // Cut inside a character.
        Err(err) => cut && err.error_len().is_none(),
    }
}

fn lines(bytes: &[u8]) -> Vec<Range<usize>> {
    let mut start = 0;
    let mut lines = Vec::new();
    for line in bytes.split_inclusive(|&byte| byte == b'\n') {
        let text = line.strip_suffix(b"\n").unwrap_or(line);
        let text = text.strip_suffix(b"\r").unwrap_or(text);
        lines.push(start..start + text.len());
        start += line.len();
    }
    lines
}

#[cfg(test)]
mod tests {
    use hegel::generators::{from_regex, integers, vecs};
    use rex_fake::scratch;

    use super::*;

    #[hegel::test]
    fn text_is_shown_line_by_line(tc: hegel::TestCase) {
        let text: String =
            tc.draw(from_regex("([a-zé ]{0,6}\r?\n){0,5}[a-zé]{0,3}").fullmatch(true));
        let contents = Contents::new(text.clone().into_bytes(), false);

        assert_eq!(contents.form(), Form::Text);
        let shown: Vec<_> = (0..contents.count(Form::Text))
            .map(|index| contents.line(Form::Text, index))
            .collect();
        assert_eq!(shown, text.lines().collect::<Vec<_>>());
    }

    #[hegel::test]
    fn hex_shows_every_byte(tc: hegel::TestCase) {
        let bytes: Vec<u8> = tc.draw(vecs(integers::<u8>()).max_size(40));
        let contents = Contents::new(bytes.clone(), false);

        let digits = HEX_COLUMNS * 3 + 1;
        let shown: Vec<u8> = (0..contents.count(Form::Hex))
            .flat_map(|index| {
                let line = contents.line(Form::Hex, index);
                let bytes: Vec<_> = line[..digits]
                    .split_whitespace()
                    .map(|byte| u8::from_str_radix(byte, 16).unwrap())
                    .collect();
                bytes
            })
            .collect();
        assert_eq!(shown, bytes);
    }

    #[test]
    fn a_file_cut_inside_a_character_is_text() {
        let bytes = &"né".as_bytes()[..2];
        assert_eq!(Contents::new(bytes.into(), true).line(Form::Text, 0), "n");
        assert_eq!(Contents::new(bytes.into(), false).form(), Form::Hex);
    }

    #[test]
    fn a_long_line_is_cut_short() {
        let line = "é".repeat(LONGEST_LINE);
        let shown = Contents::new(line.into_bytes(), false).line(Form::Text, 0);
        assert_eq!(shown.chars().count(), LONGEST_LINE / 2 + 1);
        assert!(shown.ends_with('…'));
    }

    #[test]
    fn only_regular_files_are_read() {
        let folder = scratch("contents");
        assert!(Contents::read(&folder).is_err());
        std::fs::write(folder.join("notes"), "milk\n").unwrap();
        let notes = Contents::read(&folder.join("notes")).unwrap();
        assert_eq!((notes.count(Form::Text), notes.cut), (1, false));
    }
}
