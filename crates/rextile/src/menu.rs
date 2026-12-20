//! `rextile menu`: pick a session or an action in a dmenu-style picker, such as rofi, and send
//! the daemon what was picked.

use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::daemon::ipc::{self, NewSession, Request};

/// The picker reads the prompt from this variable.
const PROMPT_VAR: &str = "REXTILE_PROMPT";
/// How long the menu waits for the daemon's list before showing the server offline.
const LIST_TIMEOUT: Duration = Duration::from_secs(1);

const OFFLINE: &str = "Rex offline";
const NEW_SESSION: &str = "+ New session";
const NEW_TAB: &str = "+ New tab…";
const KILL: &str = "× Kill session…";
/// The configured server, among hosts.
const HERE: &str = "local";
const YES: &str = "Yes";
const NO: &str = "No";
/// Marks the shown tab, and a session with a shown tab.
const SHOWN: &str = "●";
const HIDDEN: &str = " ";

/// The daemon's `ls` reply, as far as the menu reads it.
#[derive(Debug, Deserialize)]
pub struct Listing {
    pub sessions: Vec<ListedSession>,
    #[serde(default)]
    pub hosts: Vec<ListedHost>,
}

#[derive(Debug, Deserialize)]
pub struct ListedHost {
    pub label: String,
    pub connected: bool,
}

#[derive(Debug, Deserialize)]
pub struct ListedSession {
    pub session_id: String,
    pub label: String,
    /// The host holding it; `None` on the configured server.
    #[serde(default)]
    pub host: Option<String>,
    pub windows: Vec<ListedWindow>,
}

#[derive(Debug, Deserialize)]
pub struct ListedWindow {
    pub window_id: String,
    pub label: String,
    pub blocks: Vec<serde_json::Value>,
    pub shown: bool,
}

/// A dmenu-style picker: shows entries under a prompt, returns the line picked or typed.
pub trait Pick {
    /// `None` when the picker was dismissed.
    fn pick(&mut self, prompt: &str, entries: &[String]) -> Option<String>;
}

/// Runs a shell command, such as `rofi -dmenu`, once per pick.
pub struct Picker {
    pub command: String,
}

impl Pick for Picker {
    fn pick(&mut self, prompt: &str, entries: &[String]) -> Option<String> {
        let run = || -> Result<Option<String>> {
            let mut child = Command::new("sh")
                .args(["-c", &self.command])
                .env(PROMPT_VAR, prompt)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .with_context(|| format!("running {}", self.command))?;

            let mut stdin = child.stdin.take().context("picker stdin")?;
            for entry in entries {
                writeln!(stdin, "{entry}")?;
            }
            drop(stdin);

            let output = child.wait_with_output()?;
            if !output.status.success() {
                return Ok(None);
            }
            let picked = String::from_utf8_lossy(&output.stdout);
            Ok(Some(picked.trim_end_matches('\n').to_string()))
        };
        run().unwrap_or_else(|err| {
            eprintln!("rextile: {err:#}");
            None
        })
    }
}

/// Show the menu, and send the daemon what was picked.
pub async fn run(picker: &mut impl Pick) -> Result<()> {
    let listing = tokio::time::timeout(LIST_TIMEOUT, ipc::send(&Request::Ls))
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|value| serde_json::from_value::<Listing>(value).ok());

    let Some(request) = choose(listing.as_ref(), picker) else {
        return Ok(());
    };
    ipc::send(&request).await.map(drop)
}

/// Walk the picker from the top menu to one request. `None` when dismissed or offline.
pub fn choose(listing: Option<&Listing>, picker: &mut impl Pick) -> Option<Request> {
    let Some(listing) = listing else {
        picker.pick("rex", &[OFFLINE.to_string()]);
        return None;
    };

    let sessions = session_lines(listing);
    let mut top: Vec<String> = sessions.keys().cloned().collect();
    top.extend([NEW_SESSION, NEW_TAB, KILL].map(String::from));

    let picked = picker.pick("rex", &top)?;
    match picked.as_str() {
        NEW_SESSION => {
            let label = picker.pick("label", &[])?;
            let label = label.trim();
            Some(Request::New(NewSession {
                label: (!label.is_empty()).then(|| label.to_string()),
                host: pick_host(picker, listing)?,
            }))
        }
        NEW_TAB => {
            let session = pick_session(picker, "new tab in", &sessions)?;
            Some(Request::NewTab(session.session_id.clone()))
        }
        KILL => {
            let session = pick_session(picker, "kill", &sessions)?;
            let prompt = format!("kill {}?", session.label);
            let sure = picker.pick(&prompt, &[NO.to_string(), YES.to_string()])?;
            (sure == YES).then(|| Request::Kill(session.session_id.clone()))
        }
        line => {
            let session = sessions.get(line)?;
            if session.windows.len() <= 1 {
                return Some(Request::Toggle(Some(session.session_id.clone())));
            }
            let tabs = tab_lines(session);
            let picked = picker.pick(&session.label, &tabs.keys().cloned().collect::<Vec<_>>())?;
            let window = tabs.get(&picked)?;
            Some(Request::Toggle(Some(window.window_id.clone())))
        }
    }
}

