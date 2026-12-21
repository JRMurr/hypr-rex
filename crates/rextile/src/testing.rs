//! Stand-ins for a Rex server and for Hyprland, so tests can drive the daemon.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{UnixListener, UnixStream};
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{Request, Response},
    http::header::SEC_WEBSOCKET_PROTOCOL,
};

use crate::hypr::Hypr;
use crate::model::TERMINAL_CREATOR;

/// How long a test waits for something it expects.
pub const PATIENCE: Duration = Duration::from_secs(10);
/// Longer than any request Hyprland's command socket is sent.
const COMMAND_MAX: usize = 1 << 16;

/// A fresh, empty directory for one test.
pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rextile-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What the fake Rex answers a request with.
pub enum Answer {
    Ok(Value),
    /// An error response with this code.
    Refuse(&'static str),
}

type Handler = dyn Fn(&str, &Value) -> Answer + Send + Sync;

/// Start a Rex server on a Unix socket in `dir` that answers requests with `handler`. Gives its
/// endpoint.
pub fn fake_rex(
    dir: &Path,
    handler: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static,
) -> String {
    let path = dir.join("rex.sock");
    let listener = UnixListener::bind(&path).unwrap();
    let handler: Arc<Handler> = Arc::new(handler);
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(connection(stream, handler.clone()));
        }
    });
    format!("unix://{}", path.display())
}

async fn connection(stream: UnixStream, handler: Arc<Handler>) {
    let echo_protocol = |request: &Request, mut response: Response| {
        if let Some(protocol) = request.headers().get(SEC_WEBSOCKET_PROTOCOL) {
            response
                .headers_mut()
                .insert(SEC_WEBSOCKET_PROTOCOL, protocol.clone());
        }
        Ok(response)
    };
    let Ok(mut websocket) = tokio_tungstenite::accept_hdr_async(stream, echo_protocol).await else {
        return;
    };
    if websocket.next().await.is_none() {
        return;
    }
    let welcome = json!({"type": "welcome"}).to_string();
    if websocket.send(Message::text(welcome)).await.is_err() {
        return;
    }

    while let Some(Ok(message)) = websocket.next().await {
        let Message::Text(text) = message else {
            continue;
        };
        let Ok(request) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        let id = &request["id"];
        let response = match handler(
            request["method"].as_str().unwrap_or(""),
            &request["payload"],
        ) {
            Answer::Ok(payload) => json!({"type": "response", "id": id, "payload": payload}),
            Answer::Refuse(code) => {
                let error = json!({"code": code, "message": "refused by the test"});
                json!({"type": "response", "id": id, "error": error})
            }
        };
        if websocket
            .send(Message::text(response.to_string()))
            .await
            .is_err()
        {
            return;
        }
    }
}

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

/// Start a Hyprland stand-in in `dir`: it has no windows or monitors, answers every other
/// command `ok`, and sends no events.
pub fn fake_hypr(dir: &Path) -> Hypr {
    let dir = dir.join("hypr");
    std::fs::create_dir_all(&dir).unwrap();

    let commands = UnixListener::bind(dir.join(".socket.sock")).unwrap();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = commands.accept().await {
            let mut request = vec![0; COMMAND_MAX];
            let Ok(read) = stream.read(&mut request).await else {
                continue;
            };
            let answer = match &request[..read] {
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
    Hypr::at(dir)
}
