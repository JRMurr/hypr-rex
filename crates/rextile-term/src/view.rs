//! One block in a window: draws its terminal and types into it.

use anyhow::{Context as _, Result, ensure};
use gpui::{
    App, BorderStyle, Bounds, Context, FocusHandle, Focusable, Hsla, Keystroke, Pixels, Point,
    Rgba, SharedString, TextRun, UnderlineStyle, Window, canvas, div, fill, outline, point,
    prelude::*, px, rgb, size,
};
use rex_client::apc::{Piece, Splitter};
use rextile_vt::{
    grid::{
        Cursor, Focus, Grid, RgbColor, Row, Rule, Ruled, Shape, Size, Strength, Theme, Underline,
        Word,
    },
    keys::{Action, Keyboard, Mods, Stroke},
    title::DISCONNECTED,
};

use crate::{
    font::{Metrics, place},
    link::{Ends, Input, Update},
};

const TEXT: u32 = 0xcdd6f4;
const BACKGROUND: u32 = 0x1e1e2e;
const PROBLEM: u32 = 0xf38ba8;
/// Around the cells.
const PADDING: Pixels = px(2.);
const FAINT: f32 = 0.5;
/// A damaged snapshot can claim to be longer than any real one; scrollback takes 10 MB by default.
const LONGEST_SNAPSHOT: usize = 64 << 20;

/// How far a stream is.
enum Stream {
    /// Its snapshot is still arriving.
    Arriving {
        nonce: u64,
        received: Vec<u8>,
    },
    Live(Splitter),
    /// Nothing of it can be shown.
    Failed(String),
}

pub struct View {
    link: Ends,
    stream: Stream,
    /// What the window shows: the last stream's, until the next one's snapshot is whole.
    grid: Option<Grid>,
    /// Whether what is shown is up to date.
    live: bool,

    keyboard: Keyboard,
    focus: FocusHandle,

    family: SharedString,
    font_size: Pixels,
    /// For the display's scale, which it is read at.
    metrics: Option<(f32, Metrics)>,
    size: Option<Size>,
    title: String,
}

