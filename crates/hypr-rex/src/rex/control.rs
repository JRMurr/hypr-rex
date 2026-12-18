//! The control connection: JSON requests and responses over one WebSocket.

use std::collections::HashMap;

use anyhow::{Context, Result, anyhow, bail};
use futures_util::{SinkExt, StreamExt};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};
use tokio_tungstenite::tungstenite::Message;

use super::Server;

const PROTOCOL: &str = "rex.control.v1";
const PATH: &str = "/api/control";

/// The schema revision this client was written against (`docs/schema`).
const API_REVISION: u32 = 52;
const CLIENT_NAME: &str = "hypr-rex";
const TERMINAL_METHODS: &str = "com.superlogical.terminal";

type Reply = oneshot::Sender<Result<Value>>;

/// A block, by its session.
#[derive(Clone, Debug)]
pub struct Block {
    pub session: String,
    pub id: String,
}

/// Calls methods on a Rex server. Cheap to clone; all clones share one connection.
#[derive(Clone)]
pub struct Control {
    requests: mpsc::Sender<(String, Value, Reply)>,
}

impl Control {
    pub async fn connect(server: &Server) -> Result<Self> {
        let mut websocket = server.websocket(PATH, PROTOCOL).await?;

        let hello = json!({
            "type": "hello",
            "api_revision": API_REVISION,
            "client": {"kind": "other", "name": CLIENT_NAME},
        });
        websocket.send(Message::text(hello.to_string())).await?;
        let welcome: Value = match websocket
            .next()
            .await
            .context("control closed before welcome")??
        {
            Message::Text(text) => serde_json::from_str(&text)?,
            other => bail!("expected a welcome, got {other:?}"),
        };
        if welcome["type"] != "welcome" {
            bail!("expected a welcome, got {}", welcome["type"]);
        }

        let (requests, mut pending_requests) = mpsc::channel::<(String, Value, Reply)>(16);
        tokio::spawn(async move {
            let mut pending: HashMap<String, Reply> = HashMap::new();
            let mut next_id = 0u64;
            loop {
                tokio::select! {
                    request = pending_requests.recv() => {
                        let Some((method, payload, reply)) = request else { break };
                        next_id += 1;
                        let id = next_id.to_string();
                        let message = json!({"type": "request", "id": id, "method": method, "payload": payload});
                        if let Err(err) = websocket.send(Message::text(message.to_string())).await {
                            let _ = reply.send(Err(err.into()));
                            break;
                        }
                        pending.insert(id, reply);
                    }
                    message = websocket.next() => {
                        let Some(Ok(message)) = message else { break };
                        let Message::Text(text) = message else { continue };
                        let Ok(response) = serde_json::from_str::<Value>(&text) else { continue };
                        if response["type"] != "response" {
                            continue;
                        }

                        let Some(reply) = response["id"].as_str().and_then(|id| pending.remove(id)) else { continue };
                        let _ = reply.send(result(response));
                    }
                }
            }

            for (_, reply) in pending {
                let _ = reply.send(Err(anyhow!("control connection closed")));
            }
        });

        Ok(Self { requests })
    }

    pub async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        payload: impl Serialize,
    ) -> Result<T> {
        let (reply, response) = oneshot::channel();
        let payload = serde_json::to_value(payload)?;
        self.requests
            .send((method.to_string(), payload, reply))
            .await
            .map_err(|_| anyhow!("control connection closed"))?;

        let value = response
            .await
            .map_err(|_| anyhow!("control connection closed"))??;
        serde_json::from_value(value).with_context(|| format!("reading {method} result"))
    }

    /// Call one of a terminal block's own methods, such as `write`.
    pub async fn terminal<T: DeserializeOwned>(
        &self,
        block: &Block,
        method: &str,
        args: impl Serialize,
    ) -> Result<T> {
        let payload = json!({"session_id": block.session, "block_id": block.id, "args": args});
        self.call(&format!("{TERMINAL_METHODS}.{method}"), payload)
            .await
    }
}

fn result(response: Value) -> Result<Value> {
    if let Some(error) = response.get("error") {
        bail!(
            "{}: {}",
            error["code"].as_str().unwrap_or("error"),
            error["message"].as_str().unwrap_or("")
        );
    }
    Ok(response.get("payload").cloned().unwrap_or(Value::Null))
}
