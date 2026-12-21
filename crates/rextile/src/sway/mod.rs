//! Sway: its IPC socket, which takes commands, answers what is on screen and sends events. A
//! tab is a workspace of its own here, named as the rest of rextile names it.
//!
//! Tried against sway 1.12. See sway-ipc(7).

mod wire;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, BufReader};
use tokio::net::UnixStream;

use crate::hypr::{Event, Placed};
use crate::model::is_workspace;
use wire::Kind;

/// Sway's socket in the runtime directory is `sway-ipc.<uid>.<pid>.sock`.
const SOCKET_PREFIX: &str = "sway-ipc.";
/// What the daemon follows.
const EVENTS: [&str; 2] = ["window", "workspace"];

/// The running sway's socket.
#[derive(Clone, Debug)]
pub struct Sway {
    socket: PathBuf,
}

/// What a command came to; a line can hold several.
#[derive(Deserialize)]
struct Outcome {
    success: bool,
    error: Option<String>,
}

/// An output, a workspace, or a container with or without a window.
#[derive(Debug, Deserialize)]
struct Node {
    id: i64,
    name: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    focused: bool,
    /// Only a window's container has one.
    pid: Option<i64>,
    /// A Wayland window's class.
    app_id: Option<String>,
    /// An X11 window's.
    window_properties: Option<X11>,
    #[serde(default)]
    nodes: Vec<Node>,
    #[serde(default)]
    floating_nodes: Vec<Node>,
}

#[derive(Debug, Deserialize)]
struct X11 {
    class: Option<String>,
}

#[derive(Deserialize)]
struct Workspace {
    name: String,
    /// Whether an output shows it, focused or not.
    visible: bool,
}

impl Sway {
    pub fn from_env() -> Result<Self> {
        // A systemd service can start before sway's environment is imported.
        if let Some(socket) = std::env::var_os("SWAYSOCK") {
            return Ok(Self {
                socket: socket.into(),
            });
        }
        let runtime = std::env::var("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
        Ok(Self {
            socket: running(Path::new(&runtime))?,
        })
    }

    async fn connect(&self) -> Result<UnixStream> {
        UnixStream::connect(&self.socket)
            .await
            .with_context(|| format!("connecting to {}", self.socket.display()))
    }

    /// One request on its own connection.
    async fn ask<T: DeserializeOwned>(&self, kind: Kind, payload: &str) -> Result<T> {
        let mut socket = self.connect().await?;
        wire::write(&mut socket, kind, payload).await?;
        let answer = wire::read(&mut socket)
            .await?
            .context("sway closed the connection")?;
        ensure!(answer.kind == kind as u32, "sway answered something else");
        serde_json::from_str(&answer.payload).with_context(|| format!("reading {kind:?}"))
    }

    /// Run sway commands, as in its config; `;` separates several.
    pub async fn run(&self, commands: &str) -> Result<()> {
        let outcomes: Vec<Outcome> = self.ask(Kind::RunCommand, commands).await?;
        let Some(failed) = outcomes.into_iter().find(|o| !o.success) else {
            return Ok(());
        };
        bail!("{commands}: {}", failed.error.unwrap_or_default());
    }

    pub async fn windows(&self) -> Result<Vec<Placed>> {
        Ok(self.tree().await?.windows())
    }

    /// The focused window's class; `None` without a focused window.
    pub async fn focused(&self) -> Result<Option<String>> {
        Ok(self.tree().await?.focused())
    }

    /// The tabs shown on any output.
    pub async fn shown_tabs(&self) -> Result<BTreeSet<String>> {
        let workspaces: Vec<Workspace> = self.ask(Kind::GetWorkspaces, "").await?;
        Ok(shown(workspaces))
    }

    async fn tree(&self) -> Result<Node> {
        self.ask(Kind::GetTree, "").await
    }

    pub async fn events(&self) -> Result<Events> {
        let mut socket = self.connect().await?;
        let wanted = json!(EVENTS).to_string();
        wire::write(&mut socket, Kind::Subscribe, &wanted).await?;
        let answer = wire::read(&mut socket)
            .await?
            .context("sway closed the connection")?;
        let outcome: Outcome = serde_json::from_str(&answer.payload)?;
        ensure!(outcome.success, "sway sends no events");
        Ok(Events(BufReader::new(socket)))
    }
}

impl Node {
    fn class(&self) -> Option<&str> {
        let x11 = self.window_properties.as_ref();
        self.app_id
            .as_deref()
            .or_else(|| x11.and_then(|w| w.class.as_deref()))
    }

