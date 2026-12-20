//! Talking to a Rex server.

pub mod apc;
pub mod control;
pub mod data;
pub mod link;
pub mod wire;

use std::path::PathBuf;

use anyhow::{Context, Result};
use tokio::net::UnixStream;
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        client::IntoClientRequest,
        http::{HeaderValue, header::SEC_WEBSOCKET_PROTOCOL},
    },
};

const UNIX_SCHEME: &str = "unix://";

/// Where a Rex server listens: the endpoints that reach it, tried in order.
#[derive(Clone, Debug)]
pub struct Server(Vec<PathBuf>);

impl Server {
    /// From `rex server status`'s endpoint or `$REX_SERVER`: `unix:///path` or a bare path.
    pub fn parse(endpoint: &str) -> Self {
        Self::any([endpoint])
    }

    /// Reached at any of `endpoints`, as `hosts.list` gives them, in the order to try them.
    pub fn any<'a>(endpoints: impl IntoIterator<Item = &'a str>) -> Self {
        Self(
            endpoints
                .into_iter()
                .map(|e| PathBuf::from(e.strip_prefix(UNIX_SCHEME).unwrap_or(e)))
                .collect(),
        )
    }

    /// Open a WebSocket at `path` speaking `protocol`, at the first endpoint that answers. Any
    /// host name works over a socket.
    async fn websocket(
        &self,
        path: &str,
        protocol: &'static str,
    ) -> Result<WebSocketStream<UnixStream>> {
        let mut failed = anyhow::anyhow!("no endpoints");
        for socket in &self.0 {
            match UnixStream::connect(socket).await {
                Ok(stream) => return open(stream, path, protocol).await,
                Err(err) => {
                    failed = anyhow::Error::new(err)
                        .context(format!("connecting to {}", socket.display()));
                }
            }
        }
        Err(failed)
    }
}

async fn open(
    stream: UnixStream,
    path: &str,
    protocol: &'static str,
) -> Result<WebSocketStream<UnixStream>> {
    let mut request = format!("ws://localhost{path}").into_client_request()?;
    request
        .headers_mut()
        .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(protocol));
    let (websocket, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .with_context(|| format!("opening {path}"))?;
    Ok(websocket)
}
