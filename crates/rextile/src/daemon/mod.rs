//! The daemon: keeps one Ghostty window per placed Rex terminal block, places them with a Lua
//! layout, and serves the CLI.

mod arrange;
pub mod ipc;
mod launch;
mod plan;
mod serve;

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::sync::watch;

use crate::hypr::{self, Client, Event, Hypr};
use crate::model::{Session, Tree, View, class_block, workspace};
use crate::rex::Server;
use crate::rex::control::{Block, Control, Lost, refused, unless_lost};
use crate::rex::link::{Signal, link};
use crate::status::{Report, Reports, Sight};
use arrange::Intent;
pub use launch::Launcher;
use plan::{Action, Pane, World, adopted, plan};

const SESSION_NOT_FOUND: &str = "session_not_found";
const TICK: Duration = Duration::from_secs(1);

/// A pane window asked of Hyprland that hasn't opened yet.
struct Spawn {
    at: Instant,
    command: String,
}

struct Daemon {
    /// `None` while Rex is away. What it last said is kept, windows and all, until it is back.
    control: Option<Control>,
    hypr: Hypr,
    launcher: Launcher,
    sessions: BTreeMap<String, Session>,
    /// What programs report, by block.
    reports: BTreeMap<String, Reports>,
    clients: Vec<Client>,
    opened: BTreeSet<String>,
    spawning: BTreeMap<String, Spawn>,
    /// Tabs on screen now, by workspace.
    shown: BTreeSet<String>,
    /// The state as a JSON line, for the clients that follow it.
    state: watch::Sender<String>,
    /// The tab last shown, which a toggle without a target acts on.
    last: Option<String>,
    /// What the Lua layout was last told for each workspace, by Hyprland name.
    pushed: BTreeMap<String, String>,
}

pub async fn run(server: Server, launcher: Launcher) -> Result<()> {
    let hypr = Hypr::from_env()?;
    let mut hypr_events = hypr.events().await?;
    let mut signals = link(server);

    let path = ipc::socket()?;
    let _ = std::fs::remove_file(&path);
    let listener =
        UnixListener::bind(&path).with_context(|| format!("binding {}", path.display()))?;

    let mut daemon = Daemon {
        control: None,
        hypr,
        launcher,
        sessions: BTreeMap::new(),
        reports: BTreeMap::new(),
        clients: Vec::new(),
        opened: BTreeSet::new(),
        spawning: BTreeMap::new(),
        shown: BTreeSet::new(),
        state: watch::Sender::default(),
        last: None,
        pushed: BTreeMap::new(),
    };
    daemon.install().await?;
    daemon.publish();

    let mut tick = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            // Rex going away mid-request is no error: a `Down` follows, then an `Up`, which
            // reads everything again.
            signal = signals.recv() => {
                let signal = signal.context("the Rex link stopped")?;
                let handled = daemon.signal(signal).await;
                unless_lost(handled)?;
            }
            event = hypr_events.next() => {
                let event = event?.context("lost Hyprland")?;
                let handled = daemon.hypr_event(event).await;
                unless_lost(handled)?;
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                if let Err(err) = daemon.serve(stream).await {
                    eprintln!("rextile: CLI request: {err:#}");
                }
            }
            _ = tick.tick() => {
                if daemon.expire() {
                    let handled = daemon.sync().await;
                    unless_lost(handled)?;
                }
            }
        }
        daemon.publish();
    }
}

impl Daemon {
    /// The connection to Rex; a [`Lost`] error while it is away.
    fn rex(&self) -> Result<&Control> {
        Ok(self.control.as_ref().ok_or(Lost)?)
    }

    async fn signal(&mut self, signal: Signal) -> Result<()> {
        match signal {
            Signal::Event(event) => self.rex_event(event).await,
            Signal::Down => {
                eprintln!("rextile: lost Rex; keeping the windows until it is back");
                self.control = None;
                Ok(())
            }
            Signal::Up(control) => {
                self.control = Some(control);
                self.load().await?;
                self.sync().await?;
                self.look().await?;
                eprintln!(
                    "rextile: connected to Rex, {} sessions",
                    self.sessions.len()
                );
                Ok(())
            }
        }
    }

    /// Start receiving every session's events, then read each session, anew: sessions that
    /// ended while Rex was away are dropped.
    async fn load(&mut self) -> Result<()> {
        #[derive(serde::Deserialize)]
        struct Listed {
            sessions: Option<Vec<Value>>,
        }
        let listed: Listed = self
            .rex()?
            .call("session.attach_all", json!({"event_scope": "all"}))
            .await?;

        let ids: BTreeSet<String> = listed
            .sessions
            .unwrap_or_default()
            .iter()
            .filter_map(|s| s["session_id"].as_str().map(str::to_string))
            .collect();
        self.sessions.retain(|id, _| ids.contains(id));
        // Programs may have changed what they report, or restarted.
        self.reports.clear();
        for id in &ids {
            self.refresh(id).await?;
        }
        Ok(())
    }

    async fn refresh(&mut self, session: &str) -> Result<()> {
        let view = self
            .rex()?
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
        self.read_reports(session).await;
        Ok(())
    }

