//! What `ls --json` and `watch` give: every session and tab, and an overview ready to draw, so
//! that a bar or shell needs no logic of its own.

use std::cmp::Reverse;

use serde::{Deserialize, Serialize};

use crate::status::{Kind, Record, State, Status};

/// Rex's name for a tab nobody named, besides [`UNNAMED_PREFIX`] and an ID's tail.
const UNNAMED: &str = "Shell";
const UNNAMED_PREFIX: &str = "Window ";
const UNNAMED_TAIL: usize = 8;
/// The configured server, among hosts.
const LOCAL_HEADER: &str = "local";
/// The listing's shape: it changes when a field goes or changes meaning, not when one is added.
pub const VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize)]
pub struct Listing {
    pub version: u32,
    /// Whether the configured server is reachable.
    pub connected: bool,
    pub hosts: Vec<HostEntry>,
    pub sessions: Vec<SessionEntry>,
    pub forwards: Vec<ForwardEntry>,
    pub overview: Overview,
}

/// A forward the daemon keeps.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct ForwardEntry {
    /// The port on this machine.
    pub local: u16,
    /// The host it leads to, by label.
    pub host: String,
    pub port: u16,
}

#[derive(Clone, Debug, Serialize)]
pub struct HostEntry {
    pub label: String,
    pub connected: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct SessionEntry {
    pub session_id: String,
    pub label: String,
    /// Where its programs run; `None` on the configured server.
    pub host: Option<String>,
    /// The configured server holds it, though its programs run on `host`.
    pub relayed: bool,
    pub windows: Vec<TabEntry>,
}

#[derive(Clone, Debug, Serialize)]
pub struct TabEntry {
    pub window_id: String,
    pub label: String,
    /// The label, or for an unnamed tab what its programs call themselves.
    pub name: String,
    pub workspace: String,
    pub blocks: Vec<BlockEntry>,
    pub status: Status,
    /// The status in words; `None` when no program reports.
    pub notice: Option<Notice>,
    pub active: bool,
    pub opened: bool,
    pub shown: bool,
    pub unseen_done: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct BlockEntry {
    pub block_id: String,
    pub title: String,
    pub records: Vec<Record>,
}

/// How much a notice matters: what to colour it by.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    NeedsUser,
    Error,
    Working,
    /// Finished, and not seen since.
    Done,
    Quiet,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct Notice {
    pub level: Level,
    pub text: String,
}

/// The state at a glance.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Overview {
    /// The shown tab; of several, the last one shown.
    pub current: Option<Current>,
    /// The session a list offers tab actions for, by ID: the current tab's, else the last shown
    /// tab's, else the first.
    pub focused: Option<String>,
    pub counts: Counts,
    pub rows: Vec<Row>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Current {
    pub session: String,
    /// `None` for an unnamed tab without a title.
    pub tab: Option<String>,
    pub target: String,
}

/// Tabs at each level, on reachable servers.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Counts {
    pub needs_user: usize,
    pub error: usize,
    pub working: usize,
    pub done: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RowKind {
    /// A server's header.
    Host,
    Session,
    /// A tab of the session above.
    Tab,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Row {
    pub kind: RowKind,
    pub name: String,
    pub host: Option<String>,
    /// What `rextile show` takes; `None` for a header.
    pub target: Option<String>,
    pub shown: bool,
    /// Its server is unreachable.
    pub away: bool,
    pub notice: Option<Notice>,
    /// The tab's most urgent program, as it names itself, such as `claude-code`.
    pub app: Option<String>,
    /// What that program says it is doing or asking, on one line.
    pub message: Option<String>,
}

impl Listing {
    /// `last` is the workspace shown last.
    pub fn new(
        connected: bool,
        hosts: Vec<HostEntry>,
        sessions: Vec<SessionEntry>,
        forwards: Vec<ForwardEntry>,
        last: Option<&str>,
    ) -> Self {
        let mut listing = Listing {
            version: VERSION,
            connected,
            hosts,
            sessions,
            forwards,
            overview: Overview::default(),
        };
        listing.overview = listing.overview(last);
        listing
    }

    fn overview(&self, last: Option<&str>) -> Overview {
        let mut counts = Counts::default();
        let reachable = self.sessions.iter().filter(|s| !self.away(s));
        for tab in reachable.flat_map(|s| &s.windows) {
            counts.add(tab);
        }

        let urgent = self.sessions.iter().filter(|s| self.urgent(s));
        let mut rows: Vec<Row> = urgent.flat_map(|s| rows_of(s, false)).collect();
        rows.extend(self.grouped());
        Overview {
            current: self.current(last),
            focused: self.focused(last),
            counts,
            rows,
        }
    }

    fn current(&self, last: Option<&str>) -> Option<Current> {
        let shown: Vec<_> = self
            .sessions
            .iter()
            .flat_map(|s| s.windows.iter().map(move |w| (s, w)))
            .filter(|(_, w)| w.shown)
            .collect();
        let (session, tab) = shown
            .iter()
            .find(|(_, w)| Some(w.workspace.as_str()) == last)
            .or(shown.first())?;
        Some(Current {
            session: session.label.clone(),
            tab: tab.own_name(),
            target: tab.window_id.clone(),
        })
    }

    fn focused(&self, last: Option<&str>) -> Option<String> {
        let current = self.current(last).map(|c| c.target);
        let shows = |s: &&SessionEntry| {
            s.windows
                .iter()
                .any(|w| Some(&w.window_id) == current.as_ref())
        };
        let showed =
            |s: &&SessionEntry| s.windows.iter().any(|w| Some(w.workspace.as_str()) == last);

        let mut sessions = self.sessions.iter();
        let session = sessions
            .clone()
            .find(shows)
            .or_else(|| sessions.clone().find(showed))
            .or_else(|| sessions.next())?;
        Some(session.session_id.clone())
    }

    /// The rows of every session not put first. With other hosts they go under a header per server, the configured
    /// one first; a reachable one with nothing to list has none.
    fn grouped(&self) -> Vec<Row> {
        if self.hosts.is_empty() {
            return self.session_rows(None, Reach::Up);
        }

        let local = (None, LOCAL_HEADER, self.connected);
        let others = self
            .hosts
            .iter()
            .map(|h| (Some(h.label.as_str()), h.label.as_str(), h.connected));

        let mut rows = Vec::new();
        for (host, label, connected) in std::iter::once(local).chain(others) {
            let reach = Reach::of(connected);
            let held = self.session_rows(host, reach);
            if held.is_empty() && reach == Reach::Up {
                continue;
            }
            rows.push(Row::header(label, reach));
            rows.extend(held);
        }
        rows
    }

    /// The rows of a host's sessions, without those put first. `header` is what the header above
    /// them says.
    fn session_rows(&self, host: Option<&str>, header: Reach) -> Vec<Row> {
        let held = self
            .sessions
            .iter()
            .filter(|s| s.host.as_deref() == host && !self.urgent(s));
        held.flat_map(|session| {
            let away = self.away(session);
            let mut rows = rows_of(session, away);
            if away
                && header == Reach::Up
                && let Some(row) = rows.first_mut()
            {
                row.notice = Some(Notice::disconnected());
            }
            rows
        })
        .collect()
    }

    /// Whether the session goes first: a tab of it needs the user, who can reach it.
    fn urgent(&self, session: &SessionEntry) -> bool {
        !self.away(session) && session.windows.iter().any(TabEntry::needs_user)
    }

    /// Whether a server the session needs is unreachable.
    pub fn away(&self, session: &SessionEntry) -> bool {
        let Some(label) = &session.host else {
            return !self.connected;
        };
        let host_away = self.hosts.iter().any(|h| h.label == *label && !h.connected);
        host_away || session.relayed && !self.connected
    }
}

/// Whether a server can be reached.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reach {
    Up,
    Away,
}

impl Reach {
    fn of(connected: bool) -> Self {
        if connected { Reach::Up } else { Reach::Away }
    }
}

/// A session's row and its tabs'.
fn rows_of(session: &SessionEntry, away: bool) -> Vec<Row> {
    let tabs = session.windows.iter().map(|tab| Row::tab(session, tab));
    let mut rows: Vec<Row> = std::iter::once(Row::session(session)).chain(tabs).collect();
    for row in &mut rows {
        row.away = away;
        if away {
            row.message = None;
        }
    }
    rows
}

impl Row {
    fn header(label: &str, reach: Reach) -> Self {
        let away = reach == Reach::Away;
        Row {
            kind: RowKind::Host,
            name: label.into(),
            host: None,
            target: None,
            shown: false,
            away,
            notice: away.then(Notice::disconnected),
            app: None,
            message: None,
        }
    }

