//! The block's side of a window: its stream and what is typed into it. It outlives its
//! connection, and picks up where it left off once Rex is back.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, bail, ensure};
use rex_client::{
    Server,
    control::{Block, Control, Refusal, Role},
    data::{self, Next, Resume, Stream},
    event::Event,
    link::{Signal, link},
};
use rextile_pane::{
    call::Call,
    drag::{Files, News, Offer, Part, Place, Role as Drags, part},
    ipc::{self, Open, Request},
    session::{Change, arrival, change, labels},
};
use rextile_vt::{
    drag::Cell,
    theme::{RgbColor, Theme},
};
use rextile_wm::{model::Labels, wm};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, oneshot, watch},
    time::{Instant, sleep_until},
};

const FIRST_RETRY: Duration = Duration::from_millis(100);
const LONGEST_RETRY: Duration = Duration::from_secs(5);
/// Most updates held for the window. A program that writes faster than it draws waits.
pub const HELD: usize = 64;
/// Rex's limit for a file it pastes.
const LARGEST_UPLOAD: u64 = 100 << 20;
/// How long a window's size must stay before the daemon is told of it: a border being dragged
/// changes it many times.
const STILL: Duration = Duration::from_millis(100);

/// What the window learns of the block, in order.
#[derive(Debug, PartialEq)]
pub enum Update {
    /// A new stream, which starts with a snapshot. The nonce marks Rex's own messages in it.
    Started {
        nonce: u64,
    },
    Bytes(Vec<u8>),
    /// Whether what is shown is live.
    Live(bool),
    /// Where the block is: `None` if that isn't known.
    Labels(Option<Labels>),
    /// How it takes part in drags.
    Part(Part),
    Sent(Upload),
    /// How far a drag's files are.
    Copying(String),
    /// They are here, or won't come.
    Copied,
    /// Something the user asked for is done.
    Said(String),
    /// Why something the user asked for wasn't done.
    Failed(String),
    /// The block is gone; nothing follows.
    Closed,
}

/// How far a file sent to the block's machine is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upload {
    Begun,
    /// Rex has pasted its path.
    Done,
}

/// What the window asks of the block.
#[derive(Debug)]
pub enum Input {
    Typed(String),
    /// Text, for Rex to mark as a paste where the program wants that.
    Paste(String),
    /// An image, which the program is given as a file on its own machine.
    Image {
        name: String,
        bytes: Vec<u8>,
    },
    /// The files at a cell, for a drag. Dropped unanswered if there are none.
    Grab {
        at: Cell,
        offer: oneshot::Sender<Offer>,
    },
    /// Files of this machine that were dropped at a cell, or pasted.
    Drop {
        at: Option<Cell>,
        files: Vec<PathBuf>,
    },
    /// A link the user clicked.
    Open(String),
    /// Own the block, at the window's size and in its colors.
    Claim,
}

/// Columns and rows.
pub type Cells = (u16, u16);

/// A window's ends of the link.
pub struct Ends {
    pub updates: mpsc::Receiver<Update>,
    pub input: mpsc::UnboundedSender<Input>,
    pub size: watch::Sender<Cells>,
    pub theme: watch::Sender<Theme>,
}

/// How the window shows the block.
#[derive(Clone)]
struct Looks {
    size: watch::Receiver<Cells>,
    theme: watch::Receiver<Theme>,
}

/// Follow `block` until it closes or the window's ends are dropped. Needs a Tokio runtime.
pub fn follow(server: Server, block: Block, size: Cells, theme: Theme) -> Ends {
    let (updates, received) = mpsc::channel(HELD);
    let (input, asked) = mpsc::unbounded_channel();
    let (sized, size) = watch::channel(size);
    let (themed, theme) = watch::channel(theme);
    let looks = Looks { size, theme };
    let (control, to) = watch::channel(None);
    let (moved, asked_of) = watch::channel(block.clone());
    let (taking, part) = watch::channel(None);
    let asker = Asker {
        server: server.clone(),
        block: asked_of,
        part,
        control: to,
        looks: looks.clone(),
        updates: updates.downgrade(),
    };
    tokio::spawn(asker.answer(asked));
    tokio::spawn(tell_resizes(looks.size.clone()));
    let link = Link {
        server,
        block,
        moved,
        part: taking,
        looks,
        control,
        updates,
        stream: None,
        resume: None,
        retry_at: Instant::now(),
        delay: FIRST_RETRY,
    };
    tokio::spawn(link.run());
    Ends {
        updates: received,
        input,
        size: sized,
        theme: themed,
    }
}

/// What the window asks, in order.
struct Asked {
    asked: mpsc::UnboundedReceiver<Input>,
    /// Taken out already.
    next: Option<Input>,
}

