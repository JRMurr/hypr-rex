//! Every Hyprland call: the command socket, the event socket and the Lua dispatchers.
//!
//! Targets Hyprland 0.57, where `dispatch` takes Lua dispatcher expressions only.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedReadHalf;

use crate::model::Side;

const COMMAND_SOCKET: &str = ".socket.sock";
const EVENT_SOCKET: &str = ".socket2.sock";
const OK: &str = "ok";
const SPECIAL_PREFIX: &str = "special:";
const EVENT_SEPARATOR: &str = ">>";
const MIN_SPLIT_RATIO: f64 = 0.1;
/// Tries per command-socket request.
const ATTEMPTS: u32 = 3;
const RETRY_DELAY: Duration = Duration::from_millis(100);
const MAX_SPLIT_RATIO: f64 = 1.9;

/// The running Hyprland instance's sockets.
#[derive(Clone, Debug)]
pub struct Hypr {
    dir: PathBuf,
}

/// A window, as `clients` lists it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Client {
    pub address: String,
    pub class: String,
    pub workspace: WorkspaceRef,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct WorkspaceRef {
    pub name: String,
}

#[derive(Debug, Deserialize)]
struct Monitor {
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
    /// A special workspace was shown, by name without `special:`; `None` when one was hidden.
    SpecialShown(Option<String>),
    /// `hl.dsp.event`'s data, as sent.
    Custom(String),
    /// The config was read again, which drops what `eval` loaded.
    ConfigReloaded,
    Other,
}

impl Hypr {
    pub fn from_env() -> Result<Self> {
        let runtime = std::env::var("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
        let instance = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")
            .context("HYPRLAND_INSTANCE_SIGNATURE is not set; is Hyprland running?")?;
        Ok(Self {
            dir: PathBuf::from(runtime).join("hypr").join(instance),
        })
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

    pub async fn dispatch(&self, dispatcher: &str) -> Result<()> {
        let answer = self.request(&format!("/dispatch {dispatcher}")).await?;
        if answer.trim() != OK {
            bail!("dispatch {dispatcher}: {}", answer.trim());
        }
        Ok(())
    }

    /// Run Lua in Hyprland's config state.
    pub async fn eval(&self, code: &str) -> Result<()> {
        let answer = self.request(&format!("/eval {code}")).await?;
        if answer.trim() != OK {
            bail!("eval {code}: {}", answer.trim());
        }
        Ok(())
    }

    pub async fn clients(&self) -> Result<Vec<Client>> {
        let answer = self.request("j/clients").await?;
        serde_json::from_str(&answer).context("reading clients")
    }

    /// The special workspace shown on the focused monitor, by name without `special:`.
    pub async fn shown_special(&self) -> Result<Option<String>> {
        let answer = self.request("j/monitors").await?;
        let monitors: Vec<Monitor> = serde_json::from_str(&answer).context("reading monitors")?;
        let focused = monitors.into_iter().find(|m| m.focused);
        Ok(focused.and_then(|m| special_name(&m.special.name)))
    }

    pub async fn events(&self) -> Result<Events> {
        let path = self.dir.join(EVENT_SOCKET);
        let socket = UnixStream::connect(&path)
            .await
            .with_context(|| format!("connecting to {}", path.display()))?;
        let (read, _) = socket.into_split();
        Ok(Events(BufReader::new(read).lines()))
    }
}

pub struct Events(Lines<BufReader<OwnedReadHalf>>);

impl Events {
    /// The next event; `None` when Hyprland closes the socket.
    pub async fn next(&mut self) -> Result<Option<Event>> {
        Ok(self.0.next_line().await?.map(|line| Event::parse(&line)))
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
            "activespecial" => Event::SpecialShown(special_name(&field())),
            "custom" => Event::Custom(args.to_string()),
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
pub fn special(name: &str) -> String {
    format!("{SPECIAL_PREFIX}{name}")
}

/// Run `command` through the shell in a hidden special workspace, without moving focus.
pub fn exec_silent(command: &str, workspace: &str) -> String {
    let rule = lua_string(&format!("{} silent", special(workspace)));
    format!(
        "hl.dsp.exec_cmd({}, {{ workspace = {rule} }})",
        lua_string(command)
    )
}

pub fn toggle_special(name: &str) -> String {
    format!("hl.dsp.workspace.toggle_special({})", lua_string(name))
}

/// Focus a window, showing its workspace if hidden.
pub fn focus(address: &str) -> String {
    format!("hl.dsp.focus({{ window = {} }})", window(address))
}

/// Dwindle: open the next window on `side` of the focused one.
pub fn preselect(side: Side) -> String {
    let side = match side {
        Side::Left => "l",
        Side::Right => "r",
        Side::Up => "u",
        Side::Down => "d",
    };
    format!("hl.dsp.layout(\"preselect {side}\")")
}

/// Dwindle: give the focused window's split `share` to its left or top side. Dwindle's ratio
/// runs 0.1 to 1.9 with 1.0 even, and the first side gets half of it.
pub fn split_ratio(share: f64) -> String {
    let ratio = (share * 2.0).clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
    format!("hl.dsp.layout(\"splitratio {ratio} exact\")")
}

pub fn close(address: &str) -> String {
    format!("hl.dsp.window.close({{ window = {} }})", window(address))
}

pub fn move_silent(address: &str, workspace: &str) -> String {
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
pub fn lua_string(text: &str) -> String {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_window_events() {
        assert_eq!(
            Event::parse("openwindow>>55e6de562440,1,dev.hyprrex.probe1,Ghostty"),
            Event::WindowOpened {
                address: "0x55e6de562440".into(),
                class: "dev.hyprrex.probe1".into()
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
    fn parses_special_shown_and_hidden() {
        assert_eq!(
            Event::parse("activespecial>>special:rexA,WAYLAND-1"),
            Event::SpecialShown(Some("rexA".into()))
        );
        assert_eq!(
            Event::parse("activespecial>>,WAYLAND-1"),
            Event::SpecialShown(None)
        );
    }

    /// As the probe VM saw them, commas and `>>` in the data kept.
    #[test]
    fn parses_custom_events_and_reloads() {
        assert_eq!(
            Event::parse("custom>>hyprrex>>pong B,C"),
            Event::Custom("hyprrex>>pong B,C".into())
        );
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
            close("0x55e6"),
            r#"hl.dsp.window.close({ window = "address:0x55e6" })"#
        );
        assert_eq!(
            focus("0x55e6"),
            r#"hl.dsp.focus({ window = "address:0x55e6" })"#
        );
        assert_eq!(preselect(Side::Up), r#"hl.dsp.layout("preselect u")"#);
        assert_eq!(preselect(Side::Right), r#"hl.dsp.layout("preselect r")"#);
        assert_eq!(split_ratio(0.3), r#"hl.dsp.layout("splitratio 0.6 exact")"#);
        assert_eq!(
            move_silent("0x55e6", "rex-a"),
            r#"hl.dsp.window.move({ workspace = "special:rex-a", follow = false, window = "address:0x55e6" })"#
        );
    }

    /// A request Hyprland dropped unread, as it does under load, is sent again.
    #[tokio::test]
    async fn retries_a_request_dropped_unread() {
        let dir = std::env::temp_dir().join(format!("hypr-rex-test-{}", std::process::id()));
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
