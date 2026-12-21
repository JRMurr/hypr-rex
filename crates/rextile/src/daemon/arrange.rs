//! Moves made in the window manager, applied to Rex: it then sends the new tree.

use serde_json::{Value, json};

use super::Daemon;
use crate::model::{Direction, Half, Intent};

pub(super) const BEFORE: &str = "before";
pub(super) const AFTER: &str = "after";

pub(super) fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::Horizontal => "horizontal",
        Direction::Vertical => "vertical",
    }
}

/// The Rex method that makes a change, and its arguments.
fn request(intent: &Intent, session: &str) -> (&'static str, Value) {
    match intent {
        Intent::Swap { block, other } => (
            "session.swap_blocks",
            json!({"session_id": session, "block_id": block, "other_block_id": other}),
        ),
        Intent::Resize {
            direction,
            before,
            after,
            ratio,
        } => (
            "session.resize_pane",
            json!({"session_id": session, "direction": direction_name(*direction),
                   "before_block_id": before, "after_block_id": after, "ratio": ratio}),
        ),
        Intent::Move {
            block,
            anchor,
            direction,
            half,
        } => (
            "session.move_block",
            json!({"session_id": session, "block_id": block, "anchor_block_id": anchor,
                   "direction": direction_name(*direction),
                   "side": match half { Half::Before => BEFORE, Half::After => AFTER }}),
        ),
    }
}

impl Daemon {
    /// Make a change from the window manager in Rex, which then sends the new tree.
    pub(super) async fn relay(&mut self, intent: Intent) {
        let block = intent.blocks()[0];
        let Some((session, _)) = self.sessions.holding(block) else {
            return;
        };
        let (method, args) = request(&intent, &session.id);
        let Ok(control) = self.rex(&session.host) else {
            return;
        };
        if let Err(err) = control.call::<Value>(method, args).await {
            eprintln!("rextile: {method}: {err:#}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rex_requests() {
        let resize = Intent::Resize {
            direction: Direction::Vertical,
            before: "block:b".into(),
            after: "block:c".into(),
            ratio: 0.25,
        };
        assert_eq!(
            request(&resize, "session:s"),
            (
                "session.resize_pane",
                json!({"session_id": "session:s", "direction": "vertical",
                       "before_block_id": "block:b", "after_block_id": "block:c", "ratio": 0.25})
            )
        );

        let moved = Intent::Move {
            block: "block:c".into(),
            anchor: "block:a".into(),
            direction: Direction::Horizontal,
            half: Half::After,
        };
        assert_eq!(
            request(&moved, "session:s"),
            (
                "session.move_block",
                json!({"session_id": "session:s", "block_id": "block:c", "anchor_block_id": "block:a",
                       "direction": "horizontal", "side": "after"})
            )
        );

        let swap = Intent::Swap {
            block: "block:a".into(),
            other: "block:b".into(),
        };
        assert_eq!(
            request(&swap, "session:s"),
            (
                "session.swap_blocks",
                json!({"session_id": "session:s", "block_id": "block:a", "other_block_id": "block:b"})
            )
        );
    }
}
