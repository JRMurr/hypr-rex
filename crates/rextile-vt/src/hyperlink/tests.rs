use ghostty_vt::terminal::Options;
use hegel::generators::{integers, sampled_from, vecs};

use super::*;

const SIZE: Size = Size {
    columns: 20,
    rows: 6,
    cell: (10, 20),
};
const URL: &str = "https://rex.example/docs";

fn terminal(output: &str) -> Terminal {
    let options = Options {
        cols: SIZE.columns,
        rows: SIZE.rows,
        ..Options::default()
    };
    let mut terminal = Terminal::new(options).unwrap();
    terminal.vt_write(output.as_bytes());
    terminal
}

fn link(output: &str, column: u16, row: u32) -> Option<Link> {
    let cell = PointCoordinate { x: column, y: row };
    at(&terminal(output), SIZE, cell).unwrap()
}

fn found(text: &str) -> Vec<&str> {
    urls(text).map(|range| &text[range]).collect()
}

#[test]
fn a_url_that_wraps_is_one_link() {
    let expected = Link {
        url: URL.into(),
        pieces: vec![(0, 4..20), (1, 0..8)],
    };
    let output = format!("see {URL}, or");
    assert_eq!(link(&output, 4, 0).as_ref(), Some(&expected));
    assert_eq!(link(&output, 7, 1).as_ref(), Some(&expected));
    assert_eq!(link(&output, 8, 1), None, "the comma");
    assert_eq!(link(&output, 3, 0), None, "the space before");
}

#[test]
fn a_line_that_ends_ends_a_url() {
    let output = "https://rex.example/\r\ndocs";
    assert_eq!(link(output, 0, 0).unwrap().url, "https://rex.example/");
    assert_eq!(link(output, 0, 1), None);
}

#[test]
fn a_marked_link_leads_where_the_program_says() {
    let output = format!("a \x1b]8;;{URL}\x1b\\link\x1b]8;;\x1b\\ b");
    let expected = Link {
        url: URL.into(),
        pieces: vec![(0, 2..6)],
    };
    assert_eq!(link(&output, 5, 0), Some(expected));
    assert_eq!(link(&output, 6, 0), None);
}

#[test]
fn a_mark_goes_before_the_url_it_is_on() {
    let output = format!("\x1b]8;;{URL}\x1b\\https://other.example\x1b]8;;\x1b\\");
    assert_eq!(link(&output, 0, 0).unwrap().url, URL);
}

#[test]
fn wide_characters_before_a_url_dont_shift_it() {
    let output = "日本 https://a.b";
    assert_eq!(link(output, 5, 0).unwrap().pieces, [(0, 5..16)]);
}

#[test]
fn a_sentence_s_punctuation_isnt_the_url_s() {
    for (text, expected) in [
        ("(see https://a.b/c).", "https://a.b/c"),
        ("https://a.b/c_(d)", "https://a.b/c_(d)"),
        ("[x](https://a.b/c)", "https://a.b/c"),
        ("**https://a.b/c**", "https://a.b/c"),
        ("<https://a.b/c?d=e&f=g#h>", "https://a.b/c?d=e&f=g#h"),
        ("│https://a.b/c│", "https://a.b/c"),
        ("mail mailto:rex@a.b!", "mailto:rex@a.b"),
        ("http://[::1]:8080/", "http://[::1]:8080/"),
    ] {
        assert_eq!(found(text), [expected], "{text}");
    }
    assert_eq!(found("https:// and http://."), [""; 0]);
    assert_eq!(found("http://a http://b"), ["http://a", "http://b"]);
}

/// Wherever it is on screen, each of its cells gives the whole URL, and no other cell does.
#[hegel::test]
fn each_cell_of_a_url_gives_it(tc: hegel::TestCase) {
    let word = || vecs(sampled_from("abc日é".chars().collect::<Vec<_>>())).max_size(30);
    let before = tc.draw(word()).into_iter().collect::<String>();
    let after = tc.draw(word()).into_iter().collect::<String>();
    let path = tc.draw(vecs(sampled_from("xyz/%-".chars().collect::<Vec<_>>())).max_size(30));
    let url = format!("https://a.b/{}", path.into_iter().collect::<String>());

    let terminal = terminal(&format!("{before} {url} {after}"));
    let size = usize::from(SIZE.columns) * usize::from(SIZE.rows);
    let covered = (0..size)
        .filter(|index| {
            let cell = PointCoordinate {
                x: (index % 20) as u16,
                y: (index / 20) as u32,
            };
            let link = at(&terminal, SIZE, cell).unwrap();
            assert!(link.as_ref().is_none_or(|link| link.url == url), "{link:?}");
            link.is_some()
        })
        .count();
    assert_eq!(covered, url.len());
}

/// Whatever is on screen, looking for links does no harm.
#[hegel::test]
fn any_text_is_searched(tc: hegel::TestCase) {
    let pieces = [
        "http://", "https://", "é", "(", ")", "日", " ", ".", "\r\n", "x",
    ];
    let text = tc
        .draw(vecs(sampled_from(pieces.to_vec())).max_size(80))
        .concat();
    let column = tc.draw(integers::<u16>().max_value(SIZE.columns - 1));
    let row = tc.draw(integers::<u32>().max_value(u32::from(SIZE.rows) - 1));
    if let Some(link) = link(&text, column, row) {
        assert!(
            link.pieces
                .iter()
                .any(|(y, columns)| { u32::from(*y) == row && columns.contains(&column) })
        );
    }
}
