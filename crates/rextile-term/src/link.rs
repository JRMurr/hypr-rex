//! The block's side of a window: its stream and what is typed into it. It outlives its
//! connection, and picks up where it left off once Rex is back.

use std::time::Duration;

use anyhow::{Result, bail};
use rex_client::{
    Server,
    control::{Block, Control, Refusal, Role},
    data::{self, Next, Resume, Stream},
    link::{Signal, link},
};
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc, watch},
    time::{Instant, sleep_until},
};

const FIRST_RETRY: Duration = Duration::from_millis(100);
const LONGEST_RETRY: Duration = Duration::from_secs(5);
/// Most updates held for the window. A program that writes faster than it draws waits.
const HELD: usize = 64;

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
    Image(Upload),
    /// Why something the user asked for wasn't done.
    Failed(String),
    /// The block is gone; nothing follows.
    Closed,
}

/// How far a pasted image is.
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
    /// Own the block, at the window's size.
    Claim,
}

/// Columns and rows.
pub type Cells = (u16, u16);

/// A window's ends of the link.
pub struct Ends {
    pub updates: mpsc::Receiver<Update>,
    pub input: mpsc::UnboundedSender<Input>,
    pub size: watch::Sender<Cells>,
}

/// Follow `block` until it closes or the window's ends are dropped. Needs a Tokio runtime.
pub fn follow(server: Server, block: Block, size: Cells) -> Ends {
    let (updates, received) = mpsc::channel(HELD);
    let (input, asked) = mpsc::unbounded_channel();
    let (sized, size) = watch::channel(size);
    let (control, to) = watch::channel(None);
    let asker = Asker {
        server: server.clone(),
        block: block.clone(),
        control: to,
        size: size.clone(),
        updates: updates.downgrade(),
    };
    tokio::spawn(asker.answer(asked));
    let link = Link {
        server,
        block,
        size,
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
    }
}

/// Does what the window asks.
#[derive(Clone)]
struct Asker {
    server: Server,
    block: Block,
    control: watch::Receiver<Option<Control>>,
    size: watch::Receiver<Cells>,
    /// Weak: the updates end with the link.
    updates: mpsc::WeakSender<Update>,
}

impl Asker {
    /// In order, but for images: typing goes on while one is sent. What is typed while Rex is
    /// away is dropped: held, it would land in whatever runs once Rex is back.
    async fn answer(self, mut asked: mpsc::UnboundedReceiver<Input>) {
        while let Some(input) = asked.recv().await {
            let control = self.control.borrow().clone();
            match (input, control) {
                // Refused or lost: the stream's end tells what became of the block.
                (Input::Typed(text), Some(control)) => {
                    let _ = self.call(&control, "write", json!({"data": text})).await;
                }
                (Input::Claim, Some(control)) => {
                    let _ = claim(&control, &self.block, &self.size).await;
                }
                (Input::Typed(_) | Input::Claim, None) => {}

                (Input::Paste(text), Some(control)) => {
                    let args = json!({"parts": [{"paste": text}]});
                    if let Err(err) = self.call(&control, "input", args).await {
                        self.tell(Update::Failed(format!("Can't paste: {err:#}")))
                            .await;
                    }
                }
                (Input::Image { name, bytes }, Some(control)) => {
                    let asker = self.clone();
                    tokio::spawn(async move { asker.upload(&control, &name, &bytes).await });
                }
                (Input::Paste(_) | Input::Image { .. }, None) => {
                    self.tell(Update::Failed("Can't paste: Rex is away".into()))
                        .await;
                }
            }
        }
    }

    async fn upload(&self, control: &Control, name: &str, bytes: &[u8]) {
        self.tell(Update::Image(Upload::Begun)).await;
        let sent = data::upload(&self.server, control, &self.block, name, bytes).await;
        self.tell(match sent {
            Ok(()) => Update::Image(Upload::Done),
            Err(err) => Update::Failed(format!("Can't paste the image: {err:#}")),
        })
        .await;
    }

