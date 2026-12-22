//! A pane's first paint: Rex's Ghostty snapshot turned into VT for the local terminal.

mod images;

use std::io::Read;

use anyhow::{Context, Result};
use ghostty_vt::{
    Error, Terminal,
    fmt::{Format, Formatter, FormatterOptions},
    screen::{CellContentTag, Screen},
    snapshot::Decoder,
    style::RgbColor,
    terminal::{Mode, ModeKind, Options, Point, PointCoordinate},
};

const ENTER_ALT_SCREEN: &[u8] = b"\x1b[?1049h";
const LEAVE_ALT_SCREEN: &[u8] = b"\x1b[?1049l";
const SAVE_CURSOR: &[u8] = b"\x1b7";

const DEFAULT_BACKGROUND: &str = "\x1b[49m";

/// Modes that change how cells print, and the value each keeps while the cells are painted.
const CELL_MODES: &[(Mode, bool)] = &[(Mode::WRAPAROUND, true), (Mode::INSERT, false)];
const RESTORE_CURSOR: &[u8] = b"\x1b8";

const POP_KITTY_FLAGS: &[u8] = b"\x1b[<u";

/// Entries in Ghostty's Kitty keyboard flags stack; pushes past it wrap around.
const KITTY_STACK_LEN: usize = 8;

/// Blank every cell, scrollback included, so a paint carries state without content. Plain style
/// first, so erased cells take no background color.
const ERASE_ALL: &[u8] = b"\x1b[0m\x1b[2J\x1b[3J";

/// Defaults the formatter assumes before it writes what differs from them: plain style, no
/// protection, no open hyperlink, full-screen margins, ASCII in G0 to G3 with G0 invoked.
/// Full left and right margins need [`Mode::LEFT_RIGHT_MARGIN`], which this leaves set.
const RESET_ASSUMED_DEFAULTS: &[u8] =
    b"\x1b[0m\x1b[0\"q\x1b]8;;\x1b\\\x1b[r\x1b[?69h\x1b[s\x1b(B\x1b)B\x1b*B\x1b+B\x0f";

/// Modes that can be set and reset without side effects such as switching screens,
/// saving the cursor or resizing.
const PLAIN_MODES: &[Mode] = &[
    Mode::KAM,
    Mode::INSERT,
    Mode::SRM,
    Mode::LINEFEED,
    Mode::DECCKM,
    Mode::SLOW_SCROLL,
    Mode::REVERSE_COLORS,
    Mode::ORIGIN,
    Mode::WRAPAROUND,
    Mode::AUTOREPEAT,
    Mode::X10_MOUSE,
    Mode::CURSOR_BLINKING,
    Mode::CURSOR_VISIBLE,
    Mode::ENABLE_MODE3,
    Mode::REVERSE_WRAP,
    Mode::KEYPAD_KEYS,
    Mode::BACKARROW_KEY_MODE,
    Mode::LEFT_RIGHT_MARGIN,
    Mode::NORMAL_MOUSE,
    Mode::BUTTON_MOUSE,
    Mode::ANY_MOUSE,
    Mode::FOCUS_EVENT,
    Mode::UTF8_MOUSE,
    Mode::SGR_MOUSE,
    Mode::ALT_SCROLL,
    Mode::URXVT_MOUSE,
    Mode::SGR_PIXELS_MOUSE,
    Mode::NUMLOCK_KEYPAD,
    Mode::ALT_ESC_PREFIX,
    Mode::ALT_SENDS_ESC,
    Mode::REVERSE_WRAP_EXT,
    Mode::BRACKETED_PASTE,
    Mode::SYNC_OUTPUT,
    Mode::GRAPHEME_CLUSTER,
    Mode::COLOR_SCHEME_REPORT,
    Mode::VISIBILITY_REPORT,
    Mode::IN_BAND_RESIZE,
    Mode::PASTE_EVENTS,
];

/// A decoded snapshot and how many stream bytes it took.
pub struct Painted {
    /// VT that brings a blank terminal of the same size to the snapshot's state.
    pub vt: Vec<u8>,
    /// Bytes of the stream the snapshot occupied; live output follows.
    pub len: usize,
}

