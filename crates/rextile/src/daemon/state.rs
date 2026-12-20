//! The daemon's state as `ls --json` and `watch` give it.

use serde_json::{Value, json};

use std::process::Stdio;

use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use super::Daemon;
use crate::events::{self, Event};
use crate::listing::{BlockEntry, HostEntry, Listing, Notice, SessionEntry, TabEntry, tab_name};
use crate::model::{LOCAL, Session, Window, workspace};
use crate::status::Status;

/// Names the event to the hook.
const HOOK_EVENT_VAR: &str = "REXTILE_EVENT";

impl Daemon {
    /// Send the state to the clients that follow it, if it changed.
    pub(super) fn publish(&mut self) {
        let listing = self.listing();
        self.tell(&listing);

        let state = json!(listing).to_string();
        self.state.send_if_modified(|held| {
            let changed = *held != state;
            *held = state;
            changed
        });
    }

    /// Every session, its tabs and their blocks: what `ls` and `watch` give.
    pub(super) fn list(&self) -> Value {
        json!(self.listing())
    }

    pub(super) fn listing(&self) -> Listing {
        let sessions = self.sessions.values().map(|s| self.list_session(s));
        let hosts = self.hosts.hosts.values().filter_map(|host| {
            Some(HostEntry {
                label: host.label.clone()?,
                connected: host.control.is_some(),
            })
        });
        Listing::new(
            self.rex(LOCAL).is_ok(),
            hosts.collect(),
            sessions.collect(),
            self.listed_forwards(),
            self.last.get(),
        )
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

    /// Send what happened since the state last told, and run the hook on it.
    fn tell(&mut self, listing: &Listing) {
        // Until every host is read, its sessions would seem to come from nowhere.
        if !self.hosts.hosts.values().all(|h| h.loaded) {
            return;
        }
        let Some(told) = self.told.replace(listing.clone()) else {
            return;
        };

        for event in events::between(&told, listing) {
            let line = json!(event).to_string();
            if let Some(hook) = &self.hook {
                tokio::spawn(hook_run(hook.clone(), event, line.clone()));
            }
            // Nobody follows them: no matter.
            let _ = self.events.send(line);
        }
    }
}

/// Run the hook on one event, and report how it failed.
async fn hook_run(hook: String, event: Event, line: String) {
    let name = event.name();
    let run = async {
        let mut child = Command::new("sh")
            .args(["-c", &hook])
            .env(HOOK_EVENT_VAR, name)
            .stdin(Stdio::piped())
            .spawn()?;
        let mut stdin = child.stdin.take().expect("piped");
        stdin.write_all(line.as_bytes()).await?;
        drop(stdin);
        child.wait().await
    };
    match run.await {
        Ok(status) if status.success() => {}
        Ok(status) => eprintln!("rextile: hook on {name}: {status}"),
        Err(err) => eprintln!("rextile: hook on {name}: {err}"),
    }
}
