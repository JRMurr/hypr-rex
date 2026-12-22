//! What can be done, and to what: one list for every front-end, so that a menu, a popout or a
//! launcher only draws it. Pure: built from the listing and the ports panes listen on.

use serde::{Deserialize, Serialize};

use crate::daemon::ipc::ListedPort;
use crate::listing::{Listing, SessionEntry, TabEntry, unnamed};

/// Marks a host that can't be reached.
const AWAY: &str = "away";

/// Something to do, ready to run as `rextile <command>`.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Action {
    /// What it does, the same for every target: such as `rename`.
    pub id: String,
    /// The words for `id`.
    pub label: String,
    /// What sets it apart from others of its `id` on the same target, such as a port.
    pub detail: Option<String>,
    /// What it acts on, in words; `None` for an action on nothing in particular.
    pub subject: Option<String>,
    /// What it acts on, by ID, as the listing names it.
    pub target: Option<String>,
    /// A Material Symbols name.
    pub icon: String,
    pub input: Input,
    /// The question to ask first, when it ends programs or forgets something.
    pub confirm: Option<String>,
    /// The `rextile` arguments. Typed input goes after them.
    pub command: Vec<String>,
    /// Whether it puts a tab on screen, which a popout would cover.
    pub shows: bool,
    /// Whether a list of every action, such as a launcher, offers it. Such a list offers what
    /// changes a session or its tabs only for the focused session.
    pub listed: bool,
}

/// Whether a session is the listing's focused one.
#[derive(Clone, Copy, PartialEq)]
enum Focus {
    In,
    Out,
}

/// What to ask for before running it.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Input {
    None,
    /// A line of text, as one argument.
    Text {
        prompt: String,
        /// To start from; it doesn't run while the text is still this.
        initial: String,
        /// Whether it runs without any text.
        optional: bool,
    },
    /// Words, each an argument.
    Words {
        prompt: String,
    },
}

/// Every action, those on nothing in particular first.
pub fn of(listing: &Listing, ports: &[ListedPort]) -> Vec<Action> {
    let mut actions = vec![new_session(None)];
    let reachable = listing.hosts.iter().filter(|h| h.connected);
    actions.extend(reachable.map(|h| new_session(Some(&h.label))));
    actions.push(Action {
        input: Input::Words {
            prompt: "label and addresses".into(),
        },
        ..Action::new("add-host", "Add host", "add", args(["add-host", "--"]))
    });

    for session in &listing.sessions {
        let focus = if listing.overview.focused.as_ref() == Some(&session.session_id) {
            Focus::In
        } else {
            Focus::Out
        };
        actions.extend(on_session(session, focus));
        for (index, tab) in session.windows.iter().enumerate() {
            actions.extend(on_tab(session, tab, focus));
            actions.extend(moves(listing, session, index, focus));
            // A program on several addresses, such as IPv4's and IPv6's, opens the same.
            let mut own: Vec<&ListedPort> =
                ports.iter().filter(|p| p.tab_id == tab.window_id).collect();
            own.sort_by_key(|p| p.listener.port);
            own.dedup_by_key(|p| p.listener.port);
            actions.extend(own.into_iter().map(|port| open_port(session, tab, port)));
        }
    }

    for forward in &listing.forwards {
        let local = forward.local.to_string();
        actions.push(Action {
            subject: Some(format!(
                "localhost:{local} → {}:{}",
                forward.host, forward.port
            )),
            target: Some(local.clone()),
            ..Action::new(
                "stop-forward",
                "Stop forward",
                "link_off",
                args(["unforward", &local]),
            )
        });
    }

    for host in &listing.hosts {
        let label = &host.label;
        actions.push(Action {
            detail: (!host.connected).then(|| AWAY.to_string()),
            subject: Some(label.clone()),
            target: Some(label.clone()),
            confirm: Some(format!("Remove “{label}”?")),
            ..Action::new(
                "remove-host",
                "Remove host",
                "delete",
                args(["remove-host", "--", label]),
            )
        });
    }
    actions
}