fn pick_session<'a>(
    picker: &mut impl Pick,
    prompt: &str,
    sessions: &BTreeMap<String, &'a ListedSession>,
) -> Option<&'a ListedSession> {
    let lines: Vec<String> = sessions.keys().cloned().collect();
    let picked = picker.pick(prompt, &lines)?;
    sessions.get(&picked).copied()
}

/// A connected host, or `None` for the configured server. Asks only when there is a choice;
/// the outer `None` when dismissed.
fn pick_host(picker: &mut impl Pick, listing: &Listing) -> Option<Option<String>> {
    let connected = listing.hosts.iter().filter(|h| h.connected);
    let lines: Vec<String> = connected.map(|h| h.label.clone()).collect();
    if lines.is_empty() {
        return Some(None);
    }

    let lines: Vec<String> = std::iter::once(HERE.to_string()).chain(lines).collect();
    let picked = picker.pick("on", &lines)?;
    if picked == HERE {
        return Some(None);
    }
    lines.contains(&picked).then_some(Some(picked))
}

/// Each session's line, unique even when labels repeat.
fn session_lines(listing: &Listing) -> BTreeMap<String, &ListedSession> {
    let mut lines = BTreeMap::new();
    for session in &listing.sessions {
        let shown = session.windows.iter().any(|w| w.shown);
        let tabs = match session.windows.len() {
            1 => "1 tab".to_string(),
            n => format!("{n} tabs"),
        };
        let line = format!("{} {}  ·  {tabs}", mark(shown), session_name(session));
        let line = unique(&lines, line, &session.session_id);
        lines.insert(line, session);
    }
    lines
}

/// A session's label, and its host when it isn't on the configured server.
fn session_name(session: &ListedSession) -> String {
    match &session.host {
        Some(host) => format!("{} @ {host}", session.label),
        None => session.label.clone(),
    }
}

fn tab_lines(session: &ListedSession) -> BTreeMap<String, &ListedWindow> {
    let mut lines = BTreeMap::new();
    for window in &session.windows {
        let panes = match window.blocks.len() {
            1 => "1 pane".to_string(),
            n => format!("{n} panes"),
        };
        let line = format!("{} {}  ·  {panes}", mark(window.shown), window.label);
        let line = unique(&lines, line, &window.window_id);
        lines.insert(line, window);
    }
    lines
}

fn mark(shown: bool) -> &'static str {
    if shown { SHOWN } else { HIDDEN }
}

