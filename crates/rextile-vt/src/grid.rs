//! A block's terminal as a window draws it: each row as words to shape, over fills and rules.

use std::{ops::Range, time::Duration};

use anyhow::Result;
use ghostty_vt::{
    RenderState, Terminal, focus,
    render::{CellIteration, CellIterator, CursorVisualStyle, Dirty, RowIterator, Snapshot},
    screen::CellWide,
    selection::FormatOptions,
    style::{Palette, Style, StyleColor},
    terminal::{Event, Mode},
};
pub use ghostty_vt::{
    style::{RgbColor, Underline},
    terminal::{ClipboardLocation, ScrollViewport},
};

use crate::{
    hyperlink::Link,
    mouse::{self, Motion, Mouse, Spot, Told},
    picture::{self, Album, Picture, Pixels},
    screen::decode,
};

/// Until the first resize.
const UNKNOWN_CELL: (u32, u32) = (1, 1);
/// The media type of the copies that count.
const PLAIN: &str = "text/plain";
/// Room for a report of the focus, in bytes.
const LONGEST_REPORT: usize = 8;

/// The colors of cells that set none, and behind selected ones.
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub text: RgbColor,
    pub background: RgbColor,
    pub selection: RgbColor,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Size {
    pub columns: u16,
    pub rows: u16,
    /// Of one cell, in pixels.
    pub cell: (u32, u32),
}

/// Whether the window has the keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Focus {
    Here,
    Elsewhere,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Strength {
    Full,
    Faint,
}

/// How a word is drawn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub color: RgbColor,
    pub strength: Strength,
    pub bold: bool,
    pub italic: bool,
}

/// Text to shape in one piece, so that its ligatures form.
#[derive(Clone, Debug, PartialEq)]
pub struct Word {
    pub text: String,
    pub look: Look,
    /// Where each cell's text starts in `text`, and its column.
    cells: Vec<(usize, u16)>,
}