/// Decode the snapshot at the start of `stream` and render it as VT.
///
/// Besides what is on screen, a terminal holds state that output brings back later, and the paint
/// carries that too:
/// - A program on the alternate screen hides the primary one, which returns when it exits.
/// - Each screen's saved cursor (DECSC, and on entering the alternate screen), which DECRC and
///   leaving the alternate screen restore. Not the active screen's while its cursor waits to wrap
///   at the last column: the formatter saves and restores the cursor to recreate that. Nor in
///   origin mode with images on screen, which are placed the same way.
/// - Each screen's Kitty keyboard flags stack, which pops bring back, including the hidden
///   alternate screen's, which returns when it is entered again.
/// - The hidden alternate screen's background color, which entering it again erases with.
///
/// Not carried, for lack of a way to read or write them: per-cell protection (DECSCA), a pending
/// single shift, modes saved with XTSAVE, the character REP repeats, origin mode with the cursor
/// outside the scroll margins. A cursor waiting to wrap over a blank cell loses the cell's
/// background: the formatter recreates the wait by printing a space there and erasing it. A
/// broken soft wrap, such as a continuation erased or its head scrolled away by a scroll region,
/// or the last cell before the wrap emptied, comes out differently: rows are written joined, for
/// the local terminal to wrap again. A continuation that starts with erased cells loses them and
/// what follows on its row, which lands on the row before: the formatter writes erased cells as
/// cursor movement, which doesn't wrap. When that wrap scrolls, the new row's blank cells take the
/// background of the character that wrapped, which differs if it was recolored later. An image
/// whose top has scrolled off the screen is left out, as is one that isn't placed.
///
/// `None` while `stream` ends before the snapshot does.
pub fn paint(stream: &[u8]) -> Result<Option<Painted>> {
    let Some((terminal, len)) = decode(stream)? else {
        return Ok(None);
    };
    let mut painter = Painter {
        stream,
        vt: Vec::new(),
        last: None,
    };

    if terminal.active_screen()? == Screen::Primary {
        painter.vt.extend_from_slice(ENTER_ALT_SCREEN);
        painter.saved_cursor(ENTER_ALT_SCREEN)?;
        painter.kitty_stack(ENTER_ALT_SCREEN)?;
        painter.erase_background(ENTER_ALT_SCREEN)?;
        painter.vt.extend_from_slice(LEAVE_ALT_SCREEN);
        painter.screen(b"")?;
    } else {
        painter.screen(LEAVE_ALT_SCREEN)?;
        painter.vt.extend_from_slice(ENTER_ALT_SCREEN);
        painter.screen(b"")?;
    }

    Ok(Some(Painted {
        vt: painter.vt,
        len,
    }))
}

/// Writes VT for successive terminal states, each over what the one before left behind.
struct Painter<'a> {
    stream: &'a [u8],
    vt: Vec<u8>,
    last: Option<Terminal>,
}

impl Painter<'_> {
    /// Paint the screen the snapshot shows after `output`, with its saved cursor and images.
    fn screen(&mut self, output: &[u8]) -> Result<()> {
        self.saved_cursor(output)?;
        self.state(self.after(output)?)?;
        images::write(&self.after(output)?, &mut self.vt)?;
        self.kitty_stack(output)
    }

    /// Save the cursor that DECRC restores on the screen the snapshot shows after `output`.
    fn saved_cursor(&mut self, output: &[u8]) -> Result<()> {
        let saved = [output, ERASE_ALL, RESTORE_CURSOR].concat();
        self.state(self.after(&saved)?)?;
        self.vt.extend_from_slice(SAVE_CURSOR);
        Ok(())
    }

    /// Push the Kitty keyboard flags stack of the screen the snapshot shows after `output`,
    /// bottom first. The formatter writes only the top.
    fn kitty_stack(&mut self, output: &[u8]) -> Result<()> {
        let mut terminal = self.after(output)?;
        let mut stack = Vec::with_capacity(KITTY_STACK_LEN);
        for _ in 0..KITTY_STACK_LEN {
            stack.push(terminal.kitty_keyboard_flags()?);
            terminal.vt_write(POP_KITTY_FLAGS);
        }

        if stack.iter().all(|flags| flags.is_empty()) {
            return Ok(());
        }

        for flags in stack.iter().rev() {
            self.vt
                .extend_from_slice(format!("\x1b[>{}u", flags.bits()).as_bytes());
        }
        Ok(())
    }

    /// Set the background color that the screen the snapshot shows after `output` erased with,
    /// as seen in its first cell.
    fn erase_background(&mut self, output: &[u8]) -> Result<()> {
        let terminal = self.after(output)?;
        let cell = terminal
            .grid_ref(Point::Active(PointCoordinate { x: 0, y: 0 }))?
            .cell()?;
        let sgr = match cell.content_tag()? {
            CellContentTag::BgColorPalette => format!("\x1b[48;5;{}m", cell.bg_color_palette()?.0),
            CellContentTag::BgColorRgb => {
                let RgbColor { r, g, b } = cell.bg_color_rgb()?;
                format!("\x1b[48;2;{r};{g};{b}m")
            }
            CellContentTag::Codepoint | CellContentTag::CodepointGrapheme => {
                DEFAULT_BACKGROUND.to_string()
            }
        };
        self.vt.extend_from_slice(sgr.as_bytes());
        Ok(())
    }

    /// The snapshot's terminal after `output`.
    fn after(&self, output: &[u8]) -> Result<Terminal> {
        let (mut terminal, _) = decode(self.stream)?.context("snapshot cut short")?;
        terminal.vt_write(output);
        Ok(terminal)
    }

    /// The formatter writes only state that differs from a blank terminal's, so first put back
    /// those defaults wherever the last state left something else.
    ///
    /// Modes are written here, not by the formatter, which would write them before the cells: with
    /// autowrap off the joined rows of a soft wrap would not wrap again, insert mode would shift
    /// them, and on the alternate screen its `?1049h` would save the cursor again.
    fn state(&mut self, terminal: Terminal) -> Result<()> {
        let blank;
        let from = match &self.last {
            Some(last) => last,
            None => {
                let size = Options {
                    cols: terminal.cols()?,
                    rows: terminal.rows()?,
                    ..Options::default()
                };
                blank = Terminal::new(size)?;
                &blank
            }
        };

        self.vt.extend_from_slice(RESET_ASSUMED_DEFAULTS);
        write_changed_modes(from, &terminal, &mut self.vt)?;
        format_vt(&terminal, &mut self.vt)?;
        for &(mode, painting) in CELL_MODES {
            let value = terminal.mode(mode)?;
            if value != painting {
                write_mode(mode, value, &mut self.vt);
            }
        }

        self.last = Some(terminal);
        Ok(())
    }
}