impl Asked {
    /// The next thing asked. What was typed meanwhile comes as one: a distant Rex takes a while
    /// to answer each, and a touchpad scrolls faster.
    async fn next(&mut self) -> Option<Input> {
        let mut input = match self.next.take() {
            Some(input) => input,
            None => self.asked.recv().await?,
        };
        while let Input::Typed(text) = &mut input {
            match self.asked.try_recv() {
                Ok(Input::Typed(more)) => text.push_str(&more),
                Ok(other) => {
                    self.next = Some(other);
                    break;
                }
                Err(_) => break,
            }
        }
        Some(input)
    }
}

/// Does what the window asks.
#[derive(Clone)]
struct Asker {
    server: Server,
    block: watch::Receiver<Block>,
    part: watch::Receiver<Option<Part>>,
    control: watch::Receiver<Option<Control>>,
    looks: Looks,
    /// Weak: the updates end with the link.
    updates: mpsc::WeakSender<Update>,
}

impl Asker {
    /// In order, but for files: typing goes on while one is sent. What is typed while Rex is
    /// away is dropped: held, it would land in whatever runs once Rex is back.
    async fn answer(mut self, asked: mpsc::UnboundedReceiver<Input>) {
        let mut asked = Asked { asked, next: None };
        while let Some(input) = asked.next().await {
            let control = self.control.borrow().clone();
            match (input, control) {
                (Input::Typed(text), Some(control)) => {
                    if self.write(&control, &text).await.is_err() {
                        return;
                    }
                }
                (Input::Claim, Some(control)) => {
                    let block = self.block.borrow().clone();
                    let _ = claim(&control, &block, &self.looks).await;
                }
                (Input::Typed(_) | Input::Claim | Input::Grab { .. }, None) => {}
                (Input::Open(url), _) => {
                    let asker = self.clone();
                    tokio::spawn(async move { asker.open(url).await });
                }

                (Input::Paste(text), Some(control)) => {
                    if let Err(err) = self.paste(&control, &text).await {
                        self.tell(Update::Failed(format!("Can't paste: {err:#}")))
                            .await;
                    }
                }
                (Input::Image { name, bytes }, Some(control)) => {
                    let asker = self.clone();
                    tokio::spawn(async move {
                        asker.tell(Update::Sent(Upload::Begun)).await;
                        let sent = asker.upload(&control, &name, &bytes).await;
                        let sent = sent.context("Can't paste the image");
                        asker
                            .conclude(sent.map(|()| Update::Sent(Upload::Done)))
                            .await;
                    });
                }
                (Input::Grab { at, offer }, Some(control)) => {
                    let asker = self.clone();
                    tokio::spawn(async move { asker.grab(control, at, offer).await });
                }
                (Input::Drop { at, files }, Some(control)) => {
                    let asker = self.clone();
                    tokio::spawn(async move {
                        let put = asker.put(control, at, &files).await;
                        asker.conclude(put).await;
                    });
                }
                (Input::Paste(_) | Input::Image { .. } | Input::Drop { .. }, None) => {
                    self.tell(Update::Failed("Can't paste: Rex is away".into()))
                        .await;
                }
            }
        }
    }

    /// Type into the block. Refused while its tab moves to another session: sent again once the
    /// link follows. Fails once the link has ended.
    async fn write(
        &mut self,
        control: &Control,
        text: &str,
    ) -> Result<(), watch::error::RecvError> {
        loop {
            let block = self.block.borrow_and_update().clone();
            let written = control
                .terminal::<Value>(&block, "write", json!({"data": text}))
                .await;
            // Lost: the stream's end tells what became of the block.
            if !written.is_err_and(|err| err.is::<Refusal>()) {
                return Ok(());
            }
            self.block.changed().await?;
        }
    }

    async fn paste(&self, control: &Control, text: &str) -> Result<()> {
        let block = self.block.borrow().clone();
        let args = json!({"parts": [{"paste": text}]});
        control
            .terminal::<Value>(&block, "input", args)
            .await
            .map(drop)
    }

    async fn upload(&self, control: &Control, name: &str, bytes: &[u8]) -> Result<()> {
        let block = self.block.borrow().clone();
        data::upload(&self.server, control, &block, name, bytes).await
    }

    fn files(&self, control: Control, place: Place) -> Files {
        Files {
            control,
            block: self.block.borrow().clone(),
            server: self.server.clone(),
            place,
        }
    }

