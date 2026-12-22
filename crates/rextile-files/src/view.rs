//! The browser's window.

use std::collections::HashMap;
use std::future::Future;
use std::ops::Range;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context as _, Result};
use gpui::{
    ClickEvent, ClipboardItem, Context, Div, ExternalDragPayload, ExternalPaths, FileDragPaths,
    FocusHandle, FontWeight, KeyDownEvent, Keystroke, MouseButton, ScrollStrategy, SharedString,
    UniformListScrollHandle, Window, div, prelude::*, px, rgb, uniform_list,
};
use jiff::Zoned;
use tokio::{runtime::Handle, sync::watch, task::AbortHandle, time::timeout};

use crate::folder::{Entry, Hidden, Listing, join, split};
use crate::labels;
use crate::look::{
    BACKGROUND, FAINT, FOLDER, HOVERED, ICON_SIZE, Icon, LINK, PROBLEM, RESTING, ROW_HEIGHT,
    SELECTED, TEXT, bar, bold, font, hints,
};
use crate::server::{Fetched, Files, Limit, Place};
use crate::viewer::{Beside, Scroll, Step, Viewer};

const OPEN_CLICKS: usize = 2;
const SIZE_WIDTH: f32 = 44.;
const DATE_WIDTH: f32 = 110.;
/// What stands for a size or date that isn't known.
const UNKNOWN: &str = "–";
const MARKER: &str = "❯";

const HINTS: [(&str, &str); 6] = [
    ("enter", "open"),
    ("h", "up"),
    ("/", "filter"),
    (".", "hidden"),
    ("y", "copy path"),
    ("q", "close"),
];

/// How long the pointer may wait at the window's edge for a file from another machine.
const EDGE_PATIENCE: Duration = Duration::from_millis(500);

/// What a drag may copy here from another machine unasked, in bytes.
const UNASKED: u64 = 10 << 20;

/// What the bottom line says, in place of the keys.
enum Notice {
    Problem(String),
    Done(String),
}

/// What keys do.
#[derive(Clone, Copy, PartialEq)]
enum Keys {
    /// Move through the folder.
    List,
    /// Add to the filter.
    Filter,
    /// Move through the file.
    File,
}

pub struct Browser {
    files: Arc<Files>,
    /// Runs what `files` does.
    runtime: Handle,
    listing: Listing,
    hidden: Hidden,
    /// What the names shown hold.
    filter: String,
    /// `listing` as shown.
    entries: Vec<Entry>,
    selected: usize,
    /// The file beside the list.
    viewer: Option<Viewer>,
    keys: Keys,
    /// By the path of the original.
    fetches: HashMap<String, Fetch>,
    /// What was last too big to copy unasked.
    too_big: Option<String>,
    notice: Option<Notice>,
    font: SharedString,
    home: Option<String>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

type Copied = Result<Fetched, String>;

/// A copy of another machine's file: other apps take only files of this one.
struct Fetch {
    /// What came of it; `None` until then.
    copied: watch::Receiver<Option<Copied>>,
    task: AbortHandle,
    /// Whether the user waits for it, rather than a drag that may come to nothing.
    awaited: bool,
}

impl Fetch {
    fn pending(&self) -> bool {
        self.copied.borrow().is_none()
    }

    /// Whether it is here, or on its way.
    fn useful(&self) -> bool {
        matches!(*self.copied.borrow(), None | Some(Ok(Fetched::Here(_))))
    }
}

/// An entry being dragged.
#[derive(Clone)]
struct Dragged {
    path: String,
    entry: Entry,
}

impl Render for Dragged {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .rounded_sm()
            .bg(rgb(SELECTED))
            .text_color(rgb(TEXT))
            .child(self.entry.name.clone())
    }
}

fn name(path: &str) -> &str {
    split(path).map_or(path, |(_, name)| name)
}

