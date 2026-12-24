//! The mouse on a block's terminal: it reports to a program that asks for it, and otherwise
//! selects text and scrolls.

use std::time::Duration;

use anyhow::Result;
pub use ghostty_vt::mouse::Button;
use ghostty_vt::{
    Terminal,
    key::Mods,
    mouse::{Action, Encoder, EncoderSize, Event, Position},
    screen::Screen,
    selection::gesture::{
        Autoscroll, AutoscrollTickEvent, DragEvent, Geometry, Gesture, PressEvent, ReleaseEvent,
    },
    terminal::{Mode, Point, PointCoordinate, ScrollViewport},
};

use crate::{
    grid::Size,
    hyperlink::{self, Link},
};

/// The longest time between the clicks of a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Motion {
    Press(Button),
    Release(Button),
    Move,
}

/// Where the mouse is and what is held with it.
#[derive(Clone, Copy, Debug)]
pub struct Spot {
    /// In pixels, from the first cell's top left.
    pub at: (f64, f64),
    pub mods: Mods,
}

/// What is left for the window to do.
#[derive(Clone, Debug, PartialEq)]
pub enum Told {
    Nothing,
    /// Draw the terminal again: its selection or place changed.
    Redraw,
    /// Send this to the program.
    Send(String),
    /// Text was selected.
    Selected,
    /// Paste what was selected last.
    Paste,
}

/// Whose a held button is, from its press on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holder {
    Program,
    Selection,
}

pub struct Mouse {
    encoder: Encoder,
    event: Event,
    gesture: Gesture,
    press: PressEvent,
    drag: DragEvent,
    release: ReleaseEvent,
    tick: AutoscrollTickEvent,
    held: Option<(Button, Holder)>,
    /// The cell the program was last told of: it hears of a move only in another.
    told: Option<PointCoordinate>,
    /// What the wheel turned beyond whole lines.
    turned: f64,
}

impl Mouse {
    pub fn new() -> Result<Self> {
        Ok(Self {
            encoder: Encoder::new()?,
            event: Event::new()?,
            gesture: Gesture::new()?,
            press: PressEvent::new()?,
            drag: DragEvent::new()?,
            release: ReleaseEvent::new()?,
            tick: AutoscrollTickEvent::new()?,
            held: None,
            told: None,
            turned: 0.,
        })
    }

    /// `time` is since any fixed moment: it tells double clicks.
    pub fn moved(
        &mut self,
        terminal: &Terminal,
        size: Size,
        motion: Motion,
        spot: Spot,
        time: Duration,
    ) -> Result<Told> {
        let holder = match self.held {
            Some((_, holder)) => holder,
            None if asks(terminal, spot)? => Holder::Program,
            None => Holder::Selection,
        };
        let button = match motion {
            Motion::Press(button) => {
                self.held = Some((button, holder));
                Some(button)
            }
            Motion::Release(button) => {
                self.held = None;
                Some(button)
            }
            Motion::Move => self.held.map(|(button, _)| button),
        };

        match (holder, motion, button) {
            (Holder::Program, _, _) => {
                let action = match motion {
                    Motion::Press(_) => Action::Press,
                    Motion::Release(_) => Action::Release,
                    Motion::Move => Action::Motion,
                };
                self.report(terminal, size, action, button, spot)
            }
            (_, Motion::Press(Button::Middle), _) => Ok(Told::Paste),
            (_, Motion::Press(Button::Left), _) => self.start(terminal, size, spot, time),
            (_, Motion::Move, Some(Button::Left)) => self.extend(terminal, size, spot),
            (_, Motion::Release(Button::Left), _) => self.end(terminal, size, spot),
            _ => Ok(Told::Nothing),
        }
    }

    /// Turn the wheel by `lines`, up if positive.
    pub fn wheel(
        &mut self,
        terminal: &mut Terminal,
        size: Size,
        lines: f64,
        spot: Spot,
    ) -> Result<Told> {
        self.turned += lines;
        let whole = self.turned.trunc();
        self.turned -= whole;
        if whole == 0. {
            return Ok(Told::Nothing);
        }
        let up = whole > 0.;
        let count = whole.abs() as usize;

        if asks(terminal, spot)? {
            let button = if up { Button::Four } else { Button::Five };
            let turn = self.report(terminal, size, Action::Press, Some(button), spot)?;
            return Ok(match turn {
                Told::Send(turn) => Told::Send(turn.repeat(count)),
                other => other,
            });
        }
        // A full-screen program has nothing to scroll back to.
        if terminal.active_screen()? == Screen::Alternate {
            if !terminal.mode(Mode::ALT_SCROLL)? {
                return Ok(Told::Nothing);
            }
            let arrow = match (up, terminal.mode(Mode::DECCKM)?) {
                (true, false) => "\x1b[A",
                (false, false) => "\x1b[B",
                (true, true) => "\x1bOA",
                (false, true) => "\x1bOB",
            };
            return Ok(Told::Send(arrow.repeat(count)));
        }
        terminal.scroll_viewport(ScrollViewport::Delta(-whole as isize));
        Ok(Told::Redraw)
    }

    /// Whether a selection is being dragged past the top or bottom, to [`Mouse::tick`] on.
    pub fn dragging_past(&self, terminal: &Terminal) -> Result<bool> {
        let ours = self.held == Some((Button::Left, Holder::Selection));
        Ok(ours && self.gesture.autoscroll(terminal)? != Autoscroll::None)
    }

