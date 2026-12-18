//! Rex sessions as the daemon sees them, and the names that tie them to Hyprland.

use serde::Deserialize;

const TERMINAL_CREATOR: &str = "com.superlogical.terminal";
const TILED: &str = "tiled";
const BLOCK_PREFIX: &str = "block:";
/// Ghostty's `--class` for a pane: a GTK application id, so no colon. Each block gets its own.
const CLASS_PREFIX: &str = "dev.hyprrex.b";
/// Characters of an ID's UUID kept in a workspace name: its random tail.
const ID_TAIL: usize = 8;

/// A session's tabs and the terminal blocks placed in each.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub label: String,
    pub revision: u64,
    pub active_window: Option<String>,
    pub windows: Vec<Window>,
}

/// One Rex window, a tab: one special workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: String,
    pub label: String,
    /// Terminal blocks in its tiled layout, in layout order.
    pub blocks: Vec<String>,
}

impl Session {
    pub fn from_view(view: &View) -> Self {
        let windows = view
            .windows
            .iter()
            .map(|window| Window {
                id: window.window_id.clone(),
                label: window.label.clone(),
                blocks: terminal_blocks(window),
            })
            .collect();

        Session {
            id: view.session_id.clone(),
            label: view.label.clone(),
            revision: view.revision,
            active_window: view.active_window_id.clone(),
            windows,
        }
    }
}

/// A window's tiled terminal blocks, in layout order.
fn terminal_blocks(window: &ViewWindow) -> Vec<String> {
    let mut blocks = Vec::new();
    for layer in &window.layers {
        if layer.kind != TILED {
            continue;
        }
        let Some(layout) = &layer.layout else {
            continue;
        };

        let mut leaves = Vec::new();
        layout.leaves(&mut leaves);

        let terminal = |id: &&String| {
            layer
                .blocks
                .iter()
                .any(|b| &b.block_id == *id && b.creator_name == TERMINAL_CREATOR)
        };
        blocks.extend(leaves.iter().filter(terminal).cloned());
    }
    blocks
}

impl Node {
    fn leaves(&self, out: &mut Vec<String>) {
        if let Some(id) = &self.block_id {
            out.push(id.clone());
        }
        if let Some(split) = &self.split {
            split.before.leaves(out);
            split.after.leaves(out);
        }
    }
}

/// What a block's window title names.
#[derive(Debug, PartialEq)]
pub struct Labels {
    pub session: String,
    pub tab: String,
    pub block: String,
}

impl Labels {
    /// The labels of `block`, its tab and its session; `None` if the view lacks the block.
    pub fn of(view: &View, block: &str) -> Option<Self> {
        for window in &view.windows {
            let found = window
                .layers
                .iter()
                .flat_map(|layer| &layer.blocks)
                .find(|b| b.block_id == block);
            if let Some(found) = found {
                return Some(Labels {
                    session: view.label.clone(),
                    tab: window.label.clone(),
                    block: found.label.clone(),
                });
            }
        }
        None
    }
}

/// Hyprland's special workspace for a Rex window: `rex-<session>-<window>`, from the random tail
/// of each ID, so it stays the same when either is renamed.
pub fn workspace(session: &str, window: &str) -> String {
    format!("rex-{}-{}", tail(session), tail(window))
}

fn tail(id: &str) -> &str {
    &id[id.len().saturating_sub(ID_TAIL)..]
}

/// The Ghostty class that tags a block's window.
pub fn block_class(block: &str) -> String {
    let uuid = block.strip_prefix(BLOCK_PREFIX).unwrap_or(block);
    format!("{CLASS_PREFIX}{uuid}")
}

/// The block a window class tags, if it is one of ours.
pub fn class_block(class: &str) -> Option<String> {
    let uuid = class.strip_prefix(CLASS_PREFIX)?;
    if uuid.is_empty() {
        return None;
    }
    Some(format!("{BLOCK_PREFIX}{uuid}"))
}

/// `session.view`'s result, as far as the daemon reads it.
#[derive(Debug, Deserialize)]
pub struct View {
    pub session_id: String,
    pub label: String,
    pub revision: u64,
    pub active_window_id: Option<String>,
    #[serde(default)]
    pub windows: Vec<ViewWindow>,
}

#[derive(Debug, Deserialize)]
pub struct ViewWindow {
    pub window_id: String,
    pub label: String,
    #[serde(default)]
    pub layers: Vec<Layer>,
}

