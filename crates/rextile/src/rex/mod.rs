//! Talking to a Rex server.

pub mod apc;
pub mod control;
pub mod data;
pub mod event;
pub mod link;
pub mod transport;
pub mod wire;

use anyhow::{Context, Result};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderValue, header::SEC_WEBSOCKET_PROTOCOL},
    },
};

use transport::{Endpoint, Transport};

/// How often a connection pings Rex.
const PING_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
/// A connection that hears nothing, not even a pong, for this long is lost: over a network, a
/// connection can die without closing.
const SILENCE: std::time::Duration = std::time::Duration::from_secs(15);

/// Pings at [`PING_INTERVAL`] and tells when Rex has gone silent.
struct Heartbeat {
    ping: tokio::time::Interval,
    heard: tokio::time::Instant,
}

impl Heartbeat {
    fn new() -> Self {
        let mut ping = tokio::time::interval(PING_INTERVAL);
        ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        Self {
            ping,
            heard: tokio::time::Instant::now(),
        }
    }

    fn heard(&mut self) {
        self.heard = tokio::time::Instant::now();
    }

    /// When the next ping is due.
    async fn due(&mut self) {
        self.ping.tick().await;
    }

    fn silent(&self) -> bool {
        self.heard.elapsed() >= SILENCE
    }
}

/// Where a Rex server listens: the endpoints that reach it, tried in order. One that doesn't
/// parse is kept, to fail when tried.
#[derive(Clone, Debug)]
pub struct Server(Vec<Result<Endpoint, String>>);

impl Server {
    /// From `rex server status`'s endpoint or `$REX_SERVER`.
    pub fn parse(endpoint: &str) -> Self {
        Self::any([endpoint])
    }

    /// Reached at any of `endpoints`, as `hosts.list` gives them, in the order to try them.
    pub fn any<'a>(endpoints: impl IntoIterator<Item = &'a str>) -> Self {
        Self(
            endpoints
                .into_iter()
                .map(|e| Endpoint::parse(e).map_err(|err| format!("{err:#}")))
                .collect(),
        )
    }

    /// Open a WebSocket at `path` speaking `protocol`, at the first endpoint that answers.
    async fn websocket(
        &self,
        path: &str,
        protocol: &'static str,
    ) -> Result<WebSocketStream<Transport>> {
        let mut failed = anyhow::anyhow!("no endpoints");
        for endpoint in &self.0 {
            let endpoint = match endpoint {
                Ok(endpoint) => endpoint,
                Err(err) => {
                    failed = anyhow::anyhow!("{err}");
                    continue;
                }
            };
            match endpoint.connect().await {
                Ok(stream) => return open(stream, endpoint, path, protocol).await,
                Err(err) => {
                    failed = anyhow::Error::new(err).context(format!("connecting to {endpoint}"));
                }
            }
        }
        Err(failed)
    }
}

async fn open(
    stream: Transport,
    endpoint: &Endpoint,
    path: &str,
    protocol: &'static str,
) -> Result<WebSocketStream<Transport>> {
    let mut request = format!("ws://{}{path}", endpoint.host()).into_client_request()?;
    request
        .headers_mut()
        .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(protocol));
    let (websocket, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .with_context(|| format!("opening {path} at {endpoint}"))?;
    Ok(websocket)
}
