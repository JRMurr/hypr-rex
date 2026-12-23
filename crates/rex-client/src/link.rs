//! A control connection that comes back: it reconnects, with backoff, whenever Rex goes away.

use std::time::Duration;

use serde_json::Value;
use tokio::{sync::mpsc, time::sleep};

use super::{
    Server,
    control::{Control, Role},
};

const FIRST_RETRY: Duration = Duration::from_millis(100);
const LONGEST_RETRY: Duration = Duration::from_secs(5);

/// What the link reports, in order.
pub enum Signal {
    /// Connected, for the first time or again. Attachments made on an earlier connection are
    /// gone and must be made again.
    Up(Control),
    /// A server event on the current connection.
    Event(Value),
    /// The connection dropped. Calls on the last `Up`'s control fail until the next `Up`.
    Down,
    /// Connecting failed, for a reason other than the last one given.
    Unreachable(String),
}

pub type Signals = mpsc::UnboundedReceiver<Signal>;

/// Keep a control connection to `server` until the signals are dropped.
pub fn link(server: Server, role: Role) -> Signals {
    let (sender, signals) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        let mut delay = FIRST_RETRY;
        let mut said = String::new();
        loop {
            let (control, mut events) = match Control::subscribe(&server, role).await {
                Ok(connected) => connected,
                Err(err) => {
                    let reason = format!("{err:#}");
                    if reason != said {
                        if sender.send(Signal::Unreachable(reason.clone())).is_err() {
                            return;
                        }
                        said = reason;
                    }
                    sleep(delay).await;
                    delay = (delay * 2).min(LONGEST_RETRY);
                    continue;
                }
            };
            delay = FIRST_RETRY;
            said.clear();

            if sender.send(Signal::Up(control)).is_err() {
                return;
            }
            loop {
                let event = tokio::select! {
                    event = events.recv() => event,
                    // Dropped while connected and quiet: hang up now.
                    () = sender.closed() => return,
                };
                let Some(event) = event else { break };
                if sender.send(Signal::Event(event)).is_err() {
                    return;
                }
            }
            if sender.send(Signal::Down).is_err() {
                return;
            }
        }
    });
    signals
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use futures_util::{SinkExt, StreamExt};
    use serde_json::json;
    use tokio::io::{AsyncRead, AsyncWrite};
    use tokio::net::{UnixListener, UnixStream};
    use tokio::time::timeout;
    use tokio_tungstenite::WebSocketStream;
    use tokio_tungstenite::tungstenite::{
        Message,
        handshake::server::{Request, Response},
        http::header::SEC_WEBSOCKET_PROTOCOL,
    };

    use super::*;

    const PATIENCE: Duration = Duration::from_secs(10);

    fn socket(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rextile-link-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.join("rex.sock")
    }

    async fn accept<S: AsyncRead + AsyncWrite + Unpin>(
        stream: S,
    ) -> Result<WebSocketStream<S>, tokio_tungstenite::tungstenite::Error> {
        let echo_protocol = |request: &Request, mut response: Response| {
            let protocol = request.headers()[SEC_WEBSOCKET_PROTOCOL].clone();
            response
                .headers_mut()
                .insert(SEC_WEBSOCKET_PROTOCOL, protocol);
            Ok(response)
        };
        tokio_tungstenite::accept_hdr_async(stream, echo_protocol).await
    }

    async fn upgrade(listener: &UnixListener) -> WebSocketStream<UnixStream> {
        let (stream, _) = listener.accept().await.unwrap();
        accept(stream).await.unwrap()
    }

    /// A Rex server that welcomes one client, sends it `event`, then hangs up.
    async fn serve_once(listener: &UnixListener, event: &str) {
        let mut websocket = upgrade(listener).await;

        websocket.next().await.unwrap().unwrap();
        let welcome = json!({"type": "welcome"});
        websocket
            .send(Message::text(welcome.to_string()))
            .await
            .unwrap();
        let event = json!({"type": "event", "payload": {"type": event}});
        websocket
            .send(Message::text(event.to_string()))
            .await
            .unwrap();
        websocket.close(None).await.unwrap();
    }

    async fn next(signals: &mut Signals) -> Signal {
        timeout(PATIENCE, signals.recv())
            .await
            .expect("a signal in time")
            .expect("the link to keep running")
    }

    /// The next signal that isn't a reason Rex is unreachable.
    async fn next_change(signals: &mut Signals) -> Signal {
        loop {
            match next(signals).await {
                Signal::Unreachable(_) => continue,
                signal => return signal,
            }
        }
    }

    fn server(path: &Path) -> Server {
        Server::parse(path.to_str().unwrap())
    }

    #[tokio::test]
    async fn connects_once_rex_is_up_and_again_after_it_drops() {
        let path = socket("reconnect");
        // Nothing listens yet: the link keeps trying.
        let mut signals = link(server(&path), Role::Other);
        sleep(FIRST_RETRY * 3).await;
        while let Ok(signal) = signals.try_recv() {
            assert!(matches!(signal, Signal::Unreachable(_)));
        }

        let listener = UnixListener::bind(&path).unwrap();
        for event in ["first", "second"] {
            let served = serve_once(&listener, event);
            let ((), up) = tokio::join!(served, next_change(&mut signals));
            assert!(matches!(up, Signal::Up(_)));
            match next_change(&mut signals).await {
                Signal::Event(payload) => assert_eq!(payload["type"], event),
                _ => panic!("expected the event"),
            }
            assert!(matches!(next_change(&mut signals).await, Signal::Down));
        }
    }

    #[tokio::test]
    async fn reaches_rex_at_a_later_endpoint_when_an_earlier_one_is_dead() {
        let path = socket("endpoints");
        let dead = path.with_file_name("dead.sock");
        let listener = UnixListener::bind(&path).unwrap();

        let server = Server::any([dead.to_str().unwrap(), path.to_str().unwrap()]);
        let mut signals = link(server, Role::Other);
        let ((), up) = tokio::join!(serve_once(&listener, "hello"), next_change(&mut signals));
        assert!(matches!(up, Signal::Up(_)));
    }

    /// What a dead endpoint does once connected to.
    #[derive(Clone, Copy, Debug)]
    enum Dead {
        NeverAccepts,
        SilentAfterUpgrade,
        RefusesUpgrade,
    }

    async fn play_dead(listener: UnixListener, how: Dead) {
        let mut held = Vec::new();
        loop {
            match how {
                Dead::NeverAccepts => std::future::pending().await,
                Dead::SilentAfterUpgrade => held.push(upgrade(&listener).await),
                Dead::RefusesUpgrade => drop(listener.accept().await.unwrap()),
            }
        }
    }

    async fn passes_over(how: Dead) {
        let path = socket(&format!("{how:?}"));
        let dead = path.with_file_name("dead.sock");
        let dead_listener = UnixListener::bind(&dead).unwrap();
        tokio::spawn(play_dead(dead_listener, how));
        let listener = UnixListener::bind(&path).unwrap();

        let server = Server::any([dead.to_str().unwrap(), path.to_str().unwrap()]);
        let mut signals = link(server, Role::Other);
        let ((), up) = tokio::join!(
            async {
                timeout(PATIENCE, serve_once(&listener, "hello"))
                    .await
                    .expect("the live endpoint to be tried")
            },
            next_change(&mut signals)
        );
        assert!(matches!(up, Signal::Up(_)));
    }

    #[tokio::test]
    async fn passes_over_an_endpoint_that_never_accepts() {
        passes_over(Dead::NeverAccepts).await;
    }

    #[tokio::test]
    async fn passes_over_an_endpoint_that_accepts_and_stays_silent() {
        passes_over(Dead::SilentAfterUpgrade).await;
    }

    #[tokio::test]
    async fn passes_over_an_endpoint_that_refuses_the_upgrade() {
        passes_over(Dead::RefusesUpgrade).await;
    }

    /// A bare address of a server without TLS, over IPv4 and IPv6.
    #[tokio::test]
    async fn reaches_a_plain_server_at_a_bare_address() {
        for address in ["127.0.0.1:0", "[::1]:0"] {
            let listener = tokio::net::TcpListener::bind(address).await.unwrap();
            let bare = listener.local_addr().unwrap().to_string();
            tokio::spawn(async move {
                // What isn't a WebSocket request, as TLS's hello isn't, is hung up on.
                loop {
                    let (stream, _) = listener.accept().await.unwrap();
                    let Ok(mut websocket) = accept(stream).await else {
                        continue;
                    };
                    websocket.next().await.unwrap().unwrap();
                    let welcome = json!({"type": "welcome"}).to_string();
                    websocket.send(Message::text(welcome)).await.unwrap();
                    tokio::spawn(async move { while websocket.next().await.is_some() {} });
                }
            });

            let mut signals = link(Server::parse(&bare), Role::Other);
            let up = next_change(&mut signals).await;
            assert!(matches!(up, Signal::Up(_)), "{bare}");
        }
    }

    #[tokio::test]
    async fn says_why_rex_is_unreachable_once_per_reason() {
        let path = socket("unreachable");
        let mut signals = link(server(&path), Role::Other);
        match next(&mut signals).await {
            Signal::Unreachable(reason) => assert!(reason.contains("rex.sock"), "{reason}"),
            _ => panic!("expected the reason"),
        }
        // The same failure again says nothing new.
        sleep(FIRST_RETRY * 4).await;
        assert!(signals.try_recv().is_err());
    }
}
