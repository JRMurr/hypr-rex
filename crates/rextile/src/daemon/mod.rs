//! The daemon: keeps one Ghostty window per placed Rex terminal block, places them as Rex lays
//! them out, and serves the CLI.

mod arrange;
mod forwards;
mod hosts;
pub mod ipc;
mod kind;
mod last;
mod launch;
mod open;
mod plan;
mod reader;
#[cfg(test)]
pub mod rig;
mod serve;
mod sessions;
mod state;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde_json::Value;
use tokio::net::UnixListener;
use tokio::sync::{broadcast, watch};

use crate::model::{LOCAL, Session, Tree, block_class, class_block, workspace};
use crate::status::{Report, Reports, Sight};
use crate::wm::{self, Event, Placed, Wm};
use forwards::Forwards;
use hosts::{Hosts, Listed};
use last::Last;
pub use launch::Launcher;
use plan::{Action, Known, Pane, World, adopted, plan};
use reader::{News, Read, Up};
use rex_client::control::{Control, Lost, unless_lost};
use rex_client::event::Event as RexEvent;
use sessions::Sessions;

const TICK: Duration = Duration::from_secs(1);
/// Events a slow follower may fall behind by before it misses some.
const EVENT_BACKLOG: usize = 64;

/// A pane window asked of the window manager that hasn't opened yet.
struct Spawn {
    at: Instant,
    command: String,
}

struct Daemon {
    /// The servers followed. While one is away, what it last said is kept, windows and all,
    /// until it is back.
    hosts: Hosts,
    wm: Arc<dyn Wm>,
    forwards: Forwards,
    launcher: Launcher,
    sessions: Sessions,
    /// What programs report, by block.
    reports: BTreeMap<String, Reports>,
    windows: Vec<Placed>,
    opened: BTreeSet<String>,
    spawning: BTreeMap<String, Spawn>,
    /// Blocks whose program ran since their tab was last shown. A program that quit, or whose
    /// window can't be told for its block's, isn't run again until then.
    ran: BTreeSet<String>,
    /// Tabs on screen now, by workspace.
    shown: BTreeSet<String>,
    /// The state as a JSON line, for the clients that follow it.
    state: watch::Sender<String>,
    told: Option<state::Told>,
    /// Each event as a JSON line, for the clients that follow them.
    events: broadcast::Sender<String>,
    hook: Option<String>,
    /// The command `rextile menu` picks with.
    picker: String,
    /// The tab last shown, which a toggle without a target acts on.
    last: Last,
    /// The host of each block closed and not brought back, the newest last.
    closed: Vec<String>,
    /// The tree the window manager was last given for each tab, by workspace; `None` where it
    /// had nothing to lay out.
    pushed: BTreeMap<String, Option<Tree>>,
}

/// Run against the Rex server at `endpoint`, and the hosts in its `hosts.list`.
pub async fn run(
    endpoint: String,
    launcher: Launcher,
    hook: Option<String>,
    picker: String,
) -> Result<()> {
    let wm = wm::find()?;
    let listener = ipc::listen(&ipc::socket()?)?;
    run_in(
        wm,
        endpoint,
        launcher,
        hook,
        picker,
        Last::load()?,
        listener,
    )
    .await
}

