//! The daemon: keeps one Ghostty window per placed Rex terminal block, and serves the CLI.

mod arrange;
pub mod ipc;
mod layout;
mod plan;

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};

use crate::config::Layout;
use crate::hypr::{self, Client, Event, Hypr};
use crate::model::{Session, Tree, View, Window, block_class, class_block, workspace};
use crate::rex::Server;
use crate::rex::control::{Control, refused};
use arrange::Intent;
use ipc::{Reply, Request};
use layout::{Anchor, Launch, schedule};
use plan::{Action, Pane, World, adopted, plan};

const SESSION_NOT_FOUND: &str = "session_not_found";
const SHELL_FLAVOR: &str = "com.superlogical.terminal.shell";
const TICK: Duration = Duration::from_secs(1);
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

/// The layout of a new tab: one shell.
fn shell() -> Value {
    json!({"block": {"flavor": SHELL_FLAVOR}})
}

/// How the daemon starts a pane bridge window.
pub struct Launcher {
    /// The terminal command, such as `ghostty`.
    pub terminal: String,
    /// This executable.
    pub exe: PathBuf,
    /// The Rex endpoint, as the panes should be given it.
    pub server: String,
    /// How long a spawned window may take to open before it is asked for again.
    pub spawn_timeout: Duration,
    pub layout: Layout,
}

struct Daemon {
    control: Control,
    hypr: Hypr,
    launcher: Launcher,
    sessions: BTreeMap<String, Session>,
    clients: Vec<Client>,
    opened: BTreeSet<String>,
    spawning: BTreeMap<String, Instant>,
    /// The tab last shown, which a toggle without a target acts on.
    last: Option<String>,
    /// The special workspace on screen, as Hyprland last reported it.
    shown: Option<String>,
    /// The steered window on its way, which the next waits for.
    placing: Option<Placing>,
    /// Workspaces whose steering timed out: their windows open without it until all are open.
    fallback: BTreeSet<String>,
    /// What the Lua layout was last told for each workspace, by Hyprland name.
    pushed: BTreeMap<String, String>,
}

/// A window opened beside an anchor, waiting to appear so that its split's ratio can be set.
struct Placing {
    block: String,
    workspace: String,
    anchor: Option<Anchor>,
    started: Instant,
}

/// Whether a launch waits its turn and is placed.
#[derive(Clone, Copy, PartialEq)]
enum Steering {
    Steered,
    Plain,
}

pub async fn run(server: Server, launcher: Launcher) -> Result<()> {
    let hypr = Hypr::from_env()?;
    let mut hypr_events = hypr.events().await?;
    let (control, mut rex_events) = Control::subscribe(&server).await?;

    let path = ipc::socket()?;
    let _ = std::fs::remove_file(&path);
    let listener =
        UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;

    let mut daemon = Daemon {
        control,
        hypr,
        launcher,
        sessions: BTreeMap::new(),
        clients: Vec::new(),
        opened: BTreeSet::new(),
        spawning: BTreeMap::new(),
        last: None,
        shown: None,
        placing: None,
        fallback: BTreeSet::new(),
        pushed: BTreeMap::new(),
    };
    if daemon.launcher.layout == Layout::Lua {
        daemon.install().await?;
    }
    daemon.shown = daemon.hypr.shown_special().await?;
    daemon.load().await?;
    daemon.sync().await?;
    eprintln!("hypr-rex: daemon ready, {} sessions", daemon.sessions.len());

    let mut tick = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            event = rex_events.recv() => {
                let event = event.context("lost the Rex server")?;
                daemon.rex_event(event).await?;
            }
            event = hypr_events.next() => {
                let event = event?.context("lost Hyprland")?;
                daemon.hypr_event(event).await?;
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                if let Err(err) = daemon.serve(stream).await {
                    eprintln!("hypr-rex: CLI request: {err:#}");
                }
            }
            _ = tick.tick() => {
                if daemon.expire() {
                    daemon.sync().await?;
                }
            }
        }
    }
}

impl Daemon {
    /// Start receiving every session's events, then read each session.
    async fn load(&mut self) -> Result<()> {
        #[derive(serde::Deserialize)]
        struct Listed {
            sessions: Option<Vec<Value>>,
        }
        let listed: Listed = self
            .control
            .call("session.attach_all", json!({"event_scope": "session"}))
            .await?;

        for session in listed.sessions.unwrap_or_default() {
            let Some(id) = session["session_id"].as_str() else {
                continue;
            };
            self.refresh(id).await?;
        }
        Ok(())
    }