/// `line`, or `line` with the ID when another entry already reads the same.
fn unique<T>(taken: &BTreeMap<String, T>, line: String, id: &str) -> String {
    if taken.contains_key(&line) {
        return format!("{line}  ({id})");
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    /// How a scripted pick answers, given the entries.
    type Answer = Box<dyn Fn(&[String]) -> Option<String>>;

    /// Picks by a predicate on each prompt's entries, in order, and records the prompts.
    struct Script {
        answers: Vec<Answer>,
        prompts: Vec<(String, Vec<String>)>,
    }

    impl Script {
        fn new(answers: Vec<Answer>) -> Self {
            Self {
                answers: answers.into_iter().rev().collect(),
                prompts: Vec::new(),
            }
        }
    }

    impl Pick for Script {
        fn pick(&mut self, prompt: &str, entries: &[String]) -> Option<String> {
            self.prompts.push((prompt.to_string(), entries.to_vec()));
            let answer = self.answers.pop().expect("an unexpected prompt");
            answer(entries)
        }
    }

    /// The entry containing `text`.
    fn containing(text: &'static str) -> Answer {
        Box::new(move |entries| entries.iter().find(|e| e.contains(text)).cloned())
    }

    fn typed(text: &'static str) -> Answer {
        Box::new(move |_| Some(text.to_string()))
    }

    fn dismissed() -> Answer {
        Box::new(|_| None)
    }

    fn listing() -> Listing {
        let window = |id: &str, label: &str, shown| ListedWindow {
            window_id: id.into(),
            label: label.into(),
            blocks: vec!["block:x".into()],
            shown,
        };
        Listing {
            sessions: vec![
                ListedSession {
                    session_id: "session:a".into(),
                    label: "work".into(),
                    host: None,
                    windows: vec![
                        window("window:1", "editor", false),
                        window("window:2", "logs", true),
                    ],
                },
                ListedSession {
                    session_id: "session:b".into(),
                    label: "play".into(),
                    host: Some("studio".into()),
                    windows: vec![window("window:3", "main", false)],
                },
            ],
            hosts: vec![],
        }
    }

    fn walk(answers: Vec<Answer>) -> (Option<Request>, Script) {
        let mut script = Script::new(answers);
        let request = choose(Some(&listing()), &mut script);
        (request, script)
    }

    #[test]
    fn names_the_host_of_a_session_on_another_server() {
        let (_, script) = walk(vec![dismissed()]);
        let top = &script.prompts[0].1;
        assert!(top.iter().any(|e| e.contains("play @ studio")), "{top:?}");
        assert!(top.iter().any(|e| e.contains("work  ·")), "{top:?}");
    }

    #[test]
    fn a_one_tab_session_toggles_at_once() {
        let (request, _) = walk(vec![containing("play")]);
        assert!(matches!(request, Some(Request::Toggle(Some(id))) if id == "session:b"));
    }

    #[test]
    fn a_session_with_tabs_lists_them() {
        let (request, script) = walk(vec![containing("work"), containing("editor")]);
        assert!(matches!(request, Some(Request::Toggle(Some(id))) if id == "window:1"));
        assert_eq!(script.prompts[1].1.len(), 2);
    }

    #[test]
    fn marks_what_is_shown() {
        let (_, script) = walk(vec![containing("work"), dismissed()]);
        let top = &script.prompts[0].1;
        assert!(
            top.iter()
                .any(|e| e.starts_with(SHOWN) && e.contains("work")),
            "{top:?}"
        );
        assert!(
            top.iter()
                .any(|e| !e.starts_with(SHOWN) && e.contains("play")),
            "{top:?}"
        );
        let tabs = &script.prompts[1].1;
        assert!(
            tabs.iter()
                .any(|e| e.starts_with(SHOWN) && e.contains("logs")),
            "{tabs:?}"
        );
    }

    #[test]
    fn new_session_takes_a_typed_label() {
        let (request, _) = walk(vec![containing("New session"), typed("  build ")]);
        let new = NewSession {
            label: Some("build".into()),
            host: None,
        };
        assert!(matches!(request, Some(Request::New(n)) if n == new));

        let (request, _) = walk(vec![containing("New session"), typed("")]);
        assert!(matches!(request, Some(Request::New(n)) if n == NewSession::default()));
    }

    #[test]
    fn new_session_picks_a_connected_host() {
        let mut listing = listing();
        listing.hosts = vec![
            ListedHost {
                label: "studio".into(),
                connected: true,
            },
            ListedHost {
                label: "attic".into(),
                connected: false,
            },
        ];
        let pick = |host: &'static str| {
            let mut script = Script::new(vec![
                containing("New session"),
                typed("build"),
                containing(host),
            ]);
            let request = choose(Some(&listing), &mut script);
            (request, script)
        };

        let (request, script) = pick("studio");
        let new = NewSession {
            label: Some("build".into()),
            host: Some("studio".into()),
        };
        assert!(matches!(request, Some(Request::New(n)) if n == new));
        assert_eq!(script.prompts[2].1, [HERE, "studio"]);

        let (request, _) = pick(HERE);
        let new = NewSession {
            label: Some("build".into()),
            host: None,
        };
        assert!(matches!(request, Some(Request::New(n)) if n == new));
    }

    #[test]
    fn new_tab_picks_a_session() {
        let (request, _) = walk(vec![containing("New tab"), containing("play")]);
        assert!(matches!(request, Some(Request::NewTab(id)) if id == "session:b"));
    }

    #[test]
    fn kill_asks_first() {
        let (request, _) = walk(vec![
            containing("Kill"),
            containing("work"),
            containing(YES),
        ]);
        assert!(matches!(request, Some(Request::Kill(id)) if id == "session:a"));

        let (request, _) = walk(vec![containing("Kill"), containing("work"), containing(NO)]);
        assert!(request.is_none());

        let (request, _) = walk(vec![containing("Kill"), containing("work"), dismissed()]);
        assert!(request.is_none());

        let (request, _) = walk(vec![containing("Kill"), containing("work"), typed("sure")]);
        assert!(request.is_none());
    }

    #[test]
    fn dismissing_or_an_unknown_line_does_nothing() {
        assert!(walk(vec![dismissed()]).0.is_none());
        assert!(walk(vec![typed("nonsense")]).0.is_none());
    }

    #[test]
    fn offline_shows_one_line_and_does_nothing() {
        let mut script = Script::new(vec![containing(OFFLINE)]);
        assert!(choose(None, &mut script).is_none());
        assert_eq!(script.prompts[0].1, [OFFLINE]);
    }

    #[test]
    fn repeated_labels_stay_apart() {
        let mut listing = listing();
        listing.sessions[1].label = "work".into();
        listing.sessions[1].windows[0].shown = true;
        listing.sessions[0].windows.truncate(1);
        listing.sessions[0].windows[0].shown = true;

        let lines = session_lines(&listing);
        assert_eq!(lines.len(), 2, "{lines:?}");
    }

    #[test]
    fn the_picker_command_gets_entries_and_prompt() {
        let mut picker = Picker {
            command: r#"grep -x "$REXTILE_PROMPT""#.to_string(),
        };
        let entries = ["a".to_string(), "b".to_string()];
        assert_eq!(picker.pick("b", &entries), Some("b".into()));
        assert_eq!(picker.pick("c", &entries), None);
    }
}