impl Word {
    /// The column of the cell that the byte at `index` is in.
    pub fn column(&self, index: usize) -> u16 {
        let after = self.cells.partition_point(|&(start, _)| start <= index);
        self.cells[after.saturating_sub(1)].1
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rule {
    Under(Underline),
    Through,
    Over,
}

/// A line drawn along cells.
#[derive(Clone, Debug, PartialEq)]
pub struct Ruled {
    pub rule: Rule,
    pub columns: Range<u16>,
    pub color: RgbColor,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fill {
    pub columns: Range<u16>,
    pub color: RgbColor,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    /// Backgrounds that differ from the terminal's own.
    pub fills: Vec<Fill>,
    pub words: Vec<Word>,
    pub rules: Vec<Ruled>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Block,
    Hollow,
    Bar,
    Underline,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Cursor {
    pub row: u16,
    pub columns: Range<u16>,
    pub shape: Shape,
    pub color: RgbColor,
}

/// What to draw.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Frame {
    pub background: RgbColor,
    pub rows: Vec<Row>,
    pub cursor: Option<Cursor>,
    /// In the order to draw them.
    pub pictures: Vec<Picture>,
}

/// What a program copied.
#[derive(Clone, Debug, PartialEq)]
pub struct Copy {
    pub to: ClipboardLocation,
    pub text: String,
}

/// One block's terminal.
pub struct Grid {
    terminal: Terminal,
    size: Size,
    mouse: Mouse,
    selection: RgbColor,
    state: RenderState,
    rows: RowIterator,
    cells: CellIterator,
    album: Album,
    /// As last drawn: rows that didn't change are kept.
    frame: Frame,
    /// The row that was drawn around the cursor.
    split: Option<u16>,
    /// `None` until known.
    focus: Option<Focus>,
}

impl Grid {
    /// From the snapshot at the start of `stream`, and how many bytes it took. `None` until the
    /// snapshot is whole.
    pub fn open(stream: &[u8], theme: Theme) -> Result<Option<(Self, usize)>> {
        let Some((terminal, len)) = decode(stream)? else {
            return Ok(None);
        };
        Ok(Some((Self::new(terminal, theme)?, len)))
    }

    pub(crate) fn new(mut terminal: Terminal, theme: Theme) -> Result<Self> {
        terminal
            .set_default_fg_color(Some(theme.text))?
            .set_default_bg_color(Some(theme.background))?;
        picture::allow(&mut terminal)?;
        let size = Size {
            columns: terminal.cols()?,
            rows: terminal.rows()?,
            cell: UNKNOWN_CELL,
        };
        Ok(Self {
            terminal,
            size,
            mouse: Mouse::new()?,
            selection: theme.selection,
            state: RenderState::new()?,
            rows: RowIterator::new()?,
            cells: CellIterator::new()?,
            album: Album::new()?,
            frame: Frame::default(),
            split: None,
            focus: None,
        })
    }

    pub fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    /// Show a program's output. Gives what it copied.
    pub fn write(&mut self, output: &[u8]) -> Vec<Copy> {
        self.terminal.vt_write(output);
        // Answers to what programs ask are Rex's to give.
        self.terminal.events().filter_map(copy).collect()
    }

    pub fn resize(&mut self, size: Size) -> Result<()> {
        let (width, height) = size.cell;
        self.terminal
            .resize(size.columns, size.rows, width, height)?;
        self.terminal.events();
        self.size = size;
        Ok(())
    }

    /// `time` is since any fixed moment: it tells double clicks.
    pub fn mouse(&mut self, motion: Motion, spot: Spot, time: Duration) -> Result<Told> {
        self.mouse
            .moved(&self.terminal, self.size, motion, spot, time)
    }

    /// The link at `spot` that a click there opens: one with Ctrl held, and Shift too where the
    /// program takes the mouse.
    pub fn link(&self, spot: Spot) -> Result<Option<Link>> {
        mouse::link(&self.terminal, self.size, spot)
    }

    /// Turn the wheel by `lines`, up if positive.
    pub fn wheel(&mut self, lines: f64, spot: Spot) -> Result<Told> {
        self.mouse.wheel(&mut self.terminal, self.size, lines, spot)
    }

    /// Whether a selection is being dragged past the top or bottom, to [`Grid::tick`] on.
    pub fn dragging_past(&self) -> Result<bool> {
        self.mouse.dragging_past(&self.terminal)
    }

    /// Scroll a line on, and select up to there.
    pub fn tick(&mut self, spot: Spot) -> Result<()> {
        self.mouse.tick(&self.terminal, self.size, spot)
    }

    pub fn scroll(&mut self, to: ScrollViewport) {
        self.terminal.scroll_viewport(to);
    }

    /// The selected text, with wrapped lines as one.
    pub fn selected(&self) -> Result<Option<String>> {
        let options = FormatOptions::new().with_unwrap(true).with_trim(true);
        let text = self.terminal.format_selection_alloc(options)?;
        Ok(text.map(|text| String::from_utf8_lossy(&text).into_owned()))
    }

    pub fn deselect(&mut self) -> Result<()> {
        self.terminal.set_selection(None)?;
        Ok(())
    }

    /// The focus is now `focus`. Gives what to tell the program, if it asks to hear of changes.
    pub fn turn(&mut self, focus: Focus) -> Result<Option<String>> {
        let changed = self.focus.replace(focus) != Some(focus);
        if !changed || !self.terminal.mode(Mode::FOCUS_EVENT)? {
            return Ok(None);
        }

        let event = match focus {
            Focus::Here => focus::Event::Gained,
            Focus::Elsewhere => focus::Event::Lost,
        };
        let mut report = [0; LONGEST_REPORT];
        let len = event.encode(&mut report)?;
        Ok(Some(String::from_utf8(report[..len].to_vec())?))
    }

    /// The pixels of one of the frame's pictures.
    pub fn pixels(&self, picture: &Picture) -> Result<Option<Pixels>> {
        picture::pixels(&self.terminal, picture)
    }

    /// Move animated pictures on to where they are at `time`, since any fixed moment. Gives when
    /// they next change.
    pub fn play(&mut self, time: Duration) -> Result<Option<Duration>> {
        let now = u64::try_from(time.as_millis())?;
        let due = self.terminal.tick_kitty_animations(now)?;
        Ok(due.map(Duration::from_millis))
    }

    pub fn frame(&mut self, focus: Focus) -> Result<&Frame> {
        let snapshot = self.state.update(&self.terminal)?;
        let colors = snapshot.colors()?;
        let palette = Palette(colors.palette);
        let theme = Theme {
            text: colors.foreground,
            background: colors.background,
            selection: self.selection,
        };
        let cursor = cursor(&snapshot, focus, colors.cursor.unwrap_or(theme.text))?;
        // Only a block hides the text under it, which is then drawn again on top.
        let split = cursor
            .as_ref()
            .filter(|cursor| cursor.shape == Shape::Block)
            .map(|cursor| (cursor.row, cursor.columns.start));

        let all = snapshot.dirty()? == Dirty::Full;
        self.frame
            .rows
            .resize_with(snapshot.rows()?.into(), Row::default);

        let mut rows = self.rows.update(&snapshot)?;
        let mut at = 0;
        while let Some(row) = rows.next() {
            let y = at;
            at += 1;
            let under = split.filter(|&(row, _)| row == y).map(|(_, column)| column);
            let kept = !all && !row.dirty()? && under.is_none() && self.split != Some(y);
            if kept {
                continue;
            }

            let selected = row.selection()?.map(|range| range.start_x..range.end_x + 1);
            let mut painter = Painter::new(theme, &palette, under, selected);
            let mut cells = self.cells.update(row)?;
            let mut column = 0;
            while let Some(cell) = cells.next() {
                painter.cell(cell, column)?;
                column += 1;
            }
            self.frame.rows[usize::from(y)] = painter.row;
        }
        self.frame.pictures = self.album.pictures(&snapshot)?;
        snapshot.clean()?;

        self.split = split.map(|(row, _)| row);
        self.frame.background = theme.background;
        self.frame.cursor = cursor;
        Ok(&self.frame)
    }
}

fn copy(event: Event) -> Option<Copy> {
    let Event::ClipboardWrite(write) = event else {
        return None;
    };
    let mut contents = write.contents.into_iter();
    let plain = contents.find(|content| content.mime.starts_with(PLAIN))?;
    Some(Copy {
        to: write.location,
        text: String::from_utf8(plain.data).ok()?,
    })
}

fn cursor(snapshot: &Snapshot, focus: Focus, color: RgbColor) -> Result<Option<Cursor>> {
    let cursor = snapshot.cursor()?;
    let Some(at) = cursor.viewport.filter(|_| cursor.visible) else {
        return Ok(None);
    };
    let shape = match (focus, cursor.visual_style) {
        (Focus::Elsewhere, _) | (_, CursorVisualStyle::BlockHollow) => Shape::Hollow,
        (_, CursorVisualStyle::Bar) => Shape::Bar,
        (_, CursorVisualStyle::Underline) => Shape::Underline,
        (_, _) => Shape::Block,
    };
    let columns = if at.at_wide_tail {
        at.x.saturating_sub(1)..at.x + 1
    } else {
        at.x..at.x + 1
    };
    Ok(Some(Cursor {
        row: at.y,
        columns,
        shape,
        color,
    }))
}

/// Gathers a row's cells, left to right.
struct Painter<'a> {
    theme: Theme,
    palette: &'a Palette,
    /// The column of a block cursor on this row.
    under: Option<u16>,
    selected: Option<Range<u16>>,
    row: Row,
    /// Whether the last cell's word may go on.
    open: bool,
}

impl<'a> Painter<'a> {
    fn new(
        theme: Theme,
        palette: &'a Palette,
        under: Option<u16>,
        selected: Option<Range<u16>>,
    ) -> Self {
        Self {
            theme,
            palette,
            under,
            selected,
            row: Row::default(),
            open: false,
        }
    }

    fn cell(&mut self, cell: &CellIteration, column: u16) -> Result<()> {
        let wide = cell.raw_cell()?.wide()?;
        let style = cell.style()?;
        let text = cell.fg_color()?.unwrap_or(self.theme.text);
        let own = cell.bg_color()?;
        let selected = self
            .selected
            .as_ref()
            .is_some_and(|columns| columns.contains(&column));
        let (text, fill) = if selected {
            (text, Some(self.theme.selection))
        } else if style.inverse {
            (own.unwrap_or(self.theme.background), Some(text))
        } else {
            (text, own)
        };

        if let Some(color) = fill {
            self.fill(column, color);
        }
        self.rules(column, &style, text);

        // The rest of the character before.
        if wide == CellWide::SpacerTail {
            return Ok(());
        }
        let cursor = self.under == Some(column);
        let color = if cursor { self.theme.background } else { text };
        self.text(cell, column, look(&style, color), style.invisible)?;
        if cursor {
            self.open = false;
        }
        Ok(())
    }

    fn fill(&mut self, column: u16, color: RgbColor) {
        match self.row.fills.last_mut() {
            Some(last) if last.color == color && last.columns.end == column => {
                last.columns.end += 1;
            }
            _ => self.row.fills.push(Fill {
                columns: column..column + 1,
                color,
            }),
        }
    }

    fn rules(&mut self, column: u16, style: &Style, text: RgbColor) {
        if style.underline != Underline::None {
            let color = match style.underline_color {
                StyleColor::None => text,
                StyleColor::Rgb(color) => color,
                StyleColor::Palette(index) => self.palette.get(index),
            };
            self.rule(Rule::Under(style.underline), column, color);
        }
        if style.strikethrough {
            self.rule(Rule::Through, column, text);
        }
        if style.overline {
            self.rule(Rule::Over, column, text);
        }
    }

    fn rule(&mut self, rule: Rule, column: u16, color: RgbColor) {
        // Not only the last: a cell can have several.
        let same = |ruled: &&mut Ruled| {
            ruled.rule == rule && ruled.color == color && ruled.columns.end == column
        };
        if let Some(ruled) = self.row.rules.iter_mut().rev().find(same) {
            ruled.columns.end += 1;
            return;
        }
        self.row.rules.push(Ruled {
            rule,
            columns: column..column + 1,
            color,
        });
    }

    fn text(
        &mut self,
        cell: &CellIteration,
        column: u16,
        look: Look,
        invisible: bool,
    ) -> Result<()> {
        let mut text = String::new();
        cell.graphemes_utf8(&mut text)?;
        let blank = text.is_empty() || text == " " || text.starts_with(picture::PLACEHOLDER);
        if blank || invisible {
            self.open = false;
            return Ok(());
        }

        let joins = self.open && self.under != Some(column);
        match self.row.words.last_mut() {
            Some(word) if joins && word.look == look => {
                word.cells.push((word.text.len(), column));
                word.text.push_str(&text);
            }
            _ => self.row.words.push(Word {
                text,
                look,
                cells: vec![(0, column)],
            }),
        }
        self.open = true;
        Ok(())
    }
}

fn look(style: &Style, color: RgbColor) -> Look {
    Look {
        color,
        strength: if style.faint {
            Strength::Faint
        } else {
            Strength::Full
        },
        bold: style.bold,
        italic: style.italic,
    }
}

#[cfg(test)]
mod tests;