    /// Read what a session's new blocks report, and forget blocks that are gone. Events keep it
    /// current from there: those that came during the read are applied after it, in order.
    async fn read_reports(&mut self, session: &str) {
        let held: BTreeSet<&String> = self
            .sessions
            .values()
            .flat_map(|s| s.windows.iter().flat_map(|w| &w.blocks))
            .collect();
        self.reports.retain(|block, _| held.contains(block));

        let Some(listed) = self.sessions.get(session) else {
            return;
        };
        for id in listed.windows.iter().flat_map(|w| &w.blocks) {
            if self.reports.contains_key(id) {
                continue;
            }
            let block = Block {
                session: session.to_string(),
                id: id.clone(),
            };
            let Ok(control) = self.rex() else {
                return;
            };
            match read_reports(control, &block).await {
                Ok(reports) => {
                    self.reports.insert(block.id, reports);
                }
                // Tried again when its session next changes.
                Err(err) => eprintln!("rextile: {id}'s status: {err:#}"),
            }
        }
    }

    /// Apply a block's event to what its programs report.
    fn report(&mut self, event: &Value) {
        let Some((block, report)) = Report::parse(event) else {
            return;
        };
        let sight = if self.shown_blocks().contains(block) {
            Sight::Shown
        } else {
            Sight::Hidden
        };
        if let Some(reports) = self.reports.get_mut(block) {
            reports.apply(report, sight);
        }
    }

    /// Read which tabs are on screen; what finished in them has been seen.
    async fn look(&mut self) -> Result<()> {
        self.shown = self.hypr.shown_specials().await?;
        for block in self.shown_blocks() {
            if let Some(reports) = self.reports.get_mut(&block) {
                reports.unseen_done = false;
            }
        }
        Ok(())
    }

    fn shown_blocks(&self) -> BTreeSet<String> {
        self.sessions
            .values()
            .flat_map(|s| s.windows.iter().map(move |w| (s, w)))
            .filter(|(s, w)| self.shown.contains(&workspace(&s.id, &w.id)))
            .flat_map(|(_, w)| w.blocks.iter().cloned())
            .collect()
    }

    /// Send the state to the clients that follow it, if it changed.
    fn publish(&self) {
        let state = self.list().to_string();
        self.state.send_if_modified(|held| {
            let changed = *held != state;
            *held = state;
            changed
        });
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
                if inner["type"] == "block_event" {
                    self.report(&inner["payload"]);
                    return Ok(());
                }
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
            Event::ConfigReloaded => self.install().await?,
            Event::SpecialShown(name) => {
                self.look().await?;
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

    /// Read Hyprland's windows and bring them in line with Rex. Not while Rex is away: what it
    /// last said may be out of date.
    async fn sync(&mut self) -> Result<()> {
        if self.control.is_none() {
            return Ok(());
        }
        self.clients = self.hypr.clients().await?;
        self.opened.extend(adopted(&self.clients));

        let open: BTreeSet<_> = self
            .clients
            .iter()
            .filter_map(|c| class_block(&c.class))
            .collect();
        self.spawning.retain(|block, _| !open.contains(block));

        let sessions: Vec<Session> = self.sessions.values().cloned().collect();
        let spawning: BTreeSet<String> = self.spawning.keys().cloned().collect();
        let actions = plan(&World {
            sessions: &sessions,
            clients: &self.clients,
            opened: &self.opened,
            spawning: &spawning,
        });

        // Trees first, so that each window lands in place as it opens.
        self.push().await;
        for action in actions {
            if let Err(err) = self.act(action).await {
                eprintln!("rextile: {err:#}");
            }
        }
        Ok(())
    }

    /// Each tab's split tree, by workspace.
    fn trees(&self) -> BTreeMap<String, Tree> {
        self.sessions
            .values()
            .flat_map(|s| s.windows.iter().map(move |w| (s, w)))
            .filter_map(|(s, w)| Some((workspace(&s.id, &w.id), w.tree.clone()?)))
            .collect()
    }

    async fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Spawn(pane) => self.launch(pane).await?,
            Action::Close { address } => self.hypr.dispatch(&hypr::close(&address)).await?,
            Action::Move { address, workspace } => {
                self.hypr
                    .dispatch(&hypr::move_silent(&address, &workspace))
                    .await?
            }
        }
        Ok(())
    }

    /// Open a pane's window in its tab's workspace.
    async fn launch(&mut self, pane: Pane) -> Result<()> {
        let command = self.launcher.command(&pane);
        self.hypr
            .dispatch(&hypr::exec_silent(&command, &pane.workspace))
            .await?;
        let spawn = Spawn {
            at: Instant::now(),
            command,
        };
        self.spawning.insert(pane.block, spawn);
        Ok(())
    }

    /// Forget spawns that never opened, so they are tried again. True if any were.
    fn expire(&mut self) -> bool {
        let timeout = self.launcher.spawn_timeout;
        let before = self.spawning.len();
        self.spawning.retain(|block, spawn| {
            if spawn.at.elapsed() < timeout {
                return true;
            }
            eprintln!(
                "rextile: {block}'s window didn't open in {}s; ran: {}",
                timeout.as_secs(),
                spawn.command
            );
            false
        });
        self.spawning.len() != before
    }
}

async fn read_reports(control: &Control, block: &Block) -> Result<Reports> {
    let title: Value = control.terminal(block, "title", json!({})).await?;
    let status: Value = control.terminal(block, "program_status", json!({})).await?;
    Ok(Reports::read(&title, &status))
}