#[derive(Debug, Deserialize)]
pub struct Layer {
    pub kind: String,
    pub layout: Option<Node>,
    #[serde(default)]
    pub blocks: Vec<BlockInfo>,
}

#[derive(Debug, Deserialize)]
pub struct Node {
    pub block_id: Option<String>,
    pub split: Option<Box<Split>>,
}

#[derive(Debug, Deserialize)]
pub struct Split {
    pub before: Node,
    pub after: Node,
}

#[derive(Debug, Deserialize)]
pub struct BlockInfo {
    pub block_id: String,
    #[serde(default)]
    pub label: String,
    pub creator_name: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> View {
        let path = format!(
            "{}/../../docs/fixtures/{name}.json",
            env!("CARGO_MANIFEST_DIR")
        );
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn from_view_reads_each_tab_and_its_blocks() {
        let session = Session::from_view(&fixture("view-tabs"));

        assert_eq!(session.label, "fix-tabs");
        assert_eq!(
            session.active_window.as_deref(),
            Some("window:01a28707-7b38-766c-8831-f7146b7b30be")
        );
        let blocks: Vec<_> = session.windows.iter().map(|w| w.blocks.len()).collect();
        assert_eq!(blocks, [2, 1]);
    }

    #[test]
    fn from_view_lists_blocks_in_layout_order() {
        // (h 0.3 A (v 0.5 (h 0.75 B C) D))
        let session = Session::from_view(&fixture("view-deep"));
        let view = fixture("view-deep");
        let layout = view.windows[0].layers[0].layout.as_ref().unwrap();

        let mut leaves = Vec::new();
        fn walk(node: &Node, leaves: &mut Vec<String>) {
            match (&node.block_id, &node.split) {
                (Some(id), _) => leaves.push(id.clone()),
                (None, Some(split)) => {
                    walk(&split.before, leaves);
                    walk(&split.after, leaves);
                }
                (None, None) => {}
            }
        }
        walk(layout, &mut leaves);

        assert_eq!(leaves.len(), 4);
        assert_eq!(session.windows[0].blocks, leaves);
    }

    #[test]
    fn from_view_skips_other_block_kinds() {
        let mut view = fixture("view-right");
        view.windows[0].layers[0].blocks[0].creator_name = "com.example.browser".into();
        let skipped = view.windows[0].layers[0].blocks[0].block_id.clone();

        let session = Session::from_view(&view);
        assert!(!session.windows[0].blocks.contains(&skipped));
        assert_eq!(session.windows[0].blocks.len(), 1);
    }

    #[test]
    fn labels_name_a_block_its_tab_and_session() {
        let view = fixture("view-tabs");
        let labels = Labels::of(&view, "block:01a28707-7b37-7046-8dee-39ee0beee149");
        assert_eq!(
            labels,
            Some(Labels {
                session: "fix-tabs".into(),
                tab: "Window 6b7b30be".into(),
                block: "shell".into(),
            })
        );
        assert_eq!(Labels::of(&view, "block:nope"), None);
    }

    #[test]
    fn workspace_names_from_id_tails() {
        let name = workspace(
            "session:01a28707-5e6d-7b0b-b098-e56e3016540f",
            "window:01a28707-7b38-766c-8831-f7146b7b30be",
        );
        assert_eq!(name, "rex-3016540f-6b7b30be");
    }

    /// A block's class reads back as that block, and is a valid GTK application id: dot-separated
    /// elements of letters, digits, `_` and `-`, none starting with a digit.
    #[hegel::test]
    fn class_round_trips(tc: hegel::TestCase) {
        let uuid = tc.draw(
            hegel::generators::from_regex(
                "[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
            )
            .fullmatch(true),
        );
        let block = format!("{BLOCK_PREFIX}{uuid}");

        let class = block_class(&block);
        assert_eq!(class_block(&class), Some(block));
        for element in class.split('.') {
            assert!(
                !element.is_empty() && !element.starts_with(|c: char| c.is_ascii_digit()),
                "{class}"
            );
            assert!(
                element
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                "{class}"
            );
        }
    }

    #[test]
    fn class_block_ignores_other_windows() {
        assert_eq!(class_block("com.mitchellh.ghostty"), None);
        assert_eq!(class_block("dev.hyprrex.b"), None);
    }
}
