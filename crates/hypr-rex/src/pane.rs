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
    hypr::{self, Event},
    input::Utf8Chunks,
    model::{Labels, View, block_class},
    rex::{
        Server,
        apc::{Piece, Splitter},
        control::{Block, Control},
        data::{Next, Resume, Stream},
    },
    screen, title, tty,
};

/// Full reset (RIS): the blank terminal a paint starts from.
const RESET: &[u8] = b"\x1bc";
const STDIN_BUFFER: usize = 4096;
const TITLE_CHANGED: &str = "title_changed";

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
    let (control, mut events) = Control::subscribe(&server).await?;
    control
        .call::<Value>("session.attach", json!({"session_id": block.session}))
        .await?;
    claim(&control, &block).await?;

    let _raw = tty::RawMode::enable()?;
    let mut out = tokio::io::stdout();
    let mut stream = Stream::open(&server, &control, &block).await?;
    let mut splitter = attach(&mut stream, &mut out).await?;
    let mut filter = title::Filter::default();

    let mut title = Title {
        labels: labels(&control, &block).await?,
        program: program_title(&control, &block).await?,
        written: String::new(),
    };
    title.write(&mut out).await?;

    // Outside Hyprland there is no focus to follow.
    let mut focus = Focus::follow(&block).await;

    let mut input = spawn_input(control.clone(), block.clone());
    let mut winch = signal(SignalKind::window_change())?;
    let mut hangup = signal(SignalKind::hangup())?;
    let mut terminate = signal(SignalKind::terminate())?;

    loop {
        tokio::select! {
            next = stream.next() => match next {
                Next::Bytes(bytes) => relay(&mut splitter, &mut filter, &bytes, &mut out).await?,
                Next::BlockClosed => return Ok(End::BlockClosed),
                Next::Ended => {
                    stream = Stream::open(&server, &control, &block).await?;
                    splitter = attach(&mut stream, &mut out).await?;
                    filter = title::Filter::default();
                    title.rewrite(&mut out).await?;
                }
                Next::Lost => {
                    let resume = stream.resume_point();
                    stream = match reconnect(&server, resume).await? {
                        Some(resumed) => resumed,
                        None => {
                            let mut fresh = Stream::open(&server, &control, &block).await?;
                            splitter = attach(&mut fresh, &mut out).await?;
                            filter = title::Filter::default();
                            title.rewrite(&mut out).await?;
                            fresh
                        }
                    };
                }
            },
            ended = &mut input => {
                ended.context("input task")??;
                return Ok(End::StdinClosed);
            }
            Some(event) = events.recv() => {
                match change(&event, &block) {
                    // Keep the old labels if the view is gone, as when the session closes.
                    Some(Change::Labels) => {
                        if let Ok(labels) = labels(&control, &block).await {
                            title.labels = labels;
                        }
                    }
                    Some(Change::Program(program)) => title.program = program,
                    None => continue,
                }
                title.write(&mut out).await?;
            }
            _ = winch.recv() => claim(&control, &block).await?,
            _ = focus.gained() => claim(&control, &block).await?,
            _ = hangup.recv() => return Ok(End::Hangup),
            _ = terminate.recv() => return Ok(End::Hangup),
        }
    }
}

/// Own the block, taking it from any other client, and size it to the local terminal. Another
/// client, such as Rex's own app, may have taken it; Rex applies only its owner's size.
async fn claim(control: &Control, block: &Block) -> Result<()> {
    control
        .call::<Value>(
            "session.own_block",
            json!({"session_id": block.session, "block_ids": [block.id]}),
        )
        .await?;

    let (columns, rows) = tty::size()?;
    control
        .terminal::<Value>(block, "resize", json!({"columns": columns, "rows": rows}))
        .await?;
    Ok(())
}

/// Hyprland's focus changes, watched for this block's window.
struct Focus {
    events: Option<hypr::Events>,
    class: String,
}

impl Focus {
    async fn follow(block: &Block) -> Self {
        let events = match hypr::Hypr::from_env() {
            Ok(hypr) => hypr.events().await.ok(),
            Err(_) => None,
        };
        Self {
            events,
            class: block_class(&block.id),
        }
    }

