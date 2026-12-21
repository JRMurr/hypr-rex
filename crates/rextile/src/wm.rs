//! The window manager: Hyprland or sway, whichever runs. It is asked for outcomes, such as a tab
//! shown, and each brings them about its own way.

use std::collections::BTreeSet;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::hypr::{self, Hypr};
use crate::model::{Intent, Tree};
use crate::sway::{self, Sway};

/// A window on the screen or in a tab.
#[derive(Clone, Debug)]
pub struct Placed {
    pub address: String,
    pub class: String,
    /// The hidden workspace it sits in, by name; `None` on one the user sees as usual.
    pub hidden: Option<String>,
}

/// A tab whose windows the user laid out anew.
#[derive(Debug)]
pub struct Rearranged {
    pub tab: String,
    /// As it was when last arranged, or last told.
    pub was: Tree,
    pub now: Tree,
}

/// The events the daemon acts on; others are `Other`.
#[derive(Debug, PartialEq)]
pub enum Event {
    WindowOpened {
        address: String,
        class: String,
    },
    WindowClosed {
        address: String,
    },
    WindowMoved {
        address: String,
    },
    /// A window gained focus.
    WindowFocused {
        class: String,
    },
    /// A hidden workspace was shown, by name; `None` when one was hidden.
    TabShown(Option<String>),
    /// The user moved, swapped or resized windows of a tab.
    Arranged(Intent),
    /// A key or button binding ran: it may have changed what no other event tells.
    BindingRan,
    /// The config was read again, which drops what [`Wm::install`] loaded.
    ConfigReloaded,
    Other,
}

#[derive(Clone, Debug)]
pub enum Wm {
    Hypr(Hypr),
    Sway(Sway),
}

impl Wm {
    /// The one the environment names, or else one that runs: a systemd service can start before
    /// their environment is imported, or keep that of an earlier session.
    pub fn find() -> Result<Self> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
        let runtime = Path::new(&runtime);
        Hypr::named(runtime)
            .map(Self::Hypr)
            .or_else(|| Sway::named().map(Self::Sway))
            .or_else(|| Hypr::running(runtime).map(Self::Hypr))
            .or_else(|| Sway::running(runtime).map(Self::Sway))
            .with_context(|| format!("no running Hyprland or sway in {}", runtime.display()))
    }

    /// Get it ready for [`Self::arrange`], which starts from nothing.
    pub async fn install(&self) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.install().await,
            Self::Sway(_) => Ok(()),
        }
    }

    /// The part of a tab's tree to [`Self::arrange`] while windows of `open` blocks are in the
    /// tab: Hyprland places a window as it opens, sway only those that are there.
    pub fn arrangeable(&self, tree: &Tree, open: &BTreeSet<String>) -> Option<Tree> {
        match self {
            Self::Hypr(_) => Some(tree.clone()),
            Self::Sway(_) => tree.only(&|block| open.contains(block)),
        }
    }

    /// Lay a tab's windows out as its tree has them.
    pub async fn arrange(&self, tab: &str, tree: &Tree) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.arrange(tab, Some(tree)).await,
            Self::Sway(sway) => sway.arrange(tab, tree).await,
        }
    }

    /// What the user changed since that no event tells. Hyprland's layout tells it all:
    /// [`Event::Arranged`].
    pub async fn rearranged(&self) -> Result<Vec<Rearranged>> {
        match self {
            Self::Hypr(_) => Ok(Vec::new()),
            Self::Sway(sway) => sway.rearranged().await,
        }
    }

    /// Whether panes are to tell the daemon that their size changed.
    pub fn misses_resizes(&self) -> bool {
        matches!(self, Self::Sway(_))
    }

    /// Leave a tab that is no more.
    pub async fn forget(&self, tab: &str) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.arrange(tab, None).await,
            // An emptied workspace stays on screen.
            Self::Sway(sway) => sway.hide(tab).await,
        }
    }

    /// Run `command` through the shell, as a key binding would.
    pub async fn run(&self, command: &str) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.run(command).await,
            Self::Sway(sway) => sway.exec(command).await,
        }
    }

    /// Run `command` through the shell; its window, of `class`, opens in `tab`.
    pub async fn spawn(&self, command: &str, class: &str, tab: &str) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.spawn(command, tab).await,
            Self::Sway(sway) => sway.spawn(command, class, tab).await,
        }
    }

    /// Show a tab on the focused monitor, or focus the one that shows it.
    pub async fn show(&self, tab: &str) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.show(tab).await,
            Self::Sway(sway) => sway.show(tab).await,
        }
    }

    /// Hide a tab, on whichever monitor shows it, leaving focus on another be.
    pub async fn hide(&self, tab: &str) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.hide(tab).await,
            Self::Sway(sway) => sway.hide(tab).await,
        }
    }

    /// Move a window to a tab, without moving focus.
    pub async fn move_to(&self, address: &str, tab: &str) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.move_to(address, tab).await,
            Self::Sway(sway) => sway.move_to(address, tab).await,
        }
    }

    pub async fn close(&self, address: &str) -> Result<()> {
        match self {
            Self::Hypr(hypr) => hypr.close(address).await,
            Self::Sway(sway) => sway.close(address).await,
        }
    }

    pub async fn windows(&self) -> Result<Vec<Placed>> {
        match self {
            Self::Hypr(hypr) => hypr.windows().await,
            Self::Sway(sway) => sway.windows().await,
        }
    }

    /// The focused window's class; `None` without a focused window.
    pub async fn focused(&self) -> Result<Option<String>> {
        match self {
            Self::Hypr(hypr) => hypr.focused().await,
            Self::Sway(sway) => sway.focused().await,
        }
    }

    /// The tabs shown on any monitor.
    pub async fn shown_tabs(&self) -> Result<BTreeSet<String>> {
        match self {
            Self::Hypr(hypr) => hypr.shown_tabs().await,
            Self::Sway(sway) => sway.shown_tabs().await,
        }
    }

    pub async fn events(&self) -> Result<Events> {
        Ok(match self {
            Self::Hypr(hypr) => Events::Hypr(hypr.events().await?),
            Self::Sway(sway) => Events::Sway(sway.events().await?),
        })
    }
}

pub enum Events {
    Hypr(hypr::Events),
    Sway(sway::Events),
}

impl Events {
    /// The next event; `None` once the window manager is gone.
    pub async fn next(&mut self) -> Result<Option<Event>> {
        match self {
            Self::Hypr(events) => events.next().await,
            Self::Sway(events) => events.next().await,
        }
    }
}

/// Whether something listens on `socket`: a crash leaves the file behind.
pub fn answers(socket: &Path) -> bool {
    UnixStream::connect(socket).is_ok()
}

/// The path modified last.
pub fn newest(paths: impl Iterator<Item = PathBuf>) -> Option<PathBuf> {
    paths.max_by_key(|path| path.metadata().and_then(|meta| meta.modified()).ok())
}
