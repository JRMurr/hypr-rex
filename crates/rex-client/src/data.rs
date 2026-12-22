//! A block's data stream: a binary handshake, then the stream's bytes in binary messages.

use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use tokio_tungstenite::tungstenite::{Message, protocol::frame::coding::CloseCode};

use super::{
    Heartbeat, Server, Socket,
    control::{Block, Control},
    wire::{self, Answer, Reject, Ticket, Token},
};

pub const TERMINAL_PROTOCOL: &str = "rex.data.terminal.v1";
const PATH: &str = "/api/data";
const TERMINAL_DATA: &str = "terminal";

/// Close code for a block that closed: don't reconnect.
const BLOCK_CLOSED: u16 = 4000;
/// Close code asking for a new stream rather than a resume.
const RECONNECT_REQUIRED: u16 = 1013;

/// What resumes a dropped stream where it left off.
#[derive(Clone, Copy, Debug)]
pub struct Resume {
    token: Token,
    /// Stream bytes used so far, across every connection of the stream.
    received: u64,
}

pub struct Stream {
    websocket: Socket,
    heartbeat: Heartbeat,
    resume: Resume,
    /// Marks Rex's own messages in the stream.
    pub nonce: u64,
}

/// What reading the stream gave.
#[derive(Debug)]
pub enum Next {
    Bytes(Vec<u8>),
    /// The block closed. Don't reconnect.
    BlockClosed,
    /// The stream is over; a new one needs a new ticket.
    Ended,
    /// The connection dropped; resume it.
    Lost,
}

#[derive(Deserialize)]
struct TicketReply {
    ticket: String,
}

/// Send the handshake's first message and wait for the answer.
async fn greet(mut websocket: Socket, first: Vec<u8>) -> Result<(Socket, Answer)> {
    websocket.send(Message::binary(first)).await?;
    let answer = match websocket
        .next()
        .await
        .context("data closed during handshake")??
    {
        Message::Binary(bytes) => wire::answer(&bytes)?,
        other => bail!("expected a handshake answer, got {other:?}"),
    };
    Ok((websocket, answer))
}

impl Stream {
    /// Start a block's terminal stream, which begins with a snapshot.
    pub async fn open(server: &Server, control: &Control, block: &Block) -> Result<Self> {
        let args = serde_json::json!({
            "session_id": block.session,
            "block_id": block.id,
            "data_ref_id": TERMINAL_DATA,
            "subprotocol": TERMINAL_PROTOCOL,
        });
        let reply: TicketReply = control.call("data.connect", args).await?;
        let ticket: Ticket = URL_SAFE_NO_PAD
            .decode(&reply.ticket)
            .context("decoding ticket")?
            .try_into()
            .map_err(|bytes: Vec<u8>| anyhow::anyhow!("ticket of {} bytes", bytes.len()))?;

        match Self::handshake(server, wire::hello(&ticket), 0).await? {
            Ok(stream) => Ok(stream),
            Err(reject) => bail!("data stream refused: {reject:?}"),
        }
    }

    /// Continue a dropped stream. A refusal means starting over with [`Stream::open`].
    pub async fn resume(server: &Server, resume: Resume) -> Result<Result<Self, Reject>> {
        Self::handshake(
            server,
            wire::resume(&resume.token, resume.received),
            resume.received,
        )
        .await
    }

    async fn handshake(
        server: &Server,
        first: Vec<u8>,
        received: u64,
    ) -> Result<Result<Self, Reject>> {
        let greet = |websocket| greet(websocket, first.clone());
        let (websocket, answer) = server.reach(PATH, TERMINAL_PROTOCOL, greet).await?;
        let welcome = match answer {
            Answer::Welcome(welcome) => welcome,
            Answer::Reject(reject) => return Ok(Err(reject)),
        };

        let resume = Resume {
            token: welcome.token,
            received,
        };
        Ok(Ok(Self {
            websocket,
            heartbeat: Heartbeat::new(),
            resume,
            nonce: welcome.nonce,
        }))
    }

    pub fn resume_point(&self) -> Resume {
        self.resume
    }

    pub async fn next(&mut self) -> Next {
        loop {
            let received = tokio::select! {
                received = self.websocket.next() => received,
                () = self.heartbeat.due() => {
                    let ping = self.websocket.send(Message::Ping(Default::default()));
                    if self.heartbeat.silent() || ping.await.is_err() {
                        return Next::Lost;
                    }
                    continue;
                }
            };
            let message = match received {
                None => return Next::Lost,
                Some(Err(_)) => return Next::Lost,
                Some(Ok(message)) => message,
            };
            self.heartbeat.heard();

            match message {
                Message::Binary(bytes) => {
                    self.resume.received += bytes.len() as u64;
                    return Next::Bytes(bytes.into());
                }
                Message::Close(frame) => {
                    return closed(frame.map(|frame| frame.code));
                }
                _ => continue,
            }
        }
    }
}

fn closed(code: Option<CloseCode>) -> Next {
    let Some(code) = code else {
        return Next::Lost;
    };

    match u16::from(code) {
        BLOCK_CLOSED => Next::BlockClosed,
        RECONNECT_REQUIRED => Next::Ended,
        _ if matches!(
            code,
            CloseCode::Normal | CloseCode::Policy | CloseCode::Error
        ) =>
        {
            Next::Ended
        }
        _ => Next::Lost,
    }
}