    /// When this block's window next gains focus; never, without Hyprland's events.
    async fn gained(&mut self) {
        while let Some(events) = &mut self.events {
            match events.next().await {
                Ok(Some(Event::WindowFocused { class })) if class == self.class => return,
                Ok(Some(_)) => {}
                Ok(None) | Err(_) => self.events = None,
            }
        }
        std::future::pending().await
    }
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
        let mut filter = title::Filter::default();
        relay(&mut splitter, &mut filter, &received[painted.len..], out).await?;
        return Ok(splitter);
    }
}

/// Write program output to the local terminal, keeping Rex's messages out of it.
async fn relay(
    splitter: &mut Splitter,
    filter: &mut title::Filter,
    bytes: &[u8],
    out: &mut Stdout,
) -> Result<()> {
    for piece in splitter.split(bytes) {
        match piece {
            Piece::Output(output) => out.write_all(&filter.filter(&output)).await?,
            // None is needed: the pane sets the size itself, and the block closing ends the stream.
            Piece::Message(_) => {}
        }
    }
    out.flush().await?;
    Ok(())
}

/// The local window's title, kept to the block's labels and its program's title.
struct Title {
    labels: Option<Labels>,
    program: String,
    /// What the local terminal was last given.
    written: String,
}

impl Title {
    fn text(&self) -> String {
        let Some(labels) = &self.labels else {
            return title::compose("", "", "", &self.program);
        };
        title::compose(&labels.session, &labels.tab, &labels.block, &self.program)
    }

    /// Set the title, if it changed.
    async fn write(&mut self, out: &mut Stdout) -> Result<()> {
        let text = self.text();
        if text == self.written {
            return Ok(());
        }
        self.written = text;
        self.rewrite(out).await
    }

    /// Set the title again, as after a reset.
    async fn rewrite(&mut self, out: &mut Stdout) -> Result<()> {
        out.write_all(&title::sequence(&self.written)).await?;
        out.flush().await?;
        Ok(())
    }
}

/// What an event changes about the title.
#[derive(Debug, PartialEq)]
enum Change {
    /// The session's view moved on; labels may have changed.
    Labels,
    /// The program set a title.
    Program(String),
}

fn change(event: &Value, block: &Block) -> Option<Change> {
    let payload = &event["payload"];
    if event["type"] != "session_event" || payload["session_id"] != block.session.as_str() {
        return None;
    }

    let inner = &payload["event"];
    match inner["type"].as_str()? {
        "session_view_changed" => Some(Change::Labels),
        "block_event" => {
            let event = &inner["payload"];
            if event["block_id"] != block.id.as_str() || event["name"] != TITLE_CHANGED {
                return None;
            }
            Some(Change::Program(
                event["payload"]["title"].as_str()?.to_string(),
            ))
        }
        _ => None,
    }
}

async fn labels(control: &Control, block: &Block) -> Result<Option<Labels>> {
    let view: View = control
        .call("session.view", json!({"session_id": block.session}))
        .await?;
    Ok(Labels::of(&view, &block.id))
}

async fn program_title(control: &Control, block: &Block) -> Result<String> {
    let answer: Value = control.terminal(block, "title", json!({})).await?;
    Ok(answer["title"].as_str().unwrap_or_default().to_string())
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

#[cfg(test)]
mod tests {
    use super::*;

    fn block() -> Block {
        Block {
            session: "session:a".into(),
            id: "block:1".into(),
        }
    }

    fn session_event(session: &str, inner: Value) -> Value {
        json!({"type": "session_event", "payload": {"session_id": session, "event": inner}})
    }

    fn title_changed(block: &str, title: &str) -> Value {
        json!({"type": "block_event", "payload": {
            "block_id": block, "creator_name": "com.superlogical.terminal",
            "name": "title_changed", "payload": {"title": title},
        }})
    }

    #[test]
    fn title_events_for_this_block_change_the_title() {
        let event = session_event("session:a", title_changed("block:1", "vim"));
        assert_eq!(
            change(&event, &block()),
            Some(Change::Program("vim".into()))
        );

        let other_block = session_event("session:a", title_changed("block:2", "vim"));
        assert_eq!(change(&other_block, &block()), None);

        let other_session = session_event("session:b", title_changed("block:1", "vim"));
        assert_eq!(change(&other_session, &block()), None);
    }

    #[test]
    fn view_changes_reread_labels() {
        let event = session_event(
            "session:a",
            json!({"type": "session_view_changed", "payload": {"revision": 9}}),
        );
        assert_eq!(change(&event, &block()), Some(Change::Labels));
        assert_eq!(change(&json!({"type": "server_shutdown"}), &block()), None);
    }
}
