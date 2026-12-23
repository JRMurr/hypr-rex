use std::sync::{Arc, Mutex};

use hegel::generators::{binary, vecs};
use tokio::time::timeout;

use super::*;
use crate::testing::{Answer, PATIENCE, fake_rex, scratch};

const AT: Cell = Cell { x: 5, y: 2 };
const NOTES: &str = "/srv/new files/notes [1].txt";

/// What the fake Rex was asked: methods and their arguments.
type Calls = Arc<Mutex<Vec<(String, Value)>>>;

struct Rig {
    drags: Drags,
    outcomes: mpsc::UnboundedReceiver<Outcome>,
    control: Control,
    calls: Calls,
}

fn block() -> Block {
    Block {
        session: "session:a".into(),
        id: "block:1".into(),
    }
}

/// A file browser's pane, with `NOTES` under the pointer, that comes to `size` bytes.
async fn rig(name: &str, size: u64, place: Place) -> Rig {
    let calls = Calls::default();
    let seen = calls.clone();
    let endpoint = fake_rex(&scratch(name), move |method, payload| {
        if method == "session.list_blocks" {
            return Answer::Ok(json!({"blocks": [{"block_id": "block:1", "drag": true}]}));
        }
        let asked = payload["method"].as_str().unwrap_or(method).to_string();
        let args = payload["args"].clone();
        seen.lock().unwrap().push((asked.clone(), args.clone()));
        match asked.as_str() {
            "drag" => Answer::Ok(json!({"items": [{"kind": "file", "path": NOTES}]})),
            "pwd" => Answer::Ok(json!({"pwd": "file://studio/srv/new%20files"})),
            // Only this one exists.
            "download_begin" if args["paths"][0] != r"/srv/new files/notes \[1\].txt" => {
                Answer::Refuse("not_found")
            }
            "download_begin" => Answer::Ok(json!({"size": size})),
            _ => Answer::Ok(json!({})),
        }
    });
    let server = Server::parse(&endpoint);
    let (control, _events) = Control::subscribe(&server).await.unwrap();
    let (mut drags, outcomes) = Drags::new(server);
    drags.look(&control, &block()).await.unwrap();
    assert_eq!(drags.place, Some(Place::Here));
    drags.place = Some(place);
    Rig {
        drags,
        outcomes,
        control,
        calls,
    }
}

impl Rig {
    fn tell(&mut self, event: Event) -> String {
        let answer = self.drags.event(event, &self.control, &block());
        String::from_utf8(answer).unwrap()
    }

    async fn outcome(&mut self) -> Outcome {
        let outcome = timeout(PATIENCE, self.outcomes.recv()).await;
        outcome.expect("an outcome in time").unwrap()
    }

    fn drop_files(&mut self, list: &str) {
        let files = Files::At(1);
        assert_eq!(
            self.tell(Event::Dropped { at: AT, files }),
            "\x1b]72;t=r:x=1\x1b\\"
        );
        self.tell(Event::Data(list.into()));
        assert_eq!(self.tell(Event::Data(vec![])), "\x1b]72;t=r:o=1\x1b\\");
    }

    fn asked(&self, method: &str) -> Vec<Value> {
        let calls = self.calls.lock().unwrap();
        let asked = calls.iter().filter(|(asked, _)| asked == method);
        asked.map(|(_, args)| args.clone()).collect()
    }
}

