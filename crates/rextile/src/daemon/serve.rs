//! The CLI's requests: list, show and hide tabs, and create or kill sessions and tabs.

use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::net::UnixStream;
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::watch;

use super::Daemon;
use super::arrange::{AFTER, BEFORE, direction_name};
use super::ipc::{NewSession, Rename, Reply, Request, Side};
use crate::hypr;
use crate::listing::{BlockEntry, HostEntry, Listing, Notice, SessionEntry, TabEntry, tab_name};
use crate::model::{Direction, LOCAL, Session, Window, class_block, workspace};
use crate::status::Status;

const SHELL_FLAVOR: &str = "com.superlogical.terminal.shell";
/// How long a CLI client may take to send its request.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

/// What a show request does to a tab.
#[derive(Clone, Copy)]
enum Visibility {
    Shown,
    Hidden,
    /// Shown if hidden, hidden if shown.
    Flipped,
}

/// A window Rex created.
#[derive(serde::Deserialize)]
struct NewWindow {
    window_id: Option<String>,
}

/// The layout of a new tab: one shell, on `host` if given, else on the server.
fn shell(host: Option<&str>) -> Value {
    let mut block = json!({"flavor": SHELL_FLAVOR});
    if let Some(host) = host {
        block["host"] = json!(host);
    }
    json!({"block": block})
}

async fn answer(client: &mut OwnedWriteHalf, result: Result<Value>) -> Result<()> {
    let reply = match result {
        Ok(value) => Reply::Ok(value),
        Err(err) => Reply::Error(format!("{err:#}")),
    };
    let line = serde_json::to_string(&reply)? + "\n";
    client.write_all(line.as_bytes()).await?;
    Ok(())
}

/// Write the state now and at each change, until the client leaves. A slow one skips to the
/// newest.
async fn stream_state(
    mut state: watch::Receiver<String>,
    mut requests: Lines<BufReader<OwnedReadHalf>>,
    mut client: OwnedWriteHalf,
) {
    loop {
        let line = state.borrow_and_update().clone() + "\n";
        if client.write_all(line.as_bytes()).await.is_err() {
            return;
        }
        tokio::select! {
            changed = state.changed() => if changed.is_err() { return },
            // It has nothing more to ask: this is it hanging up.
            _ = requests.next_line() => return,
        }
    }
}