impl View {
    /// `updates` must reach [`View::take`].
    pub fn new(
        link: Ends,
        family: SharedString,
        font_size: Pixels,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<Self> {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        // Another client may have taken the block meanwhile, and its size with it.
        cx.observe_window_activation(window, |view, window, cx| {
            if window.is_window_active() {
                view.ask(Input::Claim);
            }
            cx.notify();
        })
        .detach();

        Ok(Self {
            link,
            stream: Stream::Arriving {
                nonce: 0,
                received: Vec::new(),
            },
            grid: None,
            live: false,
            keyboard: Keyboard::new()?,
            focus,
            family,
            font_size,
            metrics: None,
            size: None,
            title: String::new(),
        })
    }

    /// Act on what the block's link tells, until the block or the window is gone.
    pub fn listen(&mut self, window: &Window, cx: &mut Context<Self>) {
        // One is left in its place that never gives any.
        let (_, none) = tokio::sync::mpsc::channel(1);
        let mut updates = std::mem::replace(&mut self.link.updates, none);
        cx.spawn_in(window, async move |view, cx| {
            while let Some(first) = updates.recv().await {
                let taken = view.update_in(cx, |view, window, cx| {
                    view.take(first, window);
                    // Drawn once for all that has arrived.
                    while let Ok(next) = updates.try_recv() {
                        view.take(next, window);
                    }
                    view.retitle(window);
                    cx.notify();
                });
                if taken.is_err() {
                    return;
                }
            }
        })
        .detach();
    }

    fn take(&mut self, update: Update, window: &mut Window) {
        match update {
            Update::Started { nonce } => {
                self.stream = Stream::Arriving {
                    nonce,
                    received: Vec::new(),
                };
            }
            Update::Bytes(bytes) => {
                if let Err(err) = self.show(bytes) {
                    self.grid = None;
                    self.stream = Stream::Failed(format!("{err:#}"));
                }
            }
            Update::Live(live) => self.live = live,
            Update::Closed => window.remove_window(),
        }
    }

    fn show(&mut self, bytes: Vec<u8>) -> Result<()> {
        let output = match &mut self.stream {
            Stream::Failed(_) => return Ok(()),
            Stream::Live(_) => bytes,
            Stream::Arriving { nonce, received } => {
                received.extend(bytes);
                let theme = Theme {
                    text: color(TEXT),
                    background: color(BACKGROUND),
                };
                let opened = Grid::open(received, theme)
                    .context("can't read Rex's snapshot; its Rex may be newer than this")?;
                let Some((mut grid, len)) = opened else {
                    ensure!(
                        received.len() <= LONGEST_SNAPSHOT,
                        "Rex's snapshot is too long"
                    );
                    return Ok(());
                };
                if let Some(size) = self.size {
                    grid.resize(size)?;
                }
                self.grid = Some(grid);
                let rest = received.split_off(len);
                self.stream = Stream::Live(Splitter::new(*nonce));
                rest
            }
        };

        let (Stream::Live(splitter), Some(grid)) = (&mut self.stream, &mut self.grid) else {
            return Ok(());
        };
        for piece in splitter.split(&output) {
            match piece {
                Piece::Output(output) => grid.write(&output),
                // None is needed: the window sets the size, and the stream's end tells of the
                // block's.
                Piece::Message(_) => {}
            }
        }
        Ok(())
    }

    // TODO: show the labels of the block's session and tab, as `rextile pane` does.
    fn retitle(&mut self, window: &mut Window) {
        let program = self.grid.as_ref().and_then(|grid| {
            let title = grid.terminal().title().ok()?;
            Some(title.to_string())
        });
        let away = if self.live { "" } else { DISCONNECTED };
        let title = format!("{away}{}", program.unwrap_or_default());
        if title != self.title {
            window.set_window_title(&title);
            self.title = title;
        }
    }

    fn ask(&self, input: Input) {
        // Fails once the block is gone, as the window soon is.
        let _ = self.link.input.send(input);
    }

    fn key(&mut self, action: Action, key: &Keystroke, cx: &mut Context<Self>) {
        let Some(grid) = &self.grid else {
            return;
        };
        let stroke = Stroke {
            action,
            name: &key.key,
            text: key.key_char.as_deref(),
            mods: mods(key),
        };
        cx.stop_propagation();
        match self.keyboard.encode(grid.terminal(), &stroke) {
            Ok(sent) if !sent.is_empty() => self.ask(Input::Typed(sent)),
            // A key that means nothing to the program.
            Ok(_) | Err(_) => {}
        }
    }

    /// Fit the terminal to the window.
    fn fit(&mut self, bounds: Bounds<Pixels>, window: &Window) -> Result<()> {
        let scale = window.scale_factor();
        if self.metrics.as_ref().is_none_or(|(at, _)| *at != scale) {
            let metrics = Metrics::new(self.family.clone(), self.font_size, window)?;
            self.metrics = Some((scale, metrics));
        }
        let (_, metrics) = self.metrics.as_ref().context("just measured")?;

        let cell = metrics.cell;
        let count =
            |room: Pixels, each: Pixels| ((room - PADDING * 2.) / each).floor().max(1.) as u16;
        let pixels = |length: Pixels| (length.as_f32() * scale).round() as u32;
        let size = Size {
            columns: count(bounds.size.width, cell.width),
            rows: count(bounds.size.height, cell.height),
            cell: (pixels(cell.width), pixels(cell.height)),
        };
        if self.size == Some(size) {
            return Ok(());
        }

        self.size = Some(size);
        self.link.size.send_replace((size.columns, size.rows));
        self.ask(Input::Claim);
        if let Some(grid) = &mut self.grid {
            grid.resize(size)?;
        }
        Ok(())
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window) -> Result<()> {
        let (Some(grid), Some((_, metrics))) = (&mut self.grid, &self.metrics) else {
            return Ok(());
        };
        let focus = if window.is_window_active() {
            Focus::Here
        } else {
            Focus::Elsewhere
        };
        let frame = grid.frame(focus)?;
        window.paint_quad(fill(bounds, hsla(frame.background)));

        let mut brush = Brush {
            metrics,
            origin: bounds.origin + point(PADDING, PADDING),
            window,
        };
        for (y, row) in frame.rows.iter().enumerate() {
            brush.fills(y, row);
        }
        if let Some(cursor) = &frame.cursor {
            brush.cursor(cursor);
        }
        for (y, row) in frame.rows.iter().enumerate() {
            for ruled in &row.rules {
                brush.rule(y, ruled);
            }
            for word in &row.words {
                brush.word(y, word)?;
            }
        }
        Ok(())
    }
}

impl Focusable for View {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for View {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let page = div()
            .size_full()
            .bg(rgb(BACKGROUND))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|view, event: &gpui::KeyDownEvent, _, cx| {
                let action = if event.is_held {
                    Action::Repeat
                } else {
                    Action::Press
                };
                view.key(action, &event.keystroke, cx);
            }))
            .on_key_up(cx.listener(|view, event: &gpui::KeyUpEvent, _, cx| {
                view.key(Action::Release, &event.keystroke, cx);
            }));
        if let Stream::Failed(why) = &self.stream {
            return page.p_4().text_color(rgb(PROBLEM)).child(why.clone());
        }

        let (fitted, painted) = (cx.entity(), cx.entity());
        page.child(
            canvas(
                move |bounds, window, cx| {
                    fitted.update(cx, |view, _| view.fit(bounds, window)).err()
                },
                move |bounds, failed, window, cx| {
                    let drawn = match failed {
                        Some(err) => Err(err),
                        None => painted.update(cx, |view, _| view.paint(bounds, window)),
                    };
                    if let Err(err) = drawn {
                        eprintln!("rextile-term: drawing: {err:#}");
                    }
                },
            )
            .size_full(),
        )
    }
}

