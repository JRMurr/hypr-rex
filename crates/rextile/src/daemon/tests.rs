use super::ipc::{MoveTab, NewSession, Rename, open};
use super::ipc::{Request, send};
use super::rig::{BLOCK, Rig, SESSION, TAB, one_session};
use crate::model::Programs;
use crate::model::{Direction, Intent, Split, TERMINAL_CREATOR, Tree, block_class, workspace};
use crate::testing::{Answer, PATIENCE, eventually, fake_rex, scratch, view};
use crate::wm::{Event, Rearranged, Wm};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::time::timeout;

/// How soon a command must be answered, whatever else is slow.
const PROMPTLY: Duration = Duration::from_secs(1);

/// A refused request is logged, and the daemon goes on with what it could read.
#[tokio::test]
async fn a_refused_host_list_leaves_local_sessions_working() {
    let rig = Rig::start("refused-hosts", |method, payload| match method {
        "hosts.list" => Answer::Refuse("permission_denied"),
        _ => one_session(method, payload),
    })
    .await;

    rig.until(|listing| listing.contains(SESSION)).await;
    assert!(send(&Request::Ls).await.is_ok());
    assert!(!rig.daemon.is_finished(), "the daemon stopped");
}

/// A host that stops answering mid-read doesn't hold up commands on local sessions.
#[tokio::test]
async fn a_silent_host_leaves_local_commands_prompt() {
    let asked = Arc::new(AtomicBool::new(false));
    let attic_asked = asked.clone();
    let attic = fake_rex(&scratch("silent-attic"), move |method, _| match method {
        "session.attach_all" => Answer::Ok(json!({"sessions": [{"session_id": "session:x"}]})),
        "session.view" => {
            attic_asked.store(true, Ordering::SeqCst);
            Answer::Silence
        }
        _ => Answer::Ok(json!({})),
    });
    let rig = Rig::start("silent-host", move |method, payload| match method {
        "hosts.list" => Answer::Ok(json!({"hosts": [
            {"id": "host:attic", "label": "attic", "endpoints": [attic]},
        ]})),
        _ => one_session(method, payload),
    })
    .await;

    eventually("the attic to be read", || asked.load(Ordering::SeqCst)).await;
    let listed = timeout(PROMPTLY, send(&Request::Ls)).await;
    let listing = listed.expect("a prompt answer").unwrap();
    assert!(listing.to_string().contains(SESSION), "{listing}");
    assert!(!rig.daemon.is_finished());
}

/// A host that is off when the daemon starts keeps no news back, and its sessions are no
/// news once it is on.
#[tokio::test]
async fn an_unread_host_silences_only_itself() {
    // Both states come from renames: the label is the state to report.
    let reported = |payload: &Value| {
        json!({"type": "session_event", "payload": {
            "session_id": SESSION, "event": {"type": "block_event", "payload": {
                "block_id": BLOCK, "creator_name": TERMINAL_CREATOR,
                "name": "program_status_changed", "payload": {"record": {
                    "state": payload["label"], "updated_at": "2026-12-21T00:00:00Z",
                }},
            }},
        }})
    };
    let attic_dir = scratch("unread-attic");
    let attic = format!("unix://{}", attic_dir.join("rex.sock").display());
    let rig = Rig::start("unread-host", move |method, payload| match method {
        "hosts.list" => Answer::Ok(json!({"hosts": [
            {"id": "host:attic", "label": "attic", "endpoints": [attic]},
        ]})),
        "session.set_label" => Answer::Then(json!({}), vec![reported(payload)]),
        _ => one_session(method, payload),
    })
    .await;
    rig.until(|listing| listing.contains(SESSION)).await;
    let (mut events, _open) = open(&Request::Events).await.unwrap();
    let mut told_after = async |state: &str| {
        let rename = Rename {
            target: SESSION.into(),
            label: state.into(),
        };
        send(&Request::Rename(rename)).await.unwrap();
        let line = timeout(PATIENCE, events.next_line()).await;
        let line = line.expect("an event").unwrap().unwrap();
        serde_json::from_str::<Value>(&line).unwrap()
    };

    let told = told_after("blocked").await;
    assert_eq!(told["level"], "needs_user", "{told}");

    const ATTICS: &str = "session:00000000-0000-0000-0000-0000000000a0";
    fake_rex(&attic_dir, |method, _| match method {
        "session.attach_all" => Answer::Ok(json!({"sessions": [{"session_id": ATTICS}]})),
        "session.view" => Answer::Ok(view(ATTICS, "window:attic", &["block:attic"])),
        _ => Answer::Ok(json!({})),
    });
    rig.until(|listing| listing.contains(ATTICS)).await;
    let told = told_after("working").await;
    assert_eq!(told["level"], "working", "{told}");
}

