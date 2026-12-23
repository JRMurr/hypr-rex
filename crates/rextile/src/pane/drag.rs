//! Files dragged between a pane and other apps. Rex tells what is under the pointer and takes
//! what is dropped; the local terminal starts and receives the drags.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, percent_encode};
use rex_client::{
    Server,
    control::{Block, Control, Refusal},
    cp,
};
use rextile_vt::drag::{self, Cell, Event, Files, Verdict};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

/// What a drag may copy here from another machine, in bytes.
const MOST_COPIED: u64 = 10 << 20;
const MEBIBYTE: u64 = 1 << 20;
const DIRECTORY: &str = "directory";
const FILE_SCHEME: &str = "file://";
/// What a path keeps as it is in a URL.
const IN_PATHS: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// What came of asking Rex, or of a copy.
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Offer(Offer),
    /// Something to tell the user.
    Say(String),
}

/// Files of this machine for other apps.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    /// Where they are on the block's machine.
    sources: Vec<String>,
    files: Vec<PathBuf>,
}

/// The drag that began in this pane.
#[derive(Debug, Default)]
enum Own {
    #[default]
    None,
    /// The terminal has yet to take it.
    Offered(Offer),
    Underway,
}

/// Whether the block's files are this machine's.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Place {
    Here,
    Elsewhere,
    /// On a host that only its server reaches.
    Beyond,
}

pub struct Drags {
    server: Server,
    outcomes: mpsc::UnboundedSender<Outcome>,
    /// `None` for a block without files to drag.
    place: Option<Place>,
    own: Own,
    /// Copied for a drag that ended too early, for the next one.
    ready: Option<Offer>,
    /// What another app's drag has.
    over: Files,
    /// Where a drop landed, and as much of its file list as arrived.
    drop: Option<(Cell, Vec<u8>)>,
}

impl Drags {
    pub fn new(server: Server) -> (Self, mpsc::UnboundedReceiver<Outcome>) {
        let (outcomes, received) = mpsc::unbounded_channel();
        let drags = Self {
            server,
            outcomes,
            place: None,
            own: Own::default(),
            ready: None,
            over: Files::None,
            drop: None,
        };
        (drags, received)
    }

    /// Learn whether the block has files to drag.
    pub async fn look(&mut self, control: &Control, block: &Block) -> Result<()> {
        #[derive(Deserialize)]
        struct Blocks {
            blocks: Option<Vec<Listed>>,
        }
        #[derive(Deserialize)]
        struct Listed {
            block_id: String,
            #[serde(default)]
            drag: bool,
            host: Option<String>,
        }
        let blocks: Blocks = control
            .call("session.list_blocks", json!({"session_id": block.session}))
            .await?;
        let mut blocks = blocks.blocks.unwrap_or_default().into_iter();
        let listed = blocks.find(|listed| listed.block_id == block.id && listed.drag);
        self.place = listed.map(|listed| match listed.host {
            Some(_) => Place::Beyond,
            None if self.server.is_here() => Place::Here,
            None => Place::Elsewhere,
        });
        Ok(())
    }

    /// What has the local terminal take part, after each reset.
    pub fn setup(&self) -> Vec<u8> {
        match self.place {
            Some(_) => [drag::OFFER_DRAGS, drag::TAKE_DROPS].concat(),
            None => Vec::new(),
        }
    }

    /// Act on what the terminal tells. Gives the answer to it.
    pub fn event(&mut self, event: Event, control: &Control, block: &Block) -> Vec<u8> {
        let Some(place) = self.place else {
            return Vec::new();
        };
        match event {
            Event::Grabbed(at) => {
                let grab = Grab {
                    control: control.clone(),
                    block: block.clone(),
                    server: self.server.clone(),
                    place,
                    ready: self.ready.take(),
                };
                self.spawn(async move { grab.offer(at).await });
            }
            Event::Started => self.own = Own::Underway,
            Event::Refused => {
                if let Own::Offered(offer) = std::mem::take(&mut self.own)
                    && place == Place::Elsewhere
                {
                    self.say(format!("{} copied: drag again", names(&offer.sources)));
                    self.ready = Some(offer);
                }
            }
            Event::Ended => self.own = Own::None,

            Event::Over { files } => {
                self.over = files.unwrap_or(self.over);
                return drag::judge(self.verdict(self.over));
            }
            Event::Left => self.over = Files::None,
            Event::Dropped { at, files } => {
                self.over = Files::None;
                let Files::At(list) = files else {
                    return drag::finish(Verdict::Refuse);
                };
                if self.verdict(files) == Verdict::Refuse {
                    return drag::finish(Verdict::Refuse);
                }
                self.drop = Some((at, Vec::new()));
                return drag::ask(list);
            }
            Event::Data(data) if data.is_empty() => {
                let Some((at, list)) = self.drop.take() else {
                    return Vec::new();
                };
                let (control, block) = (control.clone(), block.clone());
                let server = self.server.clone();
                self.spawn(async move { put(control, block, server, place, at, &list).await });
                return drag::finish(Verdict::Copy);
            }
            Event::Data(data) => {
                if let Some((_, list)) = &mut self.drop {
                    list.extend(data);
                }
            }
            Event::Failed => {
                self.drop = None;
                return drag::finish(Verdict::Refuse);
            }
        }
        Vec::new()
    }

