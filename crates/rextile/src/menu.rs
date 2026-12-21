//! `rextile menu`: pick a session, or an action from the daemon's catalog, in a dmenu-style
//! picker such as rofi, and run what was picked as a `rextile` command.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result};
use serde::Deserialize;
use serde::de::DeserializeOwned;

use crate::actions::{Action, Input};
use crate::config::Config;
use crate::daemon::ipc::{self, Request};

/// The picker reads the prompt from this variable.
const PROMPT_VAR: &str = "REXTILE_PROMPT";
/// How long the menu waits for the daemon's list before showing the server offline.
const LIST_TIMEOUT: Duration = Duration::from_secs(1);
/// Longer: the daemon asks every pane for its ports.
const ACTIONS_TIMEOUT: Duration = Duration::from_secs(3);

const TOP: &str = "rex";
const OFFLINE: &str = "Rex offline";
const FAILED: &str = "failed";
/// After a verb whose targets come next.
const MORE: &str = "…";
const BETWEEN: &str = " · ";
/// Picking a session or tab toggles it, rather than the catalog's `show`.
const TOGGLE: &str = "toggle";
const SHOW: &str = "show";
const YES: &str = "Yes";
const NO: &str = "No";
/// Marks the shown tab, and a session with a shown tab.
const SHOWN: &str = "●";
const HIDDEN: &str = " ";

/// The daemon's `ls` reply, as far as the menu reads it.
#[derive(Debug, Deserialize)]
pub struct Listing {
    pub sessions: Vec<ListedSession>,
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
    /// What it reads as: its label, or for an unnamed tab its programs' name.
    pub name: String,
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

impl Picker {
    /// The one in `config` when given; otherwise the running daemon's, whose settings may be
    /// elsewhere, or without a daemon the default settings file's.
    pub async fn find(config: Option<&Path>) -> Result<Self> {
        if config.is_none()
            && let Ok(command) = fetch(&Request::Picker, LIST_TIMEOUT).await
        {
            return Ok(Self { command });
        }
        let command = Config::load(config)?.menu;
        Ok(Self { command })
    }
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

/// Show the menu, and run what was picked.
pub async fn run(picker: &mut impl Pick) -> Result<()> {
    let listing: Option<Listing> = fetch(&Request::Ls, LIST_TIMEOUT).await.ok();
    let actions: Vec<Action> = match listing {
        None => Vec::new(),
        Some(_) => match fetch(&Request::Actions, ACTIONS_TIMEOUT).await {
            Ok(actions) => actions,
            Err(err) => return failed(picker, &format!("{err:#}")),
        },
    };

    let Some(args) = choose(listing.as_ref(), &actions, picker) else {
        return Ok(());
    };
    // Shown in the picker: run from a key binding, nothing else would show it.
    let output = Command::new(std::env::current_exe()?)
        .args(&args)
        .output()?;
    if !output.status.success() {
        return failed(picker, &String::from_utf8_lossy(&output.stderr));
    }
    Ok(())
}

async fn fetch<T: DeserializeOwned>(request: &Request, timeout: Duration) -> Result<T> {
    let value = tokio::time::timeout(timeout, ipc::send(request))
        .await
        .context("the daemon took too long")??;
    Ok(serde_json::from_value(value)?)
}

fn failed(picker: &mut impl Pick, error: &str) -> Result<()> {
    let lines: Vec<String> = error.lines().map(String::from).collect();
    picker.pick(FAILED, &lines);
    Ok(())
}

/// Walk the picker from the top menu to the `rextile` arguments to run. `None` when dismissed
/// or offline.
pub fn choose(
    listing: Option<&Listing>,
    actions: &[Action],
    picker: &mut impl Pick,
) -> Option<Vec<String>> {
    let Some(listing) = listing else {
        picker.pick(TOP, &[OFFLINE.to_string()]);
        return None;
    };

    let listed: Vec<Action> = actions.iter().filter(|a| a.listed).cloned().collect();
    let actions = listed.as_slice();

    let sessions = session_lines(listing);
    let general: Vec<(String, &Action)> = actions
        .iter()
        .filter(|a| a.target.is_none())
        .map(|a| (general_line(a), a))
        .collect();
    let verbs = verb_lines(actions);

    let mut top: Vec<String> = sessions.keys().cloned().collect();
    top.extend(general.iter().map(|(line, _)| line.clone()));
    top.extend(verbs.iter().map(|(line, _)| line.clone()));
    let picked = picker.pick(TOP, &top)?;

    if let Some(session) = sessions.get(&picked) {
        return navigate(picker, session);
    }
    if let Some(action) = find(&general, &picked) {
        return finish(picker, action);
    }

    let verb = find(&verbs, &picked)?;
    let action = pick_target(picker, actions, verb)?;
    finish(picker, action)
}

/// What sits beside `picked` among `lines`.
fn find<T: Copy>(lines: &[(String, T)], picked: &str) -> Option<T> {
    lines
        .iter()
        .find(|(line, _)| line == picked)
        .map(|(_, t)| *t)
}

/// An action on nothing in particular: its label and detail.
fn general_line(action: &Action) -> String {
    match &action.detail {
        Some(detail) => format!("{} {detail}", action.label),
        None => action.label.clone(),
    }
}

/// One line per targeted action ID, in the catalog's order, each with its first action.
fn verb_lines(actions: &[Action]) -> Vec<(String, &Action)> {
    let mut verbs: Vec<(String, &Action)> = Vec::new();
    for action in actions {
        let Some(_) = action.target else { continue };
        if action.id == SHOW || verbs.iter().any(|(_, a)| a.id == action.id) {
            continue;
        }
        verbs.push((format!("{}{MORE}", action.label), action));
    }
    verbs
}

/// One of the actions with `verb`'s ID.
fn pick_target<'a>(
    picker: &mut impl Pick,
    actions: &'a [Action],
    verb: &Action,
) -> Option<&'a Action> {
    let lines = target_lines(actions, &verb.id);
    let entries: Vec<String> = lines.iter().map(|(line, _)| line.clone()).collect();
    let picked = picker.pick(&verb.label, &entries)?;
    find(&lines, &picked)
}