    /// The files of a drag that begins at `at`.
    async fn grab(&self, control: Control, at: Cell, offer: oneshot::Sender<Offer>) {
        let Some(part) = *self.part.borrow() else {
            return;
        };
        let (news, mut told) = mpsc::unbounded_channel();
        match self.files(control, part.place).grab(at, news).await {
            Ok(Some(found)) => {
                // Fails if the drag is over, which stops what the offer has.
                if let Err(late) = offer.send(found) {
                    late.withdraw();
                }
            }
            Ok(None) => {}
            Err(err) => self.tell(Update::Failed(format!("{err:#}"))).await,
        }
        while let Some(news) = told.recv().await {
            self.tell(match news {
                News::Copying(what) => Update::Copying(what),
                News::Copied => Update::Copied,
                News::Trouble(why) => Update::Failed(why),
            })
            .await;
        }
        // It may have been stopped halfway.
        self.tell(Update::Copied).await;
    }

    /// Give the block files dropped at `at`: a browser copies them, any other program gets their
    /// paths.
    async fn put(&self, control: Control, at: Option<Cell>, files: &[PathBuf]) -> Result<Update> {
        let part = *self.part.borrow();
        let part = part.context("Rex doesn't tell where the pane is")?;
        if part.role == Drags::Browser {
            let said = self.files(control, part.place).put(at, files).await?;
            return Ok(said.map_or(Update::Sent(Upload::Done), Update::Said));
        }

        if part.place == Place::Here {
            self.paste(&control, &words(files)).await?;
            return Ok(Update::Sent(Upload::Done));
        }
        self.tell(Update::Sent(Upload::Begun)).await;
        for file in files {
            let (name, bytes) = read_file(file).await?;
            self.upload(&control, &name, &bytes)
                .await
                .with_context(|| format!("Can't send {name}"))?;
        }
        Ok(Update::Sent(Upload::Done))
    }

    /// As a program in the block would with `rex open`: the daemon knows where links lead.
    async fn open(&self, url: String) {
        let block = self.block.borrow().id.clone();
        let failed = format!("Can't open {url}");
        let open = Request::Open(Open {
            block,
            url,
            back: None,
        });
        if let Err(err) = ipc::send(&open).await.context(failed) {
            self.tell(Update::Failed(format!("{err:#}"))).await;
        }
    }

    async fn conclude(&self, done: Result<Update>) {
        self.tell(done.unwrap_or_else(|err| Update::Failed(format!("{err:#}"))))
            .await;
    }

    async fn tell(&self, update: Update) {
        if let Some(updates) = self.updates.upgrade() {
            // Fails once the window is gone.
            let _ = updates.send(update).await;
        }
    }
}

/// Paths as words of a shell, ready for more.
fn words(files: &[PathBuf]) -> String {
    let quote = |file: &PathBuf| format!("'{}' ", file.to_string_lossy().replace('\'', r"'\''"));
    files.iter().map(quote).collect()
}

async fn read_file(file: &Path) -> Result<(String, Vec<u8>)> {
    let name = file.file_name().context("a file without a name")?;
    let name = name.to_string_lossy().into_owned();
    let about = tokio::fs::metadata(file)
        .await
        .with_context(|| format!("Can't read {name}"))?;
    ensure!(about.is_file(), "Can't send {name}: it isn't a file");
    ensure!(
        about.len() <= LARGEST_UPLOAD,
        "Can't send {name}: Rex takes up to {} MiB",
        LARGEST_UPLOAD >> 20
    );
    let bytes = tokio::fs::read(file)
        .await
        .with_context(|| format!("Can't read {name}"))?;
    Ok((name, bytes))
}

/// Tell the daemon of the window's new sizes, where the window manager doesn't.
async fn tell_resizes(mut size: watch::Receiver<Cells>) {
    if !wm::find().is_ok_and(|wm| wm.misses_resizes()) {
        return;
    }
    while size.changed().await.is_ok() {
        while let Ok(changed) = tokio::time::timeout(STILL, size.changed()).await {
            if changed.is_err() {
                return;
            }
        }
        // The daemon may be away.
        let _ = ipc::send(&Request::Resized).await;
    }
}

/// Own the block, taking it from any other client, and have it look as the window does.
async fn claim(control: &Control, block: &Block, looks: &Looks) -> Result<()> {
    let owned = json!({"session_id": block.session, "block_ids": [block.id]});
    control.call::<Value>("session.own_block", owned).await?;

    let (columns, rows) = *looks.size.borrow();
    let size = json!({"columns": columns, "rows": rows});
    control.terminal::<Value>(block, "resize", size).await?;
    // Rex answers programs that ask for the colors.
    let colors = colors(&looks.theme.borrow());
    control
        .terminal::<Value>(block, "set_theme", colors)
        .await?;
    Ok(())
}

