//! `rextile pane` as its window runs it: on a terminal, against a fake Rex.

#[path = "../src/testing/rex.rs"]
#[allow(dead_code, reason = "the unit tests use the rest")]
mod rex;

use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process};
use serde_json::{Value, json};
use tokio::process::{Child, Command};
use tokio::time::{sleep, timeout};

use rex::{Answer, PATIENCE, Play, fake_rex_streaming, scratch};

const SESSION: &str = "session:a";
const BLOCK: &str = "block:1";
/// How soon a pane told to stop must be gone.
const PROMPTLY: Duration = Duration::from_secs(2);

/// 16 zero bytes, as `data.connect` gives a ticket.
const TICKET: &str = "AAAAAAAAAAAAAAAAAAAAAA";

fn answer(method: &str, _payload: &Value) -> Answer {
    match method {
        "data.connect" => Answer::Ok(json!({"ticket": TICKET})),
        _ => Answer::Ok(json!({})),
    }
}

/// A pane on a new terminal, whose other end is given too. It can't reach the session these
/// tests run in: not its Hyprland, nor its daemon.
fn pane(dir: &Path, endpoint: &str) -> (Child, std::fs::File) {
    use rustix::pty::{OpenptFlags, grantpt, openpt, ptsname, unlockpt};
    use rustix::termios::{Winsize, tcsetwinsize};

    let screen = openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY).unwrap();
    grantpt(&screen).unwrap();
    unlockpt(&screen).unwrap();
    let size = Winsize {
        ws_row: 24,
        ws_col: 80,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    tcsetwinsize(&screen, size).unwrap();
    let name = ptsname(&screen, Vec::new()).unwrap();
    let terminal = std::fs::File::options()
        .read(true)
        .write(true)
        .open(name.to_str().unwrap())
        .unwrap();

    let child = Command::new(env!("CARGO_BIN_EXE_rextile"))
        .args(["pane", "--endpoint", endpoint, SESSION, BLOCK])
        .env("XDG_RUNTIME_DIR", dir)
        .env_remove("HYPRLAND_INSTANCE_SIGNATURE")
        .stdin(Stdio::from(terminal.try_clone().unwrap()))
        .stdout(Stdio::from(terminal.try_clone().unwrap()))
        .stderr(Stdio::from(terminal))
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    (child, screen.into())
}

/// A pane waiting for a snapshot that never comes stops when its window goes away.
async fn stops_on(name: &str, signal: Signal) {
    let dir = scratch(name);
    let waiting = Arc::new(AtomicBool::new(false));
    let opened = waiting.clone();
    let endpoint = fake_rex_streaming(&dir, answer, move |_| {
        opened.store(true, Ordering::SeqCst);
        Play::Hold(Vec::new())
    });
    let (mut child, _screen) = pane(&dir, &endpoint);
    timeout(PATIENCE, async {
        while !waiting.load(Ordering::SeqCst) {
            sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the pane to open its stream");

    let pid = Pid::from_raw(child.id().unwrap() as i32).unwrap();
    kill_process(pid, signal).unwrap();
    let ended = timeout(PROMPTLY, child.wait()).await;
    ended.expect("the pane to stop").unwrap();
}

#[tokio::test]
async fn a_pane_without_its_snapshot_stops_on_hangup() {
    stops_on("hangup", Signal::HUP).await;
}

#[tokio::test]
async fn a_pane_without_its_snapshot_stops_on_terminate() {
    stops_on("terminate", Signal::TERM).await;
}