impl Daemon {
    pub(super) async fn serve(&mut self, stream: UnixStream) -> Result<()> {
        let (read, mut write) = stream.into_split();
        let mut lines = BufReader::new(read).lines();
        let line = tokio::time::timeout(REQUEST_TIMEOUT, lines.next_line())
            .await
            .context("timed out")??
            .context("no request")?;

        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(Request::Subscribe) => {
                tokio::spawn(stream_state(self.state.subscribe(), lines, write));
                return Ok(());
            }
            // Forwarding and copying take a while: the daemon goes on meanwhile.
            Ok(Request::Open(open)) => {
                let opening = self.opening(open);
                tokio::spawn(async move {
                    let opened = async { opening?.run().await }.await;
                    answer(&mut write, opened.map(|()| Value::Null)).await
                });
                return Ok(());
            }
            Ok(request) => self.handle(request).await,
            Err(err) => Err(anyhow!("bad request: {err}")),
        };
        answer(&mut write, reply).await
    }

    async fn handle(&mut self, request: Request) -> Result<Value> {
        match request {
            Request::Ls => {
                self.look().await?;
                Ok(self.list())
            }
            Request::Subscribe => unreachable!("serve streams the state"),
            Request::Show(target) => self.set(Some(&target), Visibility::Shown).await,
            Request::Hide(target) => self.set(Some(&target), Visibility::Hidden).await,
            Request::Toggle(target) => self.set(target.as_deref(), Visibility::Flipped).await,
            Request::New(new) => self.create(new).await,
            Request::NewTab(target) => self.new_tab(&target).await,
            Request::Kill(target) => self.kill(&target).await,
            Request::CloseTab(tab) => self.close_tab(&tab).await,
            Request::Rename(rename) => self.rename(rename).await,
            Request::Split(side) => self.split(side).await,
            Request::Close => self.close().await,
            Request::Open(_) => unreachable!("serve opens it apart"),
            Request::Ports => Ok(json!(self.ports().await)),
            Request::Forwards => Ok(json!(self.listed_forwards())),
            Request::AddHost(host) => {
                let host = json!({"host": {"label": host.label, "endpoints": host.endpoints}});
                self.rex(LOCAL)?.call("hosts.put", host).await
            }
            Request::RemoveHost(label) => {
                let id = self
                    .hosts
                    .find(&label)
                    .with_context(|| format!("no host {label}"))?;
                let id = json!({"id": id});
                self.rex(LOCAL)?.call("hosts.remove", id).await
            }
            Request::Unforward(local) => {
                self.forwards.stop(local)?;
                Ok(Value::Null)
            }
        }
    }

    /// Show or hide a target's tab.
    async fn set(&mut self, target: Option<&str>, visibility: Visibility) -> Result<Value> {
        let target = self.target(target)?;
        self.apply(target, visibility).await
    }

    async fn apply(&mut self, target: String, visibility: Visibility) -> Result<Value> {
        let shown = self.hypr.shown_special().await?;
        let visible = shown.as_deref() == Some(target.as_str());

        let show = match visibility {
            Visibility::Shown => true,
            Visibility::Hidden => false,
            Visibility::Flipped => !visible,
        };
        // Before its windows open: Hyprland gives the focus back to the tab on screen when they
        // were started, which would show that one again.
        if show != visible {
            self.hypr.dispatch(&hypr::toggle_special(&target)).await?;
        }
        if show {
            self.last.set(&target);
            self.opened.insert(target.clone());
            self.sync().await?;
        }
        Ok(json!({"workspace": target, "shown": show}))
    }

    /// Create a session with one shell on its host, and show it.
    async fn create(&mut self, new: NewSession) -> Result<Value> {
        #[derive(serde::Deserialize)]
        struct Created {
            session_id: String,
            initial_windows: Vec<NewWindow>,
        }

        let mut params = json!({"initial_windows": [{"layout": shell(None)}]});
        if let Some(label) = new.label {
            params["label"] = json!(label);
        }
        let host = match &new.host {
            None => LOCAL.to_string(),
            Some(name) => self
                .hosts
                .find(name)
                .context(format!("no host {name}"))?
                .into(),
        };
        let rex = self
            .rex(&host)
            .with_context(|| format!("{} is away", self.name(&host)))?;
        let created: Created = rex.call("session.create", params).await?;
        let window = created
            .initial_windows
            .first()
            .and_then(|w| w.window_id.clone())
            .context("session.create returned no window")?;

        self.refresh(&host, &created.session_id).await?;
        self.apply(workspace(&created.session_id, &window), Visibility::Shown)
            .await
    }

    /// Open a tab with one shell in a session, on the host its blocks run on, and show it.
    async fn new_tab(&mut self, target: &str) -> Result<Value> {
        let session = self.session_of(target)?;
        let host = self.sessions[&session].runs_on();
        let layout = shell(host);
        let created: NewWindow = self
            .rex_for(&session)?
            .call(
                "session.new_window",
                json!({"session_id": session, "layout": layout}),
            )
            .await?;
        let window = created
            .window_id
            .context("session.new_window returned no window")?;

        self.refresh(&self.host_of(&session), &session).await?;
        self.apply(workspace(&session, &window), Visibility::Shown)
            .await
    }

    /// Destroy a session; its windows close when Rex reports it gone.
    async fn kill(&mut self, target: &str) -> Result<Value> {
        let session = self.session_of(target)?;
        self.rex_for(&session)?
            .call::<Value>("session.destroy", json!({"session_id": session}))
            .await?;
        Ok(json!({"session_id": session}))
    }

    /// Close a tab and its blocks, ending their programs.
    async fn close_tab(&mut self, tab: &str) -> Result<Value> {
        let sessions: Vec<&Session> = self.sessions.values().collect();
        let session = tab_session(&sessions, tab)
            .with_context(|| format!("no tab {tab}"))?
            .id
            .clone();
        let closed: Value = self
            .rex_for(&session)?
            .call(
                "session.close_window",
                json!({"session_id": session, "window_id": tab}),
            )
            .await?;
        // As for a split: Rex's event for this revision would be skipped.
        self.refresh(&self.host_of(&session), &session).await?;
        self.sync().await?;
        Ok(closed)
    }

    /// Label a tab, if the target is one's ID, or else a session.
    async fn rename(&mut self, Rename { target, label }: Rename) -> Result<Value> {
        let session = self.session_of(&target)?;
        let sessions: Vec<&Session> = self.sessions.values().collect();
        let (method, args) = if tab_session(&sessions, &target).is_some() {
            (
                "session.set_window_label",
                json!({"session_id": session, "window_id": target, "label": label}),
            )
        } else {
            (
                "session.set_label",
                json!({"session_id": session, "label": label}),
            )
        };

        let renamed: Value = self.rex_for(&session)?.call(method, args).await?;
        self.refresh(&self.host_of(&session), &session).await?;
        Ok(renamed)
    }

    /// Open a shell beside the focused window's block, on the host it runs on.
    async fn split(&mut self, side: Side) -> Result<Value> {
        let (session, block) = self.focused_block().await?;
        let host = self.sessions[&session]
            .relayed
            .get(&block)
            .map(String::as_str);
        let args = split_args(&session, &block, host, side);
        let split: Value = self
            .rex_for(&session)?
            .call("session.new_split", args)
            .await?;
        // Now, not on Rex's event: that names the revision refresh just took, so it's skipped.
        self.refresh(&self.host_of(&session), &session).await?;
        self.sync().await?;
        Ok(split)
    }

    /// Close the focused window's block, ending its program.
    async fn close(&mut self) -> Result<Value> {
        let (session, block) = self.focused_block().await?;
        let closed: Value = self
            .rex_for(&session)?
            .call(
                "block.close",
                json!({"session_id": session, "block_id": block}),
            )
            .await?;
        // As for a split: Rex's event for this revision would be skipped.
        self.refresh(&self.host_of(&session), &session).await?;
        self.sync().await?;
        Ok(closed)
    }

    /// The focused window's block, and the session holding it.
    async fn focused_block(&self) -> Result<(String, String)> {
        let class = self
            .hypr
            .active_class()
            .await?
            .context("no focused window")?;
        let block = class_block(&class).context("the focused window isn't a Rex pane")?;
        let sessions: Vec<&Session> = self.sessions.values().collect();
        let session = block_session(&sessions, &block)
            .with_context(|| format!("no tab holds {block}"))?
            .id
            .clone();
        Ok((session, block))
    }

    /// The ID of the session a target names, or of the tab's session.
    fn session_of(&self, target: &str) -> Result<String> {
        let sessions: Vec<&Session> = self.sessions.values().collect();
        let session = tab_session(&sessions, target)
            .or_else(|| find_session(&sessions, target))
            .ok_or_else(|| anyhow!("no session or tab {target}"))?;
        Ok(session.id.clone())
    }

    fn target(&self, target: Option<&str>) -> Result<String> {
        let sessions: Vec<&Session> = self.sessions.values().collect();
        resolve(&sessions, target, self.last.get())
    }

    /// The tab whose workspace is `name`.
    pub(super) fn tab_of(&self, name: &str) -> Option<(&Session, &Window)> {
        self.sessions
            .values()
            .flat_map(|s| s.windows.iter().map(move |w| (s, w)))
            .find(|(s, w)| workspace(&s.id, &w.id) == name)
    }

    /// Every session, its tabs and their blocks: what `ls` and `watch` give.
    pub(super) fn list(&self) -> Value {
        let sessions = self.sessions.values().map(|s| self.list_session(s));
        let hosts = self.hosts.hosts.values().filter_map(|host| {
            Some(HostEntry {
                label: host.label.clone()?,
                connected: host.control.is_some(),
            })
        });
        let listing = Listing::new(
            self.rex(LOCAL).is_ok(),
            hosts.collect(),
            sessions.collect(),
            self.last.get(),
        );
        json!(listing)
    }

    fn list_session(&self, session: &Session) -> SessionEntry {
        // Where its programs run: the server holding it, or the one host it relays to.
        let relayed = session.runs_on().filter(|_| session.host == LOCAL);
        let host = relayed.unwrap_or(&session.host);
        let windows = session.windows.iter().map(|w| self.list_tab(session, w));
        SessionEntry {
            session_id: session.id.clone(),
            label: session.label.clone(),
            host: self.hosts.hosts.get(host).and_then(|h| h.label.clone()),
            relayed: relayed.is_some(),
            windows: windows.collect(),
        }
    }

    fn list_tab(&self, session: &Session, window: &Window) -> TabEntry {
        let workspace = workspace(&session.id, &window.id);
        let blocks: Vec<BlockEntry> = window.blocks.iter().map(|id| self.list_block(id)).collect();
        let status = Status::of(blocks.iter().flat_map(|b| &b.records));
        let mut reports = window.blocks.iter().filter_map(|id| self.reports.get(id));
        let unseen_done = reports.any(|r| r.unseen_done);
        TabEntry {
            window_id: window.id.clone(),
            label: window.label.clone(),
            name: tab_name(&window.label, &blocks),
            notice: Notice::of(status, unseen_done, &blocks),
            blocks,
            status,
            active: session.active_window.as_ref() == Some(&window.id),
            opened: self.opened.contains(&workspace),
            shown: self.shown.contains(&workspace),
            unseen_done,
            workspace,
        }
    }

    fn list_block(&self, id: &str) -> BlockEntry {
        let reports = self.reports.get(id).cloned().unwrap_or_default();
        BlockEntry {
            block_id: id.into(),
            title: reports.title,
            records: reports.records.into_values().collect(),
        }
    }
}

