//! Links on a block's terminal: those programs mark, and URLs in plain text.

use std::ops::Range;

use anyhow::Result;
use ghostty_vt::{
    Error, Terminal,
    screen::GridRef,
    terminal::{Point, PointCoordinate},
};

use crate::grid::Size;

/// What a URL in plain text starts with.
const STARTS: [&str; 4] = ["https://", "http://", "file://", "mailto:"];
/// What ends one, besides space.
const ENDS: &str = "<>\"`{}|\\^│┃║";
/// What may follow one in a sentence.
const PUNCTUATION: &str = ".,;:!?'*_~";
const BRACKETS: [(char, char); 2] = [('(', ')'), ('[', ']')];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub url: String,
    /// The row and columns of each piece on screen.
    pub pieces: Vec<(u16, Range<u16>)>,
}

/// The link that the visible cell `at` is part of.
pub(crate) fn at(terminal: &Terminal, size: Size, at: PointCoordinate) -> Result<Option<Link>> {
    let screen = Screen { terminal, size };
    let index = at.y as usize * usize::from(size.columns) + usize::from(at.x);
    match screen.marked(index)? {
        Some(link) => Ok(Some(link)),
        None => screen.written(index),
    }
}

/// The visible cells, counted in reading order.
struct Screen<'a> {
    terminal: &'a Terminal,
    size: Size,
}

impl Screen<'_> {
    fn cell(&self, index: usize) -> Result<GridRef<'_>> {
        let columns = usize::from(self.size.columns);
        let at = PointCoordinate {
            x: (index % columns) as u16,
            y: (index / columns) as u32,
        };
        Ok(self.terminal.grid_ref(Point::Viewport(at))?)
    }

    fn count(&self) -> usize {
        usize::from(self.size.columns) * usize::from(self.size.rows)
    }

    /// The link a program marked the cell with, as far as it goes on around it.
    fn marked(&self, index: usize) -> Result<Option<Link>> {
        let url = target(&self.cell(index)?)?;
        if url.is_empty() {
            return Ok(None);
        }

        let same = |index: usize| Ok::<_, anyhow::Error>(target(&self.cell(index)?)? == url);
        let (mut start, mut end) = (index, index + 1);
        while start > 0 && same(start - 1)? {
            start -= 1;
        }
        while end < self.count() && same(end)? {
            end += 1;
        }
        Ok(Some(self.link(url, start..end)))
    }

    /// The URL written over the cell.
    fn written(&self, index: usize) -> Result<Option<Link>> {
        let (mut text, mut cells) = (String::new(), Vec::new());
        for index in self.line(index)? {
            let start = text.len();
            read(&self.cell(index)?, &mut text)?;
            cells.push((start, index));
        }

        let covers = |found: &Range<usize>| {
            let covered = cells.iter().filter(|(start, _)| found.contains(start));
            let mut covered = covered.map(|&(_, index)| index);
            let first = covered.next()?;
            let cells = first..covered.next_back().unwrap_or(first) + 1;
            cells.contains(&index).then_some(cells)
        };
        let link = urls(&text).find_map(|found| {
            let cells = covers(&found)?;
            Some(self.link(text[found].into(), cells))
        });
        Ok(link)
    }

    /// The cells of the visible rows that were one line before it wrapped.
    fn line(&self, index: usize) -> Result<Range<usize>> {
        let columns = usize::from(self.size.columns);
        let mut start = index / columns * columns;
        while start > 0 && self.cell(start)?.row()?.is_wrap_continuation()? {
            start -= columns;
        }
        let mut end = (index / columns + 1) * columns;
        while end < self.count() && self.cell(end)?.row()?.is_wrap_continuation()? {
            end += columns;
        }
        Ok(start..end)
    }

    fn link(&self, url: String, cells: Range<usize>) -> Link {
        let columns = usize::from(self.size.columns);
        let rows = cells.start / columns..=(cells.end - 1) / columns;
        let piece = |row: usize| {
            let start = cells.start.max(row * columns) - row * columns;
            let end = cells.end.min((row + 1) * columns) - row * columns;
            (row as u16, start as u16..end as u16)
        };
        Link {
            url,
            pieces: rows.map(piece).collect(),
        }
    }
}

/// Where the program has the cell lead; empty if nowhere.
fn target(cell: &GridRef) -> Result<String> {
    if !cell.cell()?.has_hyperlink()? {
        return Ok(String::new());
    }
    let mut url = Vec::new();
    let len = loop {
        match cell.hyperlink_uri(&mut url) {
            Ok(len) => break len,
            Err(Error::OutOfSpace { required }) => url.resize(required, 0),
            Err(err) => return Err(err.into()),
        }
    };
    url.truncate(len);
    Ok(String::from_utf8(url).unwrap_or_default())
}

/// Add the cell's text; a space if it has none.
fn read(cell: &GridRef, text: &mut String) -> Result<()> {
    let mut characters = Vec::new();
    let len = loop {
        match cell.graphemes(&mut characters) {
            Ok(len) => break len,
            Err(Error::OutOfSpace { required }) => characters.resize(required, ' '),
            Err(err) => return Err(err.into()),
        }
    };
    match len {
        0 => text.push(' '),
        len => text.extend(&characters[..len]),
    }
    Ok(())
}

/// Where the URLs in `text` are.
fn urls(text: &str) -> impl Iterator<Item = Range<usize>> {
    let mut from = 0;
    std::iter::from_fn(move || {
        loop {
            let starts = STARTS.iter();
            let (start, scheme) = starts
                .filter_map(|scheme| Some((from + text[from..].find(scheme)?, scheme)))
                .min()?;
            let rest = &text[start..];
            let len = rest
                .find(|c: char| c.is_whitespace() || c.is_control() || ENDS.contains(c))
                .unwrap_or(rest.len());
            from = start + len;

            let len = trimmed(&rest[..len]).len();
            if len > scheme.len() {
                return Some(start..start + len);
            }
        }
    })
}

/// `url` without what belongs to the sentence around it.
fn trimmed(mut url: &str) -> &str {
    let closes_more = |url: &str| {
        BRACKETS.iter().any(|&(open, close)| {
            url.ends_with(close) && url.matches(close).count() > url.matches(open).count()
        })
    };
    while url.ends_with(|c| PUNCTUATION.contains(c)) || closes_more(url) {
        // Its last character is ASCII.
        url = &url[..url.len() - 1];
    }
    url
}

#[cfg(test)]
mod tests;
