//! What carries a WebSocket to Rex: a Unix socket for a local server, TLS over TCP for a
//! tailnet one, or plain TCP for an address that asks for it.

use std::io;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};

use anyhow::{Result, anyhow};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpStream, UnixStream};
use tokio_rustls::{TlsConnector, client::TlsStream};

const UNIX_SCHEME: &str = "unix://";
const TLS_SCHEMES: [&str; 2] = ["https://", "wss://"];
const PLAIN_SCHEMES: [&str; 2] = ["http://", "ws://"];
const HTTPS_PORT: u16 = 443;
const HTTP_PORT: u16 = 80;
/// The host name a request over a Unix socket names; any works.
const SOCKET_HOST: &str = "localhost";

/// Whether a TCP endpoint speaks TLS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tls {
    On,
    Off,
}

/// One address of a Rex server, in a form `rex -S` takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Unix(PathBuf),
    Tcp { host: String, port: u16, tls: Tls },
}

impl Endpoint {
    /// `unix:///path` or a path for a socket; `https://`, `wss://` or a bare `host[:port]` for
    /// TLS, as a tailnet address is served; `http://` or `ws://` for plain TCP.
    pub fn parse(text: &str) -> Result<Self> {
        if let Some(path) = text.strip_prefix(UNIX_SCHEME) {
            return Ok(Self::Unix(path.into()));
        }
        if text.starts_with('/') || text.starts_with('.') {
            return Ok(Self::Unix(text.into()));
        }

        let (rest, tls, default_port) = if let Some(rest) = strip_any(text, &TLS_SCHEMES) {
            (rest, Tls::On, HTTPS_PORT)
        } else if let Some(rest) = strip_any(text, &PLAIN_SCHEMES) {
            (rest, Tls::Off, HTTP_PORT)
        } else {
            (text, Tls::On, HTTPS_PORT)
        };

        let authority = rest.trim_end_matches('/');
        let (host, port) = match authority.rsplit_once(':') {
            Some((host, port)) => {
                let port = port
                    .parse()
                    .map_err(|_| anyhow!("bad port in endpoint {text}"))?;
                (host, port)
            }
            None => (authority, default_port),
        };
        if host.is_empty() || host.contains('/') {
            return Err(anyhow!("bad endpoint {text}"));
        }
        Ok(Self::Tcp {
            host: host.to_string(),
            port,
            tls,
        })
    }

    /// The host name requests name.
    pub fn host(&self) -> &str {
        match self {
            Self::Unix(_) => SOCKET_HOST,
            Self::Tcp { host, .. } => host,
        }
    }

    pub async fn connect(&self) -> io::Result<Transport> {
        match self {
            Self::Unix(path) => Ok(Transport::Unix(UnixStream::connect(path).await?)),
            Self::Tcp {
                host,
                port,
                tls: Tls::Off,
            } => Ok(Transport::Tcp(
                TcpStream::connect((host.as_str(), *port)).await?,
            )),
            Self::Tcp {
                host,
                port,
                tls: Tls::On,
            } => {
                let tcp = TcpStream::connect((host.as_str(), *port)).await?;
                let name = ServerName::try_from(host.clone())
                    .map_err(|err| io::Error::new(io::ErrorKind::InvalidInput, err))?;
                let tls = connector().connect(name, tcp).await?;
                Ok(Transport::Tls(Box::new(tls)))
            }
        }
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Unix(path) => write!(f, "{UNIX_SCHEME}{}", path.display()),
            Self::Tcp {
                host,
                port,
                tls: Tls::On,
            } => write!(f, "https://{host}:{port}"),
            Self::Tcp {
                host,
                port,
                tls: Tls::Off,
            } => write!(f, "http://{host}:{port}"),
        }
    }
}

fn strip_any<'a>(text: &'a str, prefixes: &[&str]) -> Option<&'a str> {
    prefixes.iter().find_map(|p| text.strip_prefix(p))
}

/// Trusts the system's certificate authorities, as a tailnet's certificates are publicly
/// signed. Built once.
fn connector() -> TlsConnector {
    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    let config = CONFIG.get_or_init(|| {
        let mut roots = rustls::RootCertStore::empty();
        let found = rustls_native_certs::load_native_certs();
        for error in &found.errors {
            eprintln!("rextile: reading the system's certificates: {error}");
        }
        let (_added, _ignored) = roots.add_parsable_certificates(found.certs);
        // ring rather than aws-lc-rs, whose build needs cmake. It lacks post-quantum key
        // exchange; tailnet traffic is inside WireGuard regardless.
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .expect("ring supports the default protocol versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
        Arc::new(config)
    });
    TlsConnector::from(config.clone())
}

/// A connected byte stream to Rex.
pub enum Transport {
    Unix(UnixStream),
    Tcp(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for Transport {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Unix(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tcp(s) => Pin::new(s).poll_read(cx, buf),
            Self::Tls(s) => Pin::new(s).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for Transport {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Unix(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tcp(s) => Pin::new(s).poll_write(cx, buf),
            Self::Tls(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Unix(s) => Pin::new(s).poll_flush(cx),
            Self::Tcp(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Unix(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s).poll_shutdown(cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;

    fn tcp(host: &str, port: u16, tls: Tls) -> Endpoint {
        Endpoint::Tcp {
            host: host.into(),
            port,
            tls,
        }
    }

    #[test]
    fn reads_each_form_rex_takes() {
        let cases = [
            (
                "unix:///run/rex/server.sock",
                Endpoint::Unix("/run/rex/server.sock".into()),
            ),
            (
                "/run/rex/server.sock",
                Endpoint::Unix("/run/rex/server.sock".into()),
            ),
            (
                "studio.tail1234.ts.net",
                tcp("studio.tail1234.ts.net", 443, Tls::On),
            ),
            (
                "https://rex.tail1234.ts.net/",
                tcp("rex.tail1234.ts.net", 443, Tls::On),
            ),
            ("wss://studio.lan:8443", tcp("studio.lan", 8443, Tls::On)),
            ("studio.lan:8443", tcp("studio.lan", 8443, Tls::On)),
            ("http://127.0.0.1:8080", tcp("127.0.0.1", 8080, Tls::Off)),
            ("ws://studio.lan", tcp("studio.lan", 80, Tls::Off)),
        ];
        for (text, endpoint) in cases {
            assert_eq!(Endpoint::parse(text).unwrap(), endpoint, "{text}");
        }
    }

    #[test]
    fn refuses_what_is_no_address() {
        for text in ["", "https://", "studio:port", "https://studio/api"] {
            assert!(Endpoint::parse(text).is_err(), "{text}");
        }
    }

    /// What an endpoint prints reads back as the same endpoint.
    #[hegel::test]
    fn reads_back_what_it_prints(tc: hegel::TestCase) {
        let label = gs::text()
            .alphabet("abcdefghijklmnopqrstuvwxyz0123456789-")
            .min_size(1)
            .max_size(12);
        let labels: Vec<String> = tc.draw(gs::vecs(label).min_size(1).max_size(4));
        let host = labels.join(".");
        let port = tc.draw(gs::integers::<u16>());
        let tls = if tc.draw(gs::booleans()) {
            Tls::On
        } else {
            Tls::Off
        };
        let endpoint = tcp(&host, port, tls);

        assert_eq!(Endpoint::parse(&endpoint.to_string()).unwrap(), endpoint);
    }
}