/// Set each mode that differs between `from`, after [`RESET_ASSUMED_DEFAULTS`], and `to` to its
/// value in `to`, except [`CELL_MODES`], which get the value they keep for painting cells.
fn write_changed_modes(from: &Terminal, to: &Terminal, out: &mut Vec<u8>) -> Result<()> {
    for &mode in PLAIN_MODES {
        let painting = CELL_MODES.iter().find(|(cell_mode, _)| *cell_mode == mode);
        let value = match painting {
            Some(&(_, value)) => value,
            None => to.mode(mode)?,
        };
        let was = mode == Mode::LEFT_RIGHT_MARGIN || from.mode(mode)?;
        if was == value {
            continue;
        }

        write_mode(mode, value, out);
    }
    Ok(())
}

fn write_mode(mode: Mode, value: bool, out: &mut Vec<u8>) {
    let private = if matches!(mode.kind(), ModeKind::Dec) {
        "?"
    } else {
        ""
    };
    let action = if value { 'h' } else { 'l' };
    out.extend_from_slice(format!("\x1b[{private}{}{action}", mode.value()).as_bytes());
}

/// The snapshot at the start of `stream` and its length; `None` if `stream` ends before it does.
fn decode(stream: &[u8]) -> Result<Option<(Terminal, usize)>> {
    // The decoder calls a source that ends early as invalid as a damaged one, but reports one
    // that fails apart.
    let mut decoder = Decoder::new(Arriving(stream))?;
    match decoder.ready() {
        Err(Error::IoError) => return Ok(None),
        ready => ready.context("decoding snapshot")?,
    };
    loop {
        match decoder.next_page() {
            Ok(Some(_)) => {}
            Ok(None) => break,
            Err(Error::IoError) => return Ok(None),
            Err(err) => return Err(err).context("decoding snapshot history"),
        }
    }

    let len = decoder
        .source_offset()?
        .context("snapshot length unknown")?;
    let terminal = decoder
        .into_terminal()
        .context("decoder kept no terminal")?;
    Ok(Some((terminal, len)))
}

/// What has arrived of a stream: reading past it fails, as more may come.
struct Arriving<'a>(&'a [u8]);

impl Read for Arriving<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.0.is_empty() && !buffer.is_empty() {
            return Err(std::io::ErrorKind::WouldBlock.into());
        }
        self.0.read(buffer)
    }
}

