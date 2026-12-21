//! Stand-ins for a Rex server and for Hyprland, so tests can drive the daemon and panes.

mod rex;

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;

use crate::hypr::Hypr;
use crate::model::TERMINAL_CREATOR;
pub use rex::{Answer, PATIENCE, fake_rex, scratch};

/// Longer than any request Hyprland's command socket is sent.
const COMMAND_MAX: usize = 1 << 16;

/// A `session.view` result: one tab holding `blocks`, side by side.
pub fn view(session: &str, window: &str, blocks: &[&str]) -> Value {
    let block_info: Vec<Value> = blocks
        .iter()
        .map(|b| json!({"block_id": b, "label": "shell", "creator_name": TERMINAL_CREATOR}))
        .collect();
    let mut layout = json!({"block_id": blocks.last().expect("a block")});
    for block in blocks.iter().rev().skip(1) {
        layout = json!({"split": {
            "direction": "horizontal",
            "ratio": 0.5,
            "before": {"block_id": block},
            "after": layout,
        }});
    }
    json!({
        "session_id": session,
        "label": "work",
        "revision": 1,
        "active_window_id": window,
        "windows": [{
            "window_id": window,
            "label": "tab",
            "layers": [{"kind": "tiled", "layout": layout, "blocks": block_info}],
        }],
    })
}

/// What a Hyprland stand-in was sent, oldest first.
pub type Commands = Arc<Mutex<Vec<String>>>;

/// Start a Hyprland stand-in in `dir`: it has no windows or monitors, answers every other
/// command `ok`, and sends no events. Also gives the commands it was sent.
pub fn fake_hypr(dir: &Path) -> (Hypr, Commands) {
    let dir = dir.join("hypr");
    std::fs::create_dir_all(&dir).unwrap();

    let sent = Commands::default();
    let log = sent.clone();
    let commands = UnixListener::bind(dir.join(".socket.sock")).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = commands.accept().await {
            let mut request = vec![0; COMMAND_MAX];
            let Ok(read) = stream.read(&mut request).await else {
                continue;
            };
            let request = &request[..read];
            log.lock()
                .unwrap()
                .push(String::from_utf8_lossy(request).into_owned());
            let answer = match request {
                b"j/clients" | b"j/monitors" => "[]",
                b"j/activewindow" => "{}",
                _ => "ok",
            };
            let _ = stream.write_all(answer.as_bytes()).await;
        }
    });

    let events = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((stream, _)) = events.accept().await {
            held.push(stream);
        }
    });
    (Hypr::at(dir), sent)
}

/// Wait until `check` holds, or fail after [`PATIENCE`].
pub async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let waiting = async {
        while !check() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let waited = tokio::time::timeout(PATIENCE, waiting).await;
    assert!(waited.is_ok(), "timed out waiting for {what}");
}
