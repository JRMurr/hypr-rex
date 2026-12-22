//! The browser's window.

use std::future::Future;
use std::ops::Range;
use std::sync::Arc;

use anyhow::{Context as _, Result};
use gpui::{
    ClickEvent, Context, ExternalDragPayload, ExternalPaths, FileDragPaths, FocusHandle,
    KeyDownEvent, Rgba, ScrollStrategy, UniformListScrollHandle, Window, div, prelude::*, px, rgb,
    uniform_list,
};
use tokio::runtime::Handle;

use crate::folder::{Entry, Hidden, Listing, join, split};
use crate::server::{Files, Place};

const ROW_HEIGHT: f32 = 26.;
const BACKGROUND: u32 = 0x1e1e2e;
const BAR: u32 = 0x181825;
const SELECTED: u32 = 0x45475a;
const HOVERED: u32 = 0x313244;
const TEXT: u32 = 0xcdd6f4;
const FOLDER: u32 = 0x89b4fa;
const PROBLEM: u32 = 0xf38ba8;
const OPEN_CLICKS: usize = 2;

pub struct Browser {
    files: Arc<Files>,
    /// Runs what `files` does.
    runtime: Handle,
    listing: Listing,
    hidden: Hidden,
    /// `listing` as shown.
    entries: Vec<Entry>,
    selected: usize,
    /// What went wrong last.
    problem: Option<String>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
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
            entries: Vec::new(),
            selected: 0,
            problem: None,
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
                    Ok(answer) => {
                        browser.problem = None;
                        take(browser, answer, window, cx);
                    }
                    Err(err) => browser.problem = Some(format!("{err:#}")),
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
                browser.listing = listing;
                browser.show(select.as_deref());
            },
        );
    }

    /// Show the listing anew.
    fn show(&mut self, select: Option<&str>) {
        self.entries = self.listing.shown(self.hidden);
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

    /// Go into the selected folder, or open the selected file.
    fn open(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(entry) = self.entries.get(self.selected) else {
            return;
        };
        let path = join(&self.listing.path, &entry.name);
        if !entry.file {
            return self.go(path, None, window, cx);
        }
        self.ask(
            window,
            cx,
            async move |files| files.open(&path).await,
            |_, (), _, _| {},
        );
    }

    fn up(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some((parent, name)) = split(&self.listing.path) else {
            return;
        };
        self.go(parent.into(), Some(name.into()), window, cx);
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
        match event.keystroke.key.as_str() {
            "down" | "j" => self.select(self.selected + 1),
            "up" | "k" => self.select(self.selected.saturating_sub(1)),
            "enter" | "right" | "l" => self.open(window, cx),
            "backspace" | "left" | "h" => self.up(window, cx),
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
            _ => return,
        }
        cx.notify();
    }

    fn rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        range
            .map(|index| {
                let entry = self.entries[index].clone();
                let color = if entry.file { TEXT } else { FOLDER };
                let label = if entry.file {
                    entry.name.clone()
                } else {
                    format!("{}/", entry.name)
                };
                let dragged = Dragged {
                    path: join(&self.listing.path, &entry.name),
                    entry,
                };
                let place = self.files.place();

                div()
                    .id(index)
                    .w_full()
                    .h(px(ROW_HEIGHT))
                    .px_3()
                    .flex()
                    .items_center()
                    .whitespace_nowrap()
                    .text_color(rgb(color))
                    .hover(|row| row.bg(rgb(HOVERED)))
                    .when(index == self.selected, |row| row.bg(rgb(SELECTED)))
                    .child(label)
                    .on_click(cx.listener(move |browser, event: &ClickEvent, window, cx| {
                        browser.selected = index;
                        if event.click_count() == OPEN_CLICKS {
                            browser.open(window, cx);
                        }
                        cx.notify();
                    }))
                    .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    .external_drag_payload(move |dragged: &Dragged, _, _| {
                        // TODO: files on another machine must be copied here first.
                        if place == Place::Elsewhere {
                            return None;
                        }
                        let path = (dragged.path.clone().into(), !dragged.entry.file);
                        Some(ExternalDragPayload::Files(FileDragPaths::new([path])))
                    })
            })
            .collect()
    }

    /// The line at the bottom: a problem, or what the folder holds.
    fn status(&self) -> (String, Rgba) {
        if let Some(problem) = &self.problem {
            return (problem.clone(), rgb(PROBLEM));
        }
        let more = if self.listing.truncated { "+" } else { "" };
        let place = match self.files.place() {
            Place::Here => "",
            Place::Elsewhere => " · files can't be dragged out of another machine yet",
        };
        (
            format!("{}{more} items{place}", self.entries.len()),
            rgb(TEXT),
        )
    }
}

impl Render for Browser {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (status, color) = self.status();
        let bar = || div().flex_none().px_3().py_1().bg(rgb(BAR)).truncate();

        div()
            .id("browser")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .on_drop(cx.listener(|browser, paths: &ExternalPaths, window, cx| {
                browser.drop_in(paths, window, cx);
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BACKGROUND))
            .text_color(rgb(TEXT))
            .text_sm()
            .child(bar().child(self.listing.path.clone()))
            .child(
                uniform_list("entries", self.entries.len(), cx.processor(Self::rows))
                    .track_scroll(&self.scroll)
                    .flex_1(),
            )
            .child(bar().text_color(color).child(status))
    }
}
