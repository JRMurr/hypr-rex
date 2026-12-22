//! What carries a WebSocket to Rex: a Unix socket for a local server, TLS over TCP for a
//! tailnet one, plain TCP or `ssh` for an address that asks for it.

use std::io;
use std::net::Ipv6Addr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, OnceLock};
use std::task::{Context, Poll};

use anyhow::{Context as _, Result, ensure};
use rustls::pki_types::ServerName;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::{TcpStream, UnixStream};
use tokio_rustls::{TlsConnector, client::TlsStream};

use crate::ssh::{self, Tunnel};

const UNIX_SCHEME: &str = "unix://";
const TLS_SCHEMES: [&str; 2] = ["https://", "wss://"];
const PLAIN_SCHEMES: [&str; 2] = ["http://", "ws://"];
const SSH_SCHEME: &str = "ssh://";
const HTTPS_PORT: u16 = 443;
const HTTP_PORT: u16 = 80;
/// The host name a request to a server's own socket names; any works.
const SOCKET_HOST: &str = "localhost";

/// Whether a TCP endpoint speaks TLS.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tls {
    On,
    Off,
}

impl Tls {
    fn usual_port(self) -> u16 {
        match self {
            Tls::On => HTTPS_PORT,
            Tls::Off => HTTP_PORT,
        }
    }
}

/// One address of a Rex server, in a form `rex -S` takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    Unix(PathBuf),
    Tcp {
        host: String,
        port: u16,
        tls: Tls,
    },
    /// `ssh://[user@]host[:port]`, as `ssh` takes it.
    Ssh(String),
}

impl Endpoint {
    /// `unix:///path` or a path for a socket; `https://` or `wss://` for TLS; `http://` or
    /// `ws://` for plain TCP; `ssh://` for the server a login there finds. A bare `host[:port]` gives two to try in order, as `rex` does: TLS,
    /// as a tailnet address is served, then plain.
    pub fn parse(text: &str) -> Result<Vec<Self>> {
        if let Some(path) = text.strip_prefix(UNIX_SCHEME) {
            return Ok(vec![Self::Unix(path.into())]);
        }
        if text.starts_with('/') || text.starts_with('.') {
            return Ok(vec![Self::Unix(text.into())]);
        }

        if let Some(rest) = text.strip_prefix(SSH_SCHEME) {
            let login = rest.trim_end_matches('/');
            check_login(login).with_context(|| format!("bad endpoint {text}"))?;
            return Ok(vec![Self::Ssh(format!("{SSH_SCHEME}{login}"))]);
        }
        let (rest, tried): (_, &[Tls]) = if let Some(rest) = strip_any(text, &TLS_SCHEMES) {
            (rest, &[Tls::On])
        } else if let Some(rest) = strip_any(text, &PLAIN_SCHEMES) {
            (rest, &[Tls::Off])
        } else {
            (text, &[Tls::On, Tls::Off])
        };
        let (host, port) = authority(rest.trim_end_matches('/'))
            .with_context(|| format!("bad endpoint {text}"))?;
        let endpoint = |tls: &Tls| Self::Tcp {
            host: host.to_string(),
            port: port.unwrap_or(tls.usual_port()),
            tls: *tls,
        };
        Ok(tried.iter().map(endpoint).collect())
    }

    /// The host requests name, with its port when that isn't the scheme's own.
    pub fn authority(&self) -> String {
        match self {
            Self::Unix(_) | Self::Ssh(_) => SOCKET_HOST.into(),
            Self::Tcp { host, port, tls } if *port == tls.usual_port() => bracketed(host),
            Self::Tcp { host, port, .. } => format!("{}:{port}", bracketed(host)),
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
            Self::Ssh(address) => {
                let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
                let command = ssh::command(address, runtime.as_deref());
                Ok(Transport::Ssh(Box::new(Tunnel::start(command)?)))
            }
        }
    }
}

impl std::fmt::Display for Endpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::Unix(path) => write!(f, "{UNIX_SCHEME}{}", path.display()),
            Self::Tcp { host, port, tls } => {
                let scheme = match tls {
                    Tls::On => "https",
                    Tls::Off => "http",
                };
                write!(f, "{scheme}://{}:{port}", bracketed(host))
            }
            Self::Ssh(address) => f.write_str(address),
        }
    }
}

/// Splits `host[:port]`, where an IPv6 address stands in brackets; gives it without them.
fn authority(text: &str) -> Result<(&str, Option<u16>)> {
    let (host, rest) = match text.strip_prefix('[') {
        Some(inner) => {
            let (host, rest) = inner.split_once(']').context("no closing bracket")?;
            host.parse::<Ipv6Addr>()?;
            (host, rest)
        }
        None => text.split_at(text.find(':').unwrap_or(text.len())),
    };
    ensure!(!host.is_empty() && !host.contains('/'), "no host");

    if rest.is_empty() {
        return Ok((host, None));
    }
    let port = rest.strip_prefix(':').context("no port after the host")?;
    let port = port.parse().with_context(|| format!("bad port {port}"))?;
    Ok((host, Some(port)))
}