    async fn refresh(&mut self, session: &str) -> Result<()> {
        let view = self
            .control
            .call::<View>("session.view", json!({"session_id": session}));
        let view = match view.await {
            Ok(view) => view,
            // Destroyed since the event that sent us here; its own event follows.
            Err(err) if refused(&err, SESSION_NOT_FOUND) => {
                self.sessions.remove(session);
                return Ok(());
            }
            Err(err) => return Err(err),
        };
        self.sessions
            .insert(view.session_id.clone(), Session::from_view(&view));
        Ok(())
    }

    async fn rex_event(&mut self, event: Value) -> Result<()> {
        let payload = &event["payload"];
        match event["type"].as_str() {
            Some("session_created") => {
                let Some(id) = payload["session"]["session_id"].as_str() else {
                    return Ok(());
                };
                self.refresh(id).await?;
            }
            Some("session_destroyed") => {
                let Some(id) = payload["session_id"].as_str() else {
                    return Ok(());
                };
                self.sessions.remove(id);
            }
            Some("session_event") => {
                let Some(id) = payload["session_id"].as_str() else {
                    return Ok(());
                };
                let inner = &payload["event"];
                if inner["type"] != "session_view_changed" {
                    return Ok(());
                }
                let revision = inner["payload"]["revision"].as_u64().unwrap_or(u64::MAX);
                let held = self.sessions.get(id).map(|s| s.revision);
                if held.is_some_and(|held| revision <= held) {
                    return Ok(());
                }
                self.refresh(id).await?;
            }
            _ => return Ok(()),
        }
        self.sync().await
    }