    async fn call(&self, control: &Control, method: &str, args: Value) -> Result<()> {
        control
            .terminal::<Value>(&self.block, method, args)
            .await
            .map(drop)
    }

    async fn tell(&self, update: Update) {
        if let Some(updates) = self.updates.upgrade() {
            // Fails once the window is gone.
            let _ = updates.send(update).await;
        }
    }
}

/// Own the block, taking it from any other client, and size it to the window.
async fn claim(control: &Control, block: &Block, size: &watch::Receiver<Cells>) -> Result<()> {
    let owned = json!({"session_id": block.session, "block_ids": [block.id]});
    control.call::<Value>("session.own_block", owned).await?;

    let (columns, rows) = *size.borrow();
    let size = json!({"columns": columns, "rows": rows});
    control.terminal::<Value>(block, "resize", size).await?;
    Ok(())
}

/// The window is gone.
struct Dropped;

struct Link {
    server: Server,
    block: Block,
    size: watch::Receiver<Cells>,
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
                    // TODO: a tab that moves to another session closes its blocks here too.
                    // `rextile pane` follows them.
                    Next::BlockClosed => return self.tell(Update::Closed).await,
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
                    Err(err) if err.is::<Refusal>() => return self.tell(Update::Closed).await,
                    Err(_) => {
                        self.retry_at = Instant::now() + self.delay;
                        self.delay = (self.delay * 2).min(LONGEST_RETRY);
                    }
                },
                () = updates.closed() => return Err(Dropped),
            }
        }
    }

    async fn tell(&self, update: Update) -> Result<(), Dropped> {
        self.updates.send(update).await.map_err(|_| Dropped)
    }

    // TODO: act on events, such as `rex open` in this block, as `rextile pane` does.
    async fn signal(&mut self, signal: Signal) -> Result<(), Dropped> {
        match signal {
            Signal::Up(control) => {
                // If it fails, opening the stream says why.
                let _ = self.attach(&control).await;
                self.control.send_replace(Some(control));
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
            Signal::Event(_) | Signal::Unreachable(_) => {}
        }
        Ok(())
    }

    async fn attach(&self, control: &Control) -> Result<()> {
        let session = json!({"session_id": self.block.session});
        control.call::<Value>("session.attach", session).await?;
        claim(control, &self.block, &self.size).await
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

/// The stream's next message; never, without a stream.
async fn read(stream: &mut Option<Stream>) -> Next {
    match stream {
        Some(stream) => stream.next().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use rex_fake::{Answer, PATIENCE, Play, fake_rex_streaming, scratch};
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
        let calls = Calls::default();
        let called = calls.clone();
        let answer = move |method: &str, payload: &Value| {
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
        (follow(Server::parse(&endpoint), block, SIZE), calls)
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
        assert_eq!(next(&mut ends).await, Update::Started { nonce: 0 });
        assert_eq!(next(&mut ends).await, Update::Live(true));
        assert_eq!(next(&mut ends).await, Update::Bytes(b"shown".to_vec()));
        called(&calls, ("resize", json!({"columns": 80, "rows": 24}))).await;

        ends.input.send(Input::Typed("ls\r".into())).unwrap();
        called(&calls, ("write", json!({"data": "ls\r"}))).await;

        ends.size.send_replace((100, 30));
        ends.input.send(Input::Claim).unwrap();
        called(&calls, ("resize", json!({"columns": 100, "rows": 30}))).await;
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
                Update::Live(true) => {}
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(lapses, 1);
    }

    #[tokio::test]
    async fn text_is_pasted_by_rex() {
        let (ends, calls) = linked("term-pastes", |_| Play::Hold(Vec::new()));
        called(&calls, ("resize", json!({"columns": 80, "rows": 24}))).await;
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
                    Update::Bytes(_) => {}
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
        assert_eq!(told, [Upload::Begun, Upload::Done].map(Update::Image));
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

        let mut ends = follow(server, block, SIZE);
        let image: Vec<u8> = (0..200_000u32).map(|at| at as u8).collect();
        let told = paste(&mut ends, &image).await;
        assert_eq!(told, [Upload::Begun, Upload::Done].map(Update::Image));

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