impl Browser {
    /// Browse from `folder`.
    pub fn new(
        files: Arc<Files>,
        runtime: Handle,
        folder: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut browser = Self {
            files,
            runtime,
            listing: Listing::default(),
            hidden: Hidden::default(),
            filter: String::new(),
            entries: Vec::new(),
            selected: 0,
            viewer: None,
            keys: Keys::List,
            fetches: HashMap::new(),
            too_big: None,
            notice: None,
            font: font(),
            home: std::env::var("HOME").ok(),
            focus,
            scroll: UniformListScrollHandle::new(),
        };
        browser.go(folder, None, window, cx);
        browser
    }

    /// Ask Rex for something, and take the answer in, or show why there is none.
    fn ask<T, F>(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
        request: impl FnOnce(Arc<Files>) -> F,
        take: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) where
        T: Send + 'static,
        F: Future<Output = Result<T>> + Send + 'static,
    {
        let asked = self.runtime.spawn(request(self.files.clone()));
        cx.spawn_in(window, async move |browser, cx| {
            let answer = asked.await.context("the request stopped").flatten();
            // Fails only once the window is gone.
            let _ = browser.update_in(cx, |browser, window, cx| {
                match answer {
                    Ok(answer) => take(browser, answer, window, cx),
                    Err(err) => browser.notice = Some(Notice::Problem(format!("{err:#}"))),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Show a folder, with `select` selected if it is there.
    fn go(
        &mut self,
        folder: String,
        select: Option<String>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        self.ask(
            window,
            cx,
            async move |files| files.list(&folder).await,
            move |browser, listing, window, _| {
                window.set_window_title(&listing.path);
                if browser.listing.path != listing.path {
                    browser.filter.clear();
                }
                browser.listing = listing;
                browser.show(select.as_deref());
            },
        );
    }

    /// Show the listing anew.
    fn show(&mut self, select: Option<&str>) {
        self.entries = self.listing.shown(self.hidden, &self.filter);
        let found = select.and_then(|name| self.entries.iter().position(|e| e.name == name));
        self.select(found.unwrap_or(0));
    }

    fn select(&mut self, index: usize) {
        self.selected = index.min(self.entries.len().saturating_sub(1));
        self.scroll
            .scroll_to_item(self.selected, ScrollStrategy::Center);
    }

    fn selected_name(&self) -> Option<String> {
        self.entries.get(self.selected).map(|e| e.name.clone())
    }

    fn selected_path(&self) -> Option<String> {
        let name = self.selected_name()?;
        Some(join(&self.listing.path, &name))
    }

    /// Go into the selected folder, or show the selected file.
    fn open(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.selected) else {
            return;
        };
        let path = join(&self.listing.path, &entry.name);
        if !entry.file {
            return self.go(path, None, window, cx);
        }
        // Rex gives no way to read another machine's.
        if self.files.place() == Place::Elsewhere {
            return self.open_in_rex(path, window, cx);
        }

        let files = self.entries.iter().filter(|entry| entry.file);
        let names = files.map(|entry| entry.name.clone()).collect();
        self.viewer = Some(Viewer::new(self.listing.path.clone(), names, &entry.name));
        self.keys = Keys::File;
        self.read(window, cx);
    }

    /// Open a file in Rex's own viewer, in a pane beside this one.
    fn open_in_rex(&mut self, path: String, window: &Window, cx: &mut Context<Self>) {
        self.ask(
            window,
            cx,
            async move |files| files.open(&path).await,
            |_, (), _, _| {},
        );
    }

    /// Read the file the viewer is at.
    fn read(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(path) = self.viewer.as_ref().map(Viewer::path) else {
            return;
        };
        let read = path.clone();
        self.ask(
            window,
            cx,
            async move |files| files.read(read).await,
            move |browser, contents, _, _| {
                if let Some(viewer) = &mut browser.viewer {
                    viewer.take(&path, contents);
                }
            },
        );
    }

    /// Show the next or previous file, and select it in the list.
    fn step(&mut self, step: Step, window: &Window, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        if !viewer.step(step) {
            return;
        }
        let here = viewer.folder == self.listing.path;
        let name = viewer.name();
        let listed = self.entries.iter().position(|entry| entry.name == name);
        if let Some(index) = listed.filter(|_| here) {
            self.select(index);
        }
        self.read(window, cx);
    }

    fn copy(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        let Some(path) = path else { return };
        self.notice = Some(Notice::Done(format!("copied {path}")));
        cx.write_to_clipboard(ClipboardItem::new_string(path));
    }

    fn up(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((parent, name)) = split(&self.listing.path) else {
            return;
        };
        self.go(parent.into(), Some(name.into()), window, cx);
    }

    /// Copy a dragged file here, if it is another machine's and small.
    fn drag(&mut self, path: &str, window: &Window, cx: &mut Context<Self>) {
        if self.files.place() == Place::Here || self.fetches.get(path).is_some_and(Fetch::useful) {
            return;
        }
        self.fetch(path, Limit::Bytes(UNASKED), window, cx);
    }

    /// Copy what was too big, or the selection, because the user asks for it.
    fn copy_here(&mut self, window: &Window, cx: &mut Context<Self>) {
        if self.files.place() == Place::Here {
            return;
        }
        let Some(path) = self.too_big.take().or_else(|| self.selected_path()) else {
            return;
        };
        self.fetch(&path, Limit::None, window, cx);
        if let Some(fetch) = self.fetches.get_mut(&path) {
            fetch.awaited = true;
        }
        let name = name(&path);
        self.notice = Some(Notice::Done(format!("copying {name} here · esc stops")));
    }

    fn fetch(&mut self, path: &str, limit: Limit, window: &Window, cx: &mut Context<Self>) {
        self.forget(path);

        let (done, copied) = watch::channel(None);
        let (files, wanted) = (self.files.clone(), path.to_string());
        let task = self.runtime.spawn(async move {
            let fetched = files.fetch(&wanted, limit).await;
            // Fails only once nobody waits for it.
            let _ = done.send(Some(fetched.map_err(|err| format!("{err:#}"))));
        });
        let mut arrived = copied.clone();
        let fetch = Fetch {
            copied,
            task: task.abort_handle(),
            awaited: false,
        };
        self.fetches.insert(path.into(), fetch);

        let path = path.to_string();
        cx.spawn_in(window, async move |browser, cx| {
            // Fails if it was stopped.
            if arrived.wait_for(Option::is_some).await.is_err() {
                return;
            }
            // Fails only once the window is gone.
            let _ = browser.update(cx, |browser, cx| {
                if browser
                    .fetches
                    .get(&path)
                    .is_some_and(|fetch| fetch.awaited)
                {
                    browser.tell(&path);
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Say how far a copy is.
    fn tell(&mut self, path: &str) {
        let Some(fetch) = self.fetches.get(path) else {
            return;
        };
        let copied = fetch.copied.borrow().clone();
        let name = name(path);
        self.notice = Some(match copied {
            None => Notice::Done(format!("{name} isn't here yet")),
            Some(Ok(Fetched::Here(_))) => Notice::Done(format!("{name} is here: drag it now")),
            Some(Ok(Fetched::TooBig(size))) => {
                self.too_big = Some(path.into());
                let size = labels::size(size);
                Notice::Done(format!("{name} is {size}: press c to copy it here"))
            }
            Some(Err(problem)) => Notice::Problem(problem),
        });
    }

    fn forget(&mut self, path: &str) {
        if let Some(fetch) = self.fetches.remove(path) {
            fetch.task.abort();
        }
    }

    /// Stop all copies that aren't here yet; whether there were any.
    fn stop(&mut self) -> bool {
        let pending = self.fetches.extract_if(|_, fetch| fetch.pending());
        let stopped = pending.map(|(_, fetch)| fetch.task.abort()).count();
        stopped > 0
    }

    /// The file to give another app as the pointer leaves the window, which happens once a drag.
    fn leaving(&mut self, dragged: &Dragged) -> Option<PathBuf> {
        let path = &dragged.path;
        if self.files.place() == Place::Here {
            return Some(path.into());
        }

        let mut copied = self.fetches.get(path)?.copied.clone();
        let copied = self.runtime.block_on(async {
            let copied = timeout(EDGE_PATIENCE, copied.wait_for(Option::is_some)).await;
            copied.ok()?.ok()?.clone()
        });
        if let Some(Ok(Fetched::Here(copy))) = copied {
            // The next drag gets the file as it is by then.
            self.fetches.remove(path);
            return Some(copy);
        }
        if let Some(fetch) = self.fetches.get_mut(path) {
            fetch.awaited = true;
        }
        self.tell(path);
        None
    }

    /// A drag that ended in the window: its copy isn't needed, unless the user waits for it.
    fn put_back(&mut self, path: &str) {
        if self.fetches.get(path).is_some_and(|fetch| !fetch.awaited) {
            self.forget(path);
        }
    }

    fn drop_in(&mut self, paths: &ExternalPaths, window: &Window, cx: &mut Context<Self>) {
        let (sources, folder) = (paths.paths().to_vec(), self.listing.path.clone());
        self.ask(
            window,
            cx,
            async move |files| {
                files.put(&sources, &folder).await?;
                Ok(folder)
            },
            |browser, folder, window, cx| {
                // Unless the user went on meanwhile.
                if browser.listing.path == folder {
                    browser.go(folder, browser.selected_name(), window, cx);
                }
            },
        );
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let pressed = &event.keystroke;
        // Those are the window manager's.
        if pressed.modifiers.control || pressed.modifiers.alt || pressed.modifiers.platform {
            return;
        }
        self.notice = None;
        match self.keys {
            Keys::List => self.list_key(pressed, window, cx),
            Keys::Filter => self.filter_key(pressed, window, cx),
            Keys::File => self.file_key(pressed, window, cx),
        }
        cx.notify();
    }

    fn list_key(&mut self, pressed: &Keystroke, window: &Window, cx: &mut Context<Self>) {
        match pressed.key.as_str() {
            "down" | "j" => self.select(self.selected + 1),
            "up" | "k" => self.select(self.selected.saturating_sub(1)),
            "end" => self.select(self.entries.len()),
            "g" if pressed.modifiers.shift => self.select(self.entries.len()),
            "home" | "g" => self.select(0),
            "enter" | "right" | "l" => self.open(window, cx),
            "backspace" | "left" | "h" => self.up(window, cx),
            "/" => self.keys = Keys::Filter,
            "c" => self.copy_here(window, cx),
            "escape" if self.stop() => self.notice = Some(Notice::Done("stopped copying".into())),
            "escape" => self.narrow(String::new()),
            "y" => self.copy(self.selected_path(), cx),
            "o" => {
                if let Some(path) = self.selected_path() {
                    self.open_in_rex(path, window, cx);
                }
            }
            "tab" if self.viewer.is_some() => self.keys = Keys::File,
            "r" => {
                let folder = self.listing.path.clone();
                self.go(folder, self.selected_name(), window, cx);
            }
            "." => {
                self.hidden = match self.hidden {
                    Hidden::Shown => Hidden::Left,
                    Hidden::Left => Hidden::Shown,
                };
                self.show(self.selected_name().as_deref());
            }
            // rextile closes the window once the pane is gone.
            "q" => self.ask(
                window,
                cx,
                async |files| files.close().await,
                |_, (), window, _| window.remove_window(),
            ),
            _ => {}
        }
    }

    fn filter_key(&mut self, pressed: &Keystroke, window: &Window, cx: &mut Context<Self>) {
        match pressed.key.as_str() {
            "down" => return self.select(self.selected + 1),
            "up" => return self.select(self.selected.saturating_sub(1)),
            "enter" => {
                self.keys = Keys::List;
                return self.open(window, cx);
            }
            "escape" => {
                self.keys = Keys::List;
                return self.narrow(String::new());
            }
            "backspace" => {
                let mut filter = self.filter.clone();
                filter.pop();
                return self.narrow(filter);
            }
            _ => {}
        }
        if let Some(typed) = &pressed.key_char {
            self.narrow(format!("{}{typed}", self.filter));
        }
    }

    /// Show the names that hold `filter`.
    fn narrow(&mut self, filter: String) {
        self.filter = filter;
        self.show(self.selected_name().as_deref());
    }

    fn file_key(&mut self, pressed: &Keystroke, window: &Window, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.viewer else {
            return;
        };
        match pressed.key.as_str() {
            "down" | "j" => viewer.scroll(Scroll::Down),
            "up" | "k" => viewer.scroll(Scroll::Up),
            "pagedown" | "space" => viewer.scroll(Scroll::PageDown),
            "pageup" => viewer.scroll(Scroll::PageUp),
            "end" => viewer.scroll(Scroll::Bottom),
            "g" if pressed.modifiers.shift => viewer.scroll(Scroll::Bottom),
            "home" | "g" => viewer.scroll(Scroll::Top),
            "]" => self.step(Step::Next, window, cx),
            "[" => self.step(Step::Previous, window, cx),
            "tab" => viewer.toggle_hex(),
            "n" => {
                viewer.beside = match viewer.beside {
                    Beside::List => Beside::Nothing,
                    Beside::Nothing => Beside::List,
                };
            }
            "y" => {
                let path = viewer.path();
                self.copy(Some(path), cx);
            }
            "o" => {
                let path = viewer.path();
                self.open_in_rex(path, window, cx);
            }
            "left" | "h" if viewer.beside == Beside::List => self.keys = Keys::List,
            "q" | "escape" => {
                self.viewer = None;
                self.keys = Keys::List;
            }
            _ => {}
        }
    }

    fn row(&self, index: usize, now: &Zoned, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let entry = self.entries[index].clone();
        let (icon, color) = match &entry {
            Entry { symlink: true, .. } => (Icon::Link, rgb(LINK)),
            Entry { file: true, .. } => (Icon::File, rgb(TEXT)),
            _ => (Icon::Folder, rgb(FOLDER)),
        };
        let slash = if entry.file { "" } else { "/" };
        let details = &entry.details;
        let size = details.size.map_or(UNKNOWN.into(), labels::size);
        let modified = details.modified;
        let date = modified.map_or(UNKNOWN.into(), |time| labels::date(time, now));
        let target = details.target.as_ref().map(|to| format!("→ {to}"));

        let selected = index == self.selected;
        let marker = if selected { MARKER } else { "" };
        let shade = if self.keys == Keys::File {
            RESTING
        } else {
            SELECTED
        };
        let column = |width, text: String| {
            div()
                .flex_none()
                .w(px(width))
                .text_right()
                .text_color(rgb(FAINT))
                .child(text)
        };
        let name = div()
            .flex_1()
            .min_w_0()
            .flex()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .max_w_full()
                    .truncate()
                    .text_color(color)
                    .when(!entry.file, |name| name.font_weight(FontWeight::BOLD))
                    .child(format!("{}{slash}", entry.name)),
            )
            .children(target.map(|to| {
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(FAINT))
                    .child(to)
            }));

        let dragged = Dragged {
            path: join(&self.listing.path, &entry.name),
            entry,
        };
        let (starts, leaves) = (cx.entity(), cx.entity());
        div()
            .id(index)
            .w_full()
            .h(px(ROW_HEIGHT))
            .px_3()
            .gap_2()
            .flex()
            .items_center()
            .whitespace_nowrap()
            .hover(|row| row.bg(rgb(HOVERED)))
            .when(selected, |row| row.bg(rgb(shade)))
            .child(div().flex_none().w(px(ICON_SIZE)).child(marker))
            .child(icon.draw(color))
            .child(name)
            .child(column(SIZE_WIDTH, size))
            .child(column(DATE_WIDTH, date))
            .on_click(cx.listener(move |browser, event: &ClickEvent, window, cx| {
                browser.selected = index;
                if event.click_count() == OPEN_CLICKS {
                    browser.open(window, cx);
                }
                cx.notify();
            }))
            .on_drag(dragged, move |dragged, _, window, cx| {
                starts.update(cx, |browser, cx| browser.drag(&dragged.path, window, cx));
                cx.new(|_| dragged.clone())
            })
            .external_drag_payload(move |dragged: &Dragged, _, cx| {
                let file = leaves.update(cx, |browser, cx| {
                    cx.notify();
                    browser.leaving(dragged)
                })?;
                let path = (file, !dragged.entry.file);
                Some(ExternalDragPayload::Files(FileDragPaths::new([path])))
            })
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let now = labels::now();
        range.map(|index| self.row(index, &now, cx)).collect()
    }

    /// The folder's path, its name standing out.
    fn title(&self) -> Div {
        let home = self.home.as_deref();
        // Another machine's home may be elsewhere.
        let home = home.filter(|_| self.files.place() == Place::Here);
        let path = labels::short(&self.listing.path, home);
        let (parents, name) = path
            .rsplit_once('/')
            .map_or(("", &*path), |(parents, name)| {
                (&path[..parents.len() + 1], name)
            });
        div()
            .flex()
            .child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis_start()
                    .text_color(rgb(FAINT))
                    .child(parents.to_string()),
            )
            .child(bold(name.to_string()).flex_none())
    }

    /// Where in the folder the selection is, and what isn't shown.
    fn position(&self) -> String {
        let more = if self.listing.truncated { "+" } else { "" };
        let at = (self.selected + 1).min(self.entries.len());
        let hidden = match (self.hidden, self.listing.hidden()) {
            (Hidden::Shown, _) | (_, 0) => String::new(),
            (Hidden::Left, count) => format!(" · {count} hidden"),
        };
        format!("{at}/{}{more}{hidden}", self.entries.len())
    }

    /// The bottom line.
    fn status(&self) -> Div {
        let (text, color) = match &self.notice {
            Some(Notice::Problem(problem)) => (problem.clone(), PROBLEM),
            Some(Notice::Done(done)) => (done.clone(), TEXT),
            None if self.keys == Keys::Filter => (format!("/{}▏", self.filter), TEXT),
            None if !self.filter.is_empty() => (format!("/{} · esc clears", self.filter), TEXT),
            None => return hints(&HINTS),
        };
        div().text_color(rgb(color)).child(text)
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(bar(self.title(), self.position()))
            .child(
                uniform_list("entries", self.entries.len(), cx.processor(Self::rows))
                    .track_scroll(&self.scroll)
                    .flex_1(),
            )
            .child(bar(self.status(), ""))
    }
}

impl Render for Browser {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let alone = matches!(&self.viewer, Some(viewer) if viewer.beside == Beside::Nothing);
        // Without the list, the file's side has to tell.
        let notice = (alone && self.notice.is_some()).then(|| self.status());
        let file = self.viewer.as_mut();
        let file = file.map(|viewer| viewer.draw(notice, window, cx).into_any_element());
        let list = (!alone).then(|| self.list(cx));
        // Keys go to the side clicked last.
        let side = |keys: Keys| {
            div().flex_1().min_w_0().h_full().on_mouse_down(
                MouseButton::Left,
                cx.listener(move |browser, _, _, cx| {
                    browser.keys = keys;
                    cx.notify();
                }),
            )
        };

        div()
            .id("browser")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_drop(cx.listener(|browser, paths: &ExternalPaths, window, cx| {
                browser.drop_in(paths, window, cx);
            }))
            .on_drop(cx.listener(|browser, dragged: &Dragged, _, _| {
                browser.put_back(&dragged.path);
            }))
            .size_full()
            .flex()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .font_family(self.font.clone())
            .text_sm()
            .children(list.map(|list| side(Keys::List).child(list)))
            .children(file.map(|file| {
                side(Keys::File)
                    .when(!alone, |side| side.border_l_1().border_color(rgb(SELECTED)))
                    .child(file)
            }))
    }
}
