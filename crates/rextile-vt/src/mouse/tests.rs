use ghostty_vt::terminal::{Options, ScrollViewport};
use hegel::generators::{floats, integers, sampled_from, vecs};

use super::*;
use crate::grid::{Focus, Grid, RgbColor, Theme};

const COLUMNS: u16 = 20;
const ROWS: u16 = 4;
const CELL: (u32, u32) = (10, 20);
const SIZE: Size = Size {
    columns: COLUMNS,
    rows: ROWS,
    cell: CELL,
};
const NONE: Mods = Mods::empty();
const SELECTION: RgbColor = RgbColor { r: 1, g: 2, b: 3 };
const THEME: Theme = Theme {
    text: RgbColor { r: 9, g: 9, b: 9 },
    background: RgbColor { r: 0, g: 0, b: 0 },
    selection: SELECTION,
};
/// Longer than between the clicks of a double click.
const LATER: Duration = Duration::from_secs(5);

/// A mouse on a terminal that shows `output`.
struct Desk {
    grid: Grid,
    time: Duration,
}

impl Desk {
    fn new(output: &str) -> Self {
        let options = Options {
            cols: COLUMNS,
            rows: ROWS,
            ..Options::default()
        };
        let mut grid = Grid::new(Terminal::new(options).unwrap(), THEME).unwrap();
        grid.resize(SIZE).unwrap();
        grid.write(output.as_bytes());
        Self {
            grid,
            time: Duration::ZERO,
        }
    }

    fn does(&mut self, motion: Motion, at: (f64, f64), mods: Mods) -> Told {
        self.time += Duration::from_millis(1);
        self.grid
            .mouse(motion, Spot { at, mods }, self.time)
            .unwrap()
    }

    fn press(&mut self, at: (f64, f64)) -> Told {
        self.does(Motion::Press(Button::Left), at, NONE)
    }

    fn release(&mut self, at: (f64, f64)) -> Told {
        self.does(Motion::Release(Button::Left), at, NONE)
    }

    fn click(&mut self, at: (f64, f64)) -> Told {
        self.press(at);
        self.release(at)
    }

    fn drag(&mut self, from: (f64, f64), to: (f64, f64)) -> Told {
        self.time += LATER;
        self.press(from);
        self.does(Motion::Move, to, NONE);
        self.release(to)
    }

    fn wheel(&mut self, lines: f64) -> Told {
        let spot = Spot {
            at: middle(0, 0),
            mods: NONE,
        };
        self.grid.wheel(lines, spot).unwrap()
    }

    fn selected(&self) -> Option<String> {
        self.grid.selected().unwrap()
    }

    /// The text of the row at the top.
    fn top(&mut self) -> String {
        let row = &self.grid.frame(Focus::Here).unwrap().rows[0];
        let words: Vec<_> = row.words.iter().map(|word| word.text.as_str()).collect();
        words.join(" ")
    }
}

fn middle(column: u16, row: u16) -> (f64, f64) {
    (f64::from(column) * 10. + 5., f64::from(row) * 20. + 10.)
}

/// `left` is just inside the cell's left edge, for a drag that takes the cell in.
fn left(column: u16, row: u16) -> (f64, f64) {
    (f64::from(column) * 10. + 1., f64::from(row) * 20. + 10.)
}

fn right(column: u16, row: u16) -> (f64, f64) {
    (f64::from(column) * 10. + 9., f64::from(row) * 20. + 10.)
}

fn numbered(lines: usize) -> String {
    let lines: Vec<_> = (0..lines).map(|line| format!("line{line}")).collect();
    lines.join("\r\n")
}

#[test]
fn a_drag_selects_what_it_passes() {
    let mut desk = Desk::new("one two three\r\nfour");
    assert_eq!(desk.drag(left(4, 0), right(6, 0)), Told::Selected);
    assert_eq!(desk.selected().as_deref(), Some("two"));

    desk.drag(left(8, 0), right(1, 1));
    assert_eq!(desk.selected().as_deref(), Some("three\nfo"));
}

