//! `rextile menu`: pick a session or an action in a dmenu-style picker, such as rofi, and send
//! the daemon what was picked.

use std::collections::BTreeMap;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::daemon::ipc::{
    self, ListedForward, ListedPort, NewHost, NewSession, Open, Rename, Request,
};

/// The picker reads the prompt from this variable.
const PROMPT_VAR: &str = "REXTILE_PROMPT";
/// How long the menu waits for the daemon's list before showing the server offline.
const LIST_TIMEOUT: Duration = Duration::from_secs(1);

const OFFLINE: &str = "Rex offline";
const NEW_SESSION: &str = "+ New session";
const NEW_TAB: &str = "+ New tab…";
const KILL: &str = "× Kill session…";
const RENAME: &str = "✎ Rename…";
const CLOSE_TAB: &str = "− Close tab…";
const FORWARD: &str = "⇄ Open a pane's port…";
const FORWARDS: &str = "⇄ Forwards…";
const HOSTS: &str = "⌂ Hosts…";
const ADD_HOST: &str = "+ Add host…";
/// Renames the session rather than one of its tabs.
const WHOLE_SESSION: &str = "the whole session";
const NO_PORTS: &str = "No pane listens on a port";
const NO_FORWARDS: &str = "No forwards";
const CONNECTED: &str = "connected";
const AWAY: &str = "away";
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

/// What the menu ends in.
#[derive(Debug, PartialEq)]
pub enum Action {
    /// Send the daemon a request.
    Send(Request),
    /// Pick one of the ports panes listen on, and open it here.
    ForwardPort,
    /// Pick one of the daemon's forwards, and stop it.
    StopForward,
}

/// Show the menu, and do what was picked.
pub async fn run(picker: &mut impl Pick) -> Result<()> {
    let listing = tokio::time::timeout(LIST_TIMEOUT, ipc::send(&Request::Ls))
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|value| serde_json::from_value::<Listing>(value).ok());

    let request = match choose(listing.as_ref(), picker) {
        None => return Ok(()),
        Some(Action::Send(request)) => Some(request),
        Some(Action::ForwardPort) => {
            let ports: Vec<ListedPort> = serde_json::from_value(ipc::send(&Request::Ports).await?)?;
            choose_port(&ports, picker)
        }
        Some(Action::StopForward) => {
            let forwards: Vec<ListedForward> =
                serde_json::from_value(ipc::send(&Request::Forwards).await?)?;
            choose_forward(&forwards, picker)
        }
    };

    let Some(request) = request else {
        return Ok(());
    };
    // Shown in the picker: run from a key binding, nothing else would show it.
    if let Err(err) = ipc::send(&request).await {
        picker.pick("failed", &[format!("{err:#}")]);
    }
    Ok(())
}

/// Walk the picker from the top menu to an action. `None` when dismissed or offline.
pub fn choose(listing: Option<&Listing>, picker: &mut impl Pick) -> Option<Action> {
    let Some(listing) = listing else {
        picker.pick("rex", &[OFFLINE.to_string()]);
        return None;
    };

    let sessions = session_lines(listing);
    let mut top: Vec<String> = sessions.keys().cloned().collect();
    top.extend(
        [
            NEW_SESSION,
            NEW_TAB,
            RENAME,
            CLOSE_TAB,
            KILL,
            FORWARD,
            FORWARDS,
            HOSTS,
        ]
        .map(String::from),
    );

    let picked = picker.pick("rex", &top)?;
    let request = match picked.as_str() {
        NEW_SESSION => {
            let label = picker.pick("label", &[])?;
            let label = label.trim();
            Request::New(NewSession {
                label: (!label.is_empty()).then(|| label.to_string()),
                host: pick_host(picker, listing)?,
            })
        }
        NEW_TAB => {
            let session = pick_session(picker, "new tab in", &sessions)?;
            Request::NewTab(session.session_id.clone())
        }
        RENAME => rename(picker, &sessions)?,
        CLOSE_TAB => {
            let session = pick_session(picker, "close a tab of", &sessions)?;
            let tab = pick_tab(picker, session)?;
            confirm(
                picker,
                &format!("close {} and end its programs?", tab.label),
            )?;
            Request::CloseTab(tab.window_id.clone())
        }
        KILL => {
            let session = pick_session(picker, "kill", &sessions)?;
            confirm(picker, &format!("kill {}?", session.label))?;
            Request::Kill(session.session_id.clone())
        }
        FORWARD => return Some(Action::ForwardPort),
        FORWARDS => return Some(Action::StopForward),
        HOSTS => hosts(picker, listing)?,
        line => {
            let session = sessions.get(line)?;
            if session.windows.len() <= 1 {
                return Some(Action::Send(Request::Toggle(Some(
                    session.session_id.clone(),
                ))));
            }
            Request::Toggle(Some(pick_tab(picker, session)?.window_id.clone()))
        }
    };
    Some(Action::Send(request))
}