/// Each action with this ID, by its detail and subject; unique even when those repeat.
fn target_lines<'a>(actions: &'a [Action], id: &str) -> Vec<(String, &'a Action)> {
    let mut lines: Vec<(String, &Action)> = Vec::new();
    for action in actions.iter().filter(|a| a.id == id) {
        let subject = action.subject.clone().unwrap_or_default();
        let line = match &action.detail {
            Some(detail) => format!("{detail}{BETWEEN}{subject}"),
            None => subject,
        };
        let line = unique(|l| lines.iter().any(|(taken, _)| taken == l), line);
        lines.push((line, action));
    }
    lines
}

/// Asks for the action's input and confirmation, then gives its arguments.
fn finish(picker: &mut impl Pick, action: &Action) -> Option<Vec<String>> {
    let typed = match &action.input {
        Input::None => String::new(),
        Input::Text { prompt, .. } | Input::Words { prompt } => picker.pick(prompt, &[])?,
    };
    let args = action.argv(&typed)?;

    if let Some(question) = &action.confirm {
        confirm(picker, question)?;
    }
    Some(args)
}

/// `Some` once Yes is picked.
fn confirm(picker: &mut impl Pick, prompt: &str) -> Option<()> {
    let sure = picker.pick(prompt, &[NO.to_string(), YES.to_string()])?;
    (sure == YES).then_some(())
}

/// Toggles a one-tab session at once; otherwise the tab picked.
fn navigate(picker: &mut impl Pick, session: &ListedSession) -> Option<Vec<String>> {
    let target = match session.windows.len() {
        0 | 1 => &session.session_id,
        _ => &pick_tab(picker, session)?.window_id,
    };
    Some(vec![TOGGLE.to_string(), target.clone()])
}