/// Run with what [`run`] finds in the environment.
async fn run_in(
    wm: Arc<dyn Wm>,
    endpoint: String,
    launcher: Launcher,
    hook: Option<String>,
    picker: String,
    last: Last,
    listener: UnixListener,
) -> Result<()> {
    let mut wm_events = wm.events().await?;
    let (hosts, mut news) = Hosts::new(endpoint, launcher.programs.clone());

    let mut daemon = Daemon {
        hosts,
        wm,
        forwards: Forwards::new(launcher.rex.clone()),
        launcher,
        sessions: Sessions::default(),
        reports: BTreeMap::new(),
        windows: Vec::new(),
        opened: BTreeSet::new(),
        spawning: BTreeMap::new(),
        ran: BTreeSet::new(),
        shown: BTreeSet::new(),
        state: watch::Sender::default(),
        told: None,
        events: broadcast::Sender::new(EVENT_BACKLOG),
        hook,
        picker,
        last,
        closed: Vec::new(),
        pushed: BTreeMap::new(),
    };
    daemon.install().await?;
    daemon.publish();

    let mut tick = tokio::time::interval(TICK);
    loop {
        tokio::select! {
            told = news.recv() => {
                let (host, news) = told.context("the hosts' readers stopped")?;
                logged(daemon.news(&host, news).await);
            }
            event = wm_events.next() => {
                let event = event?.context("lost the window manager")?;
                logged(daemon.wm_event(event).await);
            }
            accepted = listener.accept() => {
                let (stream, _) = accepted?;
                if let Err(err) = daemon.serve(stream).await {
                    eprintln!("rextile: CLI request: {err:#}");
                }
            }
            // Published below.
            _ = daemon.forwards.changed() => {}
            _ = tick.tick() => {
                if daemon.expire() {
                    logged(daemon.sync().await);
                }
            }
        }
        daemon.publish();
    }
}

impl Daemon {
    /// The connection to a host; a [`Lost`] error while it is away.
    fn rex(&self, host: &str) -> Result<&Control> {
        let host = self.hosts.hosts.get(host).ok_or(Lost)?;
        Ok(host.control.as_ref().ok_or(Lost)?)
    }

    /// The host that holds `session`.
    fn host_of(&self, session: &str) -> String {
        self.sessions
            .get(session)
            .map_or(LOCAL, |s| s.host.as_str())
            .to_string()
    }

    /// The connection to the host that holds `session`.
    fn rex_for(&self, session: &str) -> Result<&Control> {
        self.rex(&self.host_of(session))
    }

    fn name(&self, host: &str) -> String {
        let label = self.hosts.hosts.get(host).and_then(|h| h.label.clone());
        label.unwrap_or_else(|| "Rex".into())
    }

    /// Take in what a host's reader told.
    async fn news(&mut self, host: &str, news: News) -> Result<()> {
        // Told before the daemon stopped following it.
        if !self.hosts.hosts.contains_key(host) {
            return Ok(());
        }

        match news {
            News::Up(up) => {
                self.up(host, up);
                self.sync().await?;
                self.look().await?;
                let held = self.sessions.values().filter(|s| s.host == host).count();
                eprintln!("rextile: connected to {}, {held} sessions", self.name(host));
                return Ok(());
            }
            News::Down => {
                eprintln!(
                    "rextile: lost {}; keeping its windows until it is back",
                    self.name(host)
                );
                if let Some(followed) = self.hosts.hosts.get_mut(host) {
                    followed.control = None;
                }
                return Ok(());
            }
            News::Unreachable(reason) => {
                eprintln!("rextile: can't reach {}: {reason}", self.name(host));
                return Ok(());
            }
            News::Block(event) => {
                if let RexEvent::Block { block, .. } = RexEvent::of(&event) {
                    self.report(block.raw);
                }
                return Ok(());
            }
            News::Session(_) | News::Ended(_) if self.hosts.is_local(host) => return Ok(()),
            News::Session(read) => self.hold(read),
            News::Ended(id) => {
                self.sessions.remove(&id);
            }
            News::Hosts(listed) => self.follow(&listed),
        }
        self.sync().await
    }

    /// A host is back, or here for the first time: hold what it has now. Sessions that ended
    /// while it was away are dropped.
    fn up(&mut self, host: &str, up: Up) {
        let Some(followed) = self.hosts.hosts.get_mut(host) else {
            return;
        };
        followed.control = Some(up.control);
        followed.machine = up.machine;
        followed.loaded |= up.sessions.is_some();
        // Before any window is judged: one may belong to a host not read yet.
        if let Some(listed) = up.hosts {
            self.follow(&listed);
        }

        let Some(sessions) = up.sessions.filter(|_| !self.hosts.is_local(host)) else {
            return;
        };
        self.sessions
            .retain(|id, s| s.host != host || sessions.unread.contains(id));
        // Its programs may have changed what they report, or restarted.
        self.forget_reports();
        for read in sessions.read {
            self.hold(read);
        }
    }

