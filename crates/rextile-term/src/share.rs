//! One process for all windows: the first to start opens those of the ones after it.

use std::{
    fs::File,
    io::{BufRead, BufReader, ErrorKind, Write},
    os::unix::{
        fs::MetadataExt,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    thread::sleep,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use serde::{Serialize, de::DeserializeOwned};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt},
    sync::{mpsc, oneshot},
};

/// How long the first may take to open a window. One that hangs mustn't keep others from opening.
pub const PATIENCE: Duration = Duration::from_secs(5);
/// Between tries while the first is quitting.
const RETRY: Duration = Duration::from_millis(20);
const ATTEMPTS: usize = 50;

/// Who opens a window.
#[derive(Debug)]
pub enum Turn {
    /// This process, and those that ask on the socket.
    First(UnixListener),
    /// This process, only its own: the first doesn't answer.
    Alone,
    /// The first has.
    Done,
}

/// A window someone asks for, and where to say how it went. Dropping that has them ask again.
pub struct Asked<T> {
    pub window: T,
    pub answer: oneshot::Sender<Answer>,
}

/// Whether the window opened, or why not.
type Answer = Result<(), String>;

/// This build's socket on this display: an update's windows get a process of their own.
pub fn socket() -> Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
    let display = std::env::var("WAYLAND_DISPLAY").unwrap_or_default();
    // The first holds its file, so no other gets its number meanwhile.
    let exe = File::open("/proc/self/exe")?.metadata()?;
    let name = format!(
        "rextile-term-{}-{}-{}.sock",
        display.replace('/', "-"),
        exe.dev(),
        exe.ino()
    );
    Ok(PathBuf::from(runtime).join(name))
}

/// Have the first process open `window`, or be it.
pub fn enter(socket: &Path, window: &impl Serialize, patience: Duration) -> Result<Turn> {
    for _ in 0..ATTEMPTS {
        let mut first = match find(socket)? {
            Found::Nobody(listener) => return Ok(Turn::First(listener)),
            Found::First(stream) => stream,
        };
        match ask(&mut first, window, patience) {
            Ok(Some(Ok(()))) => return Ok(Turn::Done),
            Ok(Some(Err(why))) => bail!("{why}"),
            Err(err) if is_late(&err) => return Ok(Turn::Alone),
            // It is quitting.
            Ok(None) | Err(_) => sleep(RETRY),
        }
    }
    Ok(Turn::Alone)
}

enum Found {
    First(UnixStream),
    Nobody(UnixListener),
}

fn find(socket: &Path) -> Result<Found> {
    // Of those that start at once, one is first.
    let lock = File::create(socket.with_extension("lock")).context("creating the lock")?;
    lock.lock()?;

    match UnixStream::connect(socket) {
        Ok(stream) => return Ok(Found::First(stream)),
        Err(err) if err.kind() == ErrorKind::NotFound => {}
        // Left by one that quit.
        Err(err) if err.kind() == ErrorKind::ConnectionRefused => std::fs::remove_file(socket)?,
        Err(err) => return Err(err).context("reaching the first rextile-term"),
    }
    let listener = UnixListener::bind(socket).context("listening for other windows")?;
    Ok(Found::Nobody(listener))
}

/// `None` if it closes without an answer.
fn ask(
    first: &mut UnixStream,
    window: &impl Serialize,
    patience: Duration,
) -> std::io::Result<Option<Answer>> {
    first.set_read_timeout(Some(patience))?;
    first.write_all(&line(window)?)?;

    let mut answer = String::new();
    BufReader::new(first).read_line(&mut answer)?;
    Ok(serde_json::from_str(&answer).ok())
}

fn is_late(err: &std::io::Error) -> bool {
    matches!(err.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

/// The windows other processes ask for. Needs a Tokio runtime.
pub fn listen<T>(listener: UnixListener) -> Result<mpsc::UnboundedReceiver<Asked<T>>>
where
    T: DeserializeOwned + Send + 'static,
{
    listener.set_nonblocking(true)?;
    let listener = tokio::net::UnixListener::from_std(listener)?;
    let (asked, windows) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        loop {
            match listener.accept().await {
                Ok((stream, _)) => {
                    let asked = asked.clone();
                    tokio::spawn(async move {
                        if let Err(err) = serve(stream, asked).await {
                            eprintln!("rextile-term: asked for a window: {err:#}");
                        }
                    });
                }
                // Such as too many open files, which may pass.
                Err(err) => {
                    eprintln!("rextile-term: listening: {err}");
                    tokio::time::sleep(RETRY).await;
                }
            }
        }
    });
    Ok(windows)
}