/// Checks `[user@]host[:port]`.
fn check_login(text: &str) -> Result<()> {
    let host = match text.rsplit_once('@') {
        Some((user, host)) => {
            ensure!(!user.is_empty(), "no user before the @");
            ensure!(!user.contains([':', '/']), "bad user");
            host
        }
        None => text,
    };
    authority(host).map(drop)
}

/// A host as URLs write it: an IPv6 address in brackets.
fn bracketed(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.into()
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
    Ssh(Box<Tunnel>),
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
            Self::Ssh(s) => Pin::new(s).poll_read(cx, buf),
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
            Self::Ssh(s) => Pin::new(s).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Unix(s) => Pin::new(s).poll_flush(cx),
            Self::Tcp(s) => Pin::new(s).poll_flush(cx),
            Self::Tls(s) => Pin::new(s).poll_flush(cx),
            Self::Ssh(s) => Pin::new(s).poll_flush(cx),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Unix(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tcp(s) => Pin::new(s).poll_shutdown(cx),
            Self::Tls(s) => Pin::new(s).poll_shutdown(cx),
            Self::Ssh(s) => Pin::new(s).poll_shutdown(cx),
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
                "https://rex.tail1234.ts.net/",
                tcp("rex.tail1234.ts.net", 443, Tls::On),
            ),
            ("wss://studio.lan:8443", tcp("studio.lan", 8443, Tls::On)),
            ("http://127.0.0.1:8080", tcp("127.0.0.1", 8080, Tls::Off)),
            ("ws://studio.lan", tcp("studio.lan", 80, Tls::Off)),
            ("http://[::1]:8080", tcp("::1", 8080, Tls::Off)),
            ("https://[fd7a::1]", tcp("fd7a::1", 443, Tls::On)),
        ];
        for (text, endpoint) in cases {
            assert_eq!(Endpoint::parse(text).unwrap(), [endpoint], "{text}");
        }
    }

    #[test]
    fn reads_ssh_addresses() {
        for text in [
            "ssh://studio",
            "ssh://alice@studio.lan",
            "ssh://alice@studio.lan:2222",
            "ssh://[fd7a::1]:2222",
        ] {
            let parsed = Endpoint::parse(text).unwrap();
            let printed: Vec<_> = parsed.iter().map(Endpoint::to_string).collect();
            assert_eq!(printed, [text]);
            assert_eq!(Endpoint::parse(&format!("{text}/")).unwrap(), parsed);
        }
    }

    /// As `rex -S` tries one: TLS, then plain.
    #[test]
    fn a_bare_address_is_tried_both_ways() {
        for (text, host, tls_port, plain_port) in [
            ("studio.tail1234.ts.net", "studio.tail1234.ts.net", 443, 80),
            ("studio.lan:8443", "studio.lan", 8443, 8443),
            ("[::1]:8080", "::1", 8080, 8080),
            ("[::1]", "::1", 443, 80),
        ] {
            let both = [
                tcp(host, tls_port, Tls::On),
                tcp(host, plain_port, Tls::Off),
            ];
            assert_eq!(Endpoint::parse(text).unwrap(), both, "{text}");
        }
    }

    #[test]
    fn requests_name_the_host_and_any_unusual_port() {
        for (endpoint, authority) in [
            (tcp("studio.lan", 443, Tls::On), "studio.lan"),
            (tcp("studio.lan", 443, Tls::Off), "studio.lan:443"),
            (tcp("::1", 80, Tls::Off), "[::1]"),
            (tcp("::1", 8080, Tls::Off), "[::1]:8080"),
        ] {
            assert_eq!(endpoint.authority(), authority);
        }
    }

    #[test]
    fn refuses_what_is_no_address() {
        for text in [
            "",
            "https://",
            "studio:port",
            "https://studio/api",
            "::1",
            "[::1",
            "[]:80",
            "[::1]80",
            "ssh://",
            "ssh://@studio",
            "ssh://alice:secret@studio",
            "ssh://studio:port",
            "ssh://studio/run/rex.sock",
        ] {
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
        let address = std::net::Ipv6Addr::from(tc.draw(gs::integers::<u128>()));
        let host = if tc.draw(gs::booleans()) {
            labels.join(".")
        } else {
            address.to_string()
        };
        let port = tc.draw(gs::integers::<u16>());
        let tls = if tc.draw(gs::booleans()) {
            Tls::On
        } else {
            Tls::Off
        };
        let endpoint = tcp(&host, port, tls);

        assert_eq!(Endpoint::parse(&endpoint.to_string()).unwrap(), [endpoint]);
    }
}