/// Paints in cells.
struct Brush<'a> {
    metrics: &'a Metrics,
    /// The top left of the first cell.
    origin: Point<Pixels>,
    window: &'a mut Window,
}

impl Brush<'_> {
    fn at(&self, column: u16, row: usize) -> Point<Pixels> {
        let cell = self.metrics.cell;
        self.origin + point(cell.width * f32::from(column), cell.height * row)
    }

    fn cells(&self, columns: &std::ops::Range<u16>, row: usize) -> Bounds<Pixels> {
        let cell = self.metrics.cell;
        let width = cell.width * f32::from(columns.end - columns.start);
        Bounds::new(self.at(columns.start, row), size(width, cell.height))
    }

    fn fills(&mut self, y: usize, row: &Row) {
        for filled in &row.fills {
            let bounds = self.cells(&filled.columns, y);
            self.window.paint_quad(fill(bounds, hsla(filled.color)));
        }
    }

    fn cursor(&mut self, cursor: &Cursor) {
        let mut bounds = self.cells(&cursor.columns, cursor.row.into());
        let color = hsla(cursor.color);
        let stroke = self.metrics.stroke;
        let quad = match cursor.shape {
            Shape::Hollow => outline(bounds, color, BorderStyle::Solid),
            Shape::Block => fill(bounds, color),
            Shape::Bar => {
                bounds.size.width = stroke;
                fill(bounds, color)
            }
            Shape::Underline => {
                bounds.origin.y += bounds.size.height - stroke;
                bounds.size.height = stroke;
                fill(bounds, color)
            }
        };
        self.window.paint_quad(quad);
    }

    fn rule(&mut self, y: usize, ruled: &Ruled) {
        let Metrics {
            baseline, stroke, ..
        } = *self.metrics;
        let color = hsla(ruled.color);
        let cells = self.cells(&ruled.columns, y);
        let mut line = |from_top: Pixels| {
            let mut line = cells;
            line.origin.y += from_top;
            line.size.height = stroke;
            self.window.paint_quad(fill(line, color));
        };

        let under = baseline + stroke;
        match ruled.rule {
            Rule::Over => line(px(0.)),
            Rule::Through => line(baseline * 0.7),
            Rule::Under(Underline::Double) => {
                line(under);
                line(under + stroke * 2.);
            }
            Rule::Under(Underline::Curly) => {
                let style = UnderlineStyle {
                    thickness: stroke,
                    color: Some(color),
                    wavy: true,
                };
                let from = cells.origin + point(px(0.), under);
                self.window.paint_underline(from, cells.size.width, &style);
            }
            // TODO: draw dotted and dashed underlines as such.
            Rule::Under(_) => line(under),
        }
    }

    fn word(&mut self, y: usize, word: &Word) -> Result<()> {
        let metrics = self.metrics;
        let mut color = hsla(word.look.color);
        if word.look.strength == Strength::Faint {
            color = color.opacity(FAINT);
        }
        let run = TextRun {
            len: word.text.len(),
            font: metrics.font(word),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = self.window.text_system().clone();
        let layout = text.layout_line(word.text.as_str(), metrics.size, &[run], None);

        let start = self.at(0, y) + point(px(0.), metrics.baseline);
        let glyphs = || {
            let runs = layout.runs.iter();
            runs.flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph)))
        };
        let shaped = glyphs().map(|(_, glyph)| (word.column(glyph.index), glyph.position.x));
        let places = place(shaped, metrics.cell.width);
        for ((font, glyph), x) in glyphs().zip(places) {
            let at = start + point(x, glyph.position.y);
            if glyph.is_emoji {
                self.window.paint_emoji(at, font, glyph.id, metrics.size)?;
            } else {
                self.window
                    .paint_glyph(at, font, glyph.id, metrics.size, color)?;
            }
        }
        Ok(())
    }
}

fn mods(key: &Keystroke) -> Mods {
    let held = key.modifiers;
    [
        (held.shift, Mods::SHIFT),
        (held.control, Mods::CTRL),
        (held.alt, Mods::ALT),
        (held.platform, Mods::SUPER),
    ]
    .into_iter()
    .filter(|(held, _)| *held)
    .fold(Mods::empty(), |all, (_, one)| all | one)
}

fn color(hex: u32) -> RgbColor {
    let [_, r, g, b] = hex.to_be_bytes();
    RgbColor { r, g, b }
}

fn hsla(RgbColor { r, g, b }: RgbColor) -> Hsla {
    let [r, g, b] = [r, g, b].map(|part| f32::from(part) / 255.);
    Rgba { r, g, b, a: 1. }.into()
}
