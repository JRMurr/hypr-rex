use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use hegel::generators::{integers, sampled_from, vecs};
use serde_json::json;

use super::*;

const WIDTH: u16 = 60;
const HEIGHT: u16 = 12;

fn form(prompt: Value) -> Form {
    Form::new(Question {
        action: "checkout".into(),
        prompt: serde_json::from_value(prompt).unwrap(),
    })
}

fn press(form: &mut Form, code: KeyCode) -> Step {
    form.key(KeyEvent::new(code, KeyModifiers::NONE))
}

fn type_in(form: &mut Form, text: &str) {
    for c in text.chars() {
        assert_eq!(press(form, KeyCode::Char(c)), Step::On);
    }
}

fn branches() -> Value {
    json!({"kind": "pick", "title": "Branch", "items": [
        {"id": "1", "title": "main", "detail": "ahead 2"},
        {"id": "2", "title": "fix-login", "subtitle": "Alice"},
        {"id": "3", "title": "fix-logout", "subtitle": "Bob"},
    ]})
}

fn with(mut prompt: Value, field: &str) -> Value {
    prompt[field] = json!(true);
    prompt
}

fn text(answer: &str) -> Step {
    Step::Answer(Answer::Text(answer.into()))
}

fn ids(ids: &[&str]) -> Step {
    Step::Answer(Answer::Ids(ids.iter().map(|id| id.to_string()).collect()))
}

#[test]
fn a_line_starts_from_its_value_and_is_answered_as_typed() {
    let mut form = form(json!({"kind": "input", "title": "Branch", "value": "fix/"}));
    type_in(&mut form, "login ");
    assert_eq!(press(&mut form, KeyCode::Enter), text("fix/login "));
}

#[test]
fn an_empty_line_is_an_answer() {
    let mut form = form(json!({"kind": "input", "title": "Message"}));
    assert_eq!(press(&mut form, KeyCode::Enter), text(""));
}

#[test]
fn a_line_is_edited_at_the_cursor() {
    let mut form = form(json!({"kind": "input", "title": "Name", "value": "héllo"}));
    for code in [KeyCode::Home, KeyCode::Right, KeyCode::Delete] {
        press(&mut form, code);
    }
    type_in(&mut form, "e");
    press(&mut form, KeyCode::End);
    press(&mut form, KeyCode::Backspace);
    assert_eq!(press(&mut form, KeyCode::Enter), text("hell"));
}

/// Pasted text is one answer: its newlines don't submit it.
#[test]
fn a_paste_stays_on_the_line() {
    let mut form = form(json!({"kind": "input", "title": "Name"}));
    form.paste("two\nlines");
    assert_eq!(press(&mut form, KeyCode::Enter), text("two lines"));
}

#[test]
fn escape_and_ctrl_c_cancel() {
    let mut form = form(branches());
    assert_eq!(press(&mut form, KeyCode::Esc), Step::Cancel);
    let interrupt = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(form.key(interrupt), Step::Cancel);
}

#[test]
fn what_is_typed_filters_by_every_word_anywhere() {
    let mut form = form(branches());
    type_in(&mut form, "FIX bob");
    assert_eq!(press(&mut form, KeyCode::Enter), ids(&["3"]));
}

#[test]
fn nothing_matching_is_no_answer() {
    let mut form = form(branches());
    type_in(&mut form, "release");
    assert_eq!(press(&mut form, KeyCode::Enter), Step::On);
}

/// Text that also matches a row can still be meant as text.
#[test]
fn other_text_is_a_row_of_its_own() {
    let mut form = form(with(branches(), "allow_other"));
    type_in(&mut form, "main");
    assert!(form.draw(WIDTH, HEIGHT).contains("Use “main”"));
    press(&mut form, KeyCode::Down);
    assert_eq!(press(&mut form, KeyCode::Enter), text("main"));
}

/// Also those the filter hides.
#[test]
fn ticked_rows_are_answered_in_the_order_given() {
    let mut prompt = with(branches(), "multiple");
    prompt["items"][2]["selected"] = json!(true);
    let mut form = form(prompt);
    type_in(&mut form, "main");
    press(&mut form, KeyCode::Tab);
    assert_eq!(press(&mut form, KeyCode::Enter), ids(&["1", "3"]));
}

#[test]
fn several_can_be_none() {
    let mut form = form(with(branches(), "multiple"));
    assert_eq!(press(&mut form, KeyCode::Enter), ids(&[]));
}

