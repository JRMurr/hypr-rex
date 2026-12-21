//! Stand-ins for a Rex server and for a window manager, so tests can drive the daemon and panes.

mod rex;
mod wm;

use serde_json::{Value, json};

use crate::model::{Direction, Split, TERMINAL_CREATOR, Tree};
pub use rex::{Answer, PATIENCE, fake_rex, scratch};
pub use wm::FakeWm;

/// A `session.view` result: one tab holding `blocks`, side by side.
pub fn view(session: &str, window: &str, blocks: &[&str]) -> Value {
    let block_info: Vec<Value> = blocks
        .iter()
        .map(|b| json!({"block_id": b, "label": "shell", "creator_name": TERMINAL_CREATOR}))
        .collect();
    let mut layout = json!({"block_id": blocks.last().expect("a block")});
    for block in blocks.iter().rev().skip(1) {
        layout = json!({"split": {
            "direction": "horizontal",
            "ratio": 0.5,
            "before": {"block_id": block},
            "after": layout,
        }});
    }
    json!({
        "session_id": session,
        "label": "work",
        "revision": 1,
        "active_window_id": window,
        "windows": [{
            "window_id": window,
            "label": "tab",
            "layers": [{"kind": "tiled", "layout": layout, "blocks": block_info}],
        }],
    })
}

/// Wait until `check` holds, or fail after [`PATIENCE`].
pub async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let waiting = async {
        while !check() {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    let waited = tokio::time::timeout(PATIENCE, waiting).await;
    assert!(waited.is_ok(), "timed out waiting for {what}");
}

/// A split tree of `blocks`, in that order.
pub fn draw_tree(tc: &hegel::TestCase, blocks: &[String]) -> Tree {
    use hegel::generators::{integers, sampled_from};

    if let [block] = blocks {
        return Tree::Leaf(block.clone());
    }
    let cut = tc.draw(integers::<usize>().min_value(1).max_value(blocks.len() - 1));
    let (before, after) = blocks.split_at(cut);
    Tree::Split(Box::new(Split {
        direction: tc.draw(sampled_from(vec![
            Direction::Horizontal,
            Direction::Vertical,
        ])),
        ratio: f64::from(tc.draw(integers::<u8>().min_value(10).max_value(90))) / 100.0,
        before: draw_tree(tc, before),
        after: draw_tree(tc, after),
    }))
}