fn pick_tab<'a>(picker: &mut impl Pick, session: &'a ListedSession) -> Option<&'a ListedWindow> {
    let tabs = tab_lines(session);
    let picked = picker.pick(&session.label, &tabs.keys().cloned().collect::<Vec<_>>())?;
    tabs.get(&picked).copied()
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
        let line = unique(|l| lines.contains_key(l), line);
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
        let line = format!("{} {}  ·  {panes}", mark(window.shown), window.name);
        let line = unique(|l| lines.contains_key(l), line);
        lines.insert(line, window);
    }
    lines
}

fn mark(shown: bool) -> &'static str {
    if shown { SHOWN } else { HIDDEN }
}

/// `line`, or `line` numbered when other entries already read the same.
fn unique(taken: impl Fn(&str) -> bool, line: String) -> String {
    if !taken(&line) {
        return line;
    }
    (2..)
        .map(|n| format!("{line}  ({n})"))
        .find(|numbered| !taken(numbered))
        .expect("a free number")
}

#[cfg(test)]
mod tests {
    use hegel::generators::{integers, vecs};

    use super::*;
    use crate::actions;
    use crate::daemon::ipc::{ListedPort, Listener};
    use crate::daemon::rig::{PICKER, Rig, one_session};
    use crate::listing::tests::{session, tab};
    use crate::listing::{self, ForwardEntry, HostEntry, SessionEntry};
    use crate::testing::scratch;

    const ATTIC: &str = "attic";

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

    /// The first entry containing `text`.
    fn containing(text: &'static str) -> Answer {
        Box::new(move |entries| entries.iter().find(|e| e.contains(text)).cloned())
    }

    fn typed(text: &'static str) -> Answer {
        Box::new(move |_| Some(text.to_string()))
    }

    /// Yes when asked, otherwise a word.
    fn agree() -> Answer {
        Box::new(|entries| {
            let answer = if entries.is_empty() { "x" } else { YES };
            Some(answer.to_string())
        })
    }

    fn dismissed() -> Answer {
        Box::new(|_| None)
    }

    fn sessions() -> Vec<SessionEntry> {
        let mut logs = tab("window:2", "logs", vec![]);
        logs.shown = true;
        vec![
            session("work", None, vec![tab("window:1", "editor", vec![]), logs]),
            session("play", Some(ATTIC), vec![tab("window:3", "main", vec![])]),
        ]
    }

    fn state(sessions: Vec<SessionEntry>) -> listing::Listing {
        let hosts = vec![HostEntry {
            label: ATTIC.into(),
            connected: true,
        }];
        let forward = ForwardEntry {
            local: 3001,
            host: ATTIC.into(),
            port: 3000,
        };
        listing::Listing::new(true, hosts, sessions, vec![forward], None)
    }

    fn port(session: &SessionEntry, tab_id: &str, number: u16, block: &str) -> ListedPort {
        ListedPort {
            block: block.into(),
            session: session.label.clone(),
            session_id: session.session_id.clone(),
            tab: "editor".into(),
            tab_id: tab_id.into(),
            host: session.host.clone(),
            listener: Listener {
                port: number,
                address: "127.0.0.1".into(),
            },
            url: format!("http://localhost:{number}/"),
            program: Some("vite".into()),
        }
    }

    /// What the daemon would give: its `ls` as the menu reads it, and its catalog.
    fn served(state: &listing::Listing, ports: &[ListedPort]) -> (Listing, Vec<Action>) {
        let listing = serde_json::from_value(serde_json::to_value(state).unwrap()).unwrap();
        (listing, actions::of(state, ports))
    }

