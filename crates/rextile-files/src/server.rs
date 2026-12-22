//! What the browser asks of Rex.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use percent_encoding::percent_decode_str;
use rex_client::{
    Server,
    control::{Block, Control, lost},
    data::Stream,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    process::Command,
    sync::Mutex,
    task::spawn_blocking,
    time::{sleep, timeout},
};

use crate::contents::Contents;
use crate::folder::Listing;

const ATTACH: &str = "session.attach";
const SHELL: &str = "com.superlogical.terminal.shell";
/// Only terminals list folders, so the browser keeps one that does nothing else.
const HELPER_COMMAND: [&str; 2] = ["sleep", "infinity"];
const HOME: &str = "~";
/// How long Rex's own browser may take to say where it is.
const START_PATIENCE: Duration = Duration::from_secs(3);
const START_POLL: Duration = Duration::from_millis(50);

/// Whether the pane's files are this machine's own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    Here,
    Elsewhere,
}

/// A file browser's pane, and the machine it is on.
pub struct Files {
    endpoint: String,
    control: Mutex<Control>,
    pane: Block,
    helper: Block,
    /// The host the pane runs on, when not the server.
    host: Option<String>,
}

#[derive(Deserialize)]
struct Blocks {
    blocks: Option<Vec<Listed>>,
}

#[derive(Deserialize)]
struct Listed {
    block_id: String,
    #[serde(default)]
    label: String,
    #[serde(default)]
    host: Option<String>,
}

impl Files {
    pub async fn connect(endpoint: &str, pane: Block) -> Result<Self> {
        let control = connect(endpoint, &pane.session).await?;
        let blocks: Blocks = control
            .call("session.list_blocks", json!({"session_id": pane.session}))
            .await?;
        let blocks = blocks.blocks.unwrap_or_default();
        let host = blocks
            .iter()
            .find(|block| block.block_id == pane.id)
            .context("the pane is gone")?
            .host
            .clone();

        // One may be left from a browser that was killed.
        let label = format!("rextile-files {}", pane.id);
        let helper = match blocks.into_iter().find(|block| block.label == label) {
            Some(left) => left.block_id,
            None => start_helper(&control, &pane, &label, host.as_deref()).await?,
        };
        Ok(Self {
            endpoint: endpoint.into(),
            control: Mutex::new(control),
            helper: Block {
                session: pane.session.clone(),
                id: helper,
            },
            pane,
            host,
        })
    }

    pub fn place(&self) -> Place {
        let unix = self.endpoint.starts_with("unix:") || self.endpoint.starts_with('/');
        if unix && self.host.is_none() {
            Place::Here
        } else {
            Place::Elsewhere
        }
    }

    /// Where Rex's own browser in the pane is, which it tells only once it is watched; else home.
    pub async fn start(&self) -> String {
        match timeout(START_PATIENCE, self.pwd()).await {
            Ok(Ok(folder)) => folder,
            _ => HOME.into(),
        }
    }

    async fn pwd(&self) -> Result<String> {
        #[derive(Deserialize)]
        struct Reported {
            pwd: Option<String>,
        }
        let control = self.control.lock().await.clone();
        let _watched = Stream::open(&Server::parse(&self.endpoint), &control, &self.pane).await?;
        loop {
            let reported: Reported = control.terminal(&self.pane, "pwd", json!({})).await?;
            if let Some(pwd) = reported.pwd {
                return Ok(folder_of(&pwd));
            }
            sleep(START_POLL).await;
        }
    }

    pub async fn list(&self, folder: &str) -> Result<Listing> {
        let args = json!({"path": folder, "files": true});
        let mut control = self.control.lock().await;
        let listing = match control.terminal(&self.helper, "list_dir", &args).await {
            Err(err) if lost(&err) => {
                *control = connect(&self.endpoint, &self.pane.session).await?;
                control.terminal(&self.helper, "list_dir", &args).await
            }
            answered => answered,
        };
        // Other calls needn't wait for the disk.
        drop(control);

        let mut listing: Listing = listing?;
        match listing.status.as_str() {
            "ok" if self.place() == Place::Elsewhere => Ok(listing),
            "ok" => Ok(spawn_blocking(move || {
                listing.detail();
                listing
            })
            .await?),
            "missing" => bail!("{folder} doesn't exist"),
            "not_dir" => bail!("{folder} isn't a folder"),
            "denied" => bail!("{folder} can't be read"),
            other => bail!("{folder}: {other}"),
        }
    }