impl Action {
    fn new(
        id: &'static str,
        label: &'static str,
        icon: &'static str,
        command: Vec<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            detail: None,
            subject: None,
            target: None,
            icon: icon.into(),
            input: Input::None,
            confirm: None,
            command,
            shows: false,
            listed: true,
        }
    }

    /// The `rextile` arguments with typed input; `None` when it shouldn't run with that.
    pub fn argv(&self, typed: &str) -> Option<Vec<String>> {
        let typed = typed.trim();
        let words: Vec<&str> = match &self.input {
            Input::None => vec![],
            Input::Text { optional, .. } if typed.is_empty() => {
                return optional.then(|| self.command.clone());
            }
            Input::Text { initial, .. } if typed == initial.trim() => return None,
            Input::Text { .. } => vec![typed],
            Input::Words { .. } if typed.is_empty() => return None,
            Input::Words { .. } => typed.split_whitespace().collect(),
        };

        let mut argv = self.command.clone();
        argv.extend(words.into_iter().map(String::from));
        Some(argv)
    }

    /// Listed only in the focused session.
    fn scoped(mut self, focus: Focus) -> Self {
        self.listed = focus == Focus::In;
        self
    }

    /// On `target`, which reads as `subject`.
    fn on(mut self, target: &str, subject: String) -> Self {
        self.target = Some(target.into());
        self.subject = Some(subject);
        self
    }
}

fn args<const N: usize>(args: [&str; N]) -> Vec<String> {
    args.map(String::from).to_vec()
}

fn rename(target: &str, initial: &str) -> Action {
    Action {
        input: Input::Text {
            prompt: "new name".into(),
            initial: initial.into(),
            optional: false,
        },
        // `--`: a label may start with a dash.
        ..Action::new("rename", "Rename", "edit", args(["rename", "--", target]))
    }
}

/// Back to the name Rex gives.
fn clear_name(target: &str) -> Action {
    let command = args(["rename", "--", target]);
    Action::new("clear-name", "Clear name", "backspace", command)
}

/// On the configured server, or on the host with this label.
fn new_session(host: Option<&str>) -> Action {
    let mut command = args(["new"]);
    command.extend(host.map(|h| format!("--host={h}")));
    Action {
        detail: host.map(|h| format!("on {h}")),
        input: Input::Text {
            prompt: "label".into(),
            initial: String::new(),
            optional: true,
        },
        shows: true,
        ..Action::new("new-session", "New session", "add", command)
    }
}

/// How a session reads: its label, and its host's.
fn session_name(session: &SessionEntry) -> String {
    match &session.host {
        Some(host) => format!("{} @ {host}", session.label),
        None => session.label.clone(),
    }
}

fn tab_name(session: &SessionEntry, tab: &TabEntry) -> String {
    format!("{} · {}", tab.name, session_name(session))
}

fn on_session(session: &SessionEntry, focus: Focus) -> [Action; 4] {
    let id = &session.session_id;
    let name = session_name(session);
    [
        Action {
            shows: true,
            ..Action::new("new-tab", "New tab", "add", args(["new-tab", id]))
        },
        rename(id, &session.label),
        // Rex names every session, so one it named looks the same.
        clear_name(id),
        Action {
            confirm: Some(format!("Kill “{}” and end its programs?", session.label)),
            ..Action::new("kill", "Kill session", "close", args(["kill", id]))
        },
    ]
    .map(|action| action.on(id, name.clone()).scoped(focus))
}

fn on_tab(session: &SessionEntry, tab: &TabEntry, focus: Focus) -> Vec<Action> {
    let id = &tab.window_id;
    let name = tab_name(session, tab);
    let mut actions = vec![
        Action {
            shows: true,
            ..Action::new("show", "Show", "visibility", args(["show", id]))
        },
        rename(id, &tab.name).scoped(focus),
    ];
    if !unnamed(&tab.label) {
        actions.push(clear_name(id).scoped(focus));
    }
    actions.push(
        Action {
            confirm: Some(format!("Close “{}” and end its programs?", tab.name)),
            ..Action::new("close-tab", "Close tab", "close", args(["close-tab", id]))
        }
        .scoped(focus),
    );
    let on = |action: Action| action.on(id, name.clone());
    actions.into_iter().map(on).collect()
}