    /// Scroll a line on, and select up to there.
    pub fn tick(&mut self, terminal: &Terminal, size: Size, spot: Spot) -> Result<()> {
        if !self.dragging_past(terminal)? {
            return Ok(());
        }

        let (x, y) = spot.at;
        self.tick.set_position(x, y)?.set_rectangle(block(spot))?;
        let selection = self.tick.apply(
            &mut self.gesture,
            terminal,
            cell(size, spot),
            geometry(size),
        )?;
        terminal.set_selection(selection.as_ref())?;
        Ok(())
    }

    fn start(
        &mut self,
        terminal: &Terminal,
        size: Size,
        spot: Spot,
        time: Duration,
    ) -> Result<Told> {
        let (x, y) = spot.at;
        self.press
            .set_position(x, y)?
            .set_time(time)?
            .set_repeat_interval(DOUBLE_CLICK)?
            .set_repeat_distance(size.cell.0.into())?;
        let at = terminal.grid_ref(Point::Viewport(cell(size, spot)))?;
        let selection = self.press.apply(&mut self.gesture, terminal, at)?;
        terminal.set_selection(selection.as_ref())?;
        Ok(Told::Redraw)
    }

    fn extend(&mut self, terminal: &Terminal, size: Size, spot: Spot) -> Result<Told> {
        let (x, y) = spot.at;
        self.drag.set_position(x, y)?.set_rectangle(block(spot))?;
        let at = terminal.grid_ref(Point::Viewport(cell(size, spot)))?;
        let selection = self
            .drag
            .apply(&mut self.gesture, terminal, at, geometry(size))?;
        terminal.set_selection(selection.as_ref())?;
        Ok(Told::Redraw)
    }

    fn end(&mut self, terminal: &Terminal, size: Size, spot: Spot) -> Result<Told> {
        let at = terminal.grid_ref(Point::Viewport(cell(size, spot)))?;
        self.release.apply(&mut self.gesture, terminal, Some(at))?;
        Ok(match terminal.selection()? {
            Some(_) => Told::Selected,
            None => Told::Nothing,
        })
    }

    fn report(
        &mut self,
        terminal: &Terminal,
        size: Size,
        action: Action,
        button: Option<Button>,
        spot: Spot,
    ) -> Result<Told> {
        let at = Some(cell(size, spot));
        let still = std::mem::replace(&mut self.told, at) == at;
        if still && action == Action::Motion && !terminal.mode(Mode::SGR_PIXELS_MOUSE)? {
            return Ok(Told::Nothing);
        }

        let (width, height) = size.cell;
        self.encoder
            .set_options_from_terminal(terminal)
            .set_size(EncoderSize {
                screen_width: width * u32::from(size.columns),
                screen_height: height * u32::from(size.rows),
                cell_width: width,
                cell_height: height,
                padding_top: 0,
                padding_bottom: 0,
                padding_right: 0,
                padding_left: 0,
            })
            .set_any_button_pressed(self.held.is_some());
        let (x, y) = spot.at;
        self.event
            .set_action(action)
            .set_button(button)
            .set_mods(spot.mods)
            .set_position(Position {
                x: x as f32,
                y: y as f32,
            });

        let mut sent = Vec::new();
        self.encoder.encode_to_vec(&self.event, &mut sent)?;
        // The oldest format has bytes that aren't text past column 95, which Rex can't be sent.
        Ok(match String::from_utf8(sent) {
            Ok(sent) if !sent.is_empty() => Told::Send(sent),
            _ => Told::Nothing,
        })
    }
}

/// See [`crate::grid::Grid::link`].
pub(crate) fn link(terminal: &Terminal, size: Size, spot: Spot) -> Result<Option<Link>> {
    // With Alt too it selects a block.
    if !spot.mods.contains(Mods::CTRL) || block(spot) || asks(terminal, spot)? {
        return Ok(None);
    }
    let (width, height) = (
        size.cell.0 * u32::from(size.columns),
        size.cell.1 * u32::from(size.rows),
    );
    let (x, y) = spot.at;
    let inside = (0. ..f64::from(width)).contains(&x) && (0. ..f64::from(height)).contains(&y);
    if !inside {
        return Ok(None);
    }
    hyperlink::at(terminal, size, cell(size, spot))
}

/// Whether the program gets the mouse. Shift keeps it from it.
fn asks(terminal: &Terminal, spot: Spot) -> Result<bool> {
    Ok(!spot.mods.contains(Mods::SHIFT) && terminal.is_mouse_tracking()?)
}

/// Whether a drag selects a block of columns rather than whole lines.
fn block(spot: Spot) -> bool {
    spot.mods.contains(Mods::CTRL | Mods::ALT)
}

/// The cell nearest to `spot`.
fn cell(size: Size, spot: Spot) -> PointCoordinate {
    let nearest = |at: f64, cell: u32, count: u16| {
        let last = f64::from(count.saturating_sub(1));
        (at / f64::from(cell)).floor().clamp(0., last)
    };
    PointCoordinate {
        x: nearest(spot.at.0, size.cell.0, size.columns) as u16,
        y: nearest(spot.at.1, size.cell.1, size.rows) as u32,
    }
}

fn geometry(size: Size) -> Geometry {
    Geometry {
        columns: size.columns.into(),
        cell_width: size.cell.0,
        padding_left: 0,
        screen_height: size.cell.1 * u32::from(size.rows),
    }
}

#[cfg(test)]
mod tests;