/// Every device can share one list of hosts, which then names the configured server too.
#[tokio::test]
async fn the_configured_servers_sessions_stay_its_own() {
    const SERVER_ID: &str = "eb5e47f5-7843-4736-b18e-4e37daedd952";
    let itself = scratch("twin-host").join("rex.sock");
    let itself = format!("unix://{}", itself.display());
    let rig = Rig::start("twin-host", move |method, payload| match method {
        "server.status" => Answer::Ok(json!({"host_id": SERVER_ID})),
        "hosts.list" => Answer::Ok(json!({"hosts": [
            {"id": "host:desk", "label": "desk", "endpoints": [itself]},
        ]})),
        "session.create" => Answer::Ok(json!({
            "session_id": SESSION, "initial_windows": [{"window_id": TAB}],
        })),
        _ => one_session(method, payload),
    })
    .await;
    rig.until(|listing| {
        let listing: Value = serde_json::from_str(listing).unwrap();
        listing["hosts"][0] == json!({"label": "desk", "connected": true})
    })
    .await;

    let own = |listing: Value| listing["sessions"][0]["host"].is_null();
    assert!(own(send(&Request::Ls).await.unwrap()), "as read");

    let new = NewSession {
        label: None,
        host: Some("desk".into()),
    };
    send(&Request::New(new)).await.unwrap();
    assert!(own(send(&Request::Ls).await.unwrap()), "after a change");
}

/// A change made here is read back at once, with whatever else changed: Rex's own event for
/// it is then skipped.
#[tokio::test]
async fn a_block_that_comes_with_a_change_gets_its_window() {
    const ADDED: &str = "block:00000000-0000-0000-0000-00000000dddd";
    let changes = [
        Request::Rename(Rename {
            target: SESSION.into(),
            label: "work".into(),
        }),
        Request::MoveTab(MoveTab {
            tab: TAB.into(),
            before: None,
            to: None,
        }),
    ];
    for (nth, change) in changes.iter().enumerate() {
        let changed = AtomicBool::new(false);
        let rig = Rig::start(&format!("added-{nth}"), move |method, payload| {
            if matches!(method, "session.set_label" | "session.move_window") {
                changed.store(true, Ordering::SeqCst);
            }
            if method != "session.view" || !changed.load(Ordering::SeqCst) {
                return one_session(method, payload);
            }
            let mut view = view(SESSION, TAB, &[BLOCK, ADDED]);
            view["revision"] = json!(2);
            Answer::Ok(view)
        })
        .await;
        rig.until(|listing| listing.contains(SESSION)).await;
        send(&Request::Show(TAB.into())).await.unwrap();

        send(change).await.unwrap();
        assert_eq!(
            rig.wm.classes(&workspace(SESSION, TAB)),
            BTreeSet::from([block_class(BLOCK), block_class(ADDED)]),
            "after {change:?}"
        );
        rig.daemon.abort();
    }
}

/// The layout takes up a drag at once. If Rex never hears of it, Rex's tree goes back in.
#[tokio::test]
async fn a_resize_rex_misses_is_undone() {
    const OTHER: &str = "block:00000000-0000-0000-0000-00000000dddd";
    for name in ["refused", "away"] {
        let rig = Rig::start(
            &format!("missed-{name}"),
            move |method, payload| match method {
                "session.view" => Answer::Ok(view(SESSION, TAB, &[BLOCK, OTHER])),
                "session.resize_pane" if name == "refused" => Answer::Refuse("internal"),
                "session.resize_pane" => Answer::HangUp,
                _ => one_session(method, payload),
            },
        )
        .await;
        rig.until(|listing| listing.contains(OTHER)).await;

        let given = side_by_side(OTHER, 0.5);
        assert_eq!(rig.wm.arranged(), std::slice::from_ref(&given), "{name}");
        rig.wm.tell(Event::Arranged(Intent::Resize {
            direction: Direction::Horizontal,
            before: BLOCK.into(),
            after: OTHER.into(),
            ratio: 0.7,
        }));
        eventually("Rex's tree to go back in", || {
            rig.wm.arranged() == [given.clone(), given.clone()]
        })
        .await;
        rig.daemon.abort();
    }
}

