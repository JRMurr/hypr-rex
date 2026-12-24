use ghostty_vt::terminal::Options;
use hegel::generators::{integers, sampled_from, vecs};

use super::*;
use crate::{
    grid::{Focus, Grid, ScrollViewport},
    theme::{Paint, RgbColor, Theme, settings},
};

const COLUMNS: u16 = 10;
const ROWS: u16 = 3;
const FOUND: RgbColor = RgbColor { r: 0, g: 0, b: 1 };
const CURRENT: RgbColor = RgbColor { r: 0, g: 0, b: 2 };

fn grid(output: &str) -> Grid {
    let options = Options {
        cols: COLUMNS,
        rows: ROWS,
        max_scrollback: 1 << 20,
    };
    let colors = "search-background = 000001\nsearch-selected-background = 000002";
    let (theme, _) = Theme::new(&settings(colors));
    assert_eq!(theme.found.background, Paint::Color(FOUND));
    let mut grid = Grid::new(Terminal::new(options).unwrap(), theme).unwrap();
    grid.write(output.as_bytes());
    grid
}

/// The marked cells on screen: row, columns and color.
fn marked(grid: &mut Grid) -> Vec<(usize, Range<u16>, RgbColor)> {
    let frame = grid.frame(Focus::Here).unwrap();
    let rows = frame.rows.iter().enumerate();
    rows.flat_map(|(y, row)| {
        row.fills
            .iter()
            .map(move |fill| (y, fill.columns.clone(), fill.color))
    })
    .collect()
}

#[test]
fn finds_whatever_the_case_newest_first() {
    let mut grid = grid("a Two\r\ntwo b");
    grid.find("two").unwrap();
    assert_eq!(grid.found().unwrap(), Found { at: 1, of: 2 });
    assert_eq!(marked(&mut grid), [(0, 2..5, FOUND), (1, 0..3, CURRENT)]);

    grid.step(Step::Older).unwrap();
    assert_eq!(grid.found().unwrap(), Found { at: 2, of: 2 });
    assert_eq!(marked(&mut grid), [(0, 2..5, CURRENT), (1, 0..3, FOUND)]);
    grid.step(Step::Newer).unwrap();
    assert_eq!(grid.found().unwrap(), Found { at: 1, of: 2 });
}

#[test]
fn goes_to_what_scrolled_away() {
    let mut grid = grid(&format!("needle{}", "\r\nhay".repeat(20)));
    grid.find("needle").unwrap();
    assert_eq!(marked(&mut grid), [(0, 0..6, CURRENT)]);
}

#[test]
fn a_match_goes_on_over_a_wrap() {
    let mut grid = grid("12345678needle");
    grid.find("needle").unwrap();
    assert_eq!(marked(&mut grid), [(0, 8..10, CURRENT), (1, 0..4, CURRENT)]);

    // Its first row is out of view.
    grid.write(b"\r\nhay\r\nhay");
    assert_eq!(marked(&mut grid), [(0, 0..4, CURRENT)]);
}

#[test]
fn what_is_written_meanwhile_is_found_too() {
    let mut grid = grid("one");
    grid.find("one").unwrap();
    grid.write(b"\r\none");
    assert_eq!(marked(&mut grid).len(), 2);
    assert_eq!(grid.found().unwrap().of, 2);
}

#[test]
fn nothing_is_marked_once_it_stops() {
    let mut grid = grid("one\r\ntwo");
    grid.find("one").unwrap();
    marked(&mut grid);
    grid.stop_finding();
    assert_eq!(marked(&mut grid), []);
    assert_eq!(grid.found().unwrap(), Found::default());
}

#[test]
fn an_empty_or_missing_needle_finds_nothing() {
    let mut grid = grid("one");
    for needle in ["", "two"] {
        grid.find(needle).unwrap();
        grid.step(Step::Older).unwrap();
        assert_eq!(grid.found().unwrap(), Found::default());
        assert_eq!(marked(&mut grid), []);
    }
}

/// Wherever the view is, what is marked in it is what is written there.
#[hegel::test]
fn marks_are_where_the_text_is(tc: hegel::TestCase) {
    let line = || sampled_from(vec!["ab", "xab ab", "a b", "", "abab", "Ab"]);
    let lines: Vec<&str> = tc.draw(vecs(line()).min_size(1).max_size(30));
    let mut grid = grid(&lines.join("\r\n"));
    grid.find("ab").unwrap();
    grid.scroll(ScrollViewport::Top);
    let down = tc.draw(integers::<usize>().max_value(lines.len()));
    grid.scroll(ScrollViewport::Delta(down as isize));

    let top = down.min(lines.len().saturating_sub(ROWS.into()));
    let mut want = Vec::new();
    for (y, line) in lines[top..].iter().take(ROWS.into()).enumerate() {
        let found = line.to_lowercase();
        want.extend(found.match_indices("ab").flat_map(|(x, _)| {
            let x = x as u16;
            [(y, x), (y, x + 1)]
        }));
    }
    let cells: Vec<_> = marked(&mut grid)
        .into_iter()
        .flat_map(|(y, columns, _)| columns.map(move |x| (y, x)))
        .collect();
    assert_eq!(cells, want);
    let all: usize = lines
        .iter()
        .map(|line| line.to_lowercase().matches("ab").count())
        .sum();
    assert_eq!(grid.found().unwrap().of, all);
}