    fn session(session: &SessionEntry) -> Self {
        Row {
            kind: RowKind::Session,
            name: session.label.clone(),
            host: session.host.clone(),
            target: Some(session.session_id.clone()),
            shown: false,
            away: false,
            notice: None,
            app: None,
            message: None,
        }
    }

    fn tab(session: &SessionEntry, tab: &TabEntry) -> Self {
        let report = tab.report();
        Row {
            kind: RowKind::Tab,
            name: tab.name.clone(),
            target: Some(tab.window_id.clone()),
            shown: tab.shown,
            notice: tab.notice.clone(),
            app: report.and_then(|r| r.app.clone()),
            message: report.and_then(|r| one_line(r.msg.as_deref()?)),
            ..Row::session(session)
        }
    }
}

impl Counts {
    fn add(&mut self, tab: &TabEntry) {
        let Some(notice) = &tab.notice else { return };
        match notice.level {
            Level::NeedsUser => self.needs_user += 1,
            Level::Error => self.error += 1,
            Level::Working => self.working += 1,
            Level::Done => self.done += 1,
            Level::Quiet => {}
        }
    }
}

impl TabEntry {
    fn needs_user(&self) -> bool {
        self.notice
            .as_ref()
            .is_some_and(|n| n.level == Level::NeedsUser)
    }