/// Where only the windows tell what the user did, Rex gets it, and they aren't laid out again.
#[tokio::test]
async fn a_resize_no_event_tells_reaches_rex() {
    const OTHER: &str = "block:00000000-0000-0000-0000-00000000dddd";
    let resized = Arc::new(AtomicBool::new(false));
    let rex_resized = resized.clone();
    let rig = Rig::start("untold-resize", move |method, payload| {
        if method == "session.resize_pane" {
            assert_eq!(payload["ratio"], 0.7);
            rex_resized.store(true, Ordering::SeqCst);
        }
        if method != "session.view" {
            return one_session(method, payload);
        }
        let mut view = view(SESSION, TAB, &[BLOCK, OTHER]);
        if rex_resized.load(Ordering::SeqCst) {
            view["revision"] = json!(2);
            view["windows"][0]["layers"][0]["layout"]["split"]["ratio"] = json!(0.7);
        }
        Answer::Ok(view)
    })
    .await;
    rig.until(|listing| listing.contains(OTHER)).await;

    rig.wm.rearrange(Rearranged {
        tab: workspace(SESSION, TAB),
        was: side_by_side(OTHER, 0.5),
        now: side_by_side(OTHER, 0.7),
    });
    eventually("Rex to be told", || resized.load(Ordering::SeqCst)).await;
    // Answered only after the daemon is done with the change.
    send(&Request::Show(TAB.into())).await.unwrap();
    assert_eq!(rig.wm.arranged(), [side_by_side(OTHER, 0.5)]);
}

/// The tab's block and `other` next to each other.
fn side_by_side(other: &str, ratio: f64) -> Tree {
    Tree::Split(Box::new(Split {
        direction: Direction::Horizontal,
        ratio,
        before: Tree::Leaf(BLOCK.into()),
        after: Tree::Leaf(other.into()),
    }))
}

/// Listing ports asks every pane, and one that never answers takes up the whole timeout.
#[tokio::test]
async fn a_silent_pane_leaves_other_commands_prompt() {
    for (name, request) in [("ports", Request::Ports), ("actions", Request::Actions)] {
        let asked = Arc::new(AtomicBool::new(false));
        let pane_asked = asked.clone();
        let rig = Rig::start(&format!("silent-{name}"), move |method, payload| {
            if method != "block.method" || payload["method"] != "ports" {
                return one_session(method, payload);
            }
            pane_asked.store(true, Ordering::SeqCst);
            Answer::Silence
        })
        .await;
        rig.until(|listing| listing.contains(SESSION)).await;

        let slow = tokio::spawn(async move { send(&request).await });
        eventually("the pane to be asked", || asked.load(Ordering::SeqCst)).await;
        let listed = timeout(PROMPTLY, send(&Request::Ls)).await;
        assert!(listed.is_ok_and(|l| l.is_ok()), "ls during {name}");
        assert!(slow.await.unwrap().is_ok(), "{name}");
        rig.daemon.abort();
    }
}

/// One pane that never answers doesn't hide what the others listen on.
#[tokio::test]
async fn a_silent_pane_leaves_other_ports_listed() {
    const QUIET: &str = "block:00000000-0000-0000-0000-00000000dddd";
    let rig = Rig::start("other-ports", |method, payload| match method {
        "session.view" => Answer::Ok(view(SESSION, TAB, &[BLOCK, QUIET])),
        "block.method" if payload["method"] != "ports" => one_session(method, payload),
        "block.method" if payload["block_id"] == QUIET => Answer::Silence,
        "block.method" => Answer::Ok(json!({"ports": [{"port": 5173, "address": "127.0.0.1"}]})),
        _ => one_session(method, payload),
    })
    .await;
    rig.until(|listing| listing.contains(QUIET)).await;

    let ports = send(&Request::Ports).await.unwrap();
    assert_eq!(ports[0]["listener"]["port"], 5173, "{ports}");
}

