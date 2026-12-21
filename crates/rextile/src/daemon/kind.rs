//! Which files from another machine are safe to open here: a type whose app only shows it.

use std::path::Path;

/// How many bytes of a file [`safe`] looks at.
pub const HEAD: usize = 4096;

/// What a file holds, among the types whose apps only show them.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Text,
    Image,
    Pdf,
    Audio,
    Video,
}

const EXTENSIONS: &[(&str, Kind)] = &[
    ("txt", Kind::Text),
    ("md", Kind::Text),
    ("log", Kind::Text),
    ("csv", Kind::Text),
    ("tsv", Kind::Text),
    ("json", Kind::Text),
    ("png", Kind::Image),
    ("jpg", Kind::Image),
    ("jpeg", Kind::Image),
    ("gif", Kind::Image),
    ("webp", Kind::Image),
    ("pdf", Kind::Pdf),
    ("mp3", Kind::Audio),
    ("ogg", Kind::Audio),
    ("oga", Kind::Audio),
    ("opus", Kind::Audio),
    ("flac", Kind::Audio),
    ("wav", Kind::Audio),
    ("m4a", Kind::Audio),
    ("mp4", Kind::Video),
    ("m4v", Kind::Video),
    ("mov", Kind::Video),
    ("webm", Kind::Video),
    ("mkv", Kind::Video),
    ("ogv", Kind::Video),
];

/// Whether a file named `name`, starting with `head`, may be given to this machine's app for it:
/// its extension and its content must both say the same shown type.
pub fn safe(name: &str, head: &[u8]) -> bool {
    let Some(named) = named(name) else {
        return false;
    };
    holds(head).contains(&named)
}

fn named(name: &str) -> Option<Kind> {
    let extension = Path::new(name).extension()?.to_str()?;
    EXTENSIONS
        .iter()
        .find(|(e, _)| e.eq_ignore_ascii_case(extension))
        .map(|(_, kind)| *kind)
}

/// The kinds `head` can be the start of; none for anything else.
fn holds(head: &[u8]) -> Vec<Kind> {
    let at = |offset: usize, magic: &[u8]| head.get(offset..offset + magic.len()) == Some(magic);
    let riff = |form: &[u8]| at(0, b"RIFF") && at(8, form);

    if at(0, b"\x89PNG\r\n\x1a\n") || at(0, b"\xff\xd8\xff") || at(0, b"GIF8") || riff(b"WEBP") {
        return vec![Kind::Image];
    }
    if at(0, b"%PDF-") {
        return vec![Kind::Pdf];
    }
    if at(0, b"ID3") || at(0, b"fLaC") || riff(b"WAVE") || mpeg_frame(head) {
        return vec![Kind::Audio];
    }
    if at(0, b"\x1a\x45\xdf\xa3") {
        return vec![Kind::Video];
    }
    // MP4 and QuickTime boxes, and Ogg, hold either.
    if at(4, b"ftyp") || at(0, b"OggS") {
        return vec![Kind::Audio, Kind::Video];
    }
    if text(head) {
        return vec![Kind::Text];
    }
    Vec::new()
}

/// An MP3 without tags starts with a frame's sync bits.
fn mpeg_frame(head: &[u8]) -> bool {
    matches!(head, [0xff, second, ..] if second & 0xe0 == 0xe0)
}

/// UTF-8 without control characters other than layout, and no `#!` that would make it a script.
fn text(head: &[u8]) -> bool {
    let valid = match std::str::from_utf8(head) {
        Ok(text) => text,
        // Cut mid-character at the end of the head.
        Err(err) if err.error_len().is_none() => {
            std::str::from_utf8(&head[..err.valid_up_to()]).expect("valid up to here")
        }
        Err(_) => return false,
    };
    let layout = |c: char| matches!(c, '\t' | '\n' | '\r' | '\x0c');
    !valid.starts_with("#!") && !valid.chars().any(|c| c.is_control() && !layout(c))
}

#[cfg(test)]
mod tests {
    use hegel::generators::{binary, sampled_from};

    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
    const PDF: &[u8] = b"%PDF-1.7\n";
    const EXE: &[u8] = b"MZ\x90\0\x03\0\0\0";
    const ELF: &[u8] = b"\x7fELF\x02\x01\x01\0";

    #[test]
    fn shown_types_open() {
        assert!(safe("plot.png", PNG));
        assert!(safe("report.PDF", PDF));
        assert!(safe("notes.txt", b"hello\n"));
        assert!(safe("song.mp3", b"ID3\x04\0"));
    }

    #[test]
    fn programs_and_unknown_types_dont() {
        assert!(!safe("setup.exe", EXE));
        assert!(!safe("run.sh", b"#!/bin/sh\nrm -rf ~\n"));
        assert!(!safe("page.html", b"<html><script>"));
        assert!(!safe("app.desktop", b"[Desktop Entry]\nExec=x\n"));
        assert!(!safe("README", b"hello\n"));
    }

    #[test]
    fn a_name_and_content_that_disagree_dont() {
        assert!(!safe("plot.png", EXE));
        assert!(!safe("notes.txt", ELF));
        assert!(!safe("report.pdf", PNG));
    }

    /// Whatever its content, a file whose extension isn't a shown type stays closed.
    #[hegel::test]
    fn other_extensions_never_open(tc: hegel::TestCase) {
        let extension = tc.draw(sampled_from(vec![
            "exe", "sh", "html", "svg", "desktop", "jar", "py", "deb", "appimage", "",
        ]));
        let head: Vec<u8> = tc.draw(binary());
        assert!(!safe(&format!("file.{extension}"), &head));
    }

    /// A program's content stays closed whatever it is named.
    #[hegel::test]
    fn programs_never_open(tc: hegel::TestCase) {
        let extension = tc.draw(sampled_from(vec![
            "txt", "md", "png", "jpg", "pdf", "mp3", "mp4", "webm",
        ]));
        let program = tc.draw(sampled_from(vec![EXE, ELF]));
        let tail: Vec<u8> = tc.draw(binary());
        let head = [program, &tail].concat();
        assert!(!safe(&format!("file.{extension}"), &head));
    }
}
