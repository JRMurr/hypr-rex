//! One file of a folder, shown beside the list.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, ListAlignment, ListOffset, ListState, Pixels, SharedString,
    Window, div, list, prelude::*, px, rgb,
};

use crate::contents::{Contents, Form};
use crate::folder::join;
use crate::look::{BACKGROUND, FAINT, ROW_HEIGHT, TEXT, bar, bold, hints};
use crate::view::Browser;

/// How far beyond the edges lines are laid out.
const OVERDRAW: f32 = 200.;
/// A little of the last page stays in sight.
const PAGE: f32 = 0.9;
/// Room for each digit of a line's number.
const DIGIT_WIDTH: f32 = 9.;

const HINTS: [(&str, &str); 6] = [
    ("]", "next"),
    ("[", "previous"),
    ("n", "list"),
    ("tab", "hex"),
    ("o", "in Rex"),
    ("q", "close"),
];

/// A way through the files of the folder.
#[derive(Clone, Copy)]
pub enum Step {
    Next,
    Previous,
}

#[derive(Clone, Copy)]
pub enum Scroll {
    Up,
    Down,
    PageUp,
    PageDown,
    Top,
    Bottom,
}

/// Whether the folder's list is beside the file.
#[derive(Clone, Copy, PartialEq)]
pub enum Beside {
    List,
    Nothing,
}

pub struct Viewer {
    pub folder: String,
    /// The folder's files, as listed when this one was opened.
    names: Vec<String>,
    at: usize,
    /// `None` until read.
    contents: Option<Arc<Contents>>,
    form: Form,
    lines: ListState,
    /// The first and last lines on screen, counted from 1, as last drawn.
    seen: Option<(usize, usize)>,
    pub beside: Beside,
}

impl Viewer {
    /// `name` must be among `names`.
    pub fn new(folder: String, names: Vec<String>, name: &str) -> Self {
        let at = names.iter().position(|n| n == name).unwrap_or(0);
        Self {
            folder,
            names,
            at,
            contents: None,
            form: Form::Text,
            lines: ListState::new(0, ListAlignment::Top, px(OVERDRAW)),
            seen: None,
            beside: Beside::List,
        }
    }

    pub fn name(&self) -> &str {
        self.names.get(self.at).map_or("", String::as_str)
    }

    pub fn path(&self) -> String {
        join(&self.folder, self.name())
    }

    /// Turn to another file; whether there is one.
    pub fn step(&mut self, step: Step) -> bool {
        let to = match step {
            Step::Next => self.at + 1,
            Step::Previous => self.at.wrapping_sub(1),
        };
        if to >= self.names.len() {
            return false;
        }
        self.at = to;
        self.contents = None;
        self.seen = None;
        true
    }

    /// Show what `path` holds, unless another file was turned to meanwhile.
    pub fn take(&mut self, path: &str, contents: Contents) {
        if path != self.path() {
            return;
        }
        self.form = contents.form();
        self.contents = Some(Arc::new(contents));
        self.recount();
    }

    /// Text as hex, or back.
    pub fn toggle_hex(&mut self) {
        let Some(contents) = &self.contents else {
            return;
        };
        self.form = match self.form {
            Form::Text => Form::Hex,
            Form::Hex => contents.form(),
        };
        self.recount();
    }

    fn recount(&mut self) {
        let count = self.contents.as_ref().map_or(0, |c| c.count(self.form));
        self.lines.reset(count);
        self.seen = None;
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        let page = self.lines.viewport_bounds().size.height * PAGE;
        let row = px(ROW_HEIGHT);
        match scroll {
            Scroll::Up => self.lines.scroll_by(-row),
            Scroll::Down => self.lines.scroll_by(row),
            Scroll::PageUp => self.lines.scroll_by(-page),
            Scroll::PageDown => self.lines.scroll_by(page),
            Scroll::Top => self.lines.scroll_to(ListOffset::default()),
            Scroll::Bottom => self.lines.scroll_to_end(),
        }
    }

    /// The first and last lines on screen, once they are laid out.
    fn in_sight(&self) -> Option<(usize, usize)> {
        let first = self.lines.logical_scroll_top().item_ix;
        let last = (first..self.lines.item_count())
            .take_while(|&index| self.lines.item_is_below_viewport(index) == Some(false))
            .last()?;
        Some((first + 1, last + 1))
    }

    /// `notice` stands in for the keys.
    pub fn draw(
        &mut self,
        notice: Option<Div>,
        window: &mut Window,
        cx: &mut Context<Browser>,
    ) -> impl IntoElement + use<> {
        // Known only once drawn: draw again until it holds.
        let seen = self.in_sight();
        if self.lines.item_count() > 0 && (seen.is_none() || seen != self.seen) {
            self.seen = seen;
            let browser = cx.entity();
            window.on_next_frame(move |_, cx| browser.update(cx, |_, cx| cx.notify()));
        }

        let title = div()
            .flex()
            .gap_2()
            .child(bold(self.name().to_string()))
            .child(div().text_color(rgb(FAINT)).child(format!(
                "· {} of {}",
                self.at + 1,
                self.names.len()
            )));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .child(bar(title, self.position()))
            .child(self.body())
            .child(bar(notice.unwrap_or_else(|| hints(&HINTS)), ""))
    }

    fn position(&self) -> String {
        let Some(contents) = &self.contents else {
            return String::new();
        };
        let form = match self.form {
            Form::Text => "text",
            Form::Hex => "hex",
        };
        let more = if contents.cut { "+" } else { "" };
        let range = self
            .seen
            .map(|(first, last)| format!("  {first}-{last}/{}{more}", self.lines.item_count()));
        format!("{form}{}", range.unwrap_or_default())
    }

    fn body(&self) -> AnyElement {
        let Some(contents) = self.contents.clone() else {
            return div().flex_1().into_any_element();
        };
        let form = self.form;
        let digits = Contents::margin(form, self.lines.item_count()).len();
        let margin = px(digits as f32 * DIGIT_WIDTH);
        list(
            self.lines.clone(),
            move |index, _: &mut Window, _: &mut App| line(&contents, form, index, margin),
        )
        .flex_1()
        .min_h_0()
        .into_any_element()
    }
}

fn line(contents: &Contents, form: Form, index: usize, margin: Pixels) -> AnyElement {
    let text: SharedString = contents.line(form, index).into();
    div()
        .w_full()
        .min_h(px(ROW_HEIGHT))
        .px_3()
        .flex()
        .gap_4()
        .child(
            div()
                .flex_none()
                .w(margin)
                .text_right()
                .text_color(rgb(FAINT))
                .child(Contents::margin(form, index)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(rgb(TEXT))
                .when(form == Form::Hex, |text| text.whitespace_nowrap())
                .child(text),
        )
        .into_any_element()
}
