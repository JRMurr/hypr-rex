//! The daemon's Unix socket: one JSON request line, one JSON reply line.

use std::path::PathBuf;

use anyhow::{Context, Result, anyhow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;

const SOCKET: &str = "hypr-rex.sock";

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "command", content = "target", rename_all = "snake_case")]
pub enum Request {
    Ls,
    Show(String),
    Hide(String),
    /// Without a target, the last shown tab.
    Toggle(Option<String>),
    /// A new session with one shell, optionally labeled, shown.
    New(Option<String>),
    /// A new tab with one shell in a session, shown.
    NewTab(String),
    /// Destroy a session.
    Kill(String),
    /// A new shell beside the focused window's block, focused.
    Split(Side),
    /// Close the focused window's block.
    Close,
}

/// Where a split puts the new block, beside its anchor.
#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, clap::ValueEnum)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Left,
    #[default]
    Right,
    Up,
    Down,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Ok(Value),
    Error(String),
}

pub fn socket() -> Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
    Ok(PathBuf::from(runtime).join(SOCKET))
}

/// Send one request to the running daemon.
pub async fn send(request: &Request) -> Result<Value> {
    let path = socket()?;
    let stream = UnixStream::connect(&path).await.with_context(|| {
        format!(
            "connecting to the daemon at {}; is `hypr-rex daemon` running?",
            path.display()
        )
    })?;
    let (read, mut write) = stream.into_split();

    let mut line = serde_json::to_string(request)?;
    line.push('\n');
    write.write_all(line.as_bytes()).await?;

    let answer = BufReader::new(read)
        .lines()
        .next_line()
        .await?
        .context("the daemon closed the connection")?;
    match serde_json::from_str(&answer)? {
        Reply::Ok(value) => Ok(value),
        Reply::Error(message) => Err(anyhow!(message)),
    }
}