    /// Read a file, which must be this machine's.
    pub async fn read(&self, path: String) -> Result<Contents> {
        spawn_blocking(move || Contents::read(Path::new(&path))).await?
    }

    /// Open a file in a new pane beside the browser's.
    pub async fn open(&self, path: &str) -> Result<()> {
        ensure!(
            self.host.is_none(),
            "Rex can't open files on another host yet"
        );
        let args = json!({
            "session_id": self.pane.session,
            "opener": self.pane.id,
            "items": [{"kind": "file", "path": path}],
        });
        self.control
            .lock()
            .await
            .call::<Value>("session.open_items", args)
            .await?;
        Ok(())
    }

    /// Copy this machine's `sources` into a folder. Nothing there is replaced.
    pub async fn put(&self, sources: &[PathBuf], folder: &str) -> Result<()> {
        ensure!(self.host.is_none(), "can't copy to another host yet");
        let listing = self.list(folder).await?;
        ensure!(
            !listing.truncated,
            "{folder} is too large to check for files of the same name"
        );
        for source in sources {
            let name = name(source)?;
            ensure!(!listing.holds(name), "{name} is already there");
        }

        let output = Command::new("rex")
            .args(["-S", &self.endpoint, "--autostart=false", "cp", "-r", "--"])
            .args(sources)
            .arg(format!(":{}/", folder.trim_end_matches('/')))
            .stdin(Stdio::null())
            .output()
            .await
            .context("running rex cp")?;
        ensure!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr).trim()
        );
        Ok(())
    }

    /// Close the pane, as a user who is done with it.
    pub async fn close(&self) -> Result<()> {
        self.close_block(&self.pane).await
    }

    /// Close what only this browser uses. The pane stays.
    pub async fn leave(&self) -> Result<()> {
        self.close_block(&self.helper).await
    }

    async fn close_block(&self, block: &Block) -> Result<()> {
        let args = json!({"session_id": block.session, "block_id": block.id});
        self.control
            .lock()
            .await
            .call::<Value>("block.close", args)
            .await?;
        Ok(())
    }
}

/// Connect, and attach to the session: Rex refuses calls about it otherwise.
async fn connect(endpoint: &str, session: &str) -> Result<Control> {
    let (control, _) = Control::subscribe(&Server::parse(endpoint)).await?;
    control
        .call::<Value>(ATTACH, json!({"session_id": session}))
        .await?;
    Ok(control)
}

async fn start_helper(
    control: &Control,
    pane: &Block,
    label: &str,
    host: Option<&str>,
) -> Result<String> {
    #[derive(Deserialize)]
    struct Started {
        block_id: String,
    }
    let mut args = json!({
        "session_id": pane.session,
        "flavor": SHELL,
        "label": label,
        "options": {"shell": "none", "command": HELPER_COMMAND},
    });
    if let Some(host) = host {
        args["host"] = host.into();
    }
    let started: Started = control.call("session.new_block", args).await?;
    Ok(started.block_id)
}

fn name(source: &Path) -> Result<&str> {
    source
        .file_name()
        .and_then(|name| name.to_str())
        .with_context(|| format!("{} has no name to copy it by", source.display()))
}

