//! A terminal's colors, as Ghostty's config and theme files set them.

use std::collections::BTreeMap;

use anyhow::{Context, Result};
pub use ghostty_vt::style::RgbColor;
use ghostty_vt::style::{Palette, PaletteIndex};

/// What Ghostty calls the colors of the cell itself.
const CELL_TEXT: &str = "cell-foreground";
const CELL_BACKGROUND: &str = "cell-background";
const PALETTE: &str = "palette";

// Ghostty's own, for what no file sets.
const TEXT: RgbColor = rgb(0xffffff);
const BACKGROUND: RgbColor = rgb(0x282c34);
const MATCH: RgbColor = rgb(0xffe082);
const CURRENT_MATCH: RgbColor = rgb(0xf2a57e);
const IN_MATCH: RgbColor = rgb(0x000000);

const fn rgb(hex: u32) -> RgbColor {
    let [_, r, g, b] = hex.to_be_bytes();
    RgbColor { r, g, b }
}

/// A color, or the one the cell has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paint {
    Color(RgbColor),
    CellText,
    CellBackground,
}

impl Paint {
    fn parse(value: &str) -> Result<Self> {
        Ok(match value {
            CELL_TEXT => Self::CellText,
            CELL_BACKGROUND => Self::CellBackground,
            _ => Self::Color(RgbColor::parse(value)?),
        })
    }

    pub(crate) fn on(self, text: RgbColor, background: RgbColor) -> RgbColor {
        match self {
            Self::Color(color) => color,
            Self::CellText => text,
            Self::CellBackground => background,
        }
    }
}

/// Text on a background.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pair {
    pub text: Paint,
    pub background: Paint,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Theme {
    pub text: RgbColor,
    pub background: RgbColor,
    pub selection: Pair,
    /// `None` for the text's color.
    pub cursor: Option<RgbColor>,
    /// Text under a block cursor.
    pub under_cursor: Paint,
    /// Where a search finds something, and where it is at.
    pub found: Pair,
    pub current: Pair,
    /// What differs from Ghostty's palette.
    pub palette: BTreeMap<u8, RgbColor>,
}

/// A line of a file: `key = value`.
pub type Setting = (String, String);

/// The settings in a config or theme file.
pub fn settings(file: &str) -> Vec<Setting> {
    let lines = file.lines().map(str::trim);
    lines
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim_end().into(), unquoted(value.trim_start()).into()))
        .collect()
}

fn unquoted(value: &str) -> &str {
    let inside = value
        .strip_prefix('"')
        .and_then(|rest| rest.strip_suffix('"'));
    inside.unwrap_or(value)
}

/// What the settings say so far.
#[derive(Default)]
struct Draft {
    text: Option<Paint>,
    background: Option<Paint>,
    cursor: Option<Paint>,
    under_cursor: Option<Paint>,
    selection: Option<Paint>,
    selected: Option<Paint>,
    found: Option<Paint>,
    in_found: Option<Paint>,
    current: Option<Paint>,
    in_current: Option<Paint>,
    palette: BTreeMap<u8, RgbColor>,
}

impl Draft {
    /// Where a color goes.
    fn slot(&mut self, key: &str) -> Option<&mut Option<Paint>> {
        Some(match key {
            "foreground" => &mut self.text,
            "background" => &mut self.background,
            "cursor-color" => &mut self.cursor,
            "cursor-text" => &mut self.under_cursor,
            "selection-background" => &mut self.selection,
            "selection-foreground" => &mut self.selected,
            "search-background" => &mut self.found,
            "search-foreground" => &mut self.in_found,
            "search-selected-background" => &mut self.current,
            "search-selected-foreground" => &mut self.in_current,
            _ => return None,
        })
    }

    fn set(&mut self, key: &str, value: &str) -> Result<()> {
        if key == PALETTE {
            if value.is_empty() {
                self.palette.clear();
                return Ok(());
            }
            let (PaletteIndex(index), color) = Palette::parse_palette_entry(value)?;
            self.palette.insert(index, color);
            return Ok(());
        }
        let Some(slot) = self.slot(key) else {
            return Ok(());
        };
        *slot = match value {
            "" => None,
            _ => Some(Paint::parse(value)?),
        };
        Ok(())
    }

    fn finish(self) -> Theme {
        let fixed = |paint: Option<Paint>| match paint {
            Some(Paint::Color(color)) => Some(color),
            _ => None,
        };
        let text = fixed(self.text).unwrap_or(TEXT);
        let background = fixed(self.background).unwrap_or(BACKGROUND);
        let pair = |over: Option<Paint>, under: Option<Paint>, text, background| Pair {
            text: over.unwrap_or(Paint::Color(text)),
            background: under.unwrap_or(Paint::Color(background)),
        };
        Theme {
            text,
            background,
            selection: pair(self.selected, self.selection, background, text),
            // The text's color stands in for the cell's.
            cursor: fixed(self.cursor),
            under_cursor: self.under_cursor.unwrap_or(Paint::Color(background)),
            found: pair(self.in_found, self.found, IN_MATCH, MATCH),
            current: pair(self.in_current, self.current, IN_MATCH, CURRENT_MATCH),
            palette: self.palette,
        }
    }
}

impl Theme {
    /// From settings, of which later ones win, and what is wrong with them.
    pub fn new<'a>(settings: impl IntoIterator<Item = &'a Setting>) -> (Self, Vec<String>) {
        let mut draft = Draft::default();
        let mut problems = Vec::new();
        for (key, value) in settings {
            let set = draft.set(key, value);
            if let Err(err) = set.with_context(|| format!("{key} = {value}")) {
                problems.push(format!("{err:#}"));
            }
        }
        (draft.finish(), problems)
    }

    /// Whether a setting is about colors.
    pub fn takes(key: &str) -> bool {
        key == PALETTE || Draft::default().slot(key).is_some()
    }

    pub(crate) fn full_palette(&self) -> Palette {
        let mut palette = Palette::default();
        for (&index, &color) in &self.palette {
            palette.set(PaletteIndex(index), color);
        }
        palette
    }
}

#[cfg(test)]
mod tests;