    /// What to write to the terminal for an outcome.
    pub fn outcome(&mut self, outcome: Outcome) -> Vec<u8> {
        match outcome {
            Outcome::Offer(offer) => {
                let list = file_list(&offer.files);
                self.own = Own::Offered(offer);
                drag::offer(&list)
            }
            Outcome::Say(text) => notification(&text),
        }
    }

    /// Files of another app may drop here; the pane's own are where they came from.
    fn verdict(&self, files: Files) -> Verdict {
        match (files, &self.own) {
            (Files::At(_), Own::None) => Verdict::Copy,
            _ => Verdict::Refuse,
        }
    }

    fn spawn(&self, work: impl Future<Output = Result<Option<Outcome>>> + Send + 'static) {
        let outcomes = self.outcomes.clone();
        tokio::spawn(async move {
            let outcome = work
                .await
                .unwrap_or_else(|err| Some(Outcome::Say(format!("{err:#}"))));
            if let Some(outcome) = outcome {
                // Fails only once the pane is gone.
                let _ = outcomes.send(outcome);
            }
        });
    }

    fn say(&self, text: String) {
        // The pane holds the receiver.
        let _ = self.outcomes.send(Outcome::Say(text));
    }
}

/// A drag that begins in the pane.
struct Grab {
    control: Control,
    block: Block,
    server: Server,
    place: Place,
    ready: Option<Offer>,
}

impl Grab {
    /// `None` when there is nothing to drag at `at`.
    async fn offer(self, at: Cell) -> Result<Option<Outcome>> {
        #[derive(Deserialize)]
        struct Dragged {
            items: Option<Vec<Item>>,
        }
        #[derive(Deserialize)]
        struct Item {
            path: Option<String>,
        }
        let args = json!({"at": {"x": at.x, "y": at.y}});
        let dragged: Dragged = self.control.terminal(&self.block, "drag", args).await?;
        let items = dragged.items.unwrap_or_default().into_iter();
        let sources: Vec<String> = items.filter_map(|item| item.path).collect();
        if sources.is_empty() {
            return Ok(None);
        }

        let files = match self.place {
            Place::Here => sources.iter().map(PathBuf::from).collect(),
            Place::Beyond => anyhow::bail!("can't drag from another host yet"),
            Place::Elsewhere => match self.ready {
                Some(ready) if ready.sources == sources => ready.files,
                _ => {
                    let size = size(&self.control, &self.block, &sources).await?;
                    if size > MOST_COPIED {
                        return Ok(Some(Outcome::Say(too_big(&sources, size))));
                    }
                    copy_here(&self.server, &sources).await?
                }
            },
        };
        Ok(Some(Outcome::Offer(Offer { sources, files })))
    }
}

fn too_big(sources: &[String], size: u64) -> String {
    format!(
        "{} is {} MB: too big to drag from another machine. Use rex cp",
        names(sources),
        size / MEBIBYTE
    )
}

/// The bytes that files of the block's machine come to, with all in folders. Rex refuses paths
/// that don't exist.
async fn size(control: &Control, block: &Block, paths: &[String]) -> Result<u64> {
    #[derive(Deserialize)]
    struct Download {
        size: u64,
    }
    // Prepares a download, which Rex gives up when nobody comes for it.
    let args = json!({
        "ref": format!("download:{}", Uuid::new_v4()),
        "paths": paths.iter().map(|path| cp::literal(path)).collect::<Vec<_>>(),
        "recursive": true,
    });
    let download: Download = control.terminal(block, "download_begin", args).await?;
    Ok(download.size)
}