/// `Some` once Yes is picked.
fn confirm(picker: &mut impl Pick, prompt: &str) -> Option<()> {
    let sure = picker.pick(prompt, &[NO.to_string(), YES.to_string()])?;
    (sure == YES).then_some(())
}

fn pick_tab<'a>(picker: &mut impl Pick, session: &'a ListedSession) -> Option<&'a ListedWindow> {
    let tabs = tab_lines(session);
    let picked = picker.pick(&session.label, &tabs.keys().cloned().collect::<Vec<_>>())?;
    tabs.get(&picked).copied()
}

/// A session, or one of its tabs, with a typed label.
fn rename(picker: &mut impl Pick, sessions: &BTreeMap<String, &ListedSession>) -> Option<Request> {
    let session = pick_session(picker, "rename", sessions)?;
    let tabs = tab_lines(session);
    let mut lines = vec![WHOLE_SESSION.to_string()];
    lines.extend(tabs.keys().cloned());
    let picked = picker.pick(&format!("rename in {}", session.label), &lines)?;
    let target = match picked.as_str() {
        WHOLE_SESSION => session.session_id.clone(),
        line => tabs.get(line)?.window_id.clone(),
    };

    // Empty gives the label back to Rex.
    let label = picker.pick("new name", &[])?;
    Some(Request::Rename(Rename {
        target,
        label: label.trim().to_string(),
    }))
}

/// Add a host, or remove one; each says whether it's connected.
fn hosts(picker: &mut impl Pick, listing: &Listing) -> Option<Request> {
    let mut lines = vec![ADD_HOST.to_string()];
    for host in &listing.hosts {
        let state = if host.connected { CONNECTED } else { AWAY };
        lines.push(format!("{}  ·  {state}", host.label));
    }

    let picked = picker.pick("hosts", &lines)?;
    if picked == ADD_HOST {
        let label = picker.pick("label", &[])?.trim().to_string();
        let addresses = picker.pick("addresses", &[])?;
        let endpoints: Vec<String> = addresses.split_whitespace().map(String::from).collect();
        let complete = !label.is_empty() && !endpoints.is_empty();
        return complete.then_some(Request::AddHost(NewHost { label, endpoints }));
    }

    let index = lines.iter().position(|l| *l == picked)?.checked_sub(1)?;
    let host = &listing.hosts[index];
    confirm(picker, &format!("remove {}?", host.label))?;
    Some(Request::RemoveHost(host.label.clone()))
}

/// A port a pane listens on, opened here.
pub fn choose_port(ports: &[ListedPort], picker: &mut impl Pick) -> Option<Request> {
    if ports.is_empty() {
        picker.pick("ports", &[NO_PORTS.to_string()]);
        return None;
    }

    let mut lines: Vec<String> = Vec::new();
    for port in ports {
        let program = port.program.as_deref().unwrap_or("?");
        let mut line = format!(
            "{}  {program}  ·  {} › {}",
            port.listener.port, port.session, port.tab
        );
        if let Some(host) = &port.host {
            line += &format!(" @ {host}");
        }
        let taken = lines.iter().filter(|l| l.starts_with(&line)).count();
        if taken > 0 {
            line += &format!("  ({})", taken + 1);
        }
        lines.push(line);
    }

    let picked = picker.pick("open", &lines)?;
    let port = &ports[lines.iter().position(|l| *l == picked)?];
    Some(Request::Open(Open {
        block: port.block.clone(),
        url: port.url.clone(),
        back: None,
    }))
}