/// The workspace a target names: a session by ID or label (its active tab), or a tab by ID.
/// Without a target, the last shown tab, if it still exists.
fn resolve(sessions: &[&Session], target: Option<&str>, last: Option<&str>) -> Result<String> {
    let Some(target) = target else {
        let last = last.context("no tab shown yet")?;
        let exists = sessions
            .iter()
            .any(|s| s.windows.iter().any(|w| workspace(&s.id, &w.id) == last));
        anyhow::ensure!(exists, "the last shown tab is gone");
        return Ok(last.to_string());
    };

    let (session, window) =
        find_tab(sessions, target).ok_or_else(|| anyhow!("no session or tab {target}"))?;
    Ok(workspace(&session.id, &window.id))
}

/// A target's tab: a tab by ID, or a session by ID or label, through its active tab.
fn find_tab<'a>(sessions: &[&'a Session], target: &str) -> Option<(&'a Session, &'a Window)> {
    if let Some(session) = tab_session(sessions, target) {
        let window = session.windows.iter().find(|w| w.id == target)?;
        return Some((session, window));
    }

    let session = find_session(sessions, target)?;
    let active = session
        .windows
        .iter()
        .find(|w| Some(&w.id) == session.active_window.as_ref());
    Some((session, active.or(session.windows.first())?))
}