#[test]
fn a_pick_can_have_no_items() {
    let mut form = form(json!({"kind": "pick", "title": "Branch"}));
    press(&mut form, KeyCode::Down);
    form.draw(WIDTH, HEIGHT);
    assert_eq!(press(&mut form, KeyCode::Enter), Step::On);
}

#[test]
fn shows_all_that_a_prompt_holds() {
    let mut prompt = branches();
    prompt["placeholder"] = json!("Find a branch");
    prompt["confirm"] = json!("Switch");
    let drawn = form(prompt).draw(WIDTH, HEIGHT);
    let shown = [
        "Branch",
        "checkout",
        "Find a branch",
        "Switch",
        "main",
        "ahead 2",
        "Alice",
    ];
    for text in shown {
        assert!(drawn.contains(text), "{text} in {drawn:?}");
    }
}

/// A repository can name a branch, and another machine an item.
#[test]
fn a_title_cant_drive_the_terminal() {
    let title = "evil\x1b]52;c;cm0=\x07\u{9b}2J";
    let prompt = json!({"kind": "pick", "title": title, "items": [{"id": "1", "title": title}]});
    let drawn = form(prompt).draw(WIDTH, HEIGHT);
    assert!(!drawn.contains("\x1b]52") && !drawn.contains(['\x07', '\u{9b}']));
}

/// Whatever is pressed, Rex takes the answer: IDs it offered, each once and in its order, one
/// unless several may be picked, and text only where it allows any.
#[hegel::test]
fn every_answer_is_one_rex_takes(tc: hegel::TestCase) {
    let count = tc.draw(integers::<usize>().max_value(30));
    let offered: Vec<String> = (0..count).map(|n| format!("id{n}")).collect();
    let items: Vec<Value> = offered
        .iter()
        .map(|id| json!({"id": id, "title": id}))
        .collect();
    let field = tc.draw(sampled_from(vec!["multiple", "allow_other", "neither"]));
    let mut form = form(with(
        json!({"kind": "pick", "title": "Pick", "items": items}),
        field,
    ));

    let codes = vec![
        KeyCode::Char('i'),
        KeyCode::Char('1'),
        KeyCode::Char(' '),
        KeyCode::Backspace,
        KeyCode::Left,
        KeyCode::Tab,
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::PageUp,
        KeyCode::PageDown,
        KeyCode::Enter,
    ];
    let height = tc.draw(integers::<u16>().max_value(20));
    for code in tc.draw(vecs(sampled_from(codes)).max_size(40)) {
        let step = press(&mut form, code);
        form.draw(WIDTH, height);
        match step {
            Step::On => {}
            Step::Cancel => panic!("nobody cancelled"),
            Step::Answer(Answer::Text(text)) => {
                assert_eq!(field, "allow_other");
                assert!(!text.is_empty());
            }
            Step::Answer(Answer::Ids(ids)) => {
                assert!(field == "multiple" || ids.len() == 1, "{ids:?}");
                let mut rest = offered.iter();
                assert!(ids.iter().all(|id| rest.any(|o| o == id)), "{ids:?}");
            }
        }
    }
}

/// The row that Enter would pick is always on screen.
#[hegel::test]
fn the_highlighted_row_is_in_sight(tc: hegel::TestCase) {
    let items: Vec<Value> = (0..40)
        .map(|n| json!({"id": format!("{n}"), "title": format!("<{n}>")}))
        .collect();
    let mut form = form(json!({"kind": "pick", "title": "Pick", "items": items}));
    let moves = vec![
        KeyCode::Up,
        KeyCode::Down,
        KeyCode::PageUp,
        KeyCode::PageDown,
    ];
    let height = tc.draw(integers::<u16>().min_value(6).max_value(30));
    for code in tc.draw(vecs(sampled_from(moves)).max_size(30)) {
        press(&mut form, code);
        let drawn = form.draw(WIDTH, height);
        let Step::Answer(Answer::Ids(ids)) = press(&mut form, KeyCode::Enter) else {
            panic!("a row is highlighted");
        };
        assert!(drawn.contains(&format!("<{}>", ids[0])), "{ids:?}");
    }
}

/// A window as high as its question asks for shows every row.
#[test]
fn a_question_s_height_fits_its_rows() {
    let form = form(branches());
    let height = form.question.height().try_into().unwrap();
    let drawn = form.draw(WIDTH, height);
    assert!(drawn.contains("fix-logout"), "{drawn:?}");
}
