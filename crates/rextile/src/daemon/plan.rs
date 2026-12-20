//! What the daemon asks of Hyprland so that its windows match Rex's blocks. Pure: the daemon
//! gathers the state and runs the actions.

use std::collections::{BTreeMap, BTreeSet};

use crate::hypr::{Client, special};
use crate::model::{Session, class_block, workspace};

/// Workspaces this client names start with it; see [`workspace`].
const WORKSPACE_PREFIX: &str = "special:rex-";

/// Whether every host's sessions have been read since the daemon started.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Known {
    All,
    /// Some host hasn't answered yet: a window of a block no session holds may be one of its.
    Partly,
}

/// What the planner sees.
pub struct World<'a> {
    pub sessions: &'a [Session],
    pub known: Known,
    pub clients: &'a [Client],
    /// Workspaces shown at least once, which therefore hold their blocks' windows.
    pub opened: &'a BTreeSet<String>,
    /// Blocks whose window was asked for and has not opened yet.
    pub spawning: &'a BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Action {
    Spawn(Pane),
    Close { address: String },
    Move { address: String, workspace: String },
}

/// A pane bridge window to open.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pane {
    /// The host that holds the session.
    pub host: String,
    pub session: String,
    pub block: String,
    pub workspace: String,
}

pub fn plan(world: &World) -> Vec<Action> {
    // Where each block's window belongs.
    let mut homes: BTreeMap<String, (&Session, String)> = BTreeMap::new();
    for session in world.sessions {
        for window in &session.windows {
            let home = workspace(&session.id, &window.id);
            for block in &window.blocks {
                homes.insert(block.clone(), (session, home.clone()));
            }
        }
    }

    let mut actions = Vec::new();
    let mut seen = BTreeSet::new();
    for client in world.clients {
        let Some(block) = class_block(&client.class) else {
            continue;
        };
        let address = client.address.clone();

        let Some((_, home)) = homes.get(&block) else {
            if world.known == Known::All {
                actions.push(Action::Close { address });
            }
            continue;
        };

        // A window the user moved out of our workspaces is theirs to place.
        let current = &client.workspace.name;
        let misplaced = current.starts_with(WORKSPACE_PREFIX) && *current != special(home);
        if misplaced && !world.opened.contains(home) {
            // It opens again when its new tab is shown.
            actions.push(Action::Close { address });
            continue;
        }

        if !seen.insert(block) {
            actions.push(Action::Close { address });
            continue;
        }
        if misplaced {
            actions.push(Action::Move {
                address,
                workspace: home.clone(),
            });
        }
    }

    for (block, (session, home)) in homes {
        if !world.opened.contains(&home) || seen.contains(&block) || world.spawning.contains(&block)
        {
            continue;
        }
        actions.push(Action::Spawn(Pane {
            host: session.host.clone(),
            session: session.id.clone(),
            block,
            workspace: home,
        }));
    }
    actions
}