/// The session holding the tab with this ID.
fn tab_session<'a>(sessions: &[&'a Session], tab: &str) -> Option<&'a Session> {
    sessions
        .iter()
        .find(|s| s.windows.iter().any(|w| w.id == tab))
        .copied()
}

/// A session by ID or label.
fn find_session<'a>(sessions: &[&'a Session], target: &str) -> Option<&'a Session> {
    sessions
        .iter()
        .find(|s| s.id == target)
        .or_else(|| sessions.iter().find(|s| s.label == target))
        .copied()
}

/// `session.new_split`'s arguments: a shell on `side` of `block`, focused.
fn split_args(session: &str, block: &str, host: Option<&str>, side: Side) -> Value {
    let (direction, half) = match side {
        Side::Left => (Direction::Horizontal, BEFORE),
        Side::Right => (Direction::Horizontal, AFTER),
        Side::Up => (Direction::Vertical, BEFORE),
        Side::Down => (Direction::Vertical, AFTER),
    };
    json!({
        "session_id": session,
        "anchor_id": block,
        "direction": direction_name(direction),
        "side": half,
        "layout": shell(host),
        "focus": true,
    })
}

/// The session whose tabs hold `block`.
fn block_session<'a>(sessions: &[&'a Session], block: &str) -> Option<&'a Session> {
    sessions
        .iter()
        .find(|s| {
            s.windows
                .iter()
                .any(|w| w.blocks.iter().any(|b| b == block))
        })
        .copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, label: &str, tabs: &[&str], active: Option<&str>) -> Session {
        Session {
            id: id.into(),
            host: crate::model::LOCAL.into(),
            label: label.into(),
            revision: 1,
            active_window: active.map(str::to_string),
            windows: tabs
                .iter()
                .map(|t| Window {
                    id: t.to_string(),
                    label: String::new(),
                    blocks: vec![],
                    tree: None,
                })
                .collect(),
            relayed: Default::default(),
        }
    }

    #[test]
    fn finds_tabs_by_session_label_or_id() {
        let work = session(
            "session:a",
            "work",
            &["window:1", "window:2"],
            Some("window:2"),
        );
        let play = session("session:b", "play", &["window:3"], None);
        let sessions = [&work, &play];
        let tab = |target| find_tab(&sessions, target).map(|(s, w)| (s.id.clone(), w.id.clone()));

        assert_eq!(tab("work"), Some(("session:a".into(), "window:2".into())));
        assert_eq!(
            tab("session:a"),
            Some(("session:a".into(), "window:2".into()))
        );
        assert_eq!(
            tab("window:1"),
            Some(("session:a".into(), "window:1".into()))
        );
        assert_eq!(tab("play"), Some(("session:b".into(), "window:3".into())));
        assert_eq!(tab("nope"), None);
    }

    #[test]
    fn no_target_means_the_last_shown_tab_while_it_exists() {
        let work = session("session:a", "work", &["window:1"], None);
        let sessions = [&work];
        let last = workspace("session:a", "window:1");

        assert_eq!(
            resolve(&sessions, None, Some(&last)).ok(),
            Some(last.clone())
        );
        assert_eq!(resolve(&sessions, Some("work"), None).ok(), Some(last));
        assert!(resolve(&sessions, None, None).is_err());

        let gone = workspace("session:b", "window:9");
        assert!(resolve(&sessions, None, Some(&gone)).is_err());
    }

    const ATTIC: &str = "host:01a293f3-4180-7fe9-b3b1-44ebb34e044f";

    #[test]
    fn a_shell_runs_on_the_host_asked() {
        let flavor = json!({"flavor": SHELL_FLAVOR});
        assert_eq!(shell(None), json!({"block": flavor}));
        let flavor = json!({"flavor": SHELL_FLAVOR, "host": ATTIC});
        assert_eq!(shell(Some(ATTIC)), json!({"block": flavor}));
    }

    #[test]
    fn splits_put_the_shell_on_the_side_asked() {
        let cases = [
            (Side::Left, "horizontal", "before"),
            (Side::Right, "horizontal", "after"),
            (Side::Up, "vertical", "before"),
            (Side::Down, "vertical", "after"),
        ];
        for (side, direction, half) in cases {
            assert_eq!(
                split_args("session:a", "block:1", Some(ATTIC), side),
                json!({
                    "session_id": "session:a",
                    "anchor_id": "block:1",
                    "direction": direction,
                    "side": half,
                    "layout": shell(Some(ATTIC)),
                    "focus": true,
                }),
                "{side:?}"
            );
        }
    }

    #[test]
    fn finds_the_session_holding_a_block() {
        let mut work = session("session:a", "work", &["window:1"], None);
        work.windows[0].blocks = vec!["block:1".into()];
        let mut play = session("session:b", "play", &["window:2", "window:3"], None);
        play.windows[1].blocks = vec!["block:2".into(), "block:3".into()];
        let sessions = [&work, &play];

        assert_eq!(
            block_session(&sessions, "block:3").map(|s| &s.id),
            Some(&play.id)
        );
        assert_eq!(
            block_session(&sessions, "block:1").map(|s| &s.id),
            Some(&work.id)
        );
        assert!(block_session(&sessions, "block:9").is_none());
    }
}