/// Moving the session's tab at `index` beside its neighbours, or to another session on its server.
fn moves(listing: &Listing, session: &SessionEntry, index: usize, focus: Focus) -> Vec<Action> {
    let tabs = &session.windows;
    let tab = &tabs[index];
    let id = &tab.window_id;
    let before = |tab: &TabEntry| args(["move-tab", id, "--before", &tab.window_id]);
    let mut moves = Vec::new();

    if let Some(previous) = index.checked_sub(1).map(|i| &tabs[i]) {
        moves.push(Action::new(
            "move-left",
            "Move left",
            "arrow_back",
            before(previous),
        ));
    }
    if index + 1 < tabs.len() {
        // Before the one after the next; past the last, to the end.
        let command = tabs.get(index + 2).map_or(args(["move-tab", id]), before);
        moves.push(Action::new(
            "move-right",
            "Move right",
            "arrow_forward",
            command,
        ));
    }

    let others = listing
        .sessions
        .iter()
        .filter(|other| other.session_id != session.session_id && server(other) == server(session));
    moves.extend(others.map(|other| Action {
        detail: Some(format!("to {}", session_name(other))),
        shows: true,
        ..Action::new(
            "move-to",
            "Move to session",
            "drive_file_move",
            args(["move-tab", id, "--to", &other.session_id]),
        )
    }));

    let name = tab_name(session, tab);
    let on = |action: Action| action.on(id, name.clone()).scoped(focus);
    moves.into_iter().map(on).collect()
}

/// The server holding a session, by host label; `None` for the configured one.
fn server(session: &SessionEntry) -> Option<&str> {
    match session.relayed {
        true => None,
        false => session.host.as_deref(),
    }
}

/// Here: the daemon forwards it first when the pane is on another machine.
fn open_port(session: &SessionEntry, tab: &TabEntry, port: &ListedPort) -> Action {
    let program = port.program.as_ref().map(|p| format!(" · {p}"));
    let command = args(["open", "--block", &port.block, &port.url]);
    Action {
        detail: Some(format!(
            ":{}{}",
            port.listener.port,
            program.unwrap_or_default()
        )),
        ..Action::new("open-port", "Open port", "open_in_browser", command)
    }
    .on(&tab.window_id, tab_name(session, tab))
}

#[cfg(test)]
mod tests {
    use clap::{CommandFactory, FromArgMatches, Parser};
    use hegel::generators::{integers, sampled_from, vecs};

    use super::*;
    use crate::daemon::ipc::Listener;
    use crate::listing::tests::{session, tab};
    use crate::listing::{ForwardEntry, HostEntry};

    const ATTIC: &str = "attic";
    /// Input as a person might type it.
    const TYPED: &str = "build server";
    /// What puts a tab on screen.
    const SHOWING: [&str; 4] = ["show", "new-tab", "new-session", "move-to"];
    const ENDING: [&str; 3] = ["kill", "close-tab", "remove-host"];
    /// What changes a session or its tabs.
    const CHANGING: [&str; 8] = [
        "new-tab",
        "rename",
        "clear-name",
        "kill",
        "close-tab",
        "move-left",
        "move-right",
        "move-to",
    ];

    fn listing(sessions: Vec<SessionEntry>) -> Listing {
        let hosts = vec![HostEntry {
            label: ATTIC.into(),
            connected: true,
        }];
        let forward = ForwardEntry {
            local: 5174,
            host: ATTIC.into(),
            port: 5173,
        };
        Listing::new(true, hosts, sessions, vec![forward], None)
    }