    /// The record its status comes from; of equals, the first.
    pub(crate) fn report(&self) -> Option<&Record> {
        let records = self.blocks.iter().flat_map(|b| &b.records);
        records.min_by_key(|r| Reverse(Status::of([*r])))
    }

    /// Its name, unless that is only Rex's for an unnamed tab.
    fn own_name(&self) -> Option<String> {
        (!unnamed(&self.name)).then(|| self.name.clone())
    }
}

/// `None` for a blank text.
fn one_line(text: &str) -> Option<String> {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!line.is_empty()).then_some(line)
}

/// Whether a tab's label is Rex's, for one nobody named.
fn unnamed(label: &str) -> bool {
    let tail = |tail: &str| {
        tail.len() == UNNAMED_TAIL && tail.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
    };
    label.is_empty() || label == UNNAMED || label.strip_prefix(UNNAMED_PREFIX).is_some_and(tail)
}

/// A tab's name: its label, or if nobody named it, the title of its reporting program, or else
/// of its first titled one.
pub fn tab_name(label: &str, blocks: &[BlockEntry]) -> String {
    if !unnamed(label) {
        return label.to_string();
    }

    let titled = || blocks.iter().filter(|b| !b.title.is_empty());
    titled()
        .find(|b| !b.records.is_empty())
        .or(titled().next())
        .map_or(label, |b| &b.title)
        .to_string()
}

impl Notice {
    fn new(level: Level, text: &str) -> Self {
        Notice {
            level,
            text: text.into(),
        }
    }

    fn disconnected() -> Self {
        Notice::new(Level::Quiet, "Disconnected")
    }