    /// Follow the hosts in the configured server's `hosts.list`, as it is now.
    fn follow(&mut self, listed: &[Listed]) {
        let changes = self.hosts.changes(listed);
        for key in changes.drop {
            self.hosts.hosts.remove(&key);
            self.sessions.retain(|_, s| s.host != key);
        }
        for host in changes.follow {
            let endpoints = host.endpoints.unwrap_or_default();
            eprintln!(
                "rextile: following {} at {}",
                host.label,
                endpoints.join(", ")
            );
            self.hosts.follow(host.id, Some(host.label), endpoints);
        }
    }

    /// Hold a session as read, unless a later read of it came first.
    fn hold(&mut self, read: Read) {
        let session = read.session;
        let held = self.sessions.get(&session.id);
        if held.is_some_and(|held| held.revision > session.revision) {
            return;
        }

        self.sessions.insert(session.id.clone(), session);
        // Events keep the reports held current.
        for (block, reports) in read.reports {
            self.reports.entry(block).or_insert(reports);
        }
        self.forget_reports();
    }

    /// Forget what blocks that are gone reported.
    fn forget_reports(&mut self) {
        let held: BTreeSet<&String> = self.sessions.values().flat_map(Session::blocks).collect();
        self.reports.retain(|block, _| held.contains(block));
    }

    /// Read a session now, after a change made here. The host's reader reads it too, but later.
    async fn refresh(&mut self, host: &str, session: &str) -> Result<()> {
        let host = if self.hosts.is_local(host) {
            LOCAL
        } else {
            host
        };
        let known = self.reports.keys().collect();
        match reader::read(self.rex(host)?, host, &self.hosts.programs, session, &known).await? {
            Some(read) => self.hold(read),
            None => {
                self.sessions.remove(session);
            }
        }
        Ok(())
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
        self.shown = self.wm.shown_tabs().await?;
        for block in self.shown_blocks() {
            if let Some(reports) = self.reports.get_mut(&block) {
                reports.unseen_done = false;
            }
        }
        Ok(())
    }

    fn shown_blocks(&self) -> BTreeSet<String> {
        self.sessions
            .tabs()
            .filter(|(s, w)| self.shown.contains(&workspace(&s.id, &w.id)))
            .flat_map(|(_, w)| w.blocks.iter().cloned())
            .collect()
    }

    async fn wm_event(&mut self, event: Event) -> Result<()> {
        match event {
            Event::WindowOpened { .. } | Event::WindowClosed { .. } => {}
            Event::WindowMoved { .. } => {
                // First, so that a window in the wrong tab isn't taken for a change to it.
                self.sync().await?;
                return self.rearranged().await;
            }
            Event::BindingRan => return self.rearranged().await,
            Event::Arranged(intent) => {
                self.relay(intent).await;
                return Ok(());
            }
            Event::ConfigReloaded => self.install().await?,
            Event::TabShown(name) => {
                self.look().await?;
                // A tab shown some other way, such as by hand, gets its windows too.
                if let Some(name) = name.filter(|n| self.sessions.at(n).is_some()) {
                    self.last.set(&name);
                    self.rerun(&name);
                    self.opened.insert(name);
                }
            }
            _ => return Ok(()),
        }
        self.sync().await
    }