    fn port(session: &SessionEntry, tab: &TabEntry) -> ListedPort {
        ListedPort {
            block: "block:7".into(),
            session: session.label.clone(),
            session_id: session.session_id.clone(),
            tab: tab.name.clone(),
            tab_id: tab.window_id.clone(),
            host: session.host.clone(),
            listener: Listener {
                port: 5173,
                address: "127.0.0.1".into(),
            },
            url: "http://localhost:5173".into(),
            program: Some("vite".into()),
        }
    }

    fn draw_listing(tc: &hegel::TestCase) -> Listing {
        let shapes: Vec<usize> = tc.draw(vecs(integers::<usize>().max_value(3)).max_size(4));
        let mut ids = 0..;
        let sessions = shapes.into_iter().enumerate().map(|(n, tabs)| {
            let tabs =
                (0..tabs).map(|_| tab(&format!("window:{}", ids.next().unwrap()), "Shell", vec![]));
            let remote = tc.draw(integers::<u8>().max_value(1)) == 1;
            session(&format!("s{n}"), remote.then_some(ATTIC), tabs.collect())
        });
        let mut sessions: Vec<SessionEntry> = sessions.collect();

        // Any tab, or none, shown.
        let tabs = sessions.iter_mut().flat_map(|s| &mut s.windows);
        let shown = tc.draw(integers::<usize>().max_value(ids.start));
        if let Some(tab) = tabs.into_iter().nth(shown) {
            tab.shown = true;
        }
        listing(sessions)
    }

    /// The command line it runs as, given typed input.
    fn argv(action: &Action) -> Vec<String> {
        let mut argv = vec!["rextile".to_string()];
        argv.extend(action.argv(TYPED).expect("runs with input"));
        argv
    }

    #[hegel::test]
    fn every_action_runs_as_a_command_the_cli_takes(tc: hegel::TestCase) {
        let listing = draw_listing(&tc);
        let ports: Vec<ListedPort> = listing
            .sessions
            .iter()
            .flat_map(|s| s.windows.iter().map(move |t| port(s, t)))
            .collect();

        // Once: building it takes far longer than parsing.
        let mut cli = crate::Cli::command();
        for action in of(&listing, &ports) {
            let argv = argv(&action);
            let parsed = cli
                .try_get_matches_from_mut(&argv)
                .and_then(|matches| crate::Cli::from_arg_matches(&matches));
            if let Err(err) = parsed {
                panic!("{argv:?}: {err}");
            }
        }
    }

    #[hegel::test]
    fn every_session_and_tab_can_be_renamed_and_ended(tc: hegel::TestCase) {
        let listing = draw_listing(&tc);
        let actions = of(&listing, &[]);
        let has = |id: &str, target: &str| {
            actions
                .iter()
                .any(|a| a.id == id && a.target.as_deref() == Some(target))
        };

        for session in &listing.sessions {
            assert!(has("rename", &session.session_id));
            assert!(has("kill", &session.session_id));
            assert!(has("new-tab", &session.session_id));
            for tab in &session.windows {
                assert!(has("show", &tab.window_id));
                assert!(has("rename", &tab.window_id));
                assert!(has("close-tab", &tab.window_id));
            }
        }
    }

    #[hegel::test]
    fn only_what_ends_or_forgets_asks_first(tc: hegel::TestCase) {
        let listing = draw_listing(&tc);
        for action in of(&listing, &[]) {
            assert_eq!(
                action.confirm.is_some(),
                ENDING.contains(&action.id.as_str()),
                "{action:?}"
            );
        }
    }

    #[hegel::test]
    fn only_a_new_session_runs_without_the_input_it_asks_for(tc: hegel::TestCase) {
        let blank = tc.draw(sampled_from(vec!["", " ", "\t "]));
        let listing = draw_listing(&tc);
        for action in of(&listing, &[]) {
            let asks = action.input != Input::None;
            let runs = !asks || action.id == "new-session";
            let argv = action.argv(blank);
            assert_eq!(argv, runs.then(|| action.command.clone()), "{action:?}");
        }
    }

