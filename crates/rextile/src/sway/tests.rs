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

/// The sway whose socket answers; one left behind by a crash doesn't.
#[test]
fn finds_the_running_sway() {
    use std::os::unix::net::UnixListener;

    let runtime = scratch("sway-running");
    let live = runtime.join("sway-ipc.1000.1.sock");
    let _listener = UnixListener::bind(&live).unwrap();
    drop(UnixListener::bind(runtime.join("sway-ipc.1000.2.sock")).unwrap());
    let _other = UnixListener::bind(runtime.join("wayland-1")).unwrap();

    assert_eq!(Sway::running(&runtime).unwrap().socket, live);

    std::fs::remove_file(&live).unwrap();
    assert!(Sway::running(&runtime).is_none());
}

/// Every call, against a real sway.
#[tokio::test]
#[ignore = "needs a sway of its own; the sway-client check starts one"]
async fn drives_sway() {
    const PANE: &str = "dev.rextile.bprobe";
    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap();
    let sway = Sway::running(Path::new(&runtime)).unwrap();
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

/// Any command survives sway's reading of it and the shell's, and gives sway nothing to replace
/// or to end it at.
#[hegel::test]
fn exec_passes_any_command_on(tc: hegel::TestCase) {
    use hegel::generators::text;

    let word: String = tc.draw(text());
    let word = word.replace('\0', "");
    let quoted = format!("'{}'", word.replace('\'', r"'\''"));
    let command = exec(&format!("printf %s {quoted}"));

    let shell = command.strip_prefix("exec ").unwrap();
    assert!(!shell.contains([';', ',']), "{shell}");
    assert_eq!(shell.matches('$').count(), 1, "{shell}");

    let ran = std::process::Command::new("sh")
        .args(["-c", shell])
        .output()
        .unwrap();
    assert_eq!(ran.stdout, word.as_bytes(), "{shell}");
}

/// Hiding a tab never leads to another tab, nor moves the user to another output.
#[hegel::test]
fn beneath_a_tab_is_the_users_own(tc: hegel::TestCase) {
    use hegel::generators::{booleans, sampled_from, vecs};

    let names = vec!["1", "2", "mail", SHOWN, HIDDEN];
    let mut held: Vec<&str> = tc.draw(vecs(sampled_from(names.clone())));
    held.sort();
    held.dedup();
    let screen = Screen(
        held.iter()
            .map(|name| Workspace {
                name: name.to_string(),
                output: tc.draw(sampled_from(vec!["left", "right"])).into(),
                visible: false,
                focused: false,
            })
            .collect(),
    );
    let replaced = tc
        .draw(booleans())
        .then(|| tc.draw(sampled_from(vec!["1", "2", "mail"])).to_string());

    let beneath = screen.beneath("left", replaced.clone());
    assert!(!is_workspace(&beneath));
    let on_left = |name: &str| screen.named(name).is_none_or(|w| w.output == "left");
    assert!(on_left(&beneath), "{beneath}");
    if let Some(replaced) = replaced.filter(|name| on_left(name)) {
        assert_eq!(beneath, replaced);
    }
}

/// Tabs on two outputs, against a real sway.
#[tokio::test]
#[ignore = "needs a sway of its own; the sway-client check starts one"]
async fn shows_tabs() {
    const PANE: &str = "dev.rextile.bshown";
    const LATE: &str = "dev.rextile.blate";
    // Names sway would read its own way.
    const MINE: &str = r#"my "own" $mod, 1; 2"#;

    let runtime = std::env::var("XDG_RUNTIME_DIR").unwrap();
    let sway = Sway::running(Path::new(&runtime)).unwrap();
    let foot = |class: &str| format!("foot --app-id '{class}' sleep 60");
    let opened = async |class: &str| {
        let opening = async {
            loop {
                let windows = sway.windows().await.unwrap();
                if let Some(window) = windows.into_iter().find(|w| w.class == class) {
                    return window;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        };
        tokio::time::timeout(PATIENCE, opening).await.expect(class)
    };
    /// The visible workspace of each output, and whether it has the focus.
    async fn visible(sway: &Sway) -> Vec<(String, bool)> {
        let mut workspaces = sway.workspaces().await.unwrap();
        workspaces.retain(|w| w.visible);
        workspaces.sort_by(|a, b| a.output.cmp(&b.output));
        workspaces
            .into_iter()
            .map(|w| (w.name, w.focused))
            .collect()
    }
    let on = |name: &str, focused: bool| (name.to_string(), focused);

    sway.run("set $mod Mod4").await.unwrap();
    sway.run(&switch(MINE)).await.unwrap();
    assert_eq!(visible(&sway).await, [on(MINE, true)]);

    // An empty workspace, which sway forgets, comes back too.
    sway.show(SHOWN).await.unwrap();
    sway.show(SHOWN).await.unwrap();
    sway.spawn(&foot(PANE), PANE, SHOWN).await.unwrap();
    assert_eq!(opened(PANE).await.hidden.as_deref(), Some(SHOWN));
    assert_eq!(visible(&sway).await, [on(SHOWN, true)]);
    sway.hide(SHOWN).await.unwrap();
    sway.hide(SHOWN).await.unwrap();
    assert_eq!(visible(&sway).await, [on(MINE, true)]);

    // A window for a hidden tab opens there, and leaves the screen be.
    sway.spawn(&foot(LATE), LATE, HIDDEN).await.unwrap();
    let late = opened(LATE).await;
    assert_eq!(late.hidden.as_deref(), Some(HIDDEN));
    assert_eq!(visible(&sway).await, [on(MINE, true)]);
    sway.move_to(&late.address, SHOWN).await.unwrap();
    assert_eq!(opened(LATE).await.hidden.as_deref(), Some(SHOWN));
    assert_eq!(visible(&sway).await, [on(MINE, true)]);

    // A hidden tab shows on the focused output, wherever it was before.
    sway.run("create_output").await.unwrap();
    sway.run("focus output HEADLESS-2; workspace side")
        .await
        .unwrap();
    assert_eq!(visible(&sway).await, [on(MINE, false), on("side", true)]);
    sway.show(SHOWN).await.unwrap();
    assert_eq!(visible(&sway).await, [on(MINE, false), on(SHOWN, true)]);

    // Shown on the other output, it is focused there, and hidden without moving focus.
    sway.run("focus output HEADLESS-1").await.unwrap();
    sway.show(SHOWN).await.unwrap();
    assert_eq!(visible(&sway).await, [on(MINE, false), on(SHOWN, true)]);
    sway.run("focus output HEADLESS-1").await.unwrap();
    sway.hide(SHOWN).await.unwrap();
    assert_eq!(visible(&sway).await, [on(MINE, true), on("side", false)]);

    // The user's variables stay out of what runs.
    let proof = Path::new(&runtime).join("proof");
    let said = "a;b, $mod \\ \"q\"";
    sway.exec(&format!("printf %s '{said}' > {}", proof.display()))
        .await
        .unwrap();
    crate::testing::eventually("the command to run", || {
        std::fs::read_to_string(&proof).is_ok_and(|text| text == said)
    })
    .await;

    for class in [PANE, LATE] {
        sway.close(&opened(class).await.address).await.unwrap();
    }
}