async fn serve<T: DeserializeOwned>(
    stream: tokio::net::UnixStream,
    asked: mpsc::UnboundedSender<Asked<T>>,
) -> Result<()> {
    let mut stream = tokio::io::BufReader::new(stream);
    let mut request = String::new();
    stream.read_line(&mut request).await?;

    let window = serde_json::from_str(&request)?;
    let (answer, answered) = oneshot::channel();
    let _ = asked.send(Asked { window, answer });
    let Ok(answer) = answered.await else {
        return Ok(());
    };
    stream.write_all(&line(&answer)?).await?;
    Ok(())
}

fn line(value: &impl Serialize) -> serde_json::Result<Vec<u8>> {
    let mut line = serde_json::to_vec(value)?;
    line.push(b'\n');
    Ok(line)
}

#[cfg(test)]
mod tests {
    use std::sync::Barrier;

    use hegel::generators::integers;
    use rex_fake::scratch;

    use super::*;

    const LATE: Duration = Duration::from_millis(100);

    /// The first process, which answers each window with `answer`; `None` hangs up.
    fn first(socket: &Path, answer: fn(u32) -> Option<Answer>) -> tokio::runtime::Runtime {
        let Turn::First(listener) = enter(socket, &0, PATIENCE).unwrap() else {
            panic!("another is first");
        };
        serve_all(listener, answer)
    }

    fn serve_all(
        listener: UnixListener,
        answer: fn(u32) -> Option<Answer>,
    ) -> tokio::runtime::Runtime {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.spawn(async move {
            let mut windows = listen::<u32>(listener).unwrap();
            while let Some(asked) = windows.recv().await {
                if let Some(answer) = answer(asked.window) {
                    let _ = asked.answer.send(answer);
                }
            }
        });
        runtime
    }

    #[test]
    fn the_first_opens_the_windows_of_the_others() {
        let socket = scratch("share-first").join("s.sock");
        let _first = first(&socket, |window| {
            Some(if window == 1 {
                Ok(())
            } else {
                Err("no such pane".into())
            })
        });

        assert!(matches!(enter(&socket, &1, PATIENCE).unwrap(), Turn::Done));
        let refused = enter(&socket, &2, PATIENCE).unwrap_err();
        assert_eq!(refused.to_string(), "no such pane");
    }

    #[test]
    fn the_next_is_first_once_the_first_has_quit() {
        let socket = scratch("share-quit").join("s.sock");
        drop(first(&socket, |_| Some(Ok(()))));

        assert!(matches!(
            enter(&socket, &1, PATIENCE).unwrap(),
            Turn::First(_)
        ));
    }

    /// It hangs up on those that ask while it quits.
    #[test]
    fn one_that_asks_while_the_first_quits_is_first_after_it() {
        let socket = scratch("share-quitting").join("s.sock");
        let quitting = first(&socket, |_| None);
        std::thread::spawn(move || {
            sleep(LATE);
            drop(quitting);
        });

        assert!(matches!(
            enter(&socket, &1, PATIENCE).unwrap(),
            Turn::First(_)
        ));
    }

    #[test]
    fn one_whose_first_hangs_opens_alone() {
        let socket = scratch("share-hangs").join("s.sock");
        let _hung = enter(&socket, &0, PATIENCE).unwrap();

        assert!(matches!(enter(&socket, &1, LATE).unwrap(), Turn::Alone));
    }

    #[hegel::test(test_cases = 20)]
    fn of_those_that_start_at_once_one_is_first(tc: hegel::TestCase) {
        let count = tc.draw(integers::<u32>().min_value(2).max_value(12));
        let dir = scratch("share-race");
        let socket = dir.join("s.sock");
        let start = Barrier::new(count as usize);

        let firsts: Vec<_> = std::thread::scope(|scope| {
            let started: Vec<_> = (0..count)
                .map(|window| {
                    let (socket, start) = (&socket, &start);
                    scope.spawn(move || {
                        start.wait();
                        match enter(socket, &window, PATIENCE).unwrap() {
                            Turn::First(listener) => Some(serve_all(listener, |_| Some(Ok(())))),
                            Turn::Done => None,
                            Turn::Alone => panic!("the first answers"),
                        }
                    })
                })
                .collect();
            let ended = started.into_iter().map(|one| one.join().unwrap());
            ended.flatten().collect()
        });
        assert_eq!(firsts.len(), 1);
    }
}