/// The active screen's cells and the state the formatter can write, but modes.
fn format_vt(terminal: &Terminal, out: &mut Vec<u8>) -> Result<()> {
    let opts = FormatterOptions::new()
        .with_format(Format::Vt)
        .with_cursor(true)
        .with_style(true)
        .with_kitty_keyboard(true)
        .with_unwrap(true)
        .with_scrolling_region(true)
        .with_tabstops(true)
        .with_charsets(true)
        .with_protection(true)
        .with_hyperlink(true)
        .with_keyboard(true)
        .with_palette(true)
        .with_pwd(true);
    Formatter::new(terminal, opts)?.format_to(out)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use base64::{Engine, engine::general_purpose::STANDARD};
    use ghostty_vt::kitty::graphics::PlacementIterator;

    use super::*;

    /// Every mode, including the ones paint never writes directly.
    fn all_modes() -> Vec<Mode> {
        let mut modes = PLAIN_MODES.to_vec();
        modes.extend([
            Mode::_132_COLUMN,
            Mode::ALT_SCREEN_LEGACY,
            Mode::ALT_SCREEN,
            Mode::SAVE_CURSOR,
            Mode::ALT_SCREEN_SAVE,
        ]);
        modes
    }

    /// What a person or program in the local terminal can observe.
    #[derive(Debug, PartialEq)]
    struct Observed {
        screen: Screen,
        text: String,
        cursor: (u16, u16),
        modes: Vec<(u16, bool)>,
        kitty_flags: String,
        scrollback_rows: usize,
        pending_wrap: bool,
        /// What the formatter can write: cells with styles and hyperlinks, soft wraps, cursor,
        /// modes, margins, tabstops, palette, pwd. Not charsets: paint resets a slot to `ascii`,
        /// which prints like the default `utf8` but formats differently; later output tests them.
        vt: String,
    }

    fn observe(terminal: &Terminal) -> Observed {
        let opts = FormatterOptions::new()
            .with_format(Format::Plain)
            .with_trim(true);
        let mut text = Vec::new();
        Formatter::new(terminal, opts)
            .unwrap()
            .format_to(&mut text)
            .unwrap();
        Observed {
            screen: terminal.active_screen().unwrap(),
            text: String::from_utf8_lossy(&text).into_owned(),
            cursor: (terminal.cursor_x().unwrap(), terminal.cursor_y().unwrap()),
            modes: all_modes()
                .iter()
                .map(|m| (m.value(), terminal.mode(*m).unwrap()))
                .collect(),
            kitty_flags: format!("{:?}", terminal.kitty_keyboard_flags().unwrap()),
            scrollback_rows: terminal.scrollback_rows().unwrap(),
            pending_wrap: terminal.is_cursor_pending_wrap().unwrap(),
            vt: {
                let opts = FormatterOptions::new()
                    .with_format(Format::Vt)
                    .with_cursor(true)
                    .with_style(true)
                    .with_kitty_keyboard(true)
                    .with_modes(true)
                    .with_scrolling_region(true)
                    .with_tabstops(true)
                    .with_protection(true)
                    .with_hyperlink(true)
                    .with_keyboard(true)
                    .with_palette(true)
                    .with_pwd(true);
                let mut vt = Vec::new();
                Formatter::new(terminal, opts)
                    .unwrap()
                    .format_to(&mut vt)
                    .unwrap();
                String::from_utf8_lossy(&vt).into_owned()
            },
        }
    }

    fn decode(stream: &[u8]) -> Terminal {
        Decoder::from_slice(stream).decode().unwrap()
    }

    /// A fresh terminal of `source`'s size after receiving `vt`.
    fn replay(source: &Terminal, vt: &[u8]) -> Terminal {
        let opts = Options {
            cols: source.cols().unwrap(),
            rows: source.rows().unwrap(),
            ..Options::default()
        };
        let mut target = Terminal::new(opts).unwrap();
        target.vt_write(vt);
        target
    }

    /// Paint `stream`'s snapshot, then write `later` output to both the snapshot's terminal and
    /// the painted one. Later output exposes state that can't be read back, such as margins,
    /// tabstops and charsets.
    fn assert_paint_restores(stream: &[u8], later: &[u8]) {
        let painted = paint(stream).unwrap().expect("a whole snapshot");
        let mut source = decode(stream);
        let mut target = replay(&source, &painted.vt);
        let on_alternate = source.active_screen().unwrap() == Screen::Alternate;

        source.vt_write(later);
        target.vt_write(later);
        assert_eq!(observe(&target), observe(&source), "after painting");

        if !on_alternate {
            return;
        }

        source.vt_write(LEAVE_ALT_SCREEN);
        target.vt_write(LEAVE_ALT_SCREEN);
        source.vt_write(later);
        target.vt_write(later);
        assert_eq!(
            observe(&target),
            observe(&source),
            "primary screen under the alternate one"
        );
    }

    const SHELL: &[u8] = include_bytes!("../../../docs/fixtures/stream/shell.bin");
    const HTOP: &[u8] = include_bytes!("../../../docs/fixtures/stream/htop.bin");
    const VIM: &[u8] = include_bytes!("../../../docs/fixtures/stream/vim.bin");

    #[test]
    fn paint_restores_shell_with_scrollback() {
        assert_paint_restores(SHELL, b"");
    }

    #[test]
    fn paint_restores_htop_over_shell_output() {
        assert_paint_restores(HTOP, b"");
    }

    #[test]
    fn paint_restores_vim() {
        assert_paint_restores(VIM, b"");
    }

    /// Inputs from review that each target state a paint could drop: (before snapshot, later).
    /// The state `paint` documents it can't carry is left out.
    const TRICKY: &[(&str, &[u8], &[u8])] = &[
        (
            "scrollback",
            b"1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9",
            b"",
        ),
        (
            "left and right margins",
            b"line1\r\nline2\x1b[?69h\x1b[5;20s",
            b"\r\nnext",
        ),
        (
            "open hyperlink",
            b"hello\x1b]8;;https://example.com\x1b\\",
            b"linked",
        ),
        ("protected cursor", b"\x1b[1\"q\x1b7\x1b[0\"q", b"X\x1b[?2J"),
        (
            "soft wrap",
            b"\x1b[?45haaaaaaaaaaaaaaaaaaaaaaaaa",
            b"\r\x08X",
        ),
        ("mouse mode set last wins", b"\x1b[?1003h\x1b[?1000h", b""),
        (
            "hidden alternate saved cursor",
            b"\x1b[?1049h\x1b[3;5H\x1b[1m\x1b7\x1b[?1049l",
            b"\x1b[?1049h\x1b8X",
        ),
        ("cursor shape", b"\x1b[5 q", b""),
        ("column mode", b"\x1b[?40h\x1b[?3h", b"\x1b[?3l"),
    ];

    #[test]
    fn paint_restores_tricky_state() {
        let mut failures = Vec::new();
        for (name, before, later) in TRICKY {
            let mut source = Terminal::new(Options {
                cols: 20,
                rows: 6,
                ..Options::default()
            })
            .unwrap();
            source.vt_write(before);
            let stream = ghostty_vt::snapshot::encode(&source).unwrap();
            let result = std::panic::catch_unwind(|| assert_paint_restores(&stream, later));
            if result.is_err() {
                failures.push(*name);
            }
        }
        assert!(failures.is_empty(), "not restored: {failures:?}");
    }

    /// An image's pixels come between the snapshot's history pages; text around it must survive.
    #[test]
    fn paint_restores_text_around_an_image() {
        // A 1x1 RGB image, shown where the cursor is.
        const IMAGE: &[u8] = b"\x1b_Ga=T,f=24,s=1,v=1,i=1,q=2;/wAA\x1b\\";

        let mut source = Terminal::new(Options {
            cols: 20,
            rows: 6,
            ..Options::default()
        })
        .unwrap();
        source.vt_write(b"before\r\n");
        source.vt_write(IMAGE);
        source.vt_write(b"\r\nafter");
        let image = source.kitty_graphics().unwrap().image(1);
        assert!(image.is_some(), "the terminal keeps the image");

        let stream = ghostty_vt::snapshot::encode(&source).unwrap();
        assert_paint_restores(&stream, b"");
    }

    /// An image placed on the active screen, and where.
    #[derive(Debug, PartialEq)]
    struct Placed {
        image: u32,
        placement: u32,
        /// A hash: whole images make failures unreadable.
        pixels: u64,
        size: (u32, u32),
        /// Column and row; none for one that placeholder cells show.
        at: Option<(i32, i32)>,
        cells: (u32, u32),
        source: (u32, u32, u32, u32),
        offset: (u32, u32),
        z: i32,
    }

    fn hash(bytes: &[u8]) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        bytes.hash(&mut hasher);
        hasher.finish()
    }

    fn placed(terminal: &Terminal) -> Vec<Placed> {
        let graphics = terminal.kitty_graphics().unwrap();
        let mut placements = PlacementIterator::new().unwrap();
        let mut placements = placements.update(&graphics).unwrap();
        let mut placed = Vec::new();
        while let Some(p) = placements.next() {
            let image = graphics.image(p.image_id().unwrap()).unwrap();
            let at = p.viewport_pos(&image, terminal).unwrap();
            let source = p.source_rect(&image).unwrap();
            placed.push(Placed {
                image: p.image_id().unwrap(),
                placement: p.placement_id().unwrap(),
                pixels: hash(image.data().unwrap()),
                size: (image.width().unwrap(), image.height().unwrap()),
                at: at.map(|at| (at.col, at.row)),
                cells: (p.columns().unwrap(), p.rows().unwrap()),
                source: (source.x, source.y, source.width, source.height),
                offset: (p.x_offset().unwrap(), p.y_offset().unwrap()),
                z: p.z().unwrap(),
            });
        }
        placed.sort_by_key(|p| (p.image, p.placement));
        placed
    }

    /// A terminal whose cells have a size in pixels, as images need.
    fn pictured(output: &[u8]) -> Terminal {
        let mut terminal = Terminal::new(Options {
            cols: 20,
            rows: 6,
            ..Options::default()
        })
        .unwrap();
        terminal.resize(20, 6, 8, 16).unwrap();
        terminal.vt_write(output);
        terminal
    }

    /// `vt` that sends a 16x32 RGB image of one color, and does `action` with it.
    fn picture(id: u32, color: u8, action: &str) -> Vec<u8> {
        let pixels = STANDARD.encode(vec![color; 16 * 32 * 3]);
        format!("\x1b_G{action},f=24,s=16,v=32,i={id},q=2;{pixels}\x1b\\").into_bytes()
    }

    #[test]
    fn paint_restores_images() {
        // As Rex's file viewer shows one: cells that name the image by their color.
        let viewer = [
            &picture(7, 9, "a=T,U=1,c=2,r=1,p=1")[..],
            "\x1b[38;5;7m\u{10eeee}\u{305}\u{305}\u{10eeee}\x1b[m".as_bytes(),
        ]
        .concat();
        let at_cursor = [b"a\r\nbc", &picture(1, 9, "a=T,C=1")[..]].concat();
        let waiting_to_wrap = [&at_cursor[..], b"\x1b[4;1H01234567890123456789"].concat();
        let origin_mode = [&at_cursor[..], b"\x1b[?6h\x1b[3;3H"].concat();
        let scrolled = [b"\r\n\n\n\n\n\n\n\nend", &at_cursor[..]].concat();
        let under_alternate = [&at_cursor[..], ENTER_ALT_SCREEN, &viewer[..]].concat();

        for (name, output) in [
            ("viewer", viewer),
            ("at cursor", at_cursor),
            ("waiting to wrap", waiting_to_wrap),
            ("origin mode", origin_mode),
            ("scrolled", scrolled),
            ("under alternate", under_alternate),
        ] {
            let source = pictured(&output);
            assert!(!placed(&source).is_empty(), "{name}");
            let stream = ghostty_vt::snapshot::encode(&source).unwrap();
            assert_paint_restores(&stream, b"X");

            let mut source = source;
            let mut target = pictured(&paint(&stream).unwrap().unwrap().vt);
            assert_eq!(placed(&target), placed(&source), "{name}");
            for terminal in [&mut source, &mut target] {
                terminal.vt_write(LEAVE_ALT_SCREEN);
            }
            assert_eq!(placed(&target), placed(&source), "{name}, primary screen");
        }
    }

    #[hegel::test]
    fn paint_restores_each_placement(tc: hegel::TestCase) {
        use hegel::generators::integers;

        let mut output = b"top\r\n".to_vec();
        for id in 1..=tc.draw(integers::<u32>().min_value(1).max_value(3)) {
            let color = tc.draw(integers::<u8>());
            let draw = |max| tc.draw(integers::<u32>().max_value(max));
            let (row, column) = (draw(5) + 1, draw(19) + 1);
            let (columns, rows) = (draw(4), draw(2));
            let (x, y, width, height) = (draw(8), draw(16), draw(8), draw(16));
            let (right, down, z) = (draw(7), draw(15), draw(10) as i32 - 5);
            output.extend(format!("\x1b[{row};{column}H").bytes());
            let action = format!(
                "a=T,C=1,p={id},c={columns},r={rows},x={x},y={y},w={width},h={height},X={right},Y={down},z={z}"
            );
            output.extend(picture(id, color, &action));
        }

        let source = pictured(&output);
        let stream = ghostty_vt::snapshot::encode(&source).unwrap();
        assert_paint_restores(&stream, b"X");
        let target = pictured(&paint(&stream).unwrap().unwrap().vt);
        // One scaled down to less than a cell is nowhere on screen, and isn't carried.
        let mut shown = placed(&source);
        shown.retain(|placement| placement.at.is_some());
        assert_eq!(placed(&target), shown);
    }

    /// Whether the cursor waits to wrap over a blank cell with a style, which paint can't carry.
    fn waits_over_styled_blank(terminal: &Terminal) -> bool {
        if !terminal.is_cursor_pending_wrap().unwrap() {
            return false;
        }
        let at = PointCoordinate {
            x: terminal.cursor_x().unwrap(),
            y: terminal.cursor_y().unwrap().into(),
        };
        let cell = terminal
            .grid_ref(Point::Active(at))
            .unwrap()
            .cell()
            .unwrap();
        let background_only = !matches!(
            cell.content_tag().unwrap(),
            CellContentTag::Codepoint | CellContentTag::CodepointGrapheme
        );
        !cell.has_text().unwrap() && (cell.has_styling().unwrap() || background_only)
    }

    /// Whether a soft wrap is one paint can't carry: a wrapped row ending in an empty cell or
    /// continuing onto a row with no text or with an empty or styled first cell, or a wrapped row
    /// and the next one disagreeing that it continues, as when a scroll region scrolls a head away.
    fn has_broken_wrap(terminal: &Terminal) -> bool {
        let at = |x, y| {
            terminal
                .grid_ref(Point::Screen(PointCoordinate { x, y }))
                .unwrap()
        };
        let height =
            terminal.scrollback_rows().unwrap() as u32 + u32::from(terminal.rows().unwrap());
        let cols = terminal.cols().unwrap();
        let blank = |y| (0..cols).all(|x| !at(x, y).cell().unwrap().has_text().unwrap());

        let first_continues = at(0, 0).row().unwrap().is_wrap_continuation().unwrap();
        first_continues
            || (0..height - 1).any(|y| {
                let wrapped = at(0, y).row().unwrap().is_wrapped().unwrap();
                let continues = at(0, y + 1).row().unwrap().is_wrap_continuation().unwrap();
                let ends_empty = !at(cols - 1, y).cell().unwrap().has_text().unwrap();
                let starts_empty = !at(0, y + 1).cell().unwrap().has_text().unwrap();
                let recolored = at(0, y + 1).cell().unwrap().has_styling().unwrap();
                wrapped != continues
                    || (wrapped && (ends_empty || starts_empty || recolored || blank(y + 1)))
            })
    }

    /// One piece of program output that changes terminal state.
    fn draw_output(tc: &hegel::TestCase, cols: u16, rows: u16) -> String {
        use hegel::generators::{from_regex, integers, sampled_from};

        const STYLES: &[&str] = &[
            "\x1b[0m",
            "\x1b[1m",
            "\x1b[4m",
            "\x1b[31m",
            "\x1b[44m",
            "\x1b[38;5;208m",
            "\x1b[38;2;10;20;30m",
        ];
        // No origin mode (6): with it, DECSC, DECSTBM and DECRC can leave the cursor outside the
        // scroll margins, which the formatter can't write, since under origin mode CUP is relative
        // to the margins and setting either homes the cursor.
        const DEC_MODES: &[u16] = &[1, 7, 25, 1000, 1002, 1003, 1004, 1006, 1007, 2004, 2026];
        const OTHER: &[&str] = &[
            "\x1b[2J",
            "\x1b[K",
            "\x1b=",
            "\x1b>",
            "\x1b[<u",
            "\x1b]7;file://host/tmp\x07",
            "\x1b]4;1;rgb:12/34/56\x1b\\",
            "\t",
            "\x1bH",
            "\x1b[3g",
            "\x1b[g",
            "\x1b(0",
            "\x1b)0",
            "\x1b(B",
            "\x0e",
            "\x0f",
            "\x1b[r",
            "\x1b7",
            "\x1b8",
            "\x1b[4h",
            "\x1b[4l",
        ];

        match tc.draw(integers::<u8>().max_value(8)) {
            0 => tc.draw(from_regex("[a-z0-9 ]{1,30}").fullmatch(true)),
            1 => "\r\n".to_string(),
            2 => {
                let row = tc.draw(integers::<u16>().min_value(1).max_value(rows));
                let col = tc.draw(integers::<u16>().min_value(1).max_value(cols));
                format!("\x1b[{row};{col}H")
            }
            3 => tc.draw(sampled_from(STYLES.to_vec())).to_string(),
            4 => {
                let mode = tc.draw(sampled_from(DEC_MODES.to_vec()));
                let set = if tc.draw(hegel::generators::booleans()) {
                    'h'
                } else {
                    'l'
                };
                format!("\x1b[?{mode}{set}")
            }
            5 => tc
                .draw(sampled_from(vec![ENTER_ALT_SCREEN, LEAVE_ALT_SCREEN]))
                .escape_ascii()
                .to_string()
                .replace("\\x1b", "\x1b"),
            6 => format!("\x1b[>{}u", tc.draw(integers::<u8>().max_value(31))),
            7 => {
                let top = tc.draw(integers::<u16>().min_value(1).max_value(rows));
                let bottom = tc.draw(integers::<u16>().min_value(top).max_value(rows));
                format!("\x1b[{top};{bottom}r")
            }
            _ => tc.draw(sampled_from(OTHER.to_vec())).to_string(),
        }
    }

    /// Whatever state programs leave a terminal in, painting Rex's snapshot of it into a blank
    /// terminal of the same size reproduces what can be observed, on both screens, now and
    /// after more output.
    #[hegel::test]
    fn paint_restores_any_terminal_state(tc: hegel::TestCase) {
        use hegel::generators::integers;

        let cols = tc.draw(integers::<u16>().min_value(2).max_value(40));
        let rows = tc.draw(integers::<u16>().min_value(2).max_value(12));
        let mut source = Terminal::new(Options {
            cols,
            rows,
            ..Options::default()
        })
        .unwrap();

        let steps = tc.draw(integers::<usize>().max_value(60));
        let output: String = (0..steps).map(|_| draw_output(&tc, cols, rows)).collect();
        source.vt_write(output.as_bytes());
        tc.note(&format!("output: {:?}", output));

        const RESTORE_CURSOR_LATER: &str = "\x1b8";
        let stream = ghostty_vt::snapshot::encode(&source).unwrap();
        let later: String = (0..tc.draw(integers::<usize>().max_value(10)))
            .map(|_| draw_output(&tc, cols, rows))
            .collect();
        tc.note(&format!("later: {:?}", later));
        tc.assume(
            !(source.is_cursor_pending_wrap().unwrap() && later.contains(RESTORE_CURSOR_LATER)),
        );
        let mut primary = decode(&stream);
        primary.vt_write(LEAVE_ALT_SCREEN);
        tc.assume(!waits_over_styled_blank(&source) && !waits_over_styled_blank(&primary));
        tc.assume(!has_broken_wrap(&source) && !has_broken_wrap(&primary));
        assert_paint_restores(&stream, later.as_bytes());
    }

    /// A small terminal with some content, as Rex would snapshot it.
    fn draw_snapshot(tc: &hegel::TestCase) -> Vec<u8> {
        use hegel::generators::integers;

        let cols = tc.draw(integers::<u16>().min_value(2).max_value(20));
        let rows = tc.draw(integers::<u16>().min_value(2).max_value(6));
        let mut terminal = Terminal::new(Options {
            cols,
            rows,
            ..Options::default()
        })
        .unwrap();
        for _ in 0..tc.draw(integers::<usize>().max_value(20)) {
            terminal.vt_write(draw_output(tc, cols, rows).as_bytes());
        }
        ghostty_vt::snapshot::encode(&terminal).unwrap().to_vec()
    }

    /// Whatever follows a snapshot in the stream, `len` is where the snapshot ends.
    #[hegel::test]
    fn paint_len_is_snapshot_end(tc: hegel::TestCase) {
        let snapshot = draw_snapshot(&tc);
        let live = tc.draw(hegel::generators::binary().max_size(64));
        let stream = [snapshot.as_slice(), &live].concat();

        assert_eq!(
            paint(&stream).unwrap().expect("a whole snapshot").len,
            snapshot.len()
        );
    }

    /// A snapshot split across data frames can't be painted until all of it has arrived.
    #[hegel::test]
    fn paint_waits_for_the_rest_of_a_snapshot(tc: hegel::TestCase) {
        let snapshot = draw_snapshot(&tc);
        let cut = tc.draw(hegel::generators::integers::<usize>().max_value(snapshot.len() - 1));

        assert!(paint(&snapshot[..cut]).unwrap().is_none());
    }

    /// Damage shows at once, but in a length: that one may read as a longer snapshot still
    /// arriving.
    #[test]
    fn paint_never_paints_a_damaged_snapshot() {
        const LENGTHS: usize = 8;

        let len = paint(SHELL).unwrap().expect("a whole snapshot").len;
        let mut waiting = Vec::new();
        for at in 0..len {
            let mut damaged = SHELL.to_vec();
            damaged[at] ^= 0xff;
            match paint(&damaged) {
                Err(_) => {}
                Ok(None) => waiting.push(at),
                Ok(Some(_)) => panic!("painted with byte {at} damaged"),
            }
        }
        assert!(waiting.len() < LENGTHS, "waits for more at {waiting:?}");
    }

    #[test]
    fn paint_reports_where_live_output_starts() {
        const SNAPSHOT_MAGIC: &[u8] = b"GHOSTSNP";
        const REX_APC: &[u8] = b"\x1b_rex1;";

        let painted = paint(SHELL).unwrap().expect("a whole snapshot");
        assert!(SHELL.starts_with(SNAPSHOT_MAGIC));
        assert!(
            SHELL[painted.len..].starts_with(REX_APC),
            "a resize message follows the snapshot"
        );
    }
}