    fn children(&self) -> impl Iterator<Item = &Node> {
        self.nodes.iter().chain(&self.floating_nodes)
    }

    /// Every window under it.
    fn windows(&self) -> Vec<Placed> {
        let mut windows = Vec::new();
        self.gather(None, &mut windows);
        windows
    }

    fn gather(&self, workspace: Option<&str>, windows: &mut Vec<Placed>) {
        let workspace = match self.kind.as_str() {
            "workspace" => self.name.as_deref(),
            _ => workspace,
        };
        if self.pid.is_some() {
            windows.push(Placed {
                address: self.id.to_string(),
                class: self.class().unwrap_or_default().into(),
                hidden: workspace.filter(|w| is_workspace(w)).map(str::to_string),
            });
        }
        for child in self.children() {
            child.gather(workspace, windows);
        }
    }

    /// The class of the focused window under it.
    fn focused(&self) -> Option<String> {
        if self.focused && self.pid.is_some() {
            return Some(self.class().unwrap_or_default().into());
        }
        self.children().find_map(Node::focused)
    }
}

fn shown(workspaces: Vec<Workspace>) -> BTreeSet<String> {
    let visible = workspaces.into_iter().filter(|w| w.visible);
    visible
        .map(|w| w.name)
        .filter(|w| is_workspace(w))
        .collect()
}

pub struct Events<R = UnixStream>(BufReader<R>);

impl<R: AsyncRead + Unpin> Events<R> {
    /// The next event; `None` when sway closes the socket.
    pub async fn next(&mut self) -> Result<Option<Event>> {
        let Some(message) = wire::read(&mut self.0).await? else {
            return Ok(None);
        };
        Ok(Some(event(message.kind, &message.payload)))
    }
}

/// What an event means to the daemon. One it can't read is one it doesn't act on.
fn event(kind: u32, payload: &str) -> Event {
    #[derive(Deserialize)]
    struct Told {
        change: String,
        /// The window, in a window event.
        container: Option<Node>,
        /// The workspace now focused, in a workspace event.
        current: Option<Value>,
    }

    let Ok(told) = serde_json::from_str::<Told>(payload) else {
        return Event::Other;
    };
    match (kind, told.change.as_str(), told.container) {
        (wire::WORKSPACE_EVENT, "focus", _) => {
            let name = told.current.as_ref().and_then(|w| w["name"].as_str());
            Event::TabShown(name.filter(|n| is_workspace(n)).map(str::to_string))
        }
        (wire::WINDOW_EVENT, change, Some(window)) => {
            let address = window.id.to_string();
            let class = window.class().unwrap_or_default().to_string();
            match change {
                "new" => Event::WindowOpened { address, class },
                "close" => Event::WindowClosed { address },
                "move" => Event::WindowMoved { address },
                "focus" => Event::WindowFocused { class },
                _ => Event::Other,
            }
        }
        _ => Event::Other,
    }
}

/// The socket of the newest sway in `runtime` that answers.
fn running(runtime: &Path) -> Result<PathBuf> {
    let entries = std::fs::read_dir(runtime)
        .with_context(|| format!("looking for sway in {}", runtime.display()))?;

    let mut live = Vec::new();
    for entry in entries.flatten() {
        if !entry
            .file_name()
            .to_string_lossy()
            .starts_with(SOCKET_PREFIX)
        {
            continue;
        }
        if std::os::unix::net::UnixStream::connect(entry.path()).is_err() {
            continue;
        }
        let modified = entry.metadata().and_then(|meta| meta.modified()).ok();
        live.push((modified, entry.path()));
    }

    live.into_iter()
        .max()
        .map(|(_, socket)| socket)
        .with_context(|| format!("no running sway in {}", runtime.display()))
}

#[cfg(test)]
mod tests;