/// One of the daemon's forwards, stopped.
pub fn choose_forward(forwards: &[ListedForward], picker: &mut impl Pick) -> Option<Request> {
    if forwards.is_empty() {
        picker.pick("forwards", &[NO_FORWARDS.to_string()]);
        return None;
    }

    let lines: Vec<String> = forwards
        .iter()
        .map(|f| format!("localhost:{}  →  {} on {}", f.local, f.port, f.host))
        .collect();
    let picked = picker.pick("stop", &lines)?;
    let forward = &forwards[lines.iter().position(|l| *l == picked)?];
    confirm(picker, &format!("stop localhost:{}?", forward.local))?;
    Some(Request::Unforward(forward.local))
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
    use crate::daemon::ipc::Listener;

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
        let (action, script) = act(answers);
        let request = match action {
            Some(Action::Send(request)) => Some(request),
            None => None,
            Some(other) => panic!("not a request: {other:?}"),
        };
        (request, script)
    }

    fn act(answers: Vec<Answer>) -> (Option<Action>, Script) {
        let mut script = Script::new(answers);
        let action = choose(Some(&listing()), &mut script);
        (action, script)
    }

    fn hosts_listing() -> Listing {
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
        listing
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
        let listing = hosts_listing();
        let pick = |host: &'static str| {
            let mut script = Script::new(vec![
                containing("New session"),
                typed("build"),
                containing(host),
            ]);
            let request = match choose(Some(&listing), &mut script) {
                Some(Action::Send(request)) => Some(request),
                _ => None,
            };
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

    #[test]
    fn renames_a_session_or_one_of_its_tabs() {
        let rename = |target: &str, label: &str| Rename {
            target: target.into(),
            label: label.into(),
        };
        let (request, script) = walk(vec![
            containing("Rename"),
            containing("work"),
            containing(WHOLE_SESSION),
            typed(" build "),
        ]);
        assert_eq!(request, Some(Request::Rename(rename("session:a", "build"))));
        assert_eq!(script.prompts[2].1.len(), 3, "the session and its two tabs");

        let (request, _) = walk(vec![
            containing("Rename"),
            containing("work"),
            containing("logs"),
            typed("tail"),
        ]);
        assert_eq!(request, Some(Request::Rename(rename("window:2", "tail"))));
    }

    #[test]
    fn closing_a_tab_asks_first() {
        let (request, _) = walk(vec![
            containing("Close tab"),
            containing("work"),
            containing("editor"),
            containing(YES),
        ]);
        assert_eq!(request, Some(Request::CloseTab("window:1".into())));

        let (request, _) = walk(vec![
            containing("Close tab"),
            containing("play"),
            containing("main"),
            containing(NO),
        ]);
        assert_eq!(request, None);
    }

    #[test]
    fn ports_and_forwards_are_looked_up_once_picked() {
        let (action, _) = act(vec![containing("port")]);
        assert!(matches!(action, Some(Action::ForwardPort)), "{action:?}");
        let (action, _) = act(vec![containing("Forwards")]);
        assert!(matches!(action, Some(Action::StopForward)), "{action:?}");
    }

    fn port(block: &str, port: u16, address: &str, host: Option<&str>) -> ListedPort {
        let listener = Listener {
            port,
            address: address.into(),
        };
        ListedPort {
            block: block.into(),
            session: "work".into(),
            session_id: "session:a".into(),
            tab: "editor".into(),
            tab_id: "window:1".into(),
            host: host.map(String::from),
            url: format!("http://{address}:{port}/"),
            listener,
            program: Some("vite".into()),
        }
    }

    #[test]
    fn a_picked_port_opens_on_its_panes_machine() {
        let ports = [
            port("block:1", 5173, "0.0.0.0", Some("studio")),
            port("block:2", 8080, "::1", None),
            port("block:3", 9000, "192.168.1.20", None),
        ];
        let open = |text| {
            let mut script = Script::new(vec![containing(text)]);
            match choose_port(&ports, &mut script) {
                Some(Request::Open(open)) => (open.block, open.url, open.back),
                other => panic!("{other:?}"),
            }
        };
        assert_eq!(
            open("5173"),
            ("block:1".into(), "http://0.0.0.0:5173/".into(), None)
        );
        assert_eq!(open("9000").1, "http://192.168.1.20:9000/");

        let mut script = Script::new(vec![containing("5173")]);
        choose_port(&ports, &mut script);
        let line = &script.prompts[0].1[0];
        assert!(
            line.contains("vite") && line.contains("work › editor @ studio"),
            "{line}"
        );
    }

    #[test]
    fn no_ports_says_so() {
        let mut script = Script::new(vec![dismissed()]);
        assert_eq!(choose_port(&[], &mut script), None);
        assert_eq!(script.prompts[0].1, [NO_PORTS]);
    }

    #[hegel::test]
    fn each_port_line_picks_its_own_port(tc: hegel::TestCase) {
        use hegel::generators::{integers, vecs};
        let numbers = tc.draw(vecs(integers::<u16>().min_value(1).max_value(4)).max_size(6));
        let ports: Vec<ListedPort> = numbers
            .iter()
            .enumerate()
            .map(|(i, n)| port(&format!("block:{}", i % 2), *n, "127.0.0.1", None))
            .collect();

        for (i, listed) in ports.iter().enumerate() {
            let pick_nth: Answer = Box::new(move |entries| entries.get(i).cloned());
            let mut script = Script::new(vec![pick_nth]);
            let Some(Request::Open(open)) = choose_port(&ports, &mut script) else {
                panic!("nothing picked");
            };
            assert_eq!(open.block, listed.block);
            assert!(open.url.ends_with(&format!(":{}/", listed.listener.port)));
        }
    }

    #[test]
    fn stopping_a_forward_asks_first() {
        let forwards = [ListedForward {
            local: 3001,
            host: "studio".into(),
            port: 3000,
        }];
        let mut script = Script::new(vec![containing("3001"), containing(YES)]);
        assert_eq!(
            choose_forward(&forwards, &mut script),
            Some(Request::Unforward(3001))
        );
        assert!(script.prompts[0].1[0].contains("3000 on studio"));

        let mut script = Script::new(vec![containing("3001"), containing(NO)]);
        assert_eq!(choose_forward(&forwards, &mut script), None);

        let mut script = Script::new(vec![dismissed()]);
        assert_eq!(choose_forward(&[], &mut script), None);
        assert_eq!(script.prompts[0].1, [NO_FORWARDS]);
    }

    fn hosts(answers: Vec<Answer>) -> Option<Request> {
        let mut script = Script::new(answers);
        match choose(Some(&hosts_listing()), &mut script) {
            Some(Action::Send(request)) => Some(request),
            None => None,
            Some(other) => panic!("not a request: {other:?}"),
        }
    }

    #[test]
    fn adds_a_host_at_its_addresses() {
        let request = hosts(vec![
            containing("Hosts"),
            containing(ADD_HOST),
            typed(" den "),
            typed("den.tail1234.ts.net  unix:///tmp/den.sock"),
        ]);
        let new = NewHost {
            label: "den".into(),
            endpoints: vec!["den.tail1234.ts.net".into(), "unix:///tmp/den.sock".into()],
        };
        assert_eq!(request, Some(Request::AddHost(new)));

        let without_address = hosts(vec![
            containing("Hosts"),
            containing(ADD_HOST),
            typed("den"),
            typed(" "),
        ]);
        assert_eq!(without_address, None);
    }

    #[test]
    fn lists_hosts_and_removes_one_after_asking() {
        let mut script = Script::new(vec![containing("Hosts"), dismissed()]);
        choose(Some(&hosts_listing()), &mut script);
        let lines = &script.prompts[1].1;
        assert!(
            lines
                .iter()
                .any(|l| l.contains("studio") && l.contains(CONNECTED)),
            "{lines:?}"
        );
        assert!(
            lines
                .iter()
                .any(|l| l.contains("attic") && l.contains(AWAY)),
            "{lines:?}"
        );

        let removed = hosts(vec![
            containing("Hosts"),
            containing("attic"),
            containing(YES),
        ]);
        assert_eq!(removed, Some(Request::RemoveHost("attic".into())));
        let kept = hosts(vec![
            containing("Hosts"),
            containing("attic"),
            containing(NO),
        ]);
        assert_eq!(kept, None);
    }
}