/// The path a terminal reports: a `file://` URL, or as it is.
fn folder_of(pwd: &str) -> String {
    let Some(rest) = pwd.strip_prefix("file://") else {
        return pwd.into();
    };
    let path = rest.find('/').map_or("/", |start| &rest[start..]);
    percent_decode_str(path).decode_utf8_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use hegel::generators::from_regex;
    use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
    use rex_fake::{Answer, fake_rex, scratch};

    use super::*;

    const SESSION: &str = "session:a";
    const PANE: &str = "block:pane";
    const HELPER: &str = "block:helper";

    type Calls = Arc<Mutex<Vec<(String, Value)>>>;

    /// A server whose session holds `blocks`, and the calls it gets.
    async fn files(name: &str, blocks: Value) -> (Files, Calls) {
        let calls = Calls::default();
        let heard = calls.clone();
        let endpoint = fake_rex(&scratch(name), move |method, payload| {
            let mut heard = heard.lock().unwrap();
            let attached = heard.iter().any(|(method, _)| method == ATTACH);
            heard.push((method.into(), payload.clone()));
            if method != ATTACH && !attached {
                return Answer::Refuse("conflict");
            }
            match (method, payload["method"].as_str()) {
                ("session.list_blocks", _) => Answer::Ok(json!({"blocks": blocks})),
                ("session.new_block", _) => Answer::Ok(json!({"block_id": HELPER, "revision": 1})),
                ("block.method", Some("list_dir")) => Answer::Ok(json!({
                    "path": payload["args"]["path"],
                    "status": "ok",
                    "entries": [{"name": "report.pdf", "file": true}, {"name": "photos"}],
                    "truncated": false,
                })),
                _ => Answer::Ok(json!({})),
            }
        });
        let pane = Block {
            session: SESSION.into(),
            id: PANE.into(),
        };
        (Files::connect(&endpoint, pane).await.unwrap(), calls)
    }

    fn methods(calls: &Calls) -> Vec<String> {
        calls
            .lock()
            .unwrap()
            .iter()
            .map(|(method, _)| method.clone())
            .collect()
    }

    #[tokio::test]
    async fn a_helper_lists_the_folder() {
        let (files, calls) = files("helper", json!([{"block_id": PANE}])).await;

        let listing = files.list("/srv").await.unwrap();
        assert!(listing.holds("photos"));
        let (_, asked) = calls.lock().unwrap().last().unwrap().clone();
        assert_eq!(asked["block_id"], HELPER);

        files.leave().await.unwrap();
        let (method, closed) = calls.lock().unwrap().last().unwrap().clone();
        assert_eq!(
            (method.as_str(), &closed["block_id"]),
            ("block.close", &json!(HELPER))
        );
    }

    #[tokio::test]
    async fn a_helper_left_behind_is_used_again() {
        let left = json!([
            {"block_id": PANE},
            {"block_id": "block:other", "label": "rextile-files block:else"},
            {"block_id": HELPER, "label": format!("rextile-files {PANE}")},
        ]);
        let (files, calls) = files("left", left).await;
        files.list("/srv").await.unwrap();
        assert_eq!(
            methods(&calls),
            [ATTACH, "session.list_blocks", "block.method"]
        );
        assert_eq!(calls.lock().unwrap()[2].1["block_id"], HELPER);
    }

    #[tokio::test]
    async fn a_pane_on_another_host_gets_its_helper_there() {
        const ATTIC: &str = "host:attic";
        let (files, calls) = files("attic", json!([{"block_id": PANE, "host": ATTIC}])).await;
        assert_eq!(calls.lock().unwrap()[2].1["host"], ATTIC);
        assert_eq!(files.place(), Place::Elsewhere);
    }

    #[tokio::test]
    async fn a_drop_replaces_nothing() {
        let (files, _) = files("replace", json!([{"block_id": PANE}])).await;
        let refused = files
            .put(&["/tmp/report.pdf".into()], "/srv")
            .await
            .unwrap_err();
        assert_eq!(refused.to_string(), "report.pdf is already there");
    }

    #[hegel::test]
    fn a_reported_folder_is_read_from_its_url(tc: hegel::TestCase) {
        let folder = tc.draw(from_regex("(/[^/\\x00]{1,6}){1,3}").fullmatch(true));
        let encoded: Vec<_> = folder
            .split('/')
            .map(|part| utf8_percent_encode(part, NON_ALPHANUMERIC).to_string())
            .collect();
        assert_eq!(
            folder_of(&format!("file://attic{}", encoded.join("/"))),
            folder
        );
        assert_eq!(folder_of(&folder), folder);
    }
}