/// Puts a script in place of `rex`.
fn stand_in(name: &str, script: &str) {
    use std::os::unix::fs::PermissionsExt;

    let bin = scratch(name);
    std::fs::write(bin.join("rex"), format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(bin.join("rex"), PermissionsExt::from_mode(0o755)).unwrap();
    // SAFETY: each test has a process of its own, and nothing else reads the environment yet.
    unsafe { std::env::set_var("PATH", &bin) };
}

#[tokio::test]
async fn a_file_of_this_machine_is_offered_as_it_is() {
    let mut rig = rig("drag-here", 1, Place::Here).await;
    rig.tell(Event::Grabbed(AT));
    let offer = Outcome::Offer(Offer {
        sources: vec![NOTES.into()],
        files: vec![NOTES.into()],
    });
    assert_eq!(rig.outcome().await, offer);
    assert_eq!(rig.asked("drag"), [json!({"at": {"x": 5, "y": 2}})]);
}

#[tokio::test]
async fn another_machines_file_is_copied_and_kept_for_a_second_try() {
    let mut rig = rig("drag-copy", MOST_COPIED, Place::Elsewhere).await;
    stand_in(
        "drag-copy-bin",
        r#"for to; do from=$last; last=$to; done; printf %s "$from" > "$to/notes [1].txt""#,
    );
    rig.tell(Event::Grabbed(AT));
    let Outcome::Offer(offer) = rig.outcome().await else {
        panic!("not offered");
    };
    assert_eq!(
        std::fs::read_to_string(&offer.files[0]).unwrap(),
        r":/srv/new files/notes \[1\].txt"
    );

    // The button was up before the copy was here.
    rig.drags.outcome(Outcome::Offer(offer.clone()));
    rig.tell(Event::Refused);
    let said = Outcome::Say("notes [1].txt copied: drag again".into());
    assert_eq!(rig.outcome().await, said);

    stand_in("drag-copy-none", "exit 1");
    rig.tell(Event::Grabbed(AT));
    assert_eq!(rig.outcome().await, Outcome::Offer(offer));
}

#[tokio::test]
async fn a_big_file_of_another_machine_isnt_copied() {
    let mut rig = rig("drag-big", 48 << 30, Place::Elsewhere).await;
    stand_in("drag-big-none", "exit 1");
    rig.tell(Event::Grabbed(AT));
    let Outcome::Say(said) = rig.outcome().await else {
        panic!("offered");
    };
    assert!(said.starts_with("notes [1].txt is 49152 MB"), "{said}");
}

#[tokio::test]
async fn rex_takes_files_dropped_on_this_machine() {
    let mut rig = rig("drop-here", 1, Place::Here).await;
    rig.drop_files("# from Thunar\r\nfile:///home/ada/new%20plan.txt\r\n");
    let items = json!([{"kind": "file", "name": "new plan.txt", "path": "/home/ada/new plan.txt"}]);
    let deadline = tokio::time::Instant::now() + PATIENCE;
    while rig.asked("drop").is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "no drop");
        tokio::task::yield_now().await;
    }
    assert_eq!(
        rig.asked("drop"),
        [json!({"at": {"x": 5, "y": 2}, "items": items})]
    );
}

#[tokio::test]
async fn files_dropped_for_another_machine_replace_nothing() {
    let mut rig = rig("drop-copy", 1, Place::Elsewhere).await;
    let log = scratch("drop-copy-log").join("args");
    stand_in(
        "drop-copy-bin",
        &format!(r#"printf '%s\n' "$@" > '{}'"#, log.display()),
    );
    rig.drop_files("file:///home/ada/plan.txt\r\n");
    assert_eq!(rig.outcome().await, Outcome::Say("plan.txt copied".into()));
    let args = std::fs::read_to_string(&log).unwrap();
    assert!(
        args.ends_with("/home/ada/plan.txt\n:/srv/new files/\n"),
        "{args}"
    );
    // The browser doesn't notice them by itself.
    assert_eq!(rig.asked("reload").len(), 1);

    std::fs::remove_file(&log).unwrap();
    rig.drop_files("file:///home/ada/notes%20[1].txt\r\n");
    let said = Outcome::Say("notes [1].txt is already there".into());
    assert_eq!(rig.outcome().await, said);
    assert!(!log.exists());
}

#[tokio::test]
async fn a_pane_refuses_its_own_drag_and_what_isnt_files() {
    let mut rig = rig("drop-own", 1, Place::Here).await;
    let refused = "\x1b]72;t=m:o=0\x1b\\";
    let over = |files| Event::Over { files: Some(files) };
    assert_eq!(rig.tell(over(Files::None)), refused);
    assert_ne!(rig.tell(over(Files::At(1))), refused);
    // As before, when the terminal leaves the types out.
    assert_ne!(rig.tell(Event::Over { files: None }), refused);

    rig.tell(Event::Started);
    assert_eq!(rig.tell(over(Files::At(1))), refused);
    rig.tell(Event::Ended);
    assert_ne!(rig.tell(over(Files::At(1))), refused);
}

#[hegel::test]
fn a_file_list_names_its_files(tc: hegel::TestCase) {
    let names = tc.draw(vecs(binary().max_size(12)).max_size(4));
    let files = names.into_iter().map(|name| {
        let name = name.into_iter().filter(|&byte| byte != 0);
        PathBuf::from(OsString::from_vec(
            [b"/nowhere/".to_vec(), name.collect()].concat(),
        ))
    });
    let files: Vec<_> = files.collect();
    assert_eq!(dropped(file_list(&files).as_bytes()), files);
}
