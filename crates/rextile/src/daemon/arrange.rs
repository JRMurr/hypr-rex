//! Moves made in the window manager, applied to Rex: it then sends the new tree.

use anyhow::Result;
use serde_json::{Value, json};

use super::Daemon;
use crate::changes::changes;
use crate::model::{Direction, Half, Intent, block_class, workspace};
use crate::wm::{Placed, Rearranged};

pub(super) const BEFORE: &str = "before";
pub(super) const AFTER: &str = "after";

pub(super) fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::Horizontal => "horizontal",
        Direction::Vertical => "vertical",
    }
}

/// The Rex method that makes a change, and its arguments.
pub(super) fn request(intent: &Intent, session: &str) -> (&'static str, Value) {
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
            ratio,
        } => {
            let mut args = json!({"session_id": session, "block_id": block,
                   "anchor_block_id": anchor, "direction": direction_name(*direction),
                   "side": match half { Half::Before => BEFORE, Half::After => AFTER }});
            if let Some(ratio) = ratio {
                args["ratio"] = json!(ratio);
            }
            ("session.move_block", args)
        }
    }
}

impl Daemon {
    /// Read what the user changed where the window manager doesn't tell it, and have Rex follow.
    pub(super) async fn rearranged(&mut self) -> Result<()> {
        for Rearranged { tab, was, now } in self.wm.rearranged().await? {
            let Some((session, window)) = self.sessions.at(&tab) else {
                continue;
            };
            let Some(rex) = &window.tree else {
                continue;
            };
            let intents = changes(rex, &was, &now);
            let (host, session) = (session.host.clone(), session.id.clone());

            for intent in intents {
                if !self.relay(intent).await {
                    break;
                }
            }
            self.refresh(&host, &session).await?;
            // Laid out so already, unless Rex made something else of it. The user may be moving
            // on: sizing the windows again would fight them.
            if self.trees().get(&tab) == Some(&Some(now.clone())) {
                self.pushed.insert(tab, Some(now));
            }
            self.push().await;
        }
        Ok(())
    }

    /// Put a window back in its tab, wherever it is.
    pub(super) async fn send_home(&mut self, block: &str) -> Result<()> {
        let Some((session, tab)) = self.sessions.holding(block) else {
            return Ok(());
        };
        let home = workspace(&session.id, &tab.id);
        let windows = self.wm.windows().await?;
        let class = block_class(block);
        let away = |w: &&Placed| w.class == class && w.hidden.as_ref() != Some(&home);
        match windows.iter().find(away) {
            Some(window) => self.wm.move_to(&window.address, &home).await,
            None => Ok(()),
        }
    }

    /// Read the session that a change was for.
    pub(super) async fn reread(&mut self, intent: &Intent) -> Result<()> {
        let Some((session, _)) = self.sessions.holding(intent.blocks()[0]) else {
            return Ok(());
        };
        let (host, session) = (session.host.clone(), session.id.clone());
        self.refresh(&host, &session).await
    }

    /// Make a change from the window manager in Rex, which then sends the new tree. If Rex
    /// doesn't take it, undo it: the windows were moved at once. Tells whether Rex took it.
    pub(super) async fn relay(&mut self, intent: Intent) -> bool {
        let block = intent.blocks()[0];
        let Some((session, tab)) = self.sessions.holding(block) else {
            return false;
        };
        let (method, args) = request(&intent, &session.id);
        let tab = workspace(&session.id, &tab.id);

        let relayed: Result<Value> =
            async { self.rex(&session.host)?.call(method, args).await }.await;
        let Err(err) = relayed else {
            return true;
        };
        eprintln!("rextile: {method}: {err:#}");
        self.pushed.remove(&tab);
        self.push().await;
        false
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
            ratio: Some(0.25),
        };
        assert_eq!(
            request(&moved, "session:s"),
            (
                "session.move_block",
                json!({"session_id": "session:s", "block_id": "block:c", "anchor_block_id": "block:a",
                       "direction": "horizontal", "side": "after", "ratio": 0.25})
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
