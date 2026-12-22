//! What the window's parts share in looks.

use std::borrow::Cow;

use anyhow::Result;
use gpui::{AssetSource, Div, FontWeight, Rgba, SharedString, Svg, div, prelude::*, px, rgb, svg};
use zed_font_kit::{family_name::FamilyName, properties::Properties, source::SystemSource};

pub const ROW_HEIGHT: f32 = 24.;
pub const ICON_SIZE: f32 = 15.;

pub const BACKGROUND: u32 = 0x1e1e2e;
pub const SELECTED: u32 = 0x45475a;
/// The selected entry of the side that keys don't go to.
pub const RESTING: u32 = 0x313244;
pub const HOVERED: u32 = 0x282839;
pub const TEXT: u32 = 0xcdd6f4;
pub const FAINT: u32 = 0x7f849c;
pub const FOLDER: u32 = 0x89b4fa;
pub const LINK: u32 = 0x94e2d5;
pub const PROBLEM: u32 = 0xf38ba8;

const FALLBACK_FONT: &str = "DejaVu Sans Mono";

#[derive(Clone, Copy)]
pub enum Icon {
    Folder,
    File,
    Link,
}

impl Icon {
    const ALL: [Self; 3] = [Self::Folder, Self::File, Self::Link];

    fn path(self) -> &'static str {
        match self {
            Self::Folder => "folder.svg",
            Self::File => "file.svg",
            Self::Link => "link.svg",
        }
    }

    fn drawing(self) -> &'static [u8] {
        match self {
            Self::Folder => include_bytes!("../icons/folder.svg"),
            Self::File => include_bytes!("../icons/file.svg"),
            Self::Link => include_bytes!("../icons/link.svg"),
        }
    }

    pub fn draw(self, color: Rgba) -> Svg {
        svg()
            .path(self.path())
            .flex_none()
            .size(px(ICON_SIZE))
            .text_color(color)
    }
}

/// Gives gpui the icons.
pub struct Icons;

impl AssetSource for Icons {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        let icon = Icon::ALL.into_iter().find(|icon| icon.path() == path);
        Ok(icon.map(|icon| icon.drawing().into()))
    }

    fn list(&self, _: &str) -> Result<Vec<SharedString>> {
        Ok(Icon::ALL.map(|icon| icon.path().into()).into())
    }
}

/// The font the system uses where a monospace one is asked for.
pub fn font() -> SharedString {
    SystemSource::new()
        .select_best_match(&[FamilyName::Monospace], &Properties::new())
        .ok()
        .and_then(|found| found.load().ok())
        .map_or(FALLBACK_FONT.into(), |font| font.family_name().into())
}

/// A line above or below a list: one part at each end.
pub fn bar(left: impl IntoElement, right: impl IntoElement) -> Div {
    div()
        .flex_none()
        .h(px(ROW_HEIGHT + 4.))
        .px_3()
        .gap_4()
        .flex()
        .items_center()
        .justify_between()
        .whitespace_nowrap()
        .child(div().flex_1().min_w_0().truncate().child(left))
        .child(div().flex_none().text_color(rgb(FAINT)).child(right))
}

pub fn bold(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::BOLD).child(text.into())
}

/// Keys and what they do.
pub fn hints(keys: &[(&'static str, &'static str)]) -> Div {
    let hints = keys.iter().enumerate().map(|(index, (key, does))| {
        div()
            .flex()
            .gap_1p5()
            .when(index > 0, |hint| hint.child("·"))
            .child(bold(*key).text_color(rgb(TEXT)))
            .child(*does)
    });
    div()
        .flex()
        .gap_1p5()
        .text_color(rgb(FAINT))
        .children(hints)
}
