//! Hyprland: its command and event sockets, its dispatchers and its Lua layout. What the rest of
//! rextile calls a tab's workspace is a special one here, and the names say so only here.
//!
//! Targets Hyprland 0.57, where `dispatch` takes Lua dispatcher expressions only.

mod layout;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedReadHalf;

use crate::model::{Intent, Tree};

const COMMAND_SOCKET: &str = ".socket.sock";
const EVENT_SOCKET: &str = ".socket2.sock";
const OK: &str = "ok";
const SPECIAL_PREFIX: &str = "special:";
const EVENT_SEPARATOR: &str = ">>";
/// Tries per command-socket request.
const ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(100);

/// The running Hyprland instance's sockets.
#[derive(Clone, Debug)]
pub struct Hypr {
    dir: PathBuf,
}

/// A window on the screen or in a tab.
#[derive(Clone, Debug)]
pub struct Placed {
    pub address: String,
    pub class: String,
    /// The hidden workspace it sits in, by name; `None` on one the user sees as usual.
    pub hidden: Option<String>,
}

/// A window, as `clients` lists it.
#[derive(Deserialize)]
struct Client {
    address: String,
    class: String,
    workspace: WorkspaceRef,
}

#[derive(Debug, Deserialize)]
struct WorkspaceRef {
    name: String,
}

#[derive(Debug, Deserialize)]
struct Monitor {
    name: String,
    focused: bool,
    #[serde(rename = "specialWorkspace")]
    special: WorkspaceRef,
}

/// The events the daemon acts on; others are `Other`.
#[derive(Debug, PartialEq)]
pub enum Event {
    WindowOpened {
        address: String,
        class: String,
    },
    WindowClosed {
        address: String,
    },
    WindowMoved {
        address: String,
    },
    /// A window gained focus.
    WindowFocused {
        class: String,
    },
    /// A hidden workspace was shown, by name; `None` when one was hidden.
    TabShown(Option<String>),
    /// The user moved, swapped or resized windows of a tab.
    Arranged(Intent),
    /// The config was read again, which drops what [`Hypr::install`] loaded.
    ConfigReloaded,
    Other,
}