    /// Also under a title a program padded.
    #[hegel::test]
    fn an_untouched_rename_never_runs(tc: hegel::TestCase) {
        let title = tc.draw(sampled_from(vec!["vim", "vim ", " vim  notes "]));
        let mut listing = draw_listing(&tc);
        let tabs = listing.sessions.iter_mut().flat_map(|s| &mut s.windows);
        tabs.for_each(|tab| tab.name = title.into());

        for action in of(&listing, &[]) {
            let Input::Text { initial, .. } = &action.input else {
                continue;
            };
            if initial.is_empty() {
                continue;
            }
            assert_eq!(action.argv(initial), None, "{action:?}");
        }
    }

    #[hegel::test]
    fn says_what_puts_a_tab_on_screen(tc: hegel::TestCase) {
        let listing = draw_listing(&tc);
        for action in of(&listing, &[]) {
            let shows = SHOWING.contains(&action.id.as_str());
            assert_eq!(action.shows, shows, "{action:?}");
        }
    }

    #[test]
    fn only_a_name_someone_gave_can_be_cleared() {
        let tabs = vec![
            tab("window:1", "Shell", vec![]),
            tab("window:2", "logs", vec![]),
        ];
        let actions = of(&listing(vec![session("work", None, tabs)]), &[]);

        let clear: Vec<&Action> = actions.iter().filter(|a| a.id == "clear-name").collect();
        let commands: Vec<&Vec<String>> = clear.iter().map(|a| &a.command).collect();
        assert_eq!(
            commands,
            [
                &["rename", "--", "session:work"],
                &["rename", "--", "window:2"]
            ]
        );
    }

    #[hegel::test]
    fn no_two_actions_read_the_same(tc: hegel::TestCase) {
        let listing = draw_listing(&tc);
        let actions = of(&listing, &[]);
        let mut read: Vec<_> = actions
            .iter()
            .map(|a| (&a.label, &a.detail, &a.subject, &a.target))
            .collect();
        let all = read.len();
        read.sort();
        read.dedup();
        assert_eq!(read.len(), all);
    }

    #[hegel::test]
    fn lists_change_the_focused_session_only(tc: hegel::TestCase) {
        let listing = draw_listing(&tc);
        let focused = listing.overview.focused.clone();
        let tabs: Vec<(&String, &String)> = listing
            .sessions
            .iter()
            .flat_map(|s| s.windows.iter().map(move |t| (&t.window_id, &s.session_id)))
            .collect();

        for action in of(&listing, &[]) {
            let target = action.target.as_ref();
            let on_tab = tabs.iter().find(|(tab, _)| Some(*tab) == target);
            let session = match on_tab {
                Some((_, session)) => Some(*session),
                None => target,
            };
            let in_focus = session.is_some() && session == focused.as_ref();
            let scoped = CHANGING.contains(&action.id.as_str());
            assert_eq!(action.listed, !scoped || in_focus, "{action:?}");
        }
    }

    #[test]
    fn a_tab_moves_beside_its_neighbours() {
        let tabs = ["window:1", "window:2", "window:3"].map(|id| tab(id, "Shell", vec![]));
        let actions = of(&listing(vec![session("work", None, tabs.to_vec())]), &[]);
        let command = |id: &str, tab: &str| {
            let found = actions
                .iter()
                .find(|a| a.id == id && a.target.as_deref() == Some(tab));
            found.map(|a| a.command.clone())
        };

        assert_eq!(command("move-left", "window:1"), None);
        assert_eq!(
            command("move-right", "window:1"),
            Some(args(["move-tab", "window:1", "--before", "window:3"]))
        );
        assert_eq!(
            command("move-left", "window:2"),
            Some(args(["move-tab", "window:2", "--before", "window:1"]))
        );
        assert_eq!(
            command("move-right", "window:2"),
            Some(args(["move-tab", "window:2"]))
        );
        assert_eq!(command("move-right", "window:3"), None);
    }