/// Colors as Rex takes them.
fn colors(theme: &Theme) -> Value {
    let hex = |RgbColor { r, g, b }: RgbColor| format!("#{r:02x}{g:02x}{b:02x}");
    let palette = theme.palette.iter();
    let palette: Vec<String> = palette
        .map(|(index, &color)| format!("{index}={}", hex(color)))
        .collect();
    json!({
        "foreground": hex(theme.text),
        "background": hex(theme.background),
        "cursor": hex(theme.cursor.unwrap_or(theme.text)),
        "palette": palette,
    })
}

/// The window or the block is gone.
struct Dropped;

struct Link {
    server: Server,
    block: Block,
    /// The block, for the asker: its session changes when its tab moves to another.
    moved: watch::Sender<Block>,
    part: watch::Sender<Option<Part>>,
    looks: Looks,
    /// The connection to Rex; `None` while it is away.
    control: watch::Sender<Option<Control>>,
    updates: mpsc::Sender<Update>,
    stream: Option<Stream>,
    /// Where the dropped stream picks up; `None` when a new one is needed.
    resume: Option<Resume>,
    retry_at: Instant,
    delay: Duration,
}

impl Link {
    async fn run(mut self) {
        // Its only failure: nobody is left to tell.
        let _ = self.relay().await;
    }

    async fn relay(&mut self) -> Result<(), Dropped> {
        let mut signals = link(self.server.clone(), Role::Other);
        let updates = self.updates.clone();
        loop {
            let wants_stream = self.stream.is_none() && self.control.borrow().is_some();
            tokio::select! {
                signal = signals.recv() => match signal {
                    Some(signal) => self.signal(signal).await?,
                    None => return Ok(()),
                },
                next = read(&mut self.stream) => match next {
                    Next::Bytes(bytes) => self.tell(Update::Bytes(bytes)).await?,
                    Next::BlockClosed => self.moved_on().await?,
                    Next::Ended => self.lose(None).await?,
                    Next::Lost => {
                        let resume = self.stream.as_ref().map(Stream::resume_point);
                        self.lose(resume).await?;
                    }
                },
                () = sleep_until(self.retry_at), if wants_stream => match self.open().await {
                    Ok(()) => {
                        self.delay = FIRST_RETRY;
                        self.tell(Update::Live(true)).await?;
                    }
                    Err(err) if err.is::<Refusal>() => self.moved_on().await?,
                    Err(_) => {
                        self.retry_at = Instant::now() + self.delay;
                        self.delay = (self.delay * 2).min(LONGEST_RETRY);
                    }
                },
                () = updates.closed() => return Err(Dropped),
            }
        }
    }

    /// The block left its session: follow it to the one its tab moved to. Without one it is
    /// closed.
    async fn moved_on(&mut self) -> Result<(), Dropped> {
        let control = self.control.borrow().clone();
        let session = match &control {
            Some(control) => arrival(control, &self.block).await.ok().flatten(),
            None => None,
        };
        let (Some(control), Some(session)) = (control, session) else {
            self.tell(Update::Closed).await?;
            return Err(Dropped);
        };

        self.block.session = session;
        self.moved.send_replace(self.block.clone());
        // If it fails, the block is claimed again once the window resizes or gains focus.
        let _ = self.attach(&control).await;
        self.describe(&control).await?;
        self.lose(None).await
    }

    async fn tell(&self, update: Update) -> Result<(), Dropped> {
        self.updates.send(update).await.map_err(|_| Dropped)
    }

    async fn signal(&mut self, signal: Signal) -> Result<(), Dropped> {
        match signal {
            Signal::Up(control) => {
                // If it fails, opening the stream says why.
                let _ = self.attach(&control).await;
                // First, as what is typed until then is dropped.
                self.control.send_replace(Some(control.clone()));
                self.describe(&control).await?;
                self.retry_at = Instant::now();
                self.delay = FIRST_RETRY;
                if self.stream.is_some() {
                    self.tell(Update::Live(true)).await?;
                }
            }
            Signal::Down => {
                self.control.send_replace(None);
                self.tell(Update::Live(false)).await?;
            }
            Signal::Event(event) => self.event(&event).await?,
            Signal::Unreachable(_) => {}
        }
        Ok(())
    }

    async fn event(&self, event: &Value) -> Result<(), Dropped> {
        let Some(control) = self.control.borrow().clone() else {
            return Ok(());
        };
        if let Some(call) = Call::of(&Event::of(event)) {
            tokio::spawn(open(call, control, self.block.id.clone()));
            return Ok(());
        }
        // The program's title is in its output.
        if change(event, &self.block) == Some(Change::Labels) {
            self.label(&control).await?;
        }
        Ok(())
    }

    async fn label(&self, control: &Control) -> Result<(), Dropped> {
        // Kept as they were if the view is gone, as when the session closes.
        match labels(control, &self.block).await {
            Ok(labels) => self.tell(Update::Labels(labels)).await,
            Err(_) => Ok(()),
        }
    }

