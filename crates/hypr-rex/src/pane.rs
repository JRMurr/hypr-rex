//! `hypr-rex pane`: one Rex terminal block in the local terminal.

use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, Stdout},
    signal::unix::{SignalKind, signal},
    task::JoinHandle,
    time::{Instant, sleep},
};

use crate::{
    input::Utf8Chunks,
    rex::{
        Server,
        apc::{Piece, Splitter},
        control::{Block, Control},
        data::{Next, Resume, Stream},
    },
    screen, tty,
};

/// Full reset (RIS): the blank terminal a paint starts from.
const RESET: &[u8] = b"\x1bc";
const STDIN_BUFFER: usize = 4096;

/// How long Rex keeps a dropped stream for a resume.
const RESUME_WINDOW: Duration = Duration::from_secs(60);
const FIRST_RETRY: Duration = Duration::from_millis(100);
const LONGEST_RETRY: Duration = Duration::from_secs(5);

/// Why the pane stopped.
#[derive(Debug)]
pub enum End {
    BlockClosed,
    /// SIGHUP or SIGTERM: the window went away. The block keeps running.
    Hangup,
    StdinClosed,
}

/// Show `block` here until it closes or the pane is told to stop.
pub async fn run(server: Server, block: Block) -> Result<End> {
    let control = Control::connect(&server).await?;
    control
        .call::<Value>("session.attach", json!({"session_id": block.session}))
        .await?;
    control
        .call::<Value>(
            "session.own_block",
            json!({"session_id": block.session, "block_id": block.id}),
        )
        .await?;
    resize(&control, &block).await?;

    let _raw = tty::RawMode::enable()?;
    let mut out = tokio::io::stdout();
    let mut stream = Stream::open(&server, &control, &block).await?;
    let mut splitter = attach(&mut stream, &mut out).await?;

    let mut input = spawn_input(control.clone(), block.clone());
    let mut winch = signal(SignalKind::window_change())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut terminate = signal(SignalKind::terminate())?;

    loop {
        tokio::select! {
            next = stream.next() => match next {
                Next::Bytes(bytes) => relay(&mut splitter, &bytes, &mut out).await?,
                Next::BlockClosed => return Ok(End::BlockClosed),
                Next::Ended => {
                    stream = Stream::open(&server, &control, &block).await?;
                    splitter = attach(&mut stream, &mut out).await?;
                }
                Next::Lost => {
                    let resume = stream.resume_point();
                    stream = match reconnect(&server, resume).await? {
                        Some(resumed) => resumed,
                        None => {
                            let mut fresh = Stream::open(&server, &control, &block).await?;
                            splitter = attach(&mut fresh, &mut out).await?;
                            fresh
                        }
                    };
                }
            },
            ended = &mut input => {
                ended.context("input task")??;
                return Ok(End::StdinClosed);
            }
            _ = winch.recv() => resize(&control, &block).await?,
            _ = hangup.recv() => return Ok(End::Hangup),
            _ = terminate.recv() => return Ok(End::Hangup),
        }
    }
}

/// Size the block to the local terminal. The pane owns the block, so this applies at once.
async fn resize(control: &Control, block: &Block) -> Result<()> {
    let (columns, rows) = tty::size()?;
    control
        .terminal::<Value>(block, "resize", json!({"columns": columns, "rows": rows}))
        .await?;
    Ok(())
}

/// Read the stream until its snapshot is whole, paint it over a reset terminal, and relay what
/// followed it.
async fn attach(stream: &mut Stream, out: &mut Stdout) -> Result<Splitter> {
    let mut received = Vec::new();
    loop {
        match stream.next().await {
            Next::Bytes(bytes) => received.extend(bytes),
            other => bail!("stream ended before its snapshot: {other:?}"),
        }

        // A snapshot can span several messages: until it is whole, it doesn't decode.
        let Ok(painted) = screen::paint(&received) else {
            continue;
        };
        out.write_all(RESET).await?;
        out.write_all(&painted.vt).await?;

        let mut splitter = Splitter::new(stream.nonce);
        relay(&mut splitter, &received[painted.len..], out).await?;
        return Ok(splitter);
    }
}

/// Write program output to the local terminal, keeping Rex's messages out of it.
async fn relay(splitter: &mut Splitter, bytes: &[u8], out: &mut Stdout) -> Result<()> {
    for piece in splitter.split(bytes) {
        match piece {
            Piece::Output(output) => out.write_all(&output).await?,
            // None is needed: the pane sets the size itself, and the block closing ends the stream.
            Piece::Message(_) => {}
        }
    }
    out.flush().await?;
    Ok(())
}

/// Resume a dropped stream, retrying with backoff while Rex keeps it. `None` if Rex refused,
/// and a new stream is needed.
async fn reconnect(server: &Server, resume: Resume) -> Result<Option<Stream>> {
    let deadline = Instant::now() + RESUME_WINDOW;
    let mut delay = FIRST_RETRY;
    loop {
        match Stream::resume(server, resume).await {
            Ok(Ok(stream)) => return Ok(Some(stream)),
            Ok(Err(_refused)) => return Ok(None),
            Err(err) if Instant::now() >= deadline => {
                return Err(err.context("resuming the stream"));
            }
            Err(_) => {}
        }

        sleep(delay).await;
        delay = (delay * 2).min(LONGEST_RETRY);
    }
}

/// Type stdin into the block, in order, until stdin closes.
fn spawn_input(control: Control, block: Block) -> JoinHandle<Result<()>> {
    tokio::spawn(async move {
        let mut stdin = tokio::io::stdin();
        let mut buffer = vec![0; STDIN_BUFFER];
        let mut chunks = Utf8Chunks::default();
        loop {
            let read = stdin.read(&mut buffer).await?;
            if read == 0 {
                return Ok(());
            }

            let text = chunks.push(&buffer[..read]);
            if text.is_empty() {
                continue;
            }
            control
                .terminal::<Value>(&block, "write", json!({"data": text}))
                .await?;
        }
    })
}