    fn walk_with(
        state: &listing::Listing,
        ports: &[ListedPort],
        answers: Vec<Answer>,
    ) -> (Option<Vec<String>>, Script) {
        let (listing, actions) = served(state, ports);
        let mut script = Script::new(answers);
        let args = choose(Some(&listing), &actions, &mut script);
        (args, script)
    }

    fn walk(answers: Vec<Answer>) -> (Option<Vec<String>>, Script) {
        let sessions = sessions();
        let ports = [port(&sessions[0], "window:1", 5173, "block:7")];
        walk_with(&state(sessions), &ports, answers)
    }

    fn argv(args: &[&str]) -> Option<Vec<String>> {
        Some(args.iter().map(|a| a.to_string()).collect())
    }

    #[test]
    fn the_top_lists_sessions_then_actions_then_verbs() {
        let (_, script) = walk(vec![dismissed()]);
        let top = &script.prompts[0].1;
        let rest: Vec<&str> = top[2..].iter().map(String::as_str).collect();
        assert_eq!(
            rest,
            [
                "New session",
                "New session on attic",
                "Add host",
                "New tab…",
                "Rename…",
                "Clear name…",
                "Kill session…",
                "Close tab…",
                "Move right…",
                "Open port…",
                "Move left…",
                "Stop forward…",
                "Remove host…",
            ]
        );
        assert!(top.iter().any(|e| e.contains("play @ attic")), "{top:?}");
        assert!(top.iter().any(|e| e.contains("work  ·")), "{top:?}");
    }

    #[test]
    fn a_tab_reads_by_its_name() {
        let work = session(
            "work",
            None,
            vec![tab("window:1", "Window 0a1b2c3d", vec![])],
        );
        let name = work.windows[0].name.clone();
        let (_, script) = walk_with(
            &state(vec![work]),
            &[],
            vec![containing("Rename"), dismissed()],
        );
        let entries = &script.prompts[1].1;
        assert!(entries.contains(&format!("{name} · work")), "{entries:?}");
    }

    #[test]
    fn a_one_tab_session_toggles_at_once() {
        let (args, _) = walk(vec![containing("play")]);
        assert_eq!(args, argv(&[TOGGLE, "session:play"]));
    }

    #[test]
    fn a_session_with_tabs_lists_them() {
        let (args, script) = walk(vec![containing("work"), containing("editor")]);
        assert_eq!(args, argv(&[TOGGLE, "window:1"]));
        assert_eq!(script.prompts[1].1.len(), 2);
    }

    #[test]
    fn marks_what_is_shown() {
        let (_, script) = walk(vec![containing("work"), dismissed()]);
        let top = &script.prompts[0].1;
        let marked = |lines: &[String], text| {
            lines
                .iter()
                .any(|e| e.starts_with(SHOWN) && e.contains(text))
        };
        assert!(marked(top, "work"), "{top:?}");
        assert!(!marked(top, "play"), "{top:?}");
        assert!(marked(&script.prompts[1].1, "logs"));
    }

    #[test]
    fn new_session_takes_a_typed_label() {
        let (args, script) = walk(vec![containing("New session"), typed("  build ")]);
        assert_eq!(args, argv(&["new", "build"]));
        assert_eq!(script.prompts[1], ("label".to_string(), vec![]));

        let (args, _) = walk(vec![containing("New session"), typed("")]);
        assert_eq!(args, argv(&["new"]));

        let (args, _) = walk(vec![containing("on attic"), typed("build")]);
        assert_eq!(args, argv(&["new", "--host=attic", "build"]));
    }

    #[test]
    fn a_verb_lists_its_targets() {
        let (args, script) = walk(vec![
            containing("Close tab"),
            containing("logs"),
            containing(YES),
        ]);
        assert_eq!(args, argv(&["close-tab", "window:2"]));
        assert_eq!(script.prompts[1].0, "Close tab");
        assert_eq!(script.prompts[1].1, ["editor · work", "logs · work"]);
    }