    async fn attach(&self, control: &Control) -> Result<()> {
        let session = json!({"session_id": self.block.session});
        control.call::<Value>("session.attach", session).await?;
        claim(control, &self.block, &self.looks).await
    }

    /// Tell what Rex knows of the block.
    async fn describe(&self, control: &Control) -> Result<(), Dropped> {
        self.label(control).await?;
        let part = part(&self.server, control, &self.block).await;
        if let Some(part) = part.ok().flatten() {
            self.part.send_replace(Some(part));
            self.tell(Update::Part(part)).await?;
        }
        Ok(())
    }

    async fn lose(&mut self, resume: Option<Resume>) -> Result<(), Dropped> {
        self.stream = None;
        self.resume = resume;
        self.retry_at = Instant::now();
        self.tell(Update::Live(false)).await
    }

    /// Resume the dropped stream, or start a new one.
    async fn open(&mut self) -> Result<()> {
        if let Some(resume) = self.resume.take() {
            match Stream::resume(&self.server, resume).await {
                Ok(Ok(stream)) => {
                    self.stream = Some(stream);
                    return Ok(());
                }
                // Rex no longer has it, as after a restart: start anew.
                Ok(Err(_refused)) => {}
                Err(err) => {
                    self.resume = Some(resume);
                    return Err(err);
                }
            }
        }

        let Some(control) = self.control.borrow().clone() else {
            bail!("Rex is away");
        };
        let stream = Stream::open(&self.server, &control, &self.block).await?;
        let nonce = stream.nonce;
        self.stream = Some(stream);
        // If the window is gone, the loop finds out.
        let _ = self.tell(Update::Started { nonce }).await;
        Ok(())
    }
}

/// Open what a program asks to, as with `rex open`: the daemon does.
async fn open(call: Call, control: Control, block: String) {
    let opened = async {
        let open = call.open(Some(&block))?;
        ipc::send(&Request::Open(open)).await.map(drop)
    };
    let opened = opened.await;
    call.reply(&control, opened).await;
}