impl Hypr {
    pub fn from_env() -> Result<Self> {
        let runtime = std::env::var("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
        let hypr = PathBuf::from(runtime).join("hypr");
        // A systemd service can start before Hyprland's environment is imported.
        let instance = match std::env::var("HYPRLAND_INSTANCE_SIGNATURE") {
            Ok(instance) => instance,
            Err(_) => running(&hypr)?,
        };
        Ok(Self {
            dir: hypr.join(instance),
        })
    }

    /// The instance whose sockets are in `dir`.
    #[cfg(test)]
    pub fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// One request on its own connection: Hyprland serves the command socket synchronously.
    /// Under load it may drop a connection with the request unread; that one is sent again.
    async fn request(&self, command: &str) -> Result<String> {
        let mut attempt = 1;
        loop {
            match self.send(command).await {
                Err(err) if attempt < ATTEMPTS && is_reset(&err) => {
                    attempt += 1;
                    tokio::time::sleep(RETRY_DELAY).await;
                }
                answer => return answer,
            }
        }
    }

    async fn send(&self, command: &str) -> Result<String> {
        let path = self.dir.join(COMMAND_SOCKET);
        let mut socket = UnixStream::connect(&path)
            .await
            .with_context(|| format!("connecting to {}", path.display()))?;
        socket.write_all(command.as_bytes()).await?;

        let mut answer = String::new();
        socket.read_to_string(&mut answer).await?;
        Ok(answer)
    }

    async fn dispatch(&self, dispatcher: &str) -> Result<()> {
        let answer = self.request(&format!("/dispatch {dispatcher}")).await?;
        if answer.trim() != OK {
            bail!("dispatch {dispatcher}: {}", answer.trim());
        }
        Ok(())
    }

    /// Run Lua in Hyprland's config state.
    async fn eval(&self, code: &str) -> Result<()> {
        let answer = self.request(&format!("/eval {code}")).await?;
        if answer.trim() != OK {
            bail!("eval {code}: {}", answer.trim());
        }
        Ok(())
    }

    /// Load the layout that [`Self::arrange`] feeds, which knows no tab yet.
    pub async fn install(&self) -> Result<()> {
        self.eval(&layout::install()?)
            .await
            .context("loading the Lua layout; Hyprland 0.57 with a Lua config is needed")?;
        eprintln!("rextile: loaded the Lua layout");
        Ok(())
    }

    /// Lay a tab's windows out as its tree has them; without a tree, forget the tab.
    pub async fn arrange(&self, tab: &str, tree: Option<&Tree>) -> Result<()> {
        self.eval(&layout::set(&special(tab), tree)).await
    }

    /// Run `command` through the shell, as a key binding would.
    pub async fn run(&self, command: &str) -> Result<()> {
        self.dispatch(&exec(command)).await
    }

    /// Run `command` through the shell, its window in `tab`, without moving focus.
    pub async fn spawn(&self, command: &str, tab: &str) -> Result<()> {
        self.dispatch(&exec_silent(command, tab)).await
    }

    /// Show a tab on the focused monitor, or focus the one that shows it.
    pub async fn show(&self, tab: &str) -> Result<()> {
        match self.showing(tab).await? {
            None => self.dispatch(&toggle_special(tab)).await,
            Some(monitor) if monitor.focused => Ok(()),
            Some(monitor) => self.dispatch(&focus_monitor(&monitor.name)).await,
        }
    }

    /// Hide a tab, on whichever monitor shows it, leaving focus on another be.
    pub async fn hide(&self, tab: &str) -> Result<()> {
        match self.showing(tab).await? {
            None => Ok(()),
            Some(monitor) if monitor.focused => self.dispatch(&toggle_special(tab)).await,
            Some(monitor) => self.eval(&clear_special(&monitor.name)).await,
        }
    }

    /// The monitor that shows a tab.
    async fn showing(&self, tab: &str) -> Result<Option<Monitor>> {
        let mut monitors = self.monitors().await?.into_iter();
        Ok(monitors.find(|m| special_name(&m.special.name).as_deref() == Some(tab)))
    }

    /// Move a window to a tab, without moving focus.
    pub async fn move_to(&self, address: &str, tab: &str) -> Result<()> {
        self.dispatch(&move_silent(address, tab)).await
    }

    pub async fn close(&self, address: &str) -> Result<()> {
        self.dispatch(&close(address)).await
    }

    pub async fn windows(&self) -> Result<Vec<Placed>> {
        let answer = self.request("j/clients").await?;
        let clients: Vec<Client> = serde_json::from_str(&answer).context("reading clients")?;
        let placed = clients.into_iter().map(|client| Placed {
            address: client.address,
            class: client.class,
            hidden: special_name(&client.workspace.name),
        });
        Ok(placed.collect())
    }

    /// The focused window's class; `None` without a focused window.
    pub async fn focused(&self) -> Result<Option<String>> {
        #[derive(Deserialize)]
        struct Active {
            class: Option<String>,
        }

        let answer = self.request("j/activewindow").await?;
        let active: Active = serde_json::from_str(&answer).context("reading the active window")?;
        Ok(active.class)
    }

    /// The tabs shown on any monitor.
    pub async fn shown_tabs(&self) -> Result<BTreeSet<String>> {
        let monitors = self.monitors().await?;
        Ok(monitors
            .iter()
            .filter_map(|m| special_name(&m.special.name))
            .collect())
    }

    async fn monitors(&self) -> Result<Vec<Monitor>> {
        let answer = self.request("j/monitors").await?;
        serde_json::from_str(&answer).context("reading monitors")
    }

    pub async fn events(&self) -> Result<Events> {
        let path = self.dir.join(EVENT_SOCKET);
        let socket = UnixStream::connect(&path)
            .await
            .with_context(|| format!("connecting to {}", path.display()))?;
        let (read, _) = socket.into_split();
        Ok(Events::new(read))
    }
}

pub struct Events<R = OwnedReadHalf>(BufReader<R>);

impl<R: AsyncRead + Unpin> Events<R> {
    pub fn new(read: R) -> Self {
        Self(BufReader::new(read))
    }

