use super::*;
use crate::testing::{PATIENCE, scratch};

const TREE: &str = include_str!("../../../../docs/fixtures/sway-tree.json");
const WORKSPACES: &str = include_str!("../../../../docs/fixtures/sway-workspaces.json");
const EVENTS_SEEN: &str = include_str!("../../../../docs/fixtures/sway-events.jsonl");

const SHOWN: &str = "rex-00000001-00000002";
const HIDDEN: &str = "rex-00000003-00000004";

fn placed(windows: &[Placed]) -> Vec<(&str, Option<&str>)> {
    let mut placed: Vec<_> = windows
        .iter()
        .map(|w| (w.class.as_str(), w.hidden.as_deref()))
        .collect();
    placed.sort();
    placed
}

#[test]
fn reads_windows_with_the_tab_they_sit_in() {
    let tree: Node = serde_json::from_str(TREE).unwrap();
    assert_eq!(
        placed(&tree.windows()),
        [
            ("dev.rextile.ba", Some(HIDDEN)),
            ("dev.rextile.bc", Some(SHOWN)),
            ("firefox", None),
        ]
    );
    assert_eq!(tree.focused().as_deref(), Some("dev.rextile.bc"));
}

/// An X11 window has a class instead of an app ID, and a workspace can have the focus.
#[test]
fn reads_x11_and_floating_windows() {
    let tree: Node = serde_json::from_value(json!({
        "id": 1, "type": "root", "nodes": [{
            "id": 2, "type": "workspace", "name": SHOWN, "focused": true, "nodes": [],
            "floating_nodes": [{
                "id": 3, "type": "floating_con", "pid": 42, "app_id": null,
                "window_properties": {"class": "Steam"},
            }],
        }],
    }))
    .unwrap();
    assert_eq!(placed(&tree.windows()), [("Steam", Some(SHOWN))]);
    assert_eq!(tree.focused(), None);
}

#[test]
fn reads_the_tabs_on_screen() {
    let workspaces = serde_json::from_str(WORKSPACES).unwrap();
    assert_eq!(shown(workspaces), BTreeSet::from([SHOWN.to_string()]));
}

/// The events of windows opening, floating, moving, closing, and workspaces switching.
#[test]
fn reads_events() {
    let seen: Vec<Event> = EVENTS_SEEN
        .lines()
        .map(|line| {
            let kind = if line.contains(r#""container""#) {
                wire::WINDOW_EVENT
            } else {
                wire::WORKSPACE_EVENT
            };
            event(kind, line)
        })
        .filter(|e| *e != Event::Other)
        .collect();

    let opened = |address: &str, class: &str| Event::WindowOpened {
        address: address.into(),
        class: class.into(),
    };
    let focused = |class: &str| Event::WindowFocused {
        class: class.into(),
    };
    let shown = |tab: &str| Event::TabShown(Some(tab.into()));
    assert_eq!(
        seen,
        [
            opened("6", "firefox"),
            focused("firefox"),
            shown(SHOWN),
            opened("8", "dev.rextile.ba"),
            focused("dev.rextile.ba"),
            opened("9", "dev.rextile.bb"),
            focused("dev.rextile.bb"),
            Event::WindowMoved {
                address: "8".into()
            },
            Event::WindowClosed {
                address: "9".into()
            },
            opened("11", "dev.rextile.bc"),
            focused("dev.rextile.bc"),
            Event::TabShown(None),
            focused("firefox"),
            shown(SHOWN),
            focused("dev.rextile.bc"),
        ]
    );
    assert_eq!(event(wire::WINDOW_EVENT, "garbage"), Event::Other);
}

/// Without SWAYSOCK, the sway whose socket answers; one left behind by a crash doesn't.
#[test]
fn finds_the_running_sway() {
    use std::os::unix::net::UnixListener;

    let runtime = scratch("sway-running");
    let live = runtime.join("sway-ipc.1000.1.sock");
    let _listener = UnixListener::bind(&live).unwrap();
    drop(UnixListener::bind(runtime.join("sway-ipc.1000.2.sock")).unwrap());
    let _other = UnixListener::bind(runtime.join("wayland-1")).unwrap();

    assert_eq!(running(&runtime).unwrap(), live);

    std::fs::remove_file(&live).unwrap();
    assert!(running(&runtime).is_err());
}

/// Every call, against a real sway.
#[tokio::test]
#[ignore = "needs a sway of its own; the sway-client check starts one"]
async fn drives_sway() {
    const PANE: &str = "dev.rextile.bprobe";
    let sway = Sway::from_env().unwrap();
    let mut events = sway.events().await.unwrap();
    let mut until = async |wanted: &dyn Fn(&Event) -> bool| {
        let waiting = async {
            loop {
                let event = events.next().await.unwrap().expect("sway is still there");
                if wanted(&event) {
                    return event;
                }
            }
        };
        tokio::time::timeout(PATIENCE, waiting).await.unwrap()
    };

    assert_eq!(sway.focused().await.unwrap(), None);
    assert!(sway.windows().await.unwrap().is_empty());
    assert!(sway.shown_tabs().await.unwrap().is_empty());

    sway.run(&format!("workspace {SHOWN}")).await.unwrap();
    until(&|e| *e == Event::TabShown(Some(SHOWN.into()))).await;
    assert_eq!(
        sway.shown_tabs().await.unwrap(),
        BTreeSet::from([SHOWN.to_string()])
    );

    sway.run(&format!("exec foot --app-id {PANE} sleep 60"))
        .await
        .unwrap();
    until(&|e| matches!(e, Event::WindowOpened { class, .. } if class == PANE)).await;
    until(&|e| matches!(e, Event::WindowFocused { class } if class == PANE)).await;
    assert_eq!(sway.focused().await.unwrap().as_deref(), Some(PANE));
    let windows = sway.windows().await.unwrap();
    assert_eq!(placed(&windows), [(PANE, Some(SHOWN))]);

    let window = &windows[0].address;
    let moved = format!("[con_id={window}] move container to workspace {HIDDEN}; workspace main");
    sway.run(&moved).await.unwrap();
    until(&|e| matches!(e, Event::WindowMoved { address } if address == window)).await;
    until(&|e| *e == Event::TabShown(None)).await;
    assert_eq!(
        placed(&sway.windows().await.unwrap()),
        [(PANE, Some(HIDDEN))]
    );
    assert!(sway.shown_tabs().await.unwrap().is_empty());

    // One failure among several commands is a failure.
    let refused = sway.run("nop; [con_id=999999] kill").await.unwrap_err();
    assert!(
        refused.to_string().contains("No matching node"),
        "{refused}"
    );

    sway.run(&format!("[con_id={window}] kill")).await.unwrap();
    until(&|e| matches!(e, Event::WindowClosed { address } if address == window)).await;
    assert!(sway.windows().await.unwrap().is_empty());
}