/// The stream's next message; never, without a stream.
async fn read(stream: &mut Option<Stream>) -> Next {
    match stream {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    };

    use rex_fake::{Answer, PATIENCE, Play, fake_rex_streaming, scratch};
    use rextile_vt::theme::settings;
    use tokio::time::timeout;

    use super::*;

    /// 16 zero bytes, as `data.connect` gives a ticket.
    const TICKET: &str = "AAAAAAAAAAAAAAAAAAAAAA";
    const SIZE: Cells = (80, 24);
    /// How Rex closes an upload it took, and one it couldn't.
    const OK: u16 = 1000;
    const FAILED: u16 = 1011;
    const PASTE_START: &str = "\x1b[200~";
    const PASTE_END: &str = "\x1b[201~";

    type Calls = Arc<Mutex<Vec<(String, Value)>>>;

    /// A link to a fake Rex, and the block methods called on it.
    fn linked(name: &str, script: impl Fn(usize) -> Play + Send + Sync + 'static) -> (Ends, Calls) {
        answering(name, script, |_, _| None)
    }

    /// Like [`linked`], where `answers` goes first.
    fn answering(
        name: &str,
        script: impl Fn(usize) -> Play + Send + Sync + 'static,
        answers: impl Fn(&str, &Value) -> Option<Answer> + Send + Sync + 'static,
    ) -> (Ends, Calls) {
        let calls = Calls::default();
        let called = calls.clone();
        let answer = move |method: &str, payload: &Value| {
            if let Some(answer) = answers(method, payload) {
                return answer;
            }
            if method == "data.connect" {
                return Answer::Ok(json!({"ticket": TICKET}));
            }
            if method == "block.method" {
                let name = payload["method"].as_str().unwrap().to_string();
                let upload = name == "upload_begin";
                called.lock().unwrap().push((name, payload["args"].clone()));
                if upload {
                    return Answer::Ok(json!({"ticket": TICKET}));
                }
            }
            Answer::Ok(json!({}))
        };
        let endpoint = fake_rex_streaming(&scratch(name), answer, script);
        let block = Block {
            session: "session:a".into(),
            id: "block:1".into(),
        };
        (
            follow(Server::parse(&endpoint), block, SIZE, theme("")),
            calls,
        )
    }

    fn theme(file: &str) -> Theme {
        Theme::new(&settings(file)).0
    }

    async fn next(ends: &mut Ends) -> Update {
        timeout(PATIENCE, ends.updates.recv())
            .await
            .expect("an update in time")
            .expect("the link to keep running")
    }

    async fn called(calls: &Calls, wanted: (&str, Value)) {
        let made = async {
            loop {
                let found =
                    |(name, args): &(String, Value)| (name.as_str(), args) == (wanted.0, &wanted.1);
                if calls.lock().unwrap().iter().any(found) {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        timeout(PATIENCE, made)
            .await
            .unwrap_or_else(|_| panic!("no {wanted:?} in {:?}", calls.lock().unwrap()));
    }

    #[tokio::test]
    async fn sizes_the_block_shows_it_and_types_into_it() {
        let (mut ends, calls) = linked("term-types", |_| Play::Hold(b"shown".to_vec()));
        while next(&mut ends).await != (Update::Started { nonce: 0 }) {}
        assert_eq!(next(&mut ends).await, Update::Live(true));
        assert_eq!(next(&mut ends).await, Update::Bytes(b"shown".to_vec()));
        called(&calls, ("resize", json!({"columns": 80, "rows": 24}))).await;

        ends.input.send(Input::Typed("ls\r".into())).unwrap();
        called(&calls, ("write", json!({"data": "ls\r"}))).await;

        ends.size.send_replace((100, 30));
        ends.input.send(Input::Claim).unwrap();
        called(&calls, ("resize", json!({"columns": 100, "rows": 30}))).await;
    }

    /// A swipe on a touchpad tells of more turns than there is time to ask Rex one by one.
    #[tokio::test]
    async fn what_piled_up_is_typed_at_once() {
        const TURN: &str = "\x1b[<65;1;1M";
        let (mut ends, calls) = linked("term-piles", |_| Play::Hold(Vec::new()));
        while next(&mut ends).await != Update::Live(true) {}

        for _ in 0..50 {
            ends.input.send(Input::Typed(TURN.into())).unwrap();
        }
        ends.input.send(Input::Paste("text".into())).unwrap();
        ends.input.send(Input::Typed("\r".into())).unwrap();
        called(&calls, ("write", json!({"data": "\r"}))).await;

        let mut calls = calls.lock().unwrap().clone();
        calls.retain(|(name, _)| ["write", "input"].contains(&name.as_str()));
        let expected = [
            ("write", json!({"data": TURN.repeat(50)})),
            ("input", json!({"parts": [{"paste": "text"}]})),
            ("write", json!({"data": "\r"})),
        ];
        assert_eq!(calls, expected.map(|(name, args)| (name.into(), args)));
    }

    /// For Rex to tell programs that ask.
    #[tokio::test]
    async fn the_block_takes_the_window_s_colors() {
        let (mut ends, calls) = linked("term-colors", |_| Play::Hold(Vec::new()));
        while next(&mut ends).await != Update::Live(true) {}
        let plain = json!({
            "foreground": "#ffffff",
            "background": "#282c34",
            "cursor": "#ffffff",
            "palette": [],
        });
        called(&calls, ("set_theme", plain)).await;

        let file =
            "foreground = 010203\nbackground = fafafa\ncursor-color = 0a0b0c\npalette = 9=#0d0e0f";
        ends.theme.send_replace(theme(file));
        ends.input.send(Input::Claim).unwrap();
        let light = json!({
            "foreground": "#010203",
            "background": "#fafafa",
            "cursor": "#0a0b0c",
            "palette": ["9=#0d0e0f"],
        });
        called(&calls, ("set_theme", light)).await;
    }

    #[tokio::test]
    async fn a_dropped_stream_goes_on() {
        let (mut ends, _) = linked("term-resumes", |nth| match nth {
            0 => Play::Cut(b"before".to_vec()),
            _ => Play::Hold(b" after".to_vec()),
        });
        let mut shown = Vec::new();
        let mut lapses = 0;
        while shown != b"before after" {
            match next(&mut ends).await {
                Update::Bytes(bytes) => shown.extend(bytes),
                Update::Live(false) => lapses += 1,
                // Resumed: not from a snapshot again.
                Update::Started { .. } => assert!(shown.is_empty()),
                Update::Live(true) | Update::Labels(_) => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(lapses, 1);
    }

    #[tokio::test]
    async fn text_is_pasted_by_rex() {
        let (mut ends, calls) = linked("term-pastes", |_| Play::Hold(Vec::new()));
        while next(&mut ends).await != Update::Live(true) {}
        ends.input.send(Input::Paste("a\nb".into())).unwrap();
        called(&calls, ("input", json!({"parts": [{"paste": "a\nb"}]}))).await;
    }

    /// Ask for an image, once the link is up. Gives what the window is told of it.
    async fn paste(ends: &mut Ends, bytes: &[u8]) -> [Update; 2] {
        while next(ends).await != Update::Live(true) {}
        let image = Input::Image {
            name: "pasted.png".into(),
            bytes: bytes.to_vec(),
        };
        ends.input.send(image).unwrap();
        let mut told = async || {
            loop {
                match next(ends).await {
                    Update::Bytes(_) | Update::Labels(_) | Update::Part(_) => {}
                    other => return other,
                }
            }
        };
        [told().await, told().await]
    }

    #[tokio::test]
    async fn an_image_is_sent_whole() {
        // Of several messages, the last not full.
        let image: Vec<u8> = (0..200_000u32).map(|at| at as u8).collect();
        let (file, taken) = std::sync::mpsc::channel();
        let (mut ends, calls) = linked("term-uploads", move |nth| match nth {
            0 => Play::Hold(Vec::new()),
            _ => Play::Take(file.clone(), OK),
        });
        let told = paste(&mut ends, &image).await;
        assert_eq!(told, [Upload::Begun, Upload::Done].map(Update::Sent));
        assert!(taken.recv().unwrap() == image);

        let calls = calls.lock().unwrap();
        let begun = calls.iter().find(|(name, _)| name == "upload_begin");
        let (_, args) = begun.unwrap();
        assert_eq!(args["name"], "pasted.png");
        assert_eq!(args["size"], 200_000);
    }

    #[tokio::test]
    async fn an_image_that_fails_is_told() {
        let (file, _taken) = std::sync::mpsc::channel();
        let (mut ends, _) = linked("term-upload-fails", move |nth| match nth {
            0 => Play::Hold(Vec::new()),
            _ => Play::Take(file.clone(), FAILED),
        });
        let [_, told] = paste(&mut ends, b"image").await;
        let Update::Failed(why) = told else {
            panic!("{told:?}");
        };
        assert!(why.contains("the upload failed: "), "{why}");
    }

    fn view(session: &str) -> Value {
        json!({
            "session_id": session, "label": session, "revision": 1,
            "windows": [{"window_id": "window:1", "label": "tab", "layers": [{
                "layer_id": "layer:1", "kind": "tiled",
                "blocks": [{"block_id": "block:1", "label": "shell", "creator_name": "c"}],
            }]}],
        })
    }

    /// Its stream ends as if it were closed, and what is typed meanwhile is refused.
    #[tokio::test]
    async fn a_block_is_followed_to_the_session_its_tab_moves_to() {
        const OLD: &str = "session:a";
        const NEW: &str = "session:b";
        let script = |nth| match nth {
            0 => Play::Close(Vec::new()),
            _ => Play::Hold(Vec::new()),
        };
        let refused = Arc::new(AtomicBool::new(false));
        let refuse = refused.clone();
        let (mut ends, calls) = answering("term-moves", script, move |method, payload| {
            let session = payload["session_id"].as_str().unwrap_or_default();
            match method {
                // The other has it only once something was typed.
                "session.list" if !refuse.load(Ordering::Relaxed) => {
                    Some(Answer::Ok(json!({"sessions": [{"session_id": OLD}]})))
                }
                "session.list" => Some(Answer::Ok(json!({"sessions": [
                    {"session_id": OLD}, {"session_id": NEW},
                ]}))),
                "session.attach" => Some(Answer::Ok(json!({"view": view(session)}))),
                "session.view" => Some(Answer::Ok(view(session))),
                "block.method" if payload["method"] == "write" && session == OLD => {
                    refuse.store(true, Ordering::Relaxed);
                    Some(Answer::Refuse("not_found"))
                }
                _ => None,
            }
        });
        let labels = |session: &str| {
            Update::Labels(Some(Labels {
                session: session.into(),
                tab: "tab".into(),
                block: "shell".into(),
            }))
        };
        while next(&mut ends).await != labels(OLD) {}

        // Dropped until the link is up.
        while !refused.load(Ordering::Relaxed) {
            ends.input.send(Input::Typed("pwd".into())).unwrap();
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        while next(&mut ends).await != labels(NEW) {}
        called(&calls, ("write", json!({"data": "pwd"}))).await;
        while next(&mut ends).await != Update::Live(true) {}
    }

    /// A shell whose machine is reached at `host`: `None` for the server's own.
    fn shell(host: Option<&str>) -> impl Fn(&str, &Value) -> Option<Answer> + use<> {
        let blocks = json!({"blocks": [{"block_id": "block:1", "host": host}]});
        move |method, _| (method == "session.list_blocks").then(|| Answer::Ok(blocks.clone()))
    }

    async fn drop_on(ends: &mut Ends, files: Vec<PathBuf>) {
        while next(ends).await != Update::Live(true) {}
        let at = Cell { x: 0, y: 0 };
        ends.input
            .send(Input::Drop {
                at: Some(at),
                files,
            })
            .unwrap();
    }

    #[tokio::test]
    async fn a_shell_here_gets_the_paths_of_dropped_files() {
        let hold = |_| Play::Hold(Vec::new());
        let (mut ends, calls) = answering("term-drop-here", hold, shell(None));
        let files = ["/tmp/it's here.png", "/tmp/plan.txt"];
        drop_on(&mut ends, files.map(PathBuf::from).to_vec()).await;
        let words = r"'/tmp/it'\''s here.png' '/tmp/plan.txt' ";
        called(&calls, ("input", json!({"parts": [{"paste": words}]}))).await;
    }

    #[tokio::test]
    async fn a_shell_elsewhere_is_sent_dropped_files() {
        let dir = scratch("term-dropped");
        std::fs::write(dir.join("plan.txt"), "a plan").unwrap();
        let (file, taken) = std::sync::mpsc::channel();
        let script = move |nth| match nth {
            0 => Play::Hold(Vec::new()),
            _ => Play::Take(file.clone(), OK),
        };
        let (mut ends, _) = answering("term-drop-away", script, shell(Some("host:studio")));
        // The folder can't be sent; what comes before it is.
        drop_on(&mut ends, vec![dir.join("plan.txt"), dir.clone()]).await;
        let told = async {
            loop {
                if let Update::Failed(why) = next(&mut ends).await {
                    return why;
                }
            }
        };
        let why = timeout(PATIENCE, told).await.unwrap();
        assert!(why.ends_with("it isn't a file"), "{why}");
        assert_eq!(taken.recv().unwrap(), b"a plan");
    }

    /// As a program like Claude Code gets it: the path of a file on its own machine.
    #[tokio::test]
    #[ignore = "needs rex; the term-rex check runs it"]
    async fn rex_pastes_the_path_of_an_image() {
        let dir = scratch("term-real-rex");
        let endpoint = format!("unix://{}", dir.join("rex.sock").display());
        std::fs::write(dir.join("init.lua"), "").unwrap();
        let _rex = tokio::process::Command::new("rex")
            .args(["server", "run", "--listen", &endpoint, "--state-dir"])
            .arg(dir.join("state"))
            .arg("--config")
            .arg(dir.join("init.lua"))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let server = Server::parse(&endpoint);
        let subscribe = async {
            loop {
                match Control::subscribe(&server, Role::Other).await {
                    Ok(open) => return open,
                    Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
                }
            }
        };
        let (control, _events) = timeout(PATIENCE, subscribe).await.expect("rex to start");

        // Asks for pastes to be marked, then writes what it reads to a file.
        let typed = dir.join("typed");
        let path = typed.display();
        let script = format!("stty raw -echo; printf '\\033[?2004h'; exec cat > {path}");
        let new = tokio::process::Command::new("rex")
            .args(["-S", &endpoint, "new", "--shell=none", "--", "sh", "-c"])
            .arg(script)
            .output()
            .await
            .unwrap();
        let session = String::from_utf8(new.stdout).unwrap().trim().to_string();
        let attach = json!({"session_id": session});
        control
            .call::<Value>("session.attach", attach)
            .await
            .unwrap();
        let view: Value = control
            .call("session.view", json!({"session_id": session}))
            .await
            .unwrap();
        let block = Block {
            id: view["windows"][0]["focused_block_id"]
                .as_str()
                .unwrap_or_else(|| panic!("no block in {view}"))
                .into(),
            session,
        };
        let started = async {
            while !typed.exists() {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        timeout(PATIENCE, started)
            .await
            .expect("the program to start");

        let mut ends = follow(server, block, SIZE, theme(""));
        let image: Vec<u8> = (0..200_000u32).map(|at| at as u8).collect();
        let told = paste(&mut ends, &image).await;
        assert_eq!(told, [Upload::Begun, Upload::Done].map(Update::Sent));

        let mut read = String::new();
        let arrived = async {
            while !read.ends_with(PASTE_END) {
                tokio::time::sleep(Duration::from_millis(20)).await;
                read = std::fs::read_to_string(&typed).unwrap();
            }
        };
        timeout(PATIENCE, arrived).await.expect("a marked paste");
        let marked = read.strip_prefix(PASTE_START).unwrap();
        let path = marked.strip_suffix(PASTE_END).unwrap().trim();
        assert!(path.ends_with(".png"), "{path}");
        assert!(std::fs::read(path).unwrap() == image);
    }

    #[tokio::test]
    async fn ends_with_the_block() {
        let (mut ends, _) = linked("term-closes", |_| Play::Close(b"bye".to_vec()));
        while next(&mut ends).await != Update::Closed {}
        assert!(
            timeout(PATIENCE, ends.updates.recv())
                .await
                .unwrap()
                .is_none()
        );
    }
}