    #[test]
    fn a_tab_moves_to_sessions_on_its_server() {
        let one = |label, host| {
            session(
                label,
                host,
                vec![tab(&format!("window:{label}"), "Shell", vec![])],
            )
        };
        let relayed = SessionEntry {
            relayed: true,
            ..one("build", Some(ATTIC))
        };
        let sessions = vec![one("work", None), relayed, one("ops", Some(ATTIC))];
        let actions = of(&listing(sessions), &[]);

        let moves: Vec<_> = actions.iter().filter(|a| a.id == "move-to").collect();
        let to = |tab: &str| {
            let to = moves.iter().filter(|a| a.target.as_deref() == Some(tab));
            to.map(|a| a.command.clone()).collect::<Vec<_>>()
        };
        assert_eq!(
            to("window:work"),
            [args(["move-tab", "window:work", "--to", "session:build"])]
        );
        assert_eq!(to("window:ops"), Vec::<Vec<String>>::new());
        assert_eq!(moves[0].detail.as_deref(), Some("to build @ attic"));
    }

    #[test]
    fn a_port_opens_here_through_its_block() {
        let work = session("work", Some(ATTIC), vec![tab("window:1", "Shell", vec![])]);
        let port = port(&work, &work.windows[0]);
        let actions = of(&listing(vec![work]), &[port]);

        let open = actions.iter().find(|a| a.id == "open-port").unwrap();
        assert_eq!(open.target.as_deref(), Some("window:1"));
        assert_eq!(open.detail.as_deref(), Some(":5173 · vite"));
        assert_eq!(
            open.command,
            ["open", "--block", "block:7", "http://localhost:5173"]
        );
    }

    #[test]
    fn a_rename_starts_from_the_name_shown() {
        let work = session(
            "work",
            None,
            vec![tab("window:1", "Window 0a1b2c3d", vec![])],
        );
        let name = work.windows[0].name.clone();
        let actions = of(&listing(vec![work]), &[]);

        let rename = actions
            .iter()
            .find(|a| a.id == "rename" && a.target.as_deref() == Some("window:1"))
            .unwrap();
        assert_eq!(
            rename.input,
            Input::Text {
                prompt: "new name".into(),
                initial: name,
                optional: false,
            }
        );
    }

    #[test]
    fn a_port_on_two_addresses_opens_once() {
        let work = session("work", None, vec![tab("window:1", "Shell", vec![])]);
        let v4 = port(&work, &work.windows[0]);
        let v6 = ListedPort {
            listener: Listener {
                port: 5173,
                address: "::1".into(),
            },
            ..port(&work, &work.windows[0])
        };
        let actions = of(&listing(vec![work]), &[v4, v6]);

        let opens = actions.iter().filter(|a| a.id == "open-port");
        assert_eq!(opens.count(), 1);
    }

    #[test]
    fn an_away_host_takes_no_session_and_says_it_is_away() {
        let mut listing = listing(vec![]);
        listing.hosts[0].connected = false;
        let actions = of(&listing, &[]);

        let on_attic = actions
            .iter()
            .filter(|a| a.id == "new-session" && a.detail.is_some());
        assert_eq!(on_attic.count(), 0);
        let remove = actions.iter().find(|a| a.id == "remove-host").unwrap();
        assert_eq!(remove.detail.as_deref(), Some("away"));
    }

    #[test]
    fn a_host_named_like_an_option_is_still_a_name() {
        let mut listing = listing(vec![]);
        listing.hosts[0].label = "-den".into();
        for action in of(&listing, &[]) {
            let argv = argv(&action);
            let cli = crate::Cli::try_parse_from(&argv);
            assert!(cli.is_ok(), "{argv:?}");
        }
    }

    #[test]
    fn a_forward_stops_by_its_port_here() {
        let actions = of(&listing(vec![]), &[]);

        let stop = actions.iter().find(|a| a.id == "stop-forward").unwrap();
        assert_eq!(stop.command, ["unforward", "5174"]);
        assert_eq!(stop.subject.as_deref(), Some("localhost:5174 → attic:5173"));
    }
}
