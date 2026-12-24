use hegel::generators::{integers, vecs};

use super::*;

const MOCHA: &str = "\
palette = 0=#45475a
palette = 15=#a6adc8
background = #1e1e2e
foreground = #cdd6f4
cursor-color = #f5e0dc
cursor-text = #1e1e2e
selection-background = #f5e0dc
selection-foreground = #1e1e2e
";

fn theme(file: &str) -> Theme {
    let (theme, problems) = Theme::new(&settings(file));
    assert_eq!(problems, [""; 0]);
    theme
}

#[test]
fn a_theme_file_sets_every_color() {
    let theme = theme(MOCHA);
    assert_eq!(theme.text, rgb(0xcdd6f4));
    assert_eq!(theme.background, rgb(0x1e1e2e));
    assert_eq!(theme.cursor, Some(rgb(0xf5e0dc)));
    assert_eq!(theme.under_cursor, Paint::Color(rgb(0x1e1e2e)));
    let selection = Pair {
        text: Paint::Color(rgb(0x1e1e2e)),
        background: Paint::Color(rgb(0xf5e0dc)),
    };
    assert_eq!(theme.selection, selection);
    assert_eq!(
        theme.palette,
        BTreeMap::from([(0, rgb(0x45475a)), (15, rgb(0xa6adc8))])
    );
}

/// As in Ghostty, a selection then swaps the text's color and the background's.
#[test]
fn what_no_file_sets_follows_the_text_and_background() {
    let theme = theme("foreground = black\nbackground = white\n");
    let swapped = Pair {
        text: Paint::Color(rgb(0xffffff)),
        background: Paint::Color(rgb(0)),
    };
    assert_eq!(theme.selection, swapped);
    assert_eq!(theme.under_cursor, Paint::Color(rgb(0xffffff)));
    assert_eq!(theme.cursor, None);
}

#[test]
fn lines_are_read_as_ghostty_does() {
    let file = "# background = 111111\n\n  foreground=\"abcdef\"  \nfont-family = Iosevka\nnonsense\r\nbackground = 222222\r\n";
    let read = settings(file);
    let read: Vec<_> = read.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    assert_eq!(
        read,
        [
            ("foreground", "abcdef"),
            ("font-family", "Iosevka"),
            ("background", "222222"),
        ]
    );
}

#[test]
fn an_empty_value_resets_a_color() {
    let theme = theme("cursor-color = red\ncursor-color =\npalette = 1=#ffffff\npalette =\n");
    assert_eq!(theme.cursor, None);
    assert_eq!(theme.palette, BTreeMap::new());
}

#[test]
fn colors_can_be_the_cell_s() {
    let theme = theme(
        "selection-foreground = cell-foreground\nselection-background = cell-background\ncursor-color = cell-foreground\n",
    );
    assert_eq!(theme.selection.text, Paint::CellText);
    assert_eq!(theme.selection.background, Paint::CellBackground);
    assert_eq!(theme.cursor, None);
}

#[test]
fn a_bad_color_is_told_of_and_the_rest_kept() {
    let (theme, problems) = Theme::new(&settings("foreground = nocolor\nbackground = 010203\n"));
    assert_eq!(theme.background, rgb(0x010203));
    assert_eq!(theme.text, TEXT);
    assert_eq!(problems.len(), 1);
    assert!(problems[0].contains("foreground"), "{problems:?}");
}

#[hegel::test]
fn the_last_of_a_palette_entry_wins(tc: hegel::TestCase) {
    let entries = tc.draw(vecs(integers::<u32>()).max_size(40));
    let entries: Vec<(u8, u32)> = entries
        .into_iter()
        .map(|both| ((both >> 24) as u8, both & 0xff_ffff))
        .collect();
    let file: String = entries
        .iter()
        .map(|(index, color)| format!("palette = {index}=#{color:06x}\n"))
        .collect();
    let want: BTreeMap<u8, RgbColor> = entries.iter().map(|&(i, color)| (i, rgb(color))).collect();
    assert_eq!(theme(&file).palette, want);
}
