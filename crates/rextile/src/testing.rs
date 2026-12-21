//! Stand-ins for a Rex server and for Hyprland, so tests can drive the daemon and panes.

mod rex;

use std::path::Path;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixListener;
use tokio::sync::broadcast;

use crate::hypr::Hypr;
use crate::model::{Direction, Split, TERMINAL_CREATOR, Tree};
use crate::wm::Wm;
pub use rex::{Answer, PATIENCE, fake_rex, scratch};

/// Longer than any request Hyprland's command socket is sent.
const COMMAND_MAX: usize = 1 << 16;
const EVENTS_MAX: usize = 16;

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

/// A Hyprland stand-in's test side.
pub struct FakeHypr {
    /// The commands it was sent, oldest first.
    pub asked: Arc<Mutex<Vec<String>>>,
    /// Sends an event's line to who listens.
    pub events: broadcast::Sender<String>,
}

/// Start a Hyprland stand-in in `dir`: it has no windows or monitors, answers every other
/// command `ok`, and sends the events the test tells it to.
pub fn fake_hypr(dir: &Path) -> (Wm, FakeHypr) {
    let dir = dir.join("hypr");
    std::fs::create_dir_all(&dir).unwrap();

    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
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

    let listeners = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
    let (events, _) = broadcast::channel::<String>(EVENTS_MAX);
    let sender = events.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listeners.accept().await {
            let mut events = sender.subscribe();
            tokio::spawn(async move {
                while let Ok(line) = events.recv().await {
                    let line = line + "\n";
                    if stream.write_all(line.as_bytes()).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    (Wm::Hypr(Hypr::at(dir)), FakeHypr { asked, events })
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

/// A split tree of `blocks`, in that order.
pub fn draw_tree(tc: &hegel::TestCase, blocks: &[String]) -> Tree {
    use hegel::generators::{integers, sampled_from};

    if let [block] = blocks {
        return Tree::Leaf(block.clone());
    }
    let cut = tc.draw(integers::<usize>().min_value(1).max_value(blocks.len() - 1));
    let (before, after) = blocks.split_at(cut);
    Tree::Split(Box::new(Split {
        direction: tc.draw(sampled_from(vec![
            Direction::Horizontal,
            Direction::Vertical,
        ])),
        ratio: f64::from(tc.draw(integers::<u8>().min_value(10).max_value(90))) / 100.0,
        before: draw_tree(tc, before),
        after: draw_tree(tc, after),
    }))
}