    #[test]
    fn verbs_change_the_focused_session_only() {
        let targets = |verb| {
            walk(vec![containing(verb), dismissed()]).1.prompts[1]
                .1
                .clone()
        };
        assert_eq!(targets("New tab"), ["work"]);
        assert_eq!(targets("Kill"), ["work"]);
        assert_eq!(targets("Rename"), ["work", "editor · work", "logs · work"]);
        assert_eq!(targets("Close tab"), ["editor · work", "logs · work"]);
    }

    #[test]
    fn kill_asks_first() {
        let kill = |answer| walk(vec![containing("Kill"), containing("work"), answer]).0;
        assert_eq!(kill(containing(YES)), argv(&["kill", "session:work"]));
        assert_eq!(kill(containing(NO)), None);
        assert_eq!(kill(dismissed()), None);
        assert_eq!(kill(typed("sure")), None);

        let (_, script) = walk(vec![containing("Kill"), containing("work"), dismissed()]);
        assert_eq!(script.prompts[2].0, "Kill “work” and end its programs?");
    }

    #[test]
    fn renames_a_session_or_one_of_its_tabs() {
        let (args, script) = walk(vec![
            containing("Rename"),
            containing("work"),
            typed(" build "),
        ]);
        assert_eq!(args, argv(&["rename", "--", "session:work", "build"]));
        assert_eq!(script.prompts[2].1, Vec::<String>::new());

        let (args, _) = walk(vec![
            containing("Rename"),
            containing("logs"),
            typed("tail"),
        ]);
        assert_eq!(args, argv(&["rename", "--", "window:2", "tail"]));

        for untouched in ["", "logs"] {
            let (args, _) = walk(vec![
                containing("Rename"),
                containing("logs"),
                typed(untouched),
            ]);
            assert_eq!(args, None, "{untouched:?}");
        }

        let (args, _) = walk(vec![containing("Clear name"), containing("logs")]);
        assert_eq!(args, argv(&["rename", "--", "window:2"]), "Rex's own name");
    }

    #[test]
    fn closing_a_tab_asks_first() {
        let close = |answer| walk(vec![containing("Close tab"), containing("editor"), answer]).0;
        assert_eq!(close(containing(YES)), argv(&["close-tab", "window:1"]));
        assert_eq!(close(containing(NO)), None);
    }

    #[test]
    fn opens_a_port_and_stops_a_forward() {
        let (args, script) = walk(vec![containing("Open port"), containing("5173")]);
        assert_eq!(
            args,
            argv(&["open", "--block", "block:7", "http://localhost:5173/"])
        );
        assert_eq!(script.prompts[1].1, [":5173 · vite · editor · work"]);

        let (args, _) = walk(vec![containing("Stop forward"), containing("3001")]);
        assert_eq!(args, argv(&["unforward", "3001"]));
    }

    #[test]
    fn adds_a_host_at_its_addresses_and_removes_one_after_asking() {
        let (args, _) = walk(vec![
            containing("Add host"),
            typed(" den  den.tail1234.ts.net unix:///tmp/den.sock "),
        ]);
        assert_eq!(
            args,
            argv(&[
                "add-host",
                "--",
                "den",
                "den.tail1234.ts.net",
                "unix:///tmp/den.sock"
            ])
        );

        let remove = |answer| walk(vec![containing("Remove host"), containing(ATTIC), answer]).0;
        assert_eq!(remove(containing(YES)), argv(&["remove-host", "--", ATTIC]));
        assert_eq!(remove(containing(NO)), None);
    }

    #[test]
    fn dismissing_or_an_unknown_line_does_nothing() {
        assert_eq!(walk(vec![dismissed()]).0, None);
        assert_eq!(walk(vec![typed("nonsense")]).0, None);
        assert_eq!(walk(vec![containing("Rename"), typed("nonsense")]).0, None);
        assert_eq!(
            walk(vec![containing("Rename"), containing("work"), dismissed()]).0,
            None
        );
    }