    /// `None` for an idle tab where no program reports.
    pub fn of(status: Status, unseen_done: bool, blocks: &[BlockEntry]) -> Option<Self> {
        let notice = match status.state {
            State::Blocked => Notice::new(
                Level::NeedsUser,
                match status.kind {
                    Some(Kind::Permission) => "Needs approval",
                    Some(Kind::Question) => "Question",
                    Some(Kind::Auth) => "Needs sign-in",
                    None => "Needs input",
                },
            ),
            State::Error => Notice::new(Level::Error, "Error"),
            State::Working => Notice::new(Level::Working, "Working"),
            State::Done | State::Idle if unseen_done => Notice::new(Level::Done, "Done"),
            State::Done => Notice::new(Level::Quiet, "Done"),
            State::Idle => {
                if blocks.iter().all(|b| b.records.is_empty()) {
                    return None;
                }
                Notice::new(Level::Quiet, "Idle")
            }
        };
        Some(notice)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use hegel::generators::{integers, sampled_from, vecs};

    use super::*;

    const ATTIC: &str = "attic";
    const STATES: [State; 5] = [
        State::Idle,
        State::Done,
        State::Working,
        State::Error,
        State::Blocked,
    ];

    fn block(title: &str, state: Option<State>) -> BlockEntry {
        let record = |state| Record {
            state,
            ..Record::default()
        };
        BlockEntry {
            block_id: "block:1".into(),
            title: title.into(),
            records: state.map(record).into_iter().collect(),
        }
    }

    pub(crate) fn tab(id: &str, label: &str, blocks: Vec<BlockEntry>) -> TabEntry {
        let status = Status::of(blocks.iter().flat_map(|b| &b.records));
        TabEntry {
            window_id: id.into(),
            label: label.into(),
            name: tab_name(label, &blocks),
            workspace: format!("rex-{id}"),
            notice: Notice::of(status, false, &blocks),
            blocks,
            status,
            active: false,
            opened: false,
            shown: false,
            unseen_done: false,
        }
    }

    pub(crate) fn reporting(id: &str, label: &str, state: State) -> TabEntry {
        tab(id, label, vec![block("", Some(state))])
    }

    pub(crate) fn session(label: &str, host: Option<&str>, windows: Vec<TabEntry>) -> SessionEntry {
        SessionEntry {
            session_id: format!("session:{label}"),
            label: label.into(),
            host: host.map(str::to_string),
            relayed: false,
            windows,
        }
    }

    fn attic(connected: bool) -> Vec<HostEntry> {
        vec![HostEntry {
            label: ATTIC.into(),
            connected,
        }]
    }

    fn overview(connected: bool, hosts: Vec<HostEntry>, sessions: Vec<SessionEntry>) -> Overview {
        Listing::new(connected, hosts, sessions, vec![], None).overview
    }

    /// Each row's kind and name.
    fn lines(overview: &Overview) -> Vec<(RowKind, &str)> {
        let rows = overview.rows.iter();
        rows.map(|row| (row.kind, row.name.as_str())).collect()
    }

    fn text(notice: &Option<Notice>) -> Option<(Level, &str)> {
        notice.as_ref().map(|n| (n.level, n.text.as_str()))
    }

    #[test]
    fn the_listing_names_its_version_and_forwards() {
        let forward = ForwardEntry {
            local: 5173,
            host: ATTIC.into(),
            port: 5173,
        };
        let listing = Listing::new(true, vec![], vec![], vec![forward], None);

        let json = serde_json::to_value(&listing).unwrap();
        assert_eq!(json["version"], VERSION);
        assert_eq!(json["forwards"][0]["host"], ATTIC);
    }

    #[test]
    fn an_unnamed_tab_goes_by_its_program() {
        let editor = || block("vim", None);
        let agent = || block("Fix the login test", Some(State::Idle));

        for label in ["", "Shell", "Window 6b7b30be"] {
            assert_eq!(tab_name(label, &[editor(), agent()]), "Fix the login test");
            assert_eq!(tab_name(label, &[block("", None), editor()]), "vim");
            assert_eq!(tab_name(label, &[block("", None)]), label);
        }
        for label in [
            "Big rearch",
            "Window 6b7b30bx",
            "Window 6b7b30be2",
            "Shells",
        ] {
            assert_eq!(tab_name(label, &[agent()]), label);
        }
    }

    #[test]
    fn a_notice_says_what_a_tab_is_up_to() {
        let notice = |state, kind, unseen| {
            let blocks = [block("", Some(state))];
            Notice::of(Status { state, kind }, unseen, &blocks)
        };
        for (state, kind, unseen, expected) in [
            (
                State::Blocked,
                None,
                false,
                (Level::NeedsUser, "Needs input"),
            ),
            (
                State::Blocked,
                Some(Kind::Permission),
                false,
                (Level::NeedsUser, "Needs approval"),
            ),
            (
                State::Blocked,
                Some(Kind::Question),
                false,
                (Level::NeedsUser, "Question"),
            ),
            (
                State::Blocked,
                Some(Kind::Auth),
                false,
                (Level::NeedsUser, "Needs sign-in"),
            ),
            (State::Error, None, true, (Level::Error, "Error")),
            (State::Working, None, true, (Level::Working, "Working")),
            (State::Done, None, true, (Level::Done, "Done")),
            (State::Idle, None, true, (Level::Done, "Done")),
            (State::Done, None, false, (Level::Quiet, "Done")),
            (State::Idle, None, false, (Level::Quiet, "Idle")),
        ] {
            let notice = notice(state, kind, unseen);
            assert_eq!(text(&notice), Some(expected), "{state:?} {kind:?} {unseen}");
        }
        assert_eq!(
            Notice::of(Status::default(), false, &[block("fish", None)]),
            None
        );
    }

    #[test]
    fn a_row_shows_the_most_urgent_program_and_its_message() {
        let record = |state, app: &str, msg: Option<&str>| Record {
            state,
            app: Some(app.into()),
            msg: msg.map(str::to_string),
            ..Record::default()
        };
        let running = |records| BlockEntry {
            records,
            ..block("", None)
        };
        let blocks = vec![
            running(vec![record(State::Idle, "codex", Some("Ready"))]),
            running(vec![record(
                State::Working,
                "claude-code",
                Some("Reading\n  the tests "),
            )]),
        ];
        let sessions = || {
            vec![session(
                "work",
                Some(ATTIC),
                vec![tab("window:1", "Shell", blocks.clone())],
            )]
        };
        let shown = |connected| {
            let overview = overview(true, attic(connected), sessions());
            let row = overview
                .rows
                .into_iter()
                .find(|r| r.kind == RowKind::Tab)
                .unwrap();
            (row.app, row.message)
        };

        let app = Some("claude-code".to_string());
        assert_eq!(shown(true), (app.clone(), Some("Reading the tests".into())));
        // What it was doing when last heard from says nothing about now.
        assert_eq!(shown(false), (app, None));

        let silent = Row::tab(
            &sessions()[0],
            &tab("window:2", "Shell", vec![block("fish", None)]),
        );
        assert_eq!((silent.app, silent.message), (None, None));
    }

    #[test]
    fn a_session_is_a_row_above_its_tabs() {
        let sessions = vec![
            session("tix", None, vec![tab("window:1", "Big rearch", vec![])]),
            session("empty", None, vec![]),
            session(
                "pair",
                None,
                vec![
                    tab("window:2", "left", vec![]),
                    tab("window:3", "right", vec![]),
                ],
            ),
        ];
        let overview = overview(true, vec![], sessions);
        assert_eq!(
            lines(&overview),
            [
                (RowKind::Session, "tix"),
                (RowKind::Tab, "Big rearch"),
                (RowKind::Session, "empty"),
                (RowKind::Session, "pair"),
                (RowKind::Tab, "left"),
                (RowKind::Tab, "right"),
            ]
        );
        let targets: Vec<_> = overview.rows.iter().map(|r| r.target.as_deref()).collect();
        assert_eq!(
            targets,
            [
                Some("session:tix"),
                Some("window:1"),
                Some("session:empty"),
                Some("session:pair"),
                Some("window:2"),
                Some("window:3"),
            ]
        );
    }

    #[test]
    fn sessions_that_need_the_user_come_first() {
        let sessions = vec![
            session(
                "quiet",
                None,
                vec![reporting("window:1", "a", State::Working)],
            ),
            session(
                "mixed",
                Some(ATTIC),
                vec![
                    reporting("window:2", "b", State::Idle),
                    reporting("window:3", "c", State::Blocked),
                ],
            ),
            session("other", Some(ATTIC), vec![]),
        ];
        let overview = overview(true, attic(true), sessions);
        assert_eq!(
            lines(&overview),
            [
                (RowKind::Session, "mixed"),
                (RowKind::Tab, "b"),
                (RowKind::Tab, "c"),
                (RowKind::Host, "local"),
                (RowKind::Session, "quiet"),
                (RowKind::Tab, "a"),
                (RowKind::Host, ATTIC),
                (RowKind::Session, "other"),
            ]
        );
        assert_eq!(overview.rows[0].host.as_deref(), Some(ATTIC));
    }

    #[test]
    fn an_unreachable_server_says_so_once() {
        let blocked = |id| vec![reporting(id, "stuck", State::Blocked)];
        let sessions = || {
            vec![
                session("here", None, blocked("window:1")),
                session("there", Some(ATTIC), blocked("window:2")),
            ]
        };

        // Nothing can be done about a tab out of reach: it isn't put first or counted.
        let host_away = overview(true, attic(false), sessions());
        assert_eq!(
            lines(&host_away),
            [
                (RowKind::Session, "here"),
                (RowKind::Tab, "stuck"),
                (RowKind::Host, ATTIC),
                (RowKind::Session, "there"),
                (RowKind::Tab, "stuck"),
            ]
        );
        assert_eq!(host_away.counts.needs_user, 1);
        let away: Vec<_> = host_away.rows.iter().map(|r| r.away).collect();
        assert_eq!(away, [false, false, true, true, true]);
        assert_eq!(
            text(&host_away.rows[2].notice),
            Some((Level::Quiet, "Disconnected"))
        );

        // Without headers, each session says it.
        let alone = overview(false, vec![], sessions()[..1].to_vec());
        assert!(alone.rows[0].away);
        assert_eq!(
            text(&alone.rows[0].notice),
            Some((Level::Quiet, "Disconnected"))
        );
    }

    #[test]
    fn a_relayed_session_needs_both_servers() {
        let relayed = || SessionEntry {
            relayed: true,
            ..session(
                "relayed",
                Some(ATTIC),
                vec![tab("window:1", "Shell", vec![])],
            )
        };
        for (local, host) in [(true, true), (true, false), (false, true), (false, false)] {
            let overview = overview(local, attic(host), vec![relayed()]);
            let row = overview.rows.iter().find(|r| r.name == "relayed").unwrap();
            assert_eq!(row.away, !(local && host), "{local} {host}");
        }
    }

    #[test]
    fn the_current_tab_is_the_last_shown() {
        let shown = |id, label| TabEntry {
            shown: true,
            ..tab(id, label, vec![])
        };
        let current = |tabs, last| {
            let sessions = vec![session("work", None, tabs)];
            let listing = Listing::new(true, vec![], sessions, vec![], last);
            listing.overview.current.map(|c| (c.target, c.tab))
        };

        let hidden = || tab("window:1", "a", vec![]);
        assert_eq!(current(vec![hidden()], Some("rex-window:1")), None);

        let two = || vec![hidden(), shown("window:2", "b"), shown("window:3", "Shell")];
        let first = ("window:2".to_string(), Some("b".to_string()));
        assert_eq!(current(two(), None), Some(first.clone()));
        assert_eq!(current(two(), Some("rex-window:1")), Some(first));
        assert_eq!(
            current(two(), Some("rex-window:3")),
            Some(("window:3".into(), None))
        );
    }

    #[test]
    fn the_focused_session_is_the_shown_tabs_else_the_last_shown_else_the_first() {
        let shown = |id| TabEntry {
            shown: true,
            ..tab(id, "Shell", vec![])
        };
        let focused = |work: TabEntry, last| {
            let ops = session("ops", None, vec![tab("window:1", "Shell", vec![])]);
            let sessions = vec![ops, session("work", None, vec![work])];
            Listing::new(true, vec![], sessions, vec![], last)
                .overview
                .focused
        };
        let work = || Some("session:work".to_string());

        assert_eq!(focused(shown("window:2"), Some("rex-window:1")), work());
        assert_eq!(
            focused(tab("window:2", "Shell", vec![]), Some("rex-window:2")),
            work()
        );
        assert_eq!(
            focused(tab("window:2", "Shell", vec![]), None),
            Some("session:ops".into())
        );

        let none = Listing::new(true, vec![], vec![], vec![], Some("rex-window:2"));
        assert_eq!(none.overview.focused, None);
    }

    /// Sessions on either server, with any number of tabs in any state.
    pub(crate) fn draw_sessions(tc: &hegel::TestCase) -> Vec<SessionEntry> {
        let shapes: Vec<Vec<State>> =
            tc.draw(vecs(vecs(sampled_from(STATES.to_vec())).max_size(4)).max_size(6));
        let mut windows = 0..;
        shapes
            .into_iter()
            .enumerate()
            .map(|(n, states)| {
                let remote = tc.draw(integers::<u8>().max_value(1)) == 1;
                let tabs = states
                    .into_iter()
                    .map(|state| {
                        let id = format!("window:{}", windows.next().unwrap());
                        reporting(&id, "Shell", state)
                    })
                    .collect();
                session(&format!("s{n}"), remote.then_some(ATTIC), tabs)
            })
            .collect()
    }

    #[hegel::test]
    fn every_session_has_one_row_and_its_tabs_follow(tc: hegel::TestCase) {
        let sessions = draw_sessions(&tc);
        let hosts = match tc.draw(integers::<u8>().max_value(2)) {
            0 => attic(false),
            _ => attic(true),
        };
        let overview = overview(true, hosts, sessions.clone());

        let mut listed: Vec<Vec<&str>> = Vec::new();
        for row in &overview.rows {
            let target = row.target.as_deref();
            match row.kind {
                RowKind::Host => {}
                RowKind::Session => listed.push(vec![target.unwrap()]),
                RowKind::Tab => listed.last_mut().unwrap().push(target.unwrap()),
            }
        }
        let mut held: Vec<Vec<&str>> = sessions
            .iter()
            .map(|s| {
                let tabs = s.windows.iter().map(|w| w.window_id.as_str());
                std::iter::once(s.session_id.as_str()).chain(tabs).collect()
            })
            .collect();
        listed.sort();
        held.sort();
        assert_eq!(listed, held);
    }

    #[hegel::test]
    fn no_session_that_needs_the_user_is_below_one_that_does_not(tc: hegel::TestCase) {
        let sessions = draw_sessions(&tc);
        let overview = overview(true, attic(true), sessions.clone());

        let needs = |row: &&Row| {
            let held = sessions
                .iter()
                .find(|s| Some(&s.session_id) == row.target.as_ref());
            held.unwrap().windows.iter().any(TabEntry::needs_user)
        };
        let order: Vec<bool> = overview
            .rows
            .iter()
            .filter(|r| r.kind == RowKind::Session)
            .map(|r| needs(&r))
            .collect();
        assert!(
            order.is_sorted_by(|above, below| above >= below),
            "{order:?}"
        );
    }
}
