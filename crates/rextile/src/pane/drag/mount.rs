//! Files of another machine in a folder here, by `rextile-mount`, an add-on.

use std::path::Path;
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use rex_client::Server;
use rustix::process::{Pid, Signal, kill_process};
use tokio::{
    io::{AsyncBufReadExt, BufReader, Lines},
    process::{Child, ChildStdin, ChildStdout, Command},
    sync::{mpsc, oneshot},
};

use super::{Item, Offer, Outcome};

const PROGRAM: &str = "rextile-mount";

/// Once dropped, lasts until nothing has used it for a while, even after the pane.
#[derive(Debug)]
pub struct Mount {
    stop: oneshot::Sender<()>,
    /// Open while the drag lasts, which the user may take their time over.
    _dragged: ChildStdin,
}

impl PartialEq for Mount {
    fn eq(&self, _: &Self) -> bool {
        false
    }
}

impl Mount {
    /// Nobody will read from it.
    pub fn stop(self) {
        // Fails when it has ended already.
        let _ = self.stop.send(());
    }
}

/// Show files of `server`'s machine here.
pub async fn show(
    server: &Server,
    items: &[Item],
    outcomes: mpsc::UnboundedSender<Outcome>,
) -> Result<Offer> {
    let mut command = Command::new(PROGRAM);
    for address in server.addresses() {
        command.args(["--endpoint", &address]);
    }
    let started = command
        .arg(serde_json::to_string(items)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        // The screen is the pane's program's.
        .stderr(Stdio::null())
        // Ghostty hangs up the pane's whole group when its window closes.
        .process_group(0)
        .spawn();
    let mut mount = match started {
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            bail!("Dragging from another machine needs {PROGRAM}. Or use rex cp")
        }
        started => started.with_context(|| format!("running {PROGRAM}"))?,
    };

    let dragged = mount.stdin.take().context("no input")?;
    let output = mount.stdout.take().context("no output")?;
    let mut lines = BufReader::new(output).lines();
    let folder = lines.next_line().await?.unwrap_or_default();
    if !folder.starts_with('/') {
        bail!("{PROGRAM}: {folder}");
    }

    let paths = items.iter().filter_map(|item| item.path.as_deref());
    let names = paths.filter_map(|path| Path::new(path).file_name());
    let files = names.map(|name| Path::new(&folder).join(name)).collect();
    let (stop, stopped) = oneshot::channel();
    tokio::spawn(watch(mount, lines, stopped, outcomes));
    Ok(Offer {
        files,
        mount: Some(Mount {
            stop,
            _dragged: dragged,
        }),
    })
}

/// Pass on what goes wrong, and stop the mount when told to.
async fn watch(
    mut mount: Child,
    mut lines: Lines<BufReader<ChildStdout>>,
    stopped: oneshot::Receiver<()>,
    outcomes: mpsc::UnboundedSender<Outcome>,
) {
    let tell = async {
        while let Ok(Some(line)) = lines.next_line().await {
            // Fails only once the pane is gone.
            let _ = outcomes.send(Outcome::Say(line));
        }
    };
    tokio::pin!(tell);

    tokio::select! {
        () = &mut tell => {}
        Ok(()) = stopped => {
            let id = mount.id().and_then(|id| Pid::from_raw(id as i32));
            if let Some(id) = id {
                // Not SIGKILL: it has to unmount.
                let _ = kill_process(id, Signal::TERM);
            }
        }
    }
    let _ = mount.wait().await;
}