#[test]
fn a_click_selects_nothing_and_ends_a_selection() {
    let mut desk = Desk::new("one two");
    assert_eq!(desk.click(middle(1, 0)), Told::Nothing);
    assert_eq!(desk.selected(), None);

    desk.drag(left(0, 0), right(2, 0));
    desk.time += LATER;
    desk.click(middle(5, 0));
    assert_eq!(desk.selected(), None);
}

#[test]
fn a_double_click_selects_a_word_and_a_triple_click_the_line() {
    let mut desk = Desk::new("one two three");
    desk.click(middle(5, 0));
    assert_eq!(desk.click(middle(5, 0)), Told::Selected);
    assert_eq!(desk.selected().as_deref(), Some("two"));
    assert_eq!(desk.click(middle(5, 0)), Told::Selected);
    assert_eq!(desk.selected().as_deref(), Some("one two three"));
}

#[test]
fn a_wrapped_line_is_copied_as_one() {
    let long = "abcdefghijklmnopqrstuvwxyz";
    let mut desk = Desk::new(long);
    desk.drag(left(0, 0), right(5, 1));
    assert_eq!(desk.selected().as_deref(), Some(long));
}

#[test]
fn what_is_selected_is_filled() {
    let mut desk = Desk::new("one two");
    let fills = |desk: &mut Desk| {
        let row = &desk.grid.frame(Focus::Here).unwrap().rows[0];
        let fills = row.fills.iter();
        fills
            .map(|fill| (fill.columns.clone(), fill.color))
            .collect::<Vec<_>>()
    };
    assert_eq!(fills(&mut desk), []);
    desk.drag(left(4, 0), right(6, 0));
    assert_eq!(fills(&mut desk), [(4..7, SELECTION)]);

    desk.grid.deselect().unwrap();
    assert_eq!(fills(&mut desk), []);
    assert_eq!(desk.selected(), None);
}

#[test]
fn the_middle_button_pastes() {
    let mut desk = Desk::new("");
    let middle_button = Motion::Press(Button::Middle);
    assert_eq!(desk.does(middle_button, middle(0, 0), NONE), Told::Paste);
}

#[test]
fn a_program_that_asks_gets_the_mouse() {
    let mut desk = Desk::new("one two\x1b[?1002h\x1b[?1006h");
    let sent = |text: &str| Told::Send(text.into());
    assert_eq!(desk.press(middle(4, 1)), sent("\x1b[<0;5;2M"));
    assert_eq!(
        desk.does(Motion::Move, middle(5, 1), NONE),
        sent("\x1b[<32;6;2M")
    );
    // Still in the same cell.
    assert_eq!(desk.does(Motion::Move, left(5, 1), NONE), Told::Nothing);
    assert_eq!(desk.release(middle(5, 1)), sent("\x1b[<0;6;2m"));
    assert_eq!(desk.selected(), None);
    assert_eq!(desk.wheel(1.), sent("\x1b[<64;1;1M"));
    assert_eq!(desk.wheel(-2.), sent(&"\x1b[<65;1;1M".repeat(2)));
}

/// Shift takes the mouse from the program, until the button is let go.
#[test]
fn shift_selects_whatever_the_program_asks() {
    let mut desk = Desk::new("one two\x1b[?1003h\x1b[?1006h");
    let shift = Mods::SHIFT;
    desk.does(Motion::Press(Button::Left), left(0, 0), shift);
    assert_eq!(desk.does(Motion::Move, right(2, 0), NONE), Told::Redraw);
    let released = desk.does(Motion::Release(Button::Left), right(2, 0), NONE);
    assert_eq!(released, Told::Selected);
    assert_eq!(desk.selected().as_deref(), Some("one"));
}

#[test]
fn the_wheel_scrolls_back_and_forth() {
    let mut desk = Desk::new(&numbered(10));
    assert_eq!(desk.top(), "line6");
    assert_eq!(desk.wheel(2.), Told::Redraw);
    assert_eq!(desk.top(), "line4");
    desk.wheel(-1.);
    assert_eq!(desk.top(), "line5");
    desk.wheel(100.);
    assert_eq!(desk.top(), "line0");
    desk.grid.scroll(ScrollViewport::Bottom);
    assert_eq!(desk.top(), "line6");
}

