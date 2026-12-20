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

/// Where a Rex server listens: its Unix socket.
#[derive(Clone, Debug)]
pub struct Server(PathBuf);

impl Server {
    /// From `rex server status`'s endpoint or `$REX_SERVER`: `unix:///path` or a bare path.
    pub fn parse(endpoint: &str) -> Self {
        Self(PathBuf::from(
            endpoint.strip_prefix(UNIX_SCHEME).unwrap_or(endpoint),
        ))
    }

    /// Open a WebSocket at `path` speaking `protocol`. Any host name works over the socket.
    async fn websocket(
        &self,
        path: &str,
        protocol: &'static str,
    ) -> Result<WebSocketStream<UnixStream>> {
        let stream = UnixStream::connect(&self.0)
            .await
            .with_context(|| format!("connecting to {}", self.0.display()))?;

        let mut request = format!("ws://localhost{path}").into_client_request()?;
        request
            .headers_mut()
            .insert(SEC_WEBSOCKET_PROTOCOL, HeaderValue::from_static(protocol));
        let (websocket, _) = tokio_tungstenite::client_async(request, stream)
            .await
            .with_context(|| format!("opening {path}"))?;
        Ok(websocket)
    }
}