    /// The next event; `None` when Hyprland closes the socket. Hyprland cuts long event data at
    /// a byte count, which can split a character: what is cut reads as U+FFFD.
    pub async fn next(&mut self) -> Result<Option<Event>> {
        let mut line = Vec::new();
        if self.0.read_until(b'\n', &mut line).await? == 0 {
            return Ok(None);
        }
        let line = String::from_utf8_lossy(&line);
        Ok(Some(Event::parse(line.trim_end_matches('\n'))))
    }
}

impl Event {
    pub fn parse(line: &str) -> Self {
        let Some((name, args)) = line.split_once(EVENT_SEPARATOR) else {
            return Event::Other;
        };
        let mut fields = args.split(',');
        let mut field = || fields.next().unwrap_or("").to_string();

        match name {
            "openwindow" => {
                let address = address(&field());
                let _workspace = field();
                Event::WindowOpened {
                    address,
                    class: field(),
                }
            }
            "closewindow" => Event::WindowClosed {
                address: address(&field()),
            },
            "movewindowv2" => Event::WindowMoved {
                address: address(&field()),
            },
            "activewindow" => Event::WindowFocused { class: field() },
            "activespecial" => Event::TabShown(special_name(&field())),
            "custom" => layout::parse(args).map_or(Event::Other, Event::Arranged),
            "configreloaded" => Event::ConfigReloaded,
            _ => Event::Other,
        }
    }
}

/// The peer closed with our request unread, so it never ran.
fn is_reset(err: &anyhow::Error) -> bool {
    err.downcast_ref::<std::io::Error>()
        .is_some_and(|io| io.kind() == std::io::ErrorKind::ConnectionReset)
}

/// Events give addresses without the `0x` that `clients` and selectors use.
fn address(raw: &str) -> String {
    format!("0x{raw}")
}

fn special_name(workspace: &str) -> Option<String> {
    workspace
        .strip_prefix(SPECIAL_PREFIX)
        .filter(|name| !name.is_empty())
        .map(str::to_string)
}

/// The workspace name `clients` reports for a special workspace.
fn special(name: &str) -> String {
    format!("{SPECIAL_PREFIX}{name}")
}

fn exec(command: &str) -> String {
    format!("hl.dsp.exec_cmd({})", lua_string(command))
}

fn exec_silent(command: &str, workspace: &str) -> String {
    let rule = lua_string(&format!("{} silent", special(workspace)));
    format!(
        "hl.dsp.exec_cmd({}, {{ workspace = {rule} }})",
        lua_string(command)
    )
}

fn toggle_special(name: &str) -> String {
    format!("hl.dsp.workspace.toggle_special({})", lua_string(name))
}

fn focus_monitor(name: &str) -> String {
    format!("hl.dsp.focus({{ monitor = {} }})", lua_string(name))
}

/// Lua that hides a monitor's special workspace. A toggle acts on the focused monitor only, and
/// would move the workspace there.
fn clear_special(monitor: &str) -> String {
    let monitor = lua_string(monitor);
    format!("hl.get_monitor({monitor}):set_special_workspace(nil)")
}

fn close(address: &str) -> String {
    format!("hl.dsp.window.close({{ window = {} }})", window(address))
}

fn move_silent(address: &str, workspace: &str) -> String {
    let workspace = lua_string(&special(workspace));
    format!(
        "hl.dsp.window.move({{ workspace = {workspace}, follow = false, window = {} }})",
        window(address)
    )
}

fn window(address: &str) -> String {
    lua_string(&format!("address:{address}"))
}

/// A Lua string literal that reads back as `text`.
fn lua_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            // Three digits, so a digit after it isn't read into the escape.
            '\0' => out.push_str("\\000"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The newest Hyprland instance in `hypr` whose command socket answers.
fn running(hypr: &Path) -> Result<String> {
    let entries = std::fs::read_dir(hypr).with_context(|| {
        format!(
            "no Hyprland instances in {}; is Hyprland running?",
            hypr.display()
        )
    })?;

    let mut live = Vec::new();
    for entry in entries.flatten() {
        if std::os::unix::net::UnixStream::connect(entry.path().join(COMMAND_SOCKET)).is_err() {
            continue;
        }
        let modified = entry.metadata().and_then(|meta| meta.modified()).ok();
        live.push((modified, entry.file_name().to_string_lossy().into_owned()));
    }

    live.into_iter()
        .max()
        .map(|(_, instance)| instance)
        .with_context(|| format!("no running Hyprland in {}", hypr.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_window_events() {
        assert_eq!(
            Event::parse("openwindow>>55e6de562440,1,dev.rextile.probe1,Ghostty"),
            Event::WindowOpened {
                address: "0x55e6de562440".into(),
                class: "dev.rextile.probe1".into()
            }
        );
        assert_eq!(
            Event::parse("closewindow>>55e6de562440"),
            Event::WindowClosed {
                address: "0x55e6de562440".into()
            }
        );
        assert_eq!(
            Event::parse("movewindowv2>>55e6de562440,-98,special:rexA"),
            Event::WindowMoved {
                address: "0x55e6de562440".into()
            }
        );
    }

    #[test]
    fn parses_focus_by_class() {
        assert_eq!(
            Event::parse("activewindow>>dev.rextile.b1,fish, in ~"),
            Event::WindowFocused {
                class: "dev.rextile.b1".into()
            }
        );
    }

    #[test]
    fn parses_special_shown_and_hidden() {
        assert_eq!(
            Event::parse("activespecial>>special:rexA,WAYLAND-1"),
            Event::TabShown(Some("rexA".into()))
        );
        assert_eq!(
            Event::parse("activespecial>>,WAYLAND-1"),
            Event::TabShown(None)
        );
    }

    /// As the probe VM saw them.
    #[test]
    fn parses_custom_events_and_reloads() {
        assert_eq!(
            Event::parse("custom>>rextile>>swap dev.rextile.ba dev.rextile.bb"),
            Event::Arranged(Intent::Swap {
                block: "block:a".into(),
                other: "block:b".into(),
            })
        );
        assert_eq!(Event::parse("custom>>rextile>>pong B,C"), Event::Other);
        assert_eq!(Event::parse("configreloaded>>"), Event::ConfigReloaded);
    }

    #[test]
    fn other_lines_are_other() {
        assert_eq!(Event::parse("workspace>>2"), Event::Other);
        assert_eq!(Event::parse("garbage"), Event::Other);
        assert_eq!(Event::parse(""), Event::Other);
    }

    #[test]
    fn builds_dispatchers() {
        assert_eq!(
            exec_silent("ghostty -e x", "rex-a"),
            r#"hl.dsp.exec_cmd("ghostty -e x", { workspace = "special:rex-a silent" })"#
        );
        assert_eq!(
            toggle_special("rex-a"),
            r#"hl.dsp.workspace.toggle_special("rex-a")"#
        );
        assert_eq!(
            focus_monitor("DP-1"),
            r#"hl.dsp.focus({ monitor = "DP-1" })"#
        );
        assert_eq!(
            clear_special("DP-1"),
            r#"hl.get_monitor("DP-1"):set_special_workspace(nil)"#
        );
        assert_eq!(
            close("0x55e6"),
            r#"hl.dsp.window.close({ window = "address:0x55e6" })"#
        );
        assert_eq!(
            move_silent("0x55e6", "rex-a"),
            r#"hl.dsp.window.move({ workspace = "special:rex-a", follow = false, window = "address:0x55e6" })"#
        );
    }

    /// Without HYPRLAND_INSTANCE_SIGNATURE, the instance whose socket answers; a newer one
    /// left behind by a crashed Hyprland doesn't.
    #[test]
    fn finds_the_running_instance() {
        let hypr = std::env::temp_dir().join(format!("rextile-instances-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&hypr);
        let live = hypr.join("live");
        let stale = hypr.join("stale");
        std::fs::create_dir_all(&live).unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(live.join(COMMAND_SOCKET)).unwrap();
        std::fs::create_dir_all(&stale).unwrap();
        drop(std::os::unix::net::UnixListener::bind(stale.join(COMMAND_SOCKET)).unwrap());

        assert_eq!(running(&hypr).unwrap(), "live");

        std::fs::remove_dir_all(&hypr).unwrap();
        assert!(running(&hypr).is_err());
    }

    /// A request Hyprland dropped unread, as it does under load, is sent again.
    #[tokio::test]
    async fn retries_a_request_dropped_unread() {
        let dir = std::env::temp_dir().join(format!("rextile-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(COMMAND_SOCKET);
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).unwrap();

        let server = tokio::spawn(async move {
            // Closing with the request unread resets the connection.
            let (dropped, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            drop(dropped);

            let (mut answered, _) = listener.accept().await.unwrap();
            let mut request = vec![0; 64];
            let read = answered.read(&mut request).await.unwrap();
            assert_eq!(&request[..read], b"/dispatch x");
            answered.write_all(OK.as_bytes()).await.unwrap();
        });

        let hypr = Hypr { dir: dir.clone() };
        hypr.dispatch("x").await.unwrap();
        server.await.unwrap();
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Hyprland cuts an event's data at a byte count, which can split a character.
    #[hegel::test]
    fn reads_events_cut_at_any_byte(tc: hegel::TestCase) {
        use hegel::generators::{integers, text, vecs};

        let titles: Vec<String> = tc.draw(vecs(text()).max_size(8));
        let mut raw = Vec::new();
        for title in &titles {
            let mut line = format!("activewindow>>dev.rextile.b1,{title}").into_bytes();
            let cut = tc.draw(integers::<usize>().max_value(line.len()));
            line.truncate(cut);
            line.retain(|b| *b != b'\n');
            raw.extend(line);
            raw.push(b'\n');
        }

        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let read = runtime.block_on(async {
            let mut events = Events::new(raw.as_slice());
            let mut read = 0;
            while events.next().await.expect("no error").is_some() {
                read += 1;
            }
            read
        });
        assert_eq!(read, titles.len());
    }

    /// Lua reads the literal back as the original text.
    #[hegel::test]
    fn lua_string_round_trips(tc: hegel::TestCase) {
        let text: String = tc.draw(hegel::generators::text());
        let literal = lua_string(&text);

        let lua = mlua::Lua::new();
        let read: mlua::String = lua.load(format!("return {literal}")).eval().unwrap();
        assert_eq!(read.as_bytes().as_ref(), text.as_bytes(), "{literal}");
    }
}