async fn copy_here(server: &Server, sources: &[String]) -> Result<Vec<PathBuf>> {
    let folder = cp::folder()?;
    let mut args: Vec<OsString> = Vec::new();
    args.extend(
        sources
            .iter()
            .map(|source| format!(":{}", cp::literal(source)).into()),
    );
    args.push(folder.clone().into());
    if let Err(err) = cp::run(server, &args).await {
        // Part of it may be there. What can't be removed stays until /tmp is cleared.
        let _ = std::fs::remove_dir_all(&folder);
        return Err(err);
    }

    let names = sources.iter().map(|source| Path::new(source).file_name());
    names
        .map(|name| Ok(folder.join(name.context("a file without a name")?)))
        .collect()
}

/// Give the block what was dropped on it.
async fn put(
    control: Control,
    block: Block,
    server: Server,
    place: Place,
    at: Cell,
    list: &[u8],
) -> Result<Option<Outcome>> {
    let files = dropped(list);
    ensure!(!files.is_empty(), "only files can be dropped here");

    match place {
        Place::Beyond => anyhow::bail!("can't copy to another host yet"),
        // Rex copies them itself, and shows that in the pane.
        Place::Here => {
            let items: Vec<Value> = files.iter().map(|file| item(file)).collect();
            let args = json!({"at": {"x": at.x, "y": at.y}, "items": items});
            control.terminal::<Value>(&block, "drop", args).await?;
            Ok(None)
        }
        Place::Elsewhere => {
            let folder = folder(&control, &block).await?;
            for file in &files {
                let name = file.file_name().context("a file without a name")?;
                let name = name.to_string_lossy();
                ensure!(
                    is_free(&control, &block, format!("{folder}/{name}")).await?,
                    "{name} is already there"
                );
            }
            let mut args: Vec<OsString> = files.iter().map(Into::into).collect();
            args.push(format!(":{folder}/").into());
            cp::run(&server, &args).await?;
            // The browser doesn't notice them by itself. Before Rex 1.1.0-preview.3 it can't be told.
            let _ = control.terminal::<Value>(&block, "reload", json!({})).await;
            let copied = names(files.iter().map(|file| file.to_string_lossy()));
            Ok(Some(Outcome::Say(format!("{copied} copied"))))
        }
    }
}

fn item(file: &Path) -> Value {
    json!({
        "kind": if file.is_dir() { DIRECTORY } else { "file" },
        "name": file.file_name().map(OsStr::to_string_lossy),
        "path": file.to_string_lossy(),
    })
}

/// The folder a file browser shows.
async fn folder(control: &Control, block: &Block) -> Result<String> {
    let answer: Value = control.terminal(block, "pwd", json!({})).await?;
    let url = answer["pwd"].as_str().context("the pane has no folder")?;
    let path = path(url).context("the pane's folder has no path")?;
    let path = path.to_str().context("the pane's folder isn't UTF-8")?;
    Ok(path.trim_end_matches('/').into())
}

/// Whether nothing has this path yet: `rex cp` would replace it.
async fn is_free(control: &Control, block: &Block, path: String) -> Result<bool> {
    match size(control, block, &[path]).await {
        Ok(_) => Ok(false),
        Err(err) if err.is::<Refusal>() => Ok(true),
        Err(err) => Err(err),
    }
}

/// The names at the end of some paths.
fn names(paths: impl IntoIterator<Item = impl AsRef<str>>) -> String {
    let names = paths.into_iter().map(|path| {
        let path = path.as_ref();
        path.rsplit('/').next().unwrap_or(path).to_string()
    });
    names.collect::<Vec<_>>().join(", ")
}

/// A desktop notification: the pane's screen is its program's.
fn notification(text: &str) -> Vec<u8> {
    let text: String = text.chars().filter(|c| !c.is_control()).collect();
    format!("\x1b]9;{text}\x1b\\").into_bytes()
}

/// `text/uri-list`. Folders end in a slash.
fn file_list(files: &[PathBuf]) -> String {
    let lines = files.iter().map(|file| {
        let path = percent_encode(file.as_os_str().as_bytes(), IN_PATHS);
        let slash = if file.is_dir() { "/" } else { "" };
        format!("{FILE_SCHEME}{path}{slash}\r\n")
    });
    lines.collect()
}

/// The files in a `text/uri-list`.
fn dropped(list: &[u8]) -> Vec<PathBuf> {
    let list = String::from_utf8_lossy(list);
    list.lines().filter_map(path).collect()
}

/// The path of a `file://` URL, whatever host it names.
fn path(url: &str) -> Option<PathBuf> {
    let rest = url.trim().strip_prefix(FILE_SCHEME)?;
    let path = &rest[rest.find('/')?..];
    let path: Vec<u8> = percent_decode_str(path).collect();
    Some(OsString::from_vec(path).into())
}

#[cfg(test)]
mod tests;