    async fn hypr_event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::WindowOpened { .. } | Event::WindowClosed { .. } | Event::WindowMoved { .. } => {
            }
            Event::Custom(data) => {
                if let Some(intent) = Intent::parse(&data) {
                    self.relay(intent).await;
                }
                return Ok(());
            }
            Event::ConfigReloaded if self.launcher.layout == Layout::Lua => self.install().await?,
            Event::SpecialShown(name) => {
                self.shown = name.clone();
                // A tab shown some other way, such as by hand, gets its windows too.
                if let Some(name) = name.filter(|n| self.tab_of(n).is_some()) {
                    self.last = Some(name.clone());
                    self.opened.insert(name);
                }
            }
            _ => return Ok(()),
        }
        self.sync().await
    }

    /// Read Hyprland's windows and bring them in line with Rex.
    async fn sync(&mut self) -> Result<()> {
        self.clients = self.hypr.clients().await?;
        self.opened.extend(adopted(&self.clients));

        let open: BTreeSet<_> = self
            .clients
            .iter()
            .filter_map(|c| class_block(&c.class))
            .collect();
        self.spawning.retain(|block, _| !open.contains(block));
        if let Err(err) = self.placed(&open).await {
            eprintln!("hypr-rex: {err:#}");
        }

        let sessions: Vec<Session> = self.sessions.values().cloned().collect();
        let spawning: BTreeSet<String> = self.spawning.keys().cloned().collect();
        let actions = plan(&World {
            sessions: &sessions,
            clients: &self.clients,
            opened: &self.opened,
            spawning: &spawning,
        });

        let mut spawns = Vec::new();
        for action in actions {
            let Action::Spawn(pane) = action else {
                if let Err(err) = self.act(action).await {
                    eprintln!("hypr-rex: {err:#}");
                }
                continue;
            };
            spawns.push(pane);
        }

        match self.launcher.layout {
            Layout::Lua => {
                // Trees first, so that each window lands in place as it opens.
                self.push().await;
                for pane in spawns {
                    let launch = Launch { pane, anchor: None };
                    if let Err(err) = self.launch(launch, Steering::Plain).await {
                        eprintln!("hypr-rex: {err:#}");
                    }
                }
            }
            Layout::Dwindle => self.steer(spawns, &open).await,
        }
        Ok(())
    }

    /// Open windows one at a time in the tab on screen, each beside its anchor.
    async fn steer(&mut self, spawns: Vec<Pane>, open: &BTreeSet<String>) {
        let waiting: BTreeSet<String> = spawns.iter().map(|p| p.workspace.clone()).collect();
        self.fallback.retain(|ws| waiting.contains(ws));

        let trees = self.trees();
        let launches = schedule(
            spawns,
            &layout::Context {
                shown: self.shown.as_deref(),
                trees: &trees,
                open,
                fallback: &self.fallback,
                busy: self.placing.is_some(),
            },
        );
        for launch in launches {
            let steering = match self.fallback.contains(&launch.pane.workspace) {
                true => Steering::Plain,
                false => Steering::Steered,
            };
            if let Err(err) = self.launch(launch, steering).await {
                eprintln!("hypr-rex: {err:#}");
            }
        }
    }

    /// Load the Lua layout into Hyprland, which forgets it on a config reload.
    async fn install(&mut self) -> Result<()> {
        let path = arrange::path()?;
        std::fs::write(&path, arrange::SCRIPT)
            .with_context(|| format!("writing {}", path.display()))?;
        self.hypr
            .eval(&arrange::load(&path.to_string_lossy()))
            .await
            .context("loading the Lua layout; Hyprland 0.57 with a Lua config is needed, or set layout = \"dwindle\"")?;
        self.pushed.clear();
        eprintln!("hypr-rex: loaded the Lua layout");
        Ok(())
    }

    /// Tell the Lua layout each tab's tree, where it changed.
    async fn push(&mut self) {
        let wanted: BTreeMap<String, String> = self
            .trees()
            .into_iter()
            .map(|(name, tree)| {
                let workspace = hypr::special(&name);
                let code = arrange::set(&workspace, Some(&tree));
                (workspace, code)
            })
            .collect();
        let gone: Vec<String> = self
            .pushed
            .keys()
            .filter(|w| !wanted.contains_key(*w))
            .cloned()
            .collect();

        for workspace in gone {
            match self.hypr.eval(&arrange::set(&workspace, None)).await {
                Ok(()) => drop(self.pushed.remove(&workspace)),
                Err(err) => eprintln!("hypr-rex: {err:#}"),
            }
        }
        for (workspace, code) in wanted {
            if self.pushed.get(&workspace) == Some(&code) {
                continue;
            }
            match self.hypr.eval(&code).await {
                Ok(()) => drop(self.pushed.insert(workspace, code)),
                Err(err) => eprintln!("hypr-rex: {err:#}"),
            }
        }
    }

    /// Make a change from Hyprland in Rex, which then sends the new tree.
    async fn relay(&mut self, intent: Intent) {
        let block = intent.blocks()[0];
        let Some(session) = self.sessions.values().find(|s| {
            s.windows
                .iter()
                .any(|w| w.blocks.iter().any(|b| b == block))
        }) else {
            return;
        };
        let (method, args) = intent.request(&session.id);
        if let Err(err) = self.control.call::<Value>(method, args).await {
            eprintln!("hypr-rex: {method}: {err:#}");
        }
    }

    /// Each tab's split tree, by workspace.
    fn trees(&self) -> BTreeMap<String, Tree> {
        self.sessions
            .values()
            .flat_map(|s| s.windows.iter().map(move |w| (s, w)))
            .filter_map(|(s, w)| Some((workspace(&s.id, &w.id), w.tree.clone()?)))
            .collect()
    }

    /// Open a pane's window: focus its anchor and pick the side first, if it has one.
    async fn launch(&mut self, launch: Launch, steering: Steering) -> Result<()> {
        let Launch { pane, anchor } = launch;
        if let Some(anchor) = &anchor {
            let address = self
                .address(&anchor.block)
                .with_context(|| format!("no window for anchor {}", anchor.block))?;
            self.hypr.dispatch(&hypr::focus(&address)).await?;
            self.hypr.dispatch(&hypr::preselect(anchor.side)).await?;
        }

        let command = self.launcher.command(&pane);
        self.hypr
            .dispatch(&hypr::exec_silent(&command, &pane.workspace))
            .await?;
        self.spawning.insert(pane.block.clone(), Instant::now());

        if steering == Steering::Steered {
            self.placing = Some(Placing {
                block: pane.block,
                workspace: pane.workspace,
                anchor,
                started: Instant::now(),
            });
        }
        Ok(())
    }

    /// Once the steered window is open, give its split Rex's ratio.
    async fn placed(&mut self, open: &BTreeSet<String>) -> Result<()> {
        let Some(placing) = self.placing.take_if(|p| open.contains(&p.block)) else {
            return Ok(());
        };
        let Some(anchor) = placing.anchor else {
            return Ok(());
        };
        let address = self
            .address(&placing.block)
            .context("the placed window is gone")?;
        self.hypr.dispatch(&hypr::focus(&address)).await?;
        self.hypr.dispatch(&hypr::split_ratio(anchor.ratio)).await
    }

    fn address(&self, block: &str) -> Option<String> {
        self.clients
            .iter()
            .find(|c| class_block(&c.class).as_deref() == Some(block))
            .map(|c| c.address.clone())
    }

    async fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Spawn(pane) => {
                let launch = Launch { pane, anchor: None };
                self.launch(launch, Steering::Plain).await?
            }
            Action::Close { address } => self.hypr.dispatch(&hypr::close(&address)).await?,
            Action::Move { address, workspace } => {
                self.hypr
                    .dispatch(&hypr::move_silent(&address, &workspace))
                    .await?
            }
        }
        Ok(())
    }

    /// Forget spawns that never opened, so they are tried again, and stop steering a workspace
    /// whose window is late. True if anything changed.
    fn expire(&mut self) -> bool {
        let timeout = self.launcher.spawn_timeout;
        let late = self.placing.take_if(|p| p.started.elapsed() >= timeout);
        if let Some(late) = &late {
            eprintln!(
                "hypr-rex: warning: {} took over {timeout:?} to open; placing {} plainly",
                late.block, late.workspace
            );
            self.fallback.insert(late.workspace.clone());
        }

        let before = self.spawning.len();
        self.spawning.retain(|_, at| at.elapsed() < timeout);
        late.is_some() || self.spawning.len() != before
    }

    async fn serve(&mut self, stream: UnixStream) -> Result<()> {
        let (read, mut write) = stream.into_split();
        let line = tokio::time::timeout(REQUEST_TIMEOUT, BufReader::new(read).lines().next_line())
            .await
            .context("timed out")??
            .context("no request")?;

        let reply = match serde_json::from_str::<Request>(&line) {
            Ok(request) => match self.handle(request).await {
                Ok(value) => Reply::Ok(value),
                Err(err) => Reply::Error(format!("{err:#}")),
            },
            Err(err) => Reply::Error(format!("bad request: {err}")),
        };

        let mut answer = serde_json::to_string(&reply)?;
        answer.push('\n');
        write.write_all(answer.as_bytes()).await?;
        Ok(())
    }

    async fn handle(&mut self, request: Request) -> Result<Value> {
        match request {
            Request::Ls => {
                let shown = self.hypr.shown_special().await?;
                Ok(self.list(shown.as_deref()))
            }
            Request::Show(target) => self.set(Some(&target), Visibility::Shown).await,
            Request::Hide(target) => self.set(Some(&target), Visibility::Hidden).await,
            Request::Toggle(target) => self.set(target.as_deref(), Visibility::Flipped).await,
            Request::New(label) => self.create(label).await,
            Request::NewTab(target) => self.new_tab(&target).await,
            Request::Kill(target) => self.kill(&target).await,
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
        if show {
            self.last = Some(target.clone());
            self.opened.insert(target.clone());
            self.sync().await?;
        }
        if show != visible {
            self.hypr.dispatch(&hypr::toggle_special(&target)).await?;
        }
        Ok(json!({"workspace": target, "shown": show}))
    }

    /// Create a session with one shell, and show it.
    async fn create(&mut self, label: Option<String>) -> Result<Value> {
        #[derive(serde::Deserialize)]
        struct Created {
            session_id: String,
            initial_windows: Vec<NewWindow>,
        }

        let mut params = json!({"initial_windows": [{"layout": shell()}]});
        if let Some(label) = label {
            params["label"] = json!(label);
        }
        let created: Created = self.control.call("session.create", params).await?;
        let window = created
            .initial_windows
            .first()
            .and_then(|w| w.window_id.clone())
            .context("session.create returned no window")?;

        self.refresh(&created.session_id).await?;
        self.apply(workspace(&created.session_id, &window), Visibility::Shown)
            .await
    }

    /// Open a tab with one shell in a session, and show it.
    async fn new_tab(&mut self, target: &str) -> Result<Value> {
        let session = self.session_of(target)?;
        let created: NewWindow = self
            .control
            .call(
                "session.new_window",
                json!({"session_id": session, "layout": shell()}),
            )
            .await?;
        let window = created
            .window_id
            .context("session.new_window returned no window")?;

        self.refresh(&session).await?;
        self.apply(workspace(&session, &window), Visibility::Shown)
            .await
    }

    /// Destroy a session; its windows close when Rex reports it gone.
    async fn kill(&mut self, target: &str) -> Result<Value> {
        let session = self.session_of(target)?;
        self.control
            .call::<Value>("session.destroy", json!({"session_id": session}))
            .await?;
        Ok(json!({"session_id": session}))
    }

    /// The ID of the session a target names, or of the tab's session.
    fn session_of(&self, target: &str) -> Result<String> {
        let sessions: Vec<&Session> = self.sessions.values().collect();
        let (session, _) =
            find_tab(&sessions, target).ok_or_else(|| anyhow!("no session or tab {target}"))?;
        Ok(session.id.clone())
    }

    fn target(&self, target: Option<&str>) -> Result<String> {
        let sessions: Vec<&Session> = self.sessions.values().collect();
        resolve(&sessions, target, self.last.as_deref())
    }

    fn tab_of(&self, name: &str) -> Option<(&Session, &Window)> {
        self.sessions
            .values()
            .flat_map(|s| s.windows.iter().map(move |w| (s, w)))
            .find(|(s, w)| workspace(&s.id, &w.id) == name)
    }

    fn list(&self, shown: Option<&str>) -> Value {
        let sessions: Vec<Value> = self
            .sessions
            .values()
            .map(|session| {
                let windows: Vec<Value> = session
                    .windows
                    .iter()
                    .map(|window| {
                        let name = workspace(&session.id, &window.id);
                        json!({
                            "window_id": window.id,
                            "label": window.label,
                            "workspace": name,
                            "blocks": window.blocks,
                            "active": session.active_window.as_ref() == Some(&window.id),
                            "opened": self.opened.contains(&name),
                            "shown": shown == Some(name.as_str()),
                        })
                    })
                    .collect();
                json!({"session_id": session.id, "label": session.label, "windows": windows})
            })
            .collect();
        json!({"sessions": sessions})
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
    for session in sessions {
        if let Some(window) = session.windows.iter().find(|w| w.id == target) {
            return Some((session, window));
        }
    }

    let session = sessions
        .iter()
        .find(|s| s.id == target)
        .or_else(|| sessions.iter().find(|s| s.label == target))?;
    let active = session
        .windows
        .iter()
        .find(|w| Some(&w.id) == session.active_window.as_ref());
    Some((session, active.or(session.windows.first())?))
}

impl Launcher {
    /// The shell command for a pane's window.
    fn command(&self, pane: &Pane) -> String {
        let bridge = [
            self.exe.to_string_lossy().as_ref(),
            "--server",
            &self.server,
            "pane",
            &pane.session,
            &pane.block,
        ]
        .map(quote)
        .join(" ");
        format!(
            "{} --class={} -e {bridge}",
            self.terminal,
            quote(&block_class(&pane.block))
        )
    }
}

/// One shell word.
fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, label: &str, tabs: &[&str], active: Option<&str>) -> Session {
        Session {
            id: id.into(),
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

    #[test]
    fn launches_the_pane_bridge_in_a_tagged_terminal() {
        let launcher = Launcher {
            terminal: "ghostty".into(),
            exe: "/nix/store/x-hypr-rex/bin/hypr-rex".into(),
            server: "unix:///run/user/1000/it's/server.sock".into(),
            spawn_timeout: Duration::from_secs(1),
            layout: Layout::Lua,
        };
        let pane = Pane {
            session: "session:a".into(),
            block: "block:01a2-b".into(),
            workspace: "rex-a-b".into(),
        };

        let command = launcher.command(&pane);
        let words = std::process::Command::new("sh")
            .args(["-c", &format!("printf '%s\\n' {command}")])
            .output()
            .unwrap();
        let words: Vec<_> = String::from_utf8(words.stdout)
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect();
        assert_eq!(
            words,
            [
                "ghostty",
                "--class=dev.hyprrex.b01a2-b",
                "-e",
                "/nix/store/x-hypr-rex/bin/hypr-rex",
                "--server",
                "unix:///run/user/1000/it's/server.sock",
                "pane",
                "session:a",
                "block:01a2-b",
            ]
        );
    }
}