    #[test]
    fn offline_shows_one_line_and_does_nothing() {
        let mut script = Script::new(vec![containing(OFFLINE)]);
        assert_eq!(choose(None, &[], &mut script), None);
        assert_eq!(script.prompts[0].1, [OFFLINE]);
    }

    #[test]
    fn repeated_labels_stay_apart() {
        let mut twin = session("work", None, vec![]);
        twin.session_id = "session:twin".into();
        let (listing, _) = served(&state(vec![session("work", None, vec![]), twin]), &[]);
        assert_eq!(session_lines(&listing).len(), 2);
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

    /// Sessions of repeating labels and tabs of repeating names, with ports of repeating numbers.
    fn draw_state(tc: &hegel::TestCase) -> (listing::Listing, Vec<ListedPort>) {
        let shapes: Vec<usize> = tc.draw(vecs(integers::<usize>().max_value(3)).max_size(4));
        let mut ids = 0..;
        let mut sessions = Vec::new();
        let mut ports = Vec::new();
        for (n, tabs) in shapes.into_iter().enumerate() {
            let tabs: Vec<_> = (0..tabs)
                .map(|_| tab(&format!("window:{}", ids.next().unwrap()), "Shell", vec![]))
                .collect();
            let mut session = session("work", None, tabs);
            session.session_id = format!("session:{n}");
            for tab in &session.windows {
                let numbers: Vec<u16> =
                    tc.draw(vecs(integers::<u16>().min_value(1).max_value(3)).max_size(3));
                for (i, number) in numbers.into_iter().enumerate() {
                    ports.push(port(
                        &session,
                        &tab.window_id,
                        number,
                        &format!("block:{i}"),
                    ));
                }
            }
            sessions.push(session);
        }
        (state(sessions), ports)
    }

    #[hegel::test]
    fn each_target_line_picks_its_own_action(tc: hegel::TestCase) {
        let (state, ports) = draw_state(&tc);
        let (listing, actions) = served(&state, &ports);
        let listed: Vec<Action> = actions.iter().filter(|a| a.listed).cloned().collect();

        for (verb, first) in verb_lines(&listed) {
            let lines = target_lines(&listed, &first.id);
            let mut read: Vec<&String> = lines.iter().map(|(line, _)| line).collect();
            read.sort();
            read.dedup();
            assert_eq!(read.len(), lines.len(), "{verb}: {lines:?}");

            for (line, action) in &lines {
                let line = line.clone();
                let mut script = Script::new(vec![
                    Box::new({
                        let verb = verb.clone();
                        move |_| Some(verb.clone())
                    }),
                    Box::new(move |_| Some(line.clone())),
                    agree(),
                    agree(),
                ]);
                let args = choose(Some(&listing), &actions, &mut script).unwrap();
                assert!(args.starts_with(&action.command), "{args:?} {action:?}");
            }
        }
    }

    #[tokio::test]
    async fn picks_with_the_daemons_picker_unless_told_otherwise() {
        let dir = scratch("menu-picker");
        let own = dir.join("rextile/config.toml");
        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "menu = 'fuzzel --dmenu'").unwrap();
        // SAFETY: nextest runs each test in its own process, and nothing else reads the
        // environment yet.
        unsafe { std::env::set_var("XDG_CONFIG_HOME", &dir) };
        unsafe { std::env::set_var("XDG_RUNTIME_DIR", &dir) };
        assert_eq!(
            Picker::find(None).await.unwrap().command,
            "fuzzel --dmenu",
            "no daemon"
        );

        let _rig = Rig::start("menu-daemon", one_session).await;
        assert_eq!(Picker::find(None).await.unwrap().command, PICKER);

        let given = dir.join("given.toml");
        std::fs::write(&given, "menu = 'bemenu'").unwrap();
        let picker = Picker::find(Some(&given)).await.unwrap();
        assert_eq!(picker.command, "bemenu");
    }
}