    /// Read the windows and bring them in line with Rex. A host that is away is taken to
    /// hold what it last said.
    async fn sync(&mut self) -> Result<()> {
        self.windows = self.wm.windows().await?;
        self.opened.extend(adopted(&self.windows));

        let open: BTreeSet<_> = self
            .windows
            .iter()
            .filter_map(|c| class_block(&c.class))
            .collect();
        self.spawning.retain(|block, _| !open.contains(block));

        let sessions: Vec<Session> = self.sessions.values().cloned().collect();
        // An earlier daemon may have run these.
        self.ran.extend(
            sessions
                .iter()
                .flat_map(|s| s.programs.keys())
                .filter(|block| open.contains(*block))
                .cloned(),
        );
        let spawning: BTreeSet<String> = self.spawning.keys().chain(&self.ran).cloned().collect();
        let known = if self.hosts.hosts.values().all(|h| h.loaded) {
            Known::All
        } else {
            Known::Partly
        };
        let actions = plan(&World {
            sessions: &sessions,
            known,
            windows: &self.windows,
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

    /// Let the programs of a tab's blocks that have no window run again.
    fn rerun(&mut self, tab: &str) {
        let Some((_, window)) = self.sessions.at(tab) else {
            return;
        };
        let open: BTreeSet<_> = self
            .windows
            .iter()
            .filter_map(|w| class_block(&w.class))
            .collect();
        self.ran.retain(|block| {
            !window.blocks.contains(block)
                || open.contains(block)
                || self.spawning.contains_key(block)
        });
    }

    async fn install(&mut self) -> Result<()> {
        self.wm.install().await?;
        self.pushed.clear();
        Ok(())
    }

    /// Give the window manager each tab's tree, where it changed.
    async fn push(&mut self) {
        let wanted = self.trees();
        let gone: Vec<String> = self
            .pushed
            .keys()
            .filter(|tab| !wanted.contains_key(*tab))
            .cloned()
            .collect();

        for tab in gone {
            match self.wm.forget(&tab).await {
                Ok(()) => drop(self.pushed.remove(&tab)),
                Err(err) => eprintln!("rextile: {err:#}"),
            }
        }
        for (tab, tree) in wanted {
            if self.pushed.get(&tab) == Some(&tree) {
                continue;
            }
            let arranged = match &tree {
                Some(tree) => self.wm.arrange(&tab, tree).await,
                None => Ok(()),
            };
            match arranged {
                Ok(()) => drop(self.pushed.insert(tab, tree)),
                Err(err) => eprintln!("rextile: {err:#}"),
            }
        }
    }

    /// Each tab's split tree, as far as the window manager can lay it out, by workspace.
    fn trees(&self) -> BTreeMap<String, Option<Tree>> {
        let mut open: BTreeMap<&str, BTreeSet<String>> = BTreeMap::new();
        for window in &self.windows {
            let (Some(tab), Some(block)) = (&window.hidden, class_block(&window.class)) else {
                continue;
            };
            open.entry(tab).or_default().insert(block);
        }

        let none = BTreeSet::new();
        self.sessions
            .tabs()
            .filter_map(|(s, w)| {
                let tab = workspace(&s.id, &w.id);
                let open = open.get(tab.as_str()).unwrap_or(&none);
                let tree = self.wm.arrangeable(w.tree.as_ref()?, open);
                Some((tab, tree))
            })
            .collect()
    }

    async fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::Spawn(pane) => self.launch(pane).await?,
            Action::Close { address } => self.wm.close(&address).await?,
            Action::Move { address, workspace } => self.wm.move_to(&address, &workspace).await?,
        }
        Ok(())
    }

    /// Open a pane's window in its tab's workspace.
    async fn launch(&mut self, pane: Pane) -> Result<()> {
        let endpoints = self
            .hosts
            .hosts
            .get(&pane.host)
            .map(|h| h.endpoints.clone())
            .unwrap_or_default();
        let command = self.launcher.command(&pane, &endpoints);
        self.wm
            .spawn(&command, &block_class(&pane.block), &pane.workspace)
            .await?;
        if pane.program.is_some() {
            self.ran.insert(pane.block.clone());
        }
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

/// Log a handler's failure: the daemon goes on with what it could do, and only losing the
/// ends it. Rex going away mid-request is no failure: a `Down` follows, then an `Up`, which
/// reads everything again.
fn logged(handled: Result<()>) {
    if let Err(err) = unless_lost(handled) {
        eprintln!("rextile: {err:#}");
    }
}

#[cfg(test)]
mod tests {
    use super::ipc::{MoveTab, NewSession, Rename, open};
    use super::ipc::{Request, send};
    use super::rig::{BLOCK, Rig, SESSION, TAB, one_session};
    use crate::model::Programs;
    use crate::model::{Direction, Intent, Split, TERMINAL_CREATOR, Tree, block_class, workspace};
    use crate::testing::{Answer, PATIENCE, eventually, fake_rex, scratch, view};
    use crate::wm::{Event, Rearranged, Wm};
    use serde_json::{Value, json};
    use std::collections::BTreeSet;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;
    use tokio::time::timeout;

    /// How soon a command must be answered, whatever else is slow.
    const PROMPTLY: Duration = Duration::from_secs(1);

    /// A refused request is logged, and the daemon goes on with what it could read.
    #[tokio::test]
    async fn a_refused_host_list_leaves_local_sessions_working() {
        let rig = Rig::start("refused-hosts", |method, payload| match method {
            "hosts.list" => Answer::Refuse("permission_denied"),
            _ => one_session(method, payload),
        })
        .await;

        rig.until(|listing| listing.contains(SESSION)).await;
        assert!(send(&Request::Ls).await.is_ok());
        assert!(!rig.daemon.is_finished(), "the daemon stopped");
    }

    /// A host that stops answering mid-read doesn't hold up commands on local sessions.
    #[tokio::test]
    async fn a_silent_host_leaves_local_commands_prompt() {
        let asked = Arc::new(AtomicBool::new(false));
        let attic_asked = asked.clone();
        let attic = fake_rex(&scratch("silent-attic"), move |method, _| match method {
            "session.attach_all" => Answer::Ok(json!({"sessions": [{"session_id": "session:x"}]})),
            "session.view" => {
                attic_asked.store(true, Ordering::SeqCst);
                Answer::Silence
            }
            _ => Answer::Ok(json!({})),
        });
        let rig = Rig::start("silent-host", move |method, payload| match method {
            "hosts.list" => Answer::Ok(json!({"hosts": [
                {"id": "host:attic", "label": "attic", "endpoints": [attic]},
            ]})),
            _ => one_session(method, payload),
        })
        .await;

        eventually("the attic to be read", || asked.load(Ordering::SeqCst)).await;
        let listed = timeout(PROMPTLY, send(&Request::Ls)).await;
        let listing = listed.expect("a prompt answer").unwrap();
        assert!(listing.to_string().contains(SESSION), "{listing}");
        assert!(!rig.daemon.is_finished());
    }

    /// A host that is off when the daemon starts keeps no news back, and its sessions are no
    /// news once it is on.
    #[tokio::test]
    async fn an_unread_host_silences_only_itself() {
        // Both states come from renames: the label is the state to report.
        let reported = |payload: &Value| {
            json!({"type": "session_event", "payload": {
                "session_id": SESSION, "event": {"type": "block_event", "payload": {
                    "block_id": BLOCK, "creator_name": TERMINAL_CREATOR,
                    "name": "program_status_changed", "payload": {"record": {
                        "state": payload["label"], "updated_at": "2026-12-21T00:00:00Z",
                    }},
                }},
            }})
        };
        let attic_dir = scratch("unread-attic");
        let attic = format!("unix://{}", attic_dir.join("rex.sock").display());
        let rig = Rig::start("unread-host", move |method, payload| match method {
            "hosts.list" => Answer::Ok(json!({"hosts": [
                {"id": "host:attic", "label": "attic", "endpoints": [attic]},
            ]})),
            "session.set_label" => Answer::Then(json!({}), vec![reported(payload)]),
            _ => one_session(method, payload),
        })
        .await;
        rig.until(|listing| listing.contains(SESSION)).await;
        let (mut events, _open) = open(&Request::Events).await.unwrap();
        let mut told_after = async |state: &str| {
            let rename = Rename {
                target: SESSION.into(),
                label: state.into(),
            };
            send(&Request::Rename(rename)).await.unwrap();
            let line = timeout(PATIENCE, events.next_line()).await;
            let line = line.expect("an event").unwrap().unwrap();
            serde_json::from_str::<Value>(&line).unwrap()
        };

        let told = told_after("blocked").await;
        assert_eq!(told["level"], "needs_user", "{told}");

        const ATTICS: &str = "session:00000000-0000-0000-0000-0000000000a0";
        fake_rex(&attic_dir, |method, _| match method {
            "session.attach_all" => Answer::Ok(json!({"sessions": [{"session_id": ATTICS}]})),
            "session.view" => Answer::Ok(view(ATTICS, "window:attic", &["block:attic"])),
            _ => Answer::Ok(json!({})),
        });
        rig.until(|listing| listing.contains(ATTICS)).await;
        let told = told_after("working").await;
        assert_eq!(told["level"], "working", "{told}");
    }

    /// Every device can share one list of hosts, which then names the configured server too.
    #[tokio::test]
    async fn the_configured_servers_sessions_stay_its_own() {
        const SERVER_ID: &str = "eb5e47f5-7843-4736-b18e-4e37daedd952";
        let itself = scratch("twin-host").join("rex.sock");
        let itself = format!("unix://{}", itself.display());
        let rig = Rig::start("twin-host", move |method, payload| match method {
            "server.status" => Answer::Ok(json!({"host_id": SERVER_ID})),
            "hosts.list" => Answer::Ok(json!({"hosts": [
                {"id": "host:desk", "label": "desk", "endpoints": [itself]},
            ]})),
            "session.create" => Answer::Ok(json!({
                "session_id": SESSION, "initial_windows": [{"window_id": TAB}],
            })),
            _ => one_session(method, payload),
        })
        .await;
        rig.until(|listing| {
            let listing: Value = serde_json::from_str(listing).unwrap();
            listing["hosts"][0] == json!({"label": "desk", "connected": true})
        })
        .await;

        let own = |listing: Value| listing["sessions"][0]["host"].is_null();
        assert!(own(send(&Request::Ls).await.unwrap()), "as read");

        let new = NewSession {
            label: None,
            host: Some("desk".into()),
        };
        send(&Request::New(new)).await.unwrap();
        assert!(own(send(&Request::Ls).await.unwrap()), "after a change");
    }

    /// A change made here is read back at once, with whatever else changed: Rex's own event for
    /// it is then skipped.
    #[tokio::test]
    async fn a_block_that_comes_with_a_change_gets_its_window() {
        const ADDED: &str = "block:00000000-0000-0000-0000-00000000dddd";
        let changes = [
            Request::Rename(Rename {
                target: SESSION.into(),
                label: "work".into(),
            }),
            Request::MoveTab(MoveTab {
                tab: TAB.into(),
                before: None,
                to: None,
            }),
        ];
        for (nth, change) in changes.iter().enumerate() {
            let changed = AtomicBool::new(false);
            let rig = Rig::start(&format!("added-{nth}"), move |method, payload| {
                if matches!(method, "session.set_label" | "session.move_window") {
                    changed.store(true, Ordering::SeqCst);
                }
                if method != "session.view" || !changed.load(Ordering::SeqCst) {
                    return one_session(method, payload);
                }
                let mut view = view(SESSION, TAB, &[BLOCK, ADDED]);
                view["revision"] = json!(2);
                Answer::Ok(view)
            })
            .await;
            rig.until(|listing| listing.contains(SESSION)).await;
            send(&Request::Show(TAB.into())).await.unwrap();

            send(change).await.unwrap();
            assert_eq!(
                rig.wm.classes(&workspace(SESSION, TAB)),
                BTreeSet::from([block_class(BLOCK), block_class(ADDED)]),
                "after {change:?}"
            );
            rig.daemon.abort();
        }
    }

    /// The layout takes up a drag at once. If Rex never hears of it, Rex's tree goes back in.
    #[tokio::test]
    async fn a_resize_rex_misses_is_undone() {
        const OTHER: &str = "block:00000000-0000-0000-0000-00000000dddd";
        for name in ["refused", "away"] {
            let rig = Rig::start(
                &format!("missed-{name}"),
                move |method, payload| match method {
                    "session.view" => Answer::Ok(view(SESSION, TAB, &[BLOCK, OTHER])),
                    "session.resize_pane" if name == "refused" => Answer::Refuse("internal"),
                    "session.resize_pane" => Answer::HangUp,
                    _ => one_session(method, payload),
                },
            )
            .await;
            rig.until(|listing| listing.contains(OTHER)).await;

            let given = side_by_side(OTHER, 0.5);
            assert_eq!(rig.wm.arranged(), std::slice::from_ref(&given), "{name}");
            rig.wm.tell(Event::Arranged(Intent::Resize {
                direction: Direction::Horizontal,
                before: BLOCK.into(),
                after: OTHER.into(),
                ratio: 0.7,
            }));
            eventually("Rex's tree to go back in", || {
                rig.wm.arranged() == [given.clone(), given.clone()]
            })
            .await;
            rig.daemon.abort();
        }
    }

    /// Where only the windows tell what the user did, Rex gets it, and they aren't laid out again.
    #[tokio::test]
    async fn a_resize_no_event_tells_reaches_rex() {
        const OTHER: &str = "block:00000000-0000-0000-0000-00000000dddd";
        let resized = Arc::new(AtomicBool::new(false));
        let rex_resized = resized.clone();
        let rig = Rig::start("untold-resize", move |method, payload| {
            if method == "session.resize_pane" {
                assert_eq!(payload["ratio"], 0.7);
                rex_resized.store(true, Ordering::SeqCst);
            }
            if method != "session.view" {
                return one_session(method, payload);
            }
            let mut view = view(SESSION, TAB, &[BLOCK, OTHER]);
            if rex_resized.load(Ordering::SeqCst) {
                view["revision"] = json!(2);
                view["windows"][0]["layers"][0]["layout"]["split"]["ratio"] = json!(0.7);
            }
            Answer::Ok(view)
        })
        .await;
        rig.until(|listing| listing.contains(OTHER)).await;

        rig.wm.rearrange(Rearranged {
            tab: workspace(SESSION, TAB),
            was: side_by_side(OTHER, 0.5),
            now: side_by_side(OTHER, 0.7),
        });
        eventually("Rex to be told", || resized.load(Ordering::SeqCst)).await;
        // Answered only after the daemon is done with the change.
        send(&Request::Show(TAB.into())).await.unwrap();
        assert_eq!(rig.wm.arranged(), [side_by_side(OTHER, 0.5)]);
    }

    /// The tab's block and `other` next to each other.
    fn side_by_side(other: &str, ratio: f64) -> Tree {
        Tree::Split(Box::new(Split {
            direction: Direction::Horizontal,
            ratio,
            before: Tree::Leaf(BLOCK.into()),
            after: Tree::Leaf(other.into()),
        }))
    }

    /// Listing ports asks every pane, and one that never answers takes up the whole timeout.
    #[tokio::test]
    async fn a_silent_pane_leaves_other_commands_prompt() {
        for (name, request) in [("ports", Request::Ports), ("actions", Request::Actions)] {
            let asked = Arc::new(AtomicBool::new(false));
            let pane_asked = asked.clone();
            let rig = Rig::start(&format!("silent-{name}"), move |method, payload| {
                if method != "block.method" || payload["method"] != "ports" {
                    return one_session(method, payload);
                }
                pane_asked.store(true, Ordering::SeqCst);
                Answer::Silence
            })
            .await;
            rig.until(|listing| listing.contains(SESSION)).await;

            let slow = tokio::spawn(async move { send(&request).await });
            eventually("the pane to be asked", || asked.load(Ordering::SeqCst)).await;
            let listed = timeout(PROMPTLY, send(&Request::Ls)).await;
            assert!(listed.is_ok_and(|l| l.is_ok()), "ls during {name}");
            assert!(slow.await.unwrap().is_ok(), "{name}");
            rig.daemon.abort();
        }
    }

    /// One pane that never answers doesn't hide what the others listen on.
    #[tokio::test]
    async fn a_silent_pane_leaves_other_ports_listed() {
        const QUIET: &str = "block:00000000-0000-0000-0000-00000000dddd";
        let rig = Rig::start("other-ports", |method, payload| match method {
            "session.view" => Answer::Ok(view(SESSION, TAB, &[BLOCK, QUIET])),
            "block.method" if payload["method"] != "ports" => one_session(method, payload),
            "block.method" if payload["block_id"] == QUIET => Answer::Silence,
            "block.method" => {
                Answer::Ok(json!({"ports": [{"port": 5173, "address": "127.0.0.1"}]}))
            }
            _ => one_session(method, payload),
        })
        .await;
        rig.until(|listing| listing.contains(QUIET)).await;

        let ports = send(&Request::Ports).await.unwrap();
        assert_eq!(ports[0]["listener"]["port"], 5173, "{ports}");
    }

    /// One session that can't be read doesn't keep the others out.
    #[tokio::test]
    async fn a_refused_view_leaves_other_sessions_working() {
        // Read first: IDs are read in order.
        const OTHER: &str = "session:00000000-0000-0000-0000-000000000001";
        let rig = Rig::start("refused-view", |method, payload| match method {
            "session.attach_all" => Answer::Ok(json!({"sessions": [
                {"session_id": OTHER}, {"session_id": SESSION},
            ]})),
            "session.view" if payload["session_id"] == OTHER => Answer::Refuse("internal"),
            _ => one_session(method, payload),
        })
        .await;

        rig.until(|listing| listing.contains(SESSION)).await;
    }

    /// A label two sessions share names neither, whatever is asked of it.
    #[tokio::test]
    async fn a_shared_label_is_refused() {
        const TWIN: &str = "session:00000000-0000-0000-0000-0000000000a0";
        const TWINS_TAB: &str = "window:00000000-0000-0000-0000-0000000000b0";
        let rig = Rig::start("shared-label", |method, payload| match method {
            "session.attach_all" => Answer::Ok(json!({"sessions": [
                {"session_id": SESSION}, {"session_id": TWIN},
            ]})),
            "session.view" if payload["session_id"] == TWIN => {
                Answer::Ok(view(TWIN, TWINS_TAB, &["block:twin"]))
            }
            "session.new_window" => Answer::Ok(json!({"window_id": TAB})),
            _ => one_session(method, payload),
        })
        .await;
        rig.until(|listing| listing.contains(SESSION) && listing.contains(TWIN))
            .await;

        let asking = |target: &str| {
            let target = target.to_string();
            [
                Request::Show(target.clone()),
                Request::Hide(target.clone()),
                Request::Toggle(Some(target.clone())),
                Request::NewTab(target.clone()),
                Request::Rename(Rename {
                    target: target.clone(),
                    label: "play".into(),
                }),
                Request::MoveTab(MoveTab {
                    tab: TAB.into(),
                    before: None,
                    to: Some(target.clone()),
                }),
                Request::Kill(target),
            ]
        };
        for request in asking("work") {
            let refused = send(&request).await;
            let refused = refused.expect_err(&format!("{request:?}")).to_string();
            assert!(
                refused.contains(SESSION) && refused.contains(TWIN),
                "{request:?}: {refused}"
            );
        }
        for request in asking(TWIN) {
            let done = send(&request).await;
            assert!(done.is_ok(), "{request:?}: {done:?}");
        }
    }

    /// A shell's window closed by hand comes back at once; a user's program that quit runs again
    /// only when its tab is next shown.
    #[tokio::test]
    async fn a_program_that_quit_runs_again_when_its_tab_is_shown() {
        const CANVAS: &str = "com.example.canvas.page";
        const PAGE: &str = "block:00000000-0000-0000-0000-00000000dddd";
        let programs = Programs::from([(CANVAS.into(), "my-canvas".into())]);
        let rig = Rig::with("program-quits", programs, |method, payload| match method {
            "session.view" => {
                let mut view = view(SESSION, TAB, &[BLOCK, PAGE]);
                let page = &mut view["windows"][0]["layers"][0]["blocks"][1];
                page["flavor"] = json!(CANVAS);
                page["ui"] = json!(["web"]);
                Answer::Ok(view)
            }
            _ => one_session(method, payload),
        })
        .await;
        rig.until(|listing| listing.contains(PAGE)).await;

        let tab = workspace(SESSION, TAB);
        let (shell, page) = (block_class(BLOCK), block_class(PAGE));
        let both = BTreeSet::from([shell.clone(), page.clone()]);
        rig.wm.show(&tab).await.unwrap();
        eventually("both windows", || rig.wm.classes(&tab) == both).await;

        rig.wm.quit(&page).await;
        rig.wm.quit(&shell).await;
        eventually("the shell's window again", || rig.wm.spawns(&shell) == 2).await;
        assert_eq!(rig.wm.spawns(&page), 1);

        rig.wm.hide(&tab).await.unwrap();
        rig.wm.show(&tab).await.unwrap();
        eventually("the program again", || rig.wm.classes(&tab) == both).await;
        assert_eq!(rig.wm.spawns(&page), 2);
    }
}