/// One session that can't be read doesn't keep the others out.
#[tokio::test]
async fn a_refused_view_leaves_other_sessions_working() {
    // Read first: IDs are read in order.
    const OTHER: &str = "session:00000000-0000-0000-0000-000000000001";
    let rig = Rig::start("refused-view", |method, payload| match method {
        "session.attach_all" => Answer::Ok(json!({"sessions": [
            {"session_id": OTHER}, {"session_id": SESSION},
        ]})),
        "session.view" if payload["session_id"] == OTHER => Answer::Refuse("internal"),
        _ => one_session(method, payload),
    })
    .await;

    rig.until(|listing| listing.contains(SESSION)).await;
}

/// A label two sessions share names neither, whatever is asked of it.
#[tokio::test]
async fn a_shared_label_is_refused() {
    const TWIN: &str = "session:00000000-0000-0000-0000-0000000000a0";
    const TWINS_TAB: &str = "window:00000000-0000-0000-0000-0000000000b0";
    let rig = Rig::start("shared-label", |method, payload| match method {
        "session.attach_all" => Answer::Ok(json!({"sessions": [
            {"session_id": SESSION}, {"session_id": TWIN},
        ]})),
        "session.view" if payload["session_id"] == TWIN => {
            Answer::Ok(view(TWIN, TWINS_TAB, &["block:twin"]))
        }
        "session.new_window" => Answer::Ok(json!({"window_id": TAB})),
        _ => one_session(method, payload),
    })
    .await;
    rig.until(|listing| listing.contains(SESSION) && listing.contains(TWIN))
        .await;

    let asking = |target: &str| {
        let target = target.to_string();
        [
            Request::Show(target.clone()),
            Request::Hide(target.clone()),
            Request::Toggle(Some(target.clone())),
            Request::NewTab(target.clone()),
            Request::Rename(Rename {
                target: target.clone(),
                label: "play".into(),
            }),
            Request::MoveTab(MoveTab {
                tab: TAB.into(),
                before: None,
                to: Some(target.clone()),
            }),
            Request::Kill(target),
        ]
    };
    for request in asking("work") {
        let refused = send(&request).await;
        let refused = refused.expect_err(&format!("{request:?}")).to_string();
        assert!(
            refused.contains(SESSION) && refused.contains(TWIN),
            "{request:?}: {refused}"
        );
    }
    for request in asking(TWIN) {
        let done = send(&request).await;
        assert!(done.is_ok(), "{request:?}: {done:?}");
    }
}

/// A shell's window closed by hand comes back at once; a user's program that quit runs again
/// only when its tab is next shown.
#[tokio::test]
async fn a_program_that_quit_runs_again_when_its_tab_is_shown() {
    const CANVAS: &str = "com.example.canvas.page";
    const PAGE: &str = "block:00000000-0000-0000-0000-00000000dddd";
    let programs = Programs::from([(CANVAS.into(), "my-canvas".into())]);
    let rig = Rig::with("program-quits", programs, |method, payload| match method {
        "session.view" => {
            let mut view = view(SESSION, TAB, &[BLOCK, PAGE]);
            let page = &mut view["windows"][0]["layers"][0]["blocks"][1];
            page["flavor"] = json!(CANVAS);
            page["ui"] = json!(["web"]);
            Answer::Ok(view)
        }
        _ => one_session(method, payload),
    })
    .await;
    rig.until(|listing| listing.contains(PAGE)).await;

    let tab = workspace(SESSION, TAB);
    let (shell, page) = (block_class(BLOCK), block_class(PAGE));
    let both = BTreeSet::from([shell.clone(), page.clone()]);
    rig.wm.show(&tab).await.unwrap();
    eventually("both windows", || rig.wm.classes(&tab) == both).await;

    rig.wm.quit(&page).await;
    rig.wm.quit(&shell).await;
    eventually("the shell's window again", || rig.wm.spawns(&shell) == 2).await;
    assert_eq!(rig.wm.spawns(&page), 1);

    rig.wm.hide(&tab).await.unwrap();
    rig.wm.show(&tab).await.unwrap();
    eventually("the program again", || rig.wm.classes(&tab) == both).await;
    assert_eq!(rig.wm.spawns(&page), 2);
}
