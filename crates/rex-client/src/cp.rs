//! Copies between this machine and a server, with `rex cp`.

use std::ffi::OsString;
use std::os::unix::fs::DirBuilderExt;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use tokio::process::Command;

use crate::Server;

/// How far `rextile-mount` is with its copies: a line of its output, in JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Progress {
    /// Bytes that are here.
    Copying(u64),
    /// It ended, well or not.
    Over,
}

/// A path as `rex cp` takes it, without its patterns.
pub fn literal(path: &str) -> String {
    let mut escaped = String::new();
    for c in path.chars() {
        if matches!(c, '*' | '?' | '[' | ']' | '\\') {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// A new folder for copies that only this user can read.
pub fn folder() -> Result<PathBuf> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let folder = std::env::temp_dir().join(format!("rextile-open-{}", now.as_nanos()));
    std::fs::DirBuilder::new().mode(0o700).create(&folder)?;
    Ok(folder)
}

/// Run `rex cp` with these sources and destination, at the first endpoint where it works.
pub async fn run(server: &Server, args: &[OsString]) -> Result<()> {
    let mut failures = Vec::new();
    for address in server.addresses() {
        let output = Command::new("rex")
            .args(["-S", &address, "--autostart=false", "cp", "-r", "--"])
            .args(args)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output()
            .await
            .context("running rex cp")?;
        if output.status.success() {
            return Ok(());
        }
        failures.push(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    bail!("{}", failures.join("; "))
}
