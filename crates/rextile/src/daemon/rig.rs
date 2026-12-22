//! A daemon running against a fake Rex and a fake window manager, for tests.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{Value, json};
use tokio::net::UnixListener;
use tokio::task::JoinHandle;

use super::ipc::{Request, send};
use super::{Launcher, last::Last, run_in};
use crate::config::Programs;
use crate::testing::{Answer, FakeWm, PATIENCE, fake_rex, scratch, view};

pub const SESSION: &str = "session:00000000-0000-0000-0000-00000000aaaa";
pub const TAB: &str = "window:00000000-0000-0000-0000-00000000bbbb";
pub const BLOCK: &str = "block:00000000-0000-0000-0000-00000000cccc";

/// The picker the daemon was started with.
pub const PICKER: &str = "wofi --dmenu";

pub struct Rig {
    pub daemon: JoinHandle<anyhow::Result<()>>,
    pub wm: FakeWm,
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
        let listener = UnixListener::bind(super::ipc::socket().unwrap()).unwrap();
        let launcher = Launcher {
            terminal: "ghostty".into(),
            rex: "rex".into(),
            exe: "rextile".into(),
            spawn_timeout: Duration::from_secs(60),
            programs: Arc::new(programs),
        };
        let last = Last::read(dir.join("last-tab"));
        let daemon = tokio::spawn(run_in(
            Arc::new(wm.clone()),
            endpoint,
            launcher,
            None,
            PICKER.into(),
            last,
            listener,
        ));
        Self { daemon, wm }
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