/// What a touchpad tells in parts of a line adds up.
#[hegel::test]
fn parts_of_a_line_add_up(tc: hegel::TestCase) {
    let mut desk = Desk::new(&numbered(200));
    let parts = tc.draw(vecs(floats::<f64>().min_value(0.).max_value(3.)).max_size(30));
    for part in &parts {
        desk.wheel(*part);
    }
    let whole = parts.iter().sum::<f64>();
    let top: f64 = desk.top()["line".len()..].parse().unwrap();
    assert!((196. - top - whole).abs() <= 1., "{top} after {whole}");
}

/// As in a pager: it has no scrollback, and gets arrow keys.
#[test]
fn the_wheel_is_arrow_keys_in_a_full_screen_program() {
    let mut desk = Desk::new("\x1b[?1049h");
    assert_eq!(desk.wheel(2.), Told::Send("\x1b[A\x1b[A".into()));
    desk.grid.write(b"\x1b[?1h");
    assert_eq!(desk.wheel(-1.), Told::Send("\x1bOB".into()));
    desk.grid.write(b"\x1b[?1007l");
    assert_eq!(desk.wheel(1.), Told::Nothing);
}

#[test]
fn a_drag_past_the_top_scrolls_and_selects_on() {
    let mut desk = Desk::new(&numbered(10));
    desk.press(right(4, 1));
    let above = (5., -30.);
    desk.does(Motion::Move, above, NONE);
    assert!(desk.grid.dragging_past().unwrap());

    let spot = Spot {
        at: above,
        mods: NONE,
    };
    desk.grid.tick(spot).unwrap();
    desk.grid.tick(spot).unwrap();
    assert_eq!(desk.top(), "line4");
    desk.release(above);
    assert!(!desk.grid.dragging_past().unwrap());
    let selected = desk.selected().unwrap();
    assert!(selected.ends_with("line5\nline6\nline7"), "{selected:?}");
}

#[test]
fn a_program_s_copy_is_told() {
    let mut desk = Desk::new("");
    let copied = desk.grid.write(b"\x1b]52;c;aGVsbG8=\x07");
    let copied: Vec<_> = copied.iter().map(|copy| copy.text.as_str()).collect();
    assert_eq!(copied, ["hello"]);
}

/// Wherever the mouse goes, nothing fails: a drag can leave the window, and a resize comes
/// while it goes on.
#[hegel::test]
fn no_motion_fails(tc: hegel::TestCase) {
    let mut desk = Desk::new(&numbered(30));
    for _ in 0..tc.draw(integers::<usize>().max_value(20)) {
        let coordinate = || floats::<f64>().min_value(-500.).max_value(500.);
        let at = (tc.draw(coordinate()), tc.draw(coordinate()));
        let motion = tc.draw(sampled_from(vec![
            Motion::Press(Button::Left),
            Motion::Release(Button::Left),
            Motion::Move,
        ]));
        desk.does(motion, at, NONE);
        match tc.draw(integers::<u8>().max_value(4)) {
            0 => drop(desk.wheel(at.1 / 20.)),
            1 => desk.grid.tick(Spot { at, mods: NONE }).unwrap(),
            2 => drop(desk.grid.write(b"more\r\n\x1b[2J\x1b[3J")),
            3 => {
                let columns = tc.draw(integers::<u16>().min_value(1).max_value(40));
                desk.grid.resize(Size { columns, ..SIZE }).unwrap();
            }
            _ => {}
        }
        desk.grid.frame(Focus::Here).unwrap();
        desk.selected();
    }
}

/// Where the program takes the mouse, Shift keeps it from it, for links too.
#[test]
fn a_link_takes_ctrl_and_shift_in_a_program_with_the_mouse() {
    let at = (5., 5.);
    let has = |desk: &Desk, mods| desk.grid.link(Spot { at, mods }).unwrap().is_some();

    let plain = Desk::new("https://a.b");
    assert!(!has(&plain, NONE));
    assert!(has(&plain, Mods::CTRL));

    let taken = Desk::new("\x1b[?1000h\x1b[?1006hhttps://a.b");
    assert!(!has(&taken, Mods::CTRL));
    assert!(has(&taken, Mods::CTRL | Mods::SHIFT));

    let outside = Spot {
        at: (-5., 5.),
        mods: Mods::CTRL,
    };
    assert_eq!(plain.grid.link(outside).unwrap(), None);
}
