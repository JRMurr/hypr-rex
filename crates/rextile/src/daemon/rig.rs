//! A daemon running against a fake Rex and a fake window manager, for tests.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::task::JoinHandle;

use super::{Launcher, last::Last, run_in};
use crate::model::Programs;
use crate::testing::{Answer, FakeWm, PATIENCE, fake_rex, scratch, view};
use rextile_pane::ipc::{Request, send};

pub const SESSION: &str = "session:00000000-0000-0000-0000-00000000aaaa";
pub const TAB: &str = "window:00000000-0000-0000-0000-00000000bbbb";
pub const BLOCK: &str = "block:00000000-0000-0000-0000-00000000cccc";

/// The picker the daemon was started with.
pub const PICKER: &str = "wofi --dmenu";

pub struct Rig {
    pub daemon: JoinHandle<anyhow::Result<()>>,
    pub wm: FakeWm,
    endpoint: String,
    launcher: Launcher,
    dir: PathBuf,
}

impl Rig {
    /// A daemon following a Rex that answers with `handler`. The daemon's socket and files go
    /// in a directory of the test's own.
    pub async fn start(
        name: &str,
        handler: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static,
    ) -> Self {
        Self::with(name, Programs::new(), handler).await
    }

    /// The same, for a user with `programs`.
    pub async fn with(
        name: &str,
        programs: Programs,
        handler: impl Fn(&str, &Value) -> Answer + Send + Sync + 'static,
    ) -> Self {
        let dir = scratch(name);
        // SAFETY: nextest runs each test in its own process, and nothing reads the environment
        // concurrently yet.
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };

        let endpoint = fake_rex(&dir, handler);
        let wm = FakeWm::default();
        let launcher = Launcher {
            terminal: "ghostty".into(),
            term: None,
            rex: "rex".into(),
            exe: "rextile".into(),
            spawn_timeout: Duration::from_secs(60),
            programs: Arc::new(programs),
        };
        let daemon = run(&wm, &endpoint, &launcher, &dir);
        Self {
            daemon,
            wm,
            endpoint,
            launcher,
            dir,
        }
    }

    /// Stop the daemon and start another, over the same Rex and windows.
    pub async fn restart(&mut self) {
        self.daemon.abort();
        let _ = (&mut self.daemon).await;
        std::fs::remove_file(rextile_pane::ipc::socket().unwrap()).unwrap();
        self.daemon = run(&self.wm, &self.endpoint, &self.launcher, &self.dir);
    }

    /// Wait until `ls --json` gives what `check` accepts, or fail if the daemon stops first.
    pub async fn until(&self, check: impl Fn(&str) -> bool) {
        let deadline = tokio::time::Instant::now() + PATIENCE;
        loop {
            assert!(!self.daemon.is_finished(), "the daemon stopped");
            if let Ok(listing) = send(&Request::Ls).await
                && check(&listing.to_string())
            {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "timed out");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
}

fn run(
    wm: &FakeWm,
    endpoint: &str,
    launcher: &Launcher,
    dir: &Path,
) -> JoinHandle<anyhow::Result<()>> {
    let listener = UnixListener::bind(rextile_pane::ipc::socket().unwrap()).unwrap();
    tokio::spawn(run_in(
        Arc::new(wm.clone()),
        endpoint.into(),
        launcher.clone(),
        None,
        PICKER.into(),
        Last::read(dir.join("last-tab")),
        listener,
    ))
}

/// The answers of a Rex holding one session with one tab of one block.
pub fn one_session(method: &str, _payload: &Value) -> Answer {
    match method {
        "server.status" => Answer::Ok(json!({})),
        "session.attach_all" => Answer::Ok(json!({"sessions": [{"session_id": SESSION}]})),
        "session.view" => Answer::Ok(view(SESSION, TAB, &[BLOCK])),
        "hosts.list" => Answer::Ok(json!({"hosts": []})),
        _ => Answer::Ok(json!({})),
    }
}