/// The workspaces that already hold one of our windows: shown before, such as by an earlier
/// daemon.
pub fn adopted(clients: &[Client]) -> BTreeSet<String> {
    clients
        .iter()
        .filter(|c| class_block(&c.class).is_some())
        .filter_map(|c| c.workspace.name.strip_prefix(WORKSPACE_PREFIX))
        .map(|rest| format!("rex-{rest}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;
    use crate::hypr::WorkspaceRef;
    use crate::model::{Window, block_class};

    const SESSION: &str = "session:00000000-0000-0000-0000-00000000000a";
    const TAB_1: &str = "window:00000000-0000-0000-0000-000000000001";
    const TAB_2: &str = "window:00000000-0000-0000-0000-000000000002";

    fn block(n: usize) -> String {
        format!("block:00000000-0000-0000-0000-{n:012}")
    }

    fn session(tabs: &[(&str, &[usize])]) -> Session {
        let windows = tabs
            .iter()
            .map(|(id, blocks)| Window {
                id: id.to_string(),
                label: String::new(),
                blocks: blocks.iter().map(|&n| block(n)).collect(),
                tree: None,
            })
            .collect();
        Session {
            id: SESSION.into(),
            host: crate::model::LOCAL.into(),
            label: "work".into(),
            revision: 1,
            active_window: None,
            windows,
            relayed: Default::default(),
        }
    }

    fn ws(tab: &str) -> String {
        workspace(SESSION, tab)
    }

    fn client(address: &str, class: &str, workspace: &str) -> Client {
        Client {
            address: address.into(),
            class: class.into(),
            workspace: WorkspaceRef {
                name: workspace.into(),
            },
        }
    }

    fn pane_window(address: &str, n: usize, tab: &str) -> Client {
        client(address, &block_class(&block(n)), &special(&ws(tab)))
    }

    fn run(
        sessions: &[Session],
        clients: &[Client],
        opened: &[String],
        spawning: &[String],
    ) -> Vec<Action> {
        run_knowing(Known::All, sessions, clients, opened, spawning)
    }

    fn run_knowing(
        known: Known,
        sessions: &[Session],
        clients: &[Client],
        opened: &[String],
        spawning: &[String],
    ) -> Vec<Action> {
        let opened = opened.iter().cloned().collect();
        let spawning = spawning.iter().cloned().collect();
        let mut actions = plan(&World {
            sessions,
            known,
            clients,
            opened: &opened,
            spawning: &spawning,
        });
        actions.sort();
        actions
    }

    fn spawn(n: usize, tab: &str) -> Action {
        Action::Spawn(Pane {
            host: crate::model::LOCAL.into(),
            session: SESSION.into(),
            block: block(n),
            workspace: ws(tab),
        })
    }

    #[test]
    fn spawns_every_block_of_an_opened_tab() {
        let actions = run(&[session(&[(TAB_1, &[1, 2])])], &[], &[ws(TAB_1)], &[]);
        assert_eq!(actions, [spawn(1, TAB_1), spawn(2, TAB_1)]);
    }

    #[test]
    fn leaves_unopened_tabs_alone() {
        let actions = run(
            &[session(&[(TAB_1, &[1]), (TAB_2, &[2])])],
            &[],
            &[ws(TAB_1)],
            &[],
        );
        assert_eq!(actions, [spawn(1, TAB_1)]);
    }

    #[test]
    fn does_not_spawn_twice() {
        let sessions = [session(&[(TAB_1, &[1, 2])])];
        let actions = run(
            &sessions,
            &[pane_window("0x1", 1, TAB_1)],
            &[ws(TAB_1)],
            &[block(2)],
        );
        assert_eq!(actions, []);
    }

    #[test]
    fn closes_windows_of_gone_blocks_only() {
        let clients = [
            pane_window("0x1", 1, TAB_1),
            pane_window("0x9", 9, TAB_1),
            client("0xf", "firefox", "1"),
        ];
        let actions = run(&[session(&[(TAB_1, &[1])])], &clients, &[ws(TAB_1)], &[]);
        assert_eq!(
            actions,
            [Action::Close {
                address: "0x9".into()
            }]
        );
    }

    #[test]
    fn closes_a_second_window_of_one_block() {
        let clients = [pane_window("0x1", 1, TAB_1), pane_window("0x2", 1, TAB_1)];
        let actions = run(&[session(&[(TAB_1, &[1])])], &clients, &[ws(TAB_1)], &[]);
        assert_eq!(
            actions,
            [Action::Close {
                address: "0x2".into()
            }]
        );
    }

    #[test]
    fn follows_a_block_to_another_opened_tab() {
        let sessions = [session(&[(TAB_1, &[2]), (TAB_2, &[1])])];
        let clients = [pane_window("0x1", 1, TAB_1), pane_window("0x2", 2, TAB_1)];
        let actions = run(&sessions, &clients, &[ws(TAB_1), ws(TAB_2)], &[]);
        assert_eq!(
            actions,
            [Action::Move {
                address: "0x1".into(),
                workspace: ws(TAB_2)
            }]
        );
    }

    #[test]
    fn closes_a_block_moved_to_an_unopened_tab() {
        let sessions = [session(&[(TAB_1, &[2]), (TAB_2, &[1])])];
        let clients = [pane_window("0x1", 1, TAB_1), pane_window("0x2", 2, TAB_1)];
        let actions = run(&sessions, &clients, &[ws(TAB_1)], &[]);
        assert_eq!(
            actions,
            [Action::Close {
                address: "0x1".into()
            }]
        );
    }

    #[test]
    fn leaves_a_window_the_user_moved_out() {
        let clients = [client("0x1", &block_class(&block(1)), "3")];
        let actions = run(&[session(&[(TAB_1, &[1])])], &clients, &[ws(TAB_1)], &[]);
        assert_eq!(actions, []);
    }

    #[test]
    fn adopts_workspaces_holding_our_windows() {
        let clients = [
            pane_window("0x1", 1, TAB_1),
            client("0xf", "firefox", "special:scratch"),
            client("0x2", "x", "special:rex-a-b"),
        ];
        assert_eq!(adopted(&clients), BTreeSet::from([ws(TAB_1)]));
    }

    /// A random world: one session, its tabs splitting a pool of blocks, and windows for blocks
    /// in and out of it, on our workspaces and others.
    fn draw_world(tc: &hegel::TestCase) -> (Session, Vec<Client>, Vec<String>, Vec<String>) {
        let tabs = [TAB_1, TAB_2];
        let blocks: Vec<usize> = tc.draw(
            gs::vecs(gs::integers::<usize>().min_value(1).max_value(6))
                .unique(true)
                .max_size(6),
        );

        let mut layout: Vec<(&str, Vec<usize>)> = tabs.iter().map(|t| (*t, Vec::new())).collect();
        for &n in &blocks {
            let tab = tc.draw(gs::integers::<usize>().max_value(tabs.len() - 1));
            layout[tab].1.push(n);
        }
        let layout: Vec<(&str, &[usize])> =
            layout.iter().map(|(t, b)| (*t, b.as_slice())).collect();
        let session = session(&layout);

        let workspaces = vec![
            special(&ws(TAB_1)),
            special(&ws(TAB_2)),
            "special:rex-0-0".into(),
            "1".into(),
        ];
        let count = tc.draw(gs::integers::<usize>().max_value(8));
        let clients = (0..count)
            .map(|i| {
                let class = match tc.draw(gs::integers::<usize>().max_value(7)) {
                    0 => "firefox".to_string(),
                    n => block_class(&block(n)),
                };
                let workspace = tc.draw(gs::sampled_from(workspaces.clone()));
                client(&format!("0x{i}"), &class, &workspace)
            })
            .collect();

        let opened = tabs
            .iter()
            .filter(|_| tc.draw(gs::booleans()))
            .map(|t| ws(t))
            .collect();
        let spawning = (1..=6)
            .filter(|_| tc.draw(gs::booleans()))
            .map(block)
            .collect();
        (session, clients, opened, spawning)
    }

    /// Apply actions as Hyprland would, then plan again: nothing is left to do but wait for the
    /// spawns already in flight.
    #[hegel::test]
    fn converges_in_one_round(tc: hegel::TestCase) {
        let (session, mut clients, opened, spawning) = draw_world(&tc);
        let sessions = [session];
        let actions = run(&sessions, &clients, &opened, &spawning);
        tc.note(&format!(
            "clients {clients:?}\nopened {opened:?} spawning {spawning:?}\nactions {actions:?}"
        ));

        for (i, action) in actions.into_iter().enumerate() {
            match action {
                Action::Spawn(pane) => clients.push(client(
                    &format!("0xnew{i}"),
                    &block_class(&pane.block),
                    &special(&pane.workspace),
                )),
                Action::Close { address } => clients.retain(|c| c.address != address),
                Action::Move { address, workspace } => {
                    let moved = clients.iter_mut().find(|c| c.address == address).unwrap();
                    moved.workspace.name = special(&workspace);
                }
            }
        }

        assert_eq!(run(&sessions, &clients, &opened, &spawning), []);
    }

    /// Windows that are not ours are never touched, and nothing opens in an unopened workspace.
    #[hegel::test]
    fn touches_only_its_own_windows_and_opened_workspaces(tc: hegel::TestCase) {
        let (session, clients, opened, spawning) = draw_world(&tc);
        let actions = run(&[session], &clients, &opened, &spawning);

        for action in actions {
            let (address, target) = match action {
                Action::Spawn(pane) => (None, Some(pane.workspace)),
                Action::Close { address } => (Some(address), None),
                Action::Move { address, workspace } => (Some(address), Some(workspace)),
            };
            if let Some(address) = address {
                let window = clients.iter().find(|c| c.address == address).unwrap();
                assert!(class_block(&window.class).is_some(), "{window:?}");
            }
            if let Some(target) = target {
                assert!(opened.contains(&target), "{target}");
            }
        }
    }

    /// Until every host has answered, a window of a block no session holds may be another
    /// host's: it is kept.
    #[hegel::test]
    fn keeps_unknown_windows_until_every_host_is_known(tc: hegel::TestCase) {
        let (session, clients, opened, spawning) = draw_world(&tc);
        let held: BTreeSet<&String> = session.windows.iter().flat_map(|w| &w.blocks).collect();
        let sessions = [session.clone()];
        let actions = run_knowing(Known::Partly, &sessions, &clients, &opened, &spawning);

        for action in actions {
            let Action::Close { address } = action else {
                continue;
            };
            let window = clients.iter().find(|c| c.address == address).unwrap();
            let block = class_block(&window.class).unwrap();
            assert!(held.contains(&block), "closed {window:?}");
        }
    }
}
