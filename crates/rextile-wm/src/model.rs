//! Rex sessions as the daemon sees them, and the names that tie them to their windows.

use std::collections::BTreeMap;

use serde::Deserialize;

/// The command that shows each type of pane, by its Rex flavor.
pub type Programs = BTreeMap<String, String>;

pub const TERMINAL_CREATOR: &str = "com.superlogical.terminal";
/// The kind of interface that rextile can draw.
const TERMINAL_UI: &str = "terminal";
const TILED: &str = "tiled";
const MINIMIZED: &str = "minimized";
const BLOCK_PREFIX: &str = "block:";
/// Ghostty's `--class` for a pane: a GTK application id, so no colon. Each block gets its own.
const CLASS_PREFIX: &str = "dev.rextile.b";
/// The class of windows that ask the user something.
pub const PROMPT_CLASS: &str = "dev.rextile.prompt";
const WORKSPACE_PREFIX: &str = "rex-";
/// The workspace that holds the windows of minimized blocks. It is never shown.
pub const SHELF: &str = "rex-minimized";
/// Characters of an ID's UUID kept in a workspace name: its random tail.
const ID_TAIL: usize = 8;

/// The host key of the server rextile is configured with. Other hosts go by their `hosts.list`
/// ID, such as `host:<uuid>`.
pub const LOCAL: &str = "local";

/// A session's tabs and the terminal blocks placed in each.
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    /// The server that holds it: [`LOCAL`] or a host's ID.
    pub host: String,
    pub label: String,
    pub revision: u64,
    pub active_window: Option<String>,
    pub windows: Vec<Window>,
    /// Its terminal blocks that run on another of its server's hosts, with that host's ID.
    pub relayed: BTreeMap<String, String>,
    /// The user's command for each block that has one, in place of the terminal.
    pub programs: BTreeMap<String, String>,
}

/// One Rex window, a tab: one hidden workspace.
#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: String,
    pub label: String,
    /// Its terminal blocks: the tiled ones in layout order, then the floating ones.
    pub blocks: Vec<String>,
    /// The tiled layout of its terminal blocks.
    pub tree: Option<Tree>,
    /// The terminal blocks shown over the layout, from back to front.
    pub floats: Vec<Float>,
    /// The terminal blocks that run on without a window, from back to front.
    pub minimized: Vec<Float>,
    /// The block that fills the tab, in front of the others.
    pub zoomed: Option<String>,
}

/// A block over a tab's layout.
#[derive(Clone, Debug, PartialEq)]
pub struct Float {
    pub block: String,
    pub area: Area,
    /// Rex's layer that holds it, maybe with others.
    pub layer: String,
}

/// Part of a tab, in shares of its width and height.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(from = "[f64; 4]")]
pub struct Area {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

impl From<[f64; 4]> for Area {
    fn from([x, y, width, height]: [f64; 4]) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

impl Area {
    /// The part that holds both.
    pub fn with(self, other: Area) -> Area {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        Area {
            x,
            y,
            width: (self.x + self.width).max(other.x + other.width) - x,
            height: (self.y + self.height).max(other.y + other.height) - y,
        }
    }

    /// Where it goes along with a part of it that went from `was` to `now`.
    pub fn follow(self, was: Area, now: Area) -> Area {
        // Divided first, so that a part that is the whole goes exactly to `now`.
        Area {
            x: now.x + (self.x - was.x) / was.width * now.width,
            y: now.y + (self.y - was.y) / was.height * now.height,
            width: self.width / was.width * now.width,
            height: self.height / was.height * now.height,
        }
    }

    /// Moved into the tab, and shrunk if it is larger.
    pub fn fitted(self) -> Area {
        let (width, height) = (self.width.min(1.0), self.height.min(1.0));
        Area {
            x: self.x.clamp(0.0, 1.0 - width),
            y: self.y.clamp(0.0, 1.0 - height),
            width,
            height,
        }
    }
}

impl Window {
    pub fn is_minimized(&self, block: &str) -> bool {
        self.minimized.iter().any(|float| float.block == block)
    }

    /// The blocks that get a window.
    pub fn drawn(&self) -> impl Iterator<Item = &String> {
        self.blocks.iter().filter(|b| !self.is_minimized(b))
    }
}

/// A tab's split tree, holding terminal blocks only.
#[derive(Clone, Debug, PartialEq)]
pub enum Tree {
    Leaf(String),
    Split(Box<Split>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    pub direction: Direction,
    /// The `before` side's share.
    pub ratio: f64,
    /// Left or top.
    pub before: Tree,
    /// Right or bottom.
    pub after: Tree,
}

/// How a split lays out its sides.
#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    /// Side by side.
    Horizontal,
    /// Stacked.
    Vertical,
}

/// Which part of a split a moved block takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Half {
    Before,
    After,
}

/// A change the user made to the windows, for Rex to apply.
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    Swap {
        block: String,
        other: String,
    },
    /// Set the ratio of the innermost `direction` split between `before` and `after`.
    Resize {
        direction: Direction,
        before: String,
        after: String,
        ratio: f64,
    },
    /// Put `block` in a new split beside `anchor`.
    Move {
        block: String,
        anchor: String,
        direction: Direction,
        half: Half,
        /// The new split's; Rex's own default without one.
        ratio: Option<f64>,
    },
}

impl Intent {
    /// The blocks it names.
    pub fn blocks(&self) -> Vec<&str> {
        match self {
            Intent::Swap { block, other } => vec![block, other],
            Intent::Resize { before, after, .. } => vec![before, after],
            Intent::Move { block, anchor, .. } => vec![block, anchor],
        }
    }
}

impl Tree {
    /// The leaves in layout order: each split's `before` side first.
    pub fn leaves(&self) -> Vec<&str> {
        match self {
            Tree::Leaf(block) => vec![block],
            Tree::Split(split) => {
                let mut leaves = split.before.leaves();
                leaves.extend(split.after.leaves());
                leaves
            }
        }
    }

    /// Its first leaf.
    pub fn first(&self) -> &str {
        match self {
            Tree::Leaf(block) => block,
            Tree::Split(split) => split.before.first(),
        }
    }

    /// Its last leaf.
    pub fn last(&self) -> &str {
        match self {
            Tree::Leaf(block) => block,
            Tree::Split(split) => split.after.last(),
        }
    }

    /// Whether both split alike, whatever their blocks and ratios.
    pub fn nested_as(&self, other: &Tree) -> bool {
        match (self, other) {
            (Tree::Leaf(_), Tree::Leaf(_)) => true,
            (Tree::Split(a), Tree::Split(b)) => {
                a.direction == b.direction
                    && a.before.nested_as(&b.before)
                    && a.after.nested_as(&b.after)
            }
            _ => false,
        }
    }

    /// How to put `block` back once it is taken out of the tree. Beside several, it can go next to
    /// one of them only. `None` if it is alone.
    pub fn home(&self, block: &str) -> Option<Intent> {
        let Tree::Split(split) = self else {
            return None;
        };
        let is = |side: &Tree| matches!(side, Tree::Leaf(leaf) if leaf == block);
        let (anchor, half) = if is(&split.before) {
            (split.after.first(), Half::Before)
        } else if is(&split.after) {
            (split.before.last(), Half::After)
        } else {
            let before = split.before.home(block);
            return before.or_else(|| split.after.home(block));
        };
        Some(Intent::Move {
            block: block.into(),
            anchor: anchor.into(),
            direction: split.direction,
            half,
            ratio: Some(split.ratio),
        })
    }

    /// The tree with only the blocks that `keep` accepts. A split losing a side becomes the other.
    pub fn only(&self, keep: &impl Fn(&str) -> bool) -> Option<Tree> {
        let split = match self {
            Tree::Leaf(block) => return keep(block).then(|| self.clone()),
            Tree::Split(split) => split,
        };
        match (split.before.only(keep), split.after.only(keep)) {
            (Some(before), Some(after)) => Some(Tree::Split(Box::new(Split {
                before,
                after,
                ..**split
            }))),
            (side, None) | (None, side) => side,
        }
    }

    /// The tree of `node`'s blocks that `keep` accepts. A split losing a side becomes the other.
    fn prune(node: &Node, keep: &impl Fn(&str) -> bool) -> Option<Tree> {
        if let Some(id) = &node.block_id {
            return keep(id).then(|| Tree::Leaf(id.clone()));
        }

        let split = node.split.as_ref()?;
        let before = Tree::prune(&split.before, keep);
        let after = Tree::prune(&split.after, keep);
        match (before, after) {
            (Some(before), Some(after)) => Some(Tree::Split(Box::new(Split {
                direction: split.direction,
                ratio: split.ratio,
                before,
                after,
            }))),
            (side, None) | (None, side) => side,
        }
    }
}

impl Session {
    /// The terminal blocks of all its tabs.
    pub fn blocks(&self) -> impl Iterator<Item = &String> {
        self.windows.iter().flat_map(|w| &w.blocks)
    }

    /// Its blocks that are drawn as terminals, or that `programs` can show.
    pub fn from_view(view: &View, programs: &Programs) -> Self {
        let windows = view
            .windows
            .iter()
            .map(|window| {
                let tree = shown_tree(window, programs);
                let tiled = tree.iter().flat_map(Tree::leaves).map(str::to_string);
                let mut blocks: Vec<String> = tiled.collect();
                let mut floats = Vec::new();
                let mut minimized = Vec::new();
                // A kind of layer yet to come floats too.
                for layer in window.layers.iter().filter(|layer| layer.kind != TILED) {
                    let shown = layer.floats(programs);
                    blocks.extend(shown.iter().map(|float| float.block.clone()));
                    match layer.is_minimized() {
                        true => minimized.extend(shown),
                        false => floats.extend(shown),
                    }
                }
                let zoomed = window.zoomed_block_id.as_ref();
                let zoomed = zoomed.or(window.tiled_zoomed_block_id.as_ref());
                let zoomed = zoomed.filter(|block| blocks.contains(block)).cloned();
                Window {
                    id: window.window_id.clone(),
                    label: window.label.clone(),
                    blocks,
                    tree,
                    floats,
                    minimized,
                    zoomed,
                }
            })
            .collect::<Vec<Window>>();

        let shown: Vec<&String> = windows.iter().flat_map(|w| &w.blocks).collect();
        let infos = || {
            view.windows
                .iter()
                .flat_map(|w| &w.layers)
                .flat_map(|l| &l.blocks)
                .filter(|b| shown.contains(&&b.block_id))
        };
        let relayed = infos()
            .filter_map(|b| Some((b.block_id.clone(), b.host.clone()?)))
            .collect();
        let programs = infos()
            .filter_map(|b| Some((b.block_id.clone(), b.program(programs)?.clone())))
            .collect();

        Session {
            id: view.session_id.clone(),
            host: LOCAL.into(),
            label: view.label.clone(),
            revision: view.revision,
            active_window: view.active_window_id.clone(),
            windows,
            relayed,
            programs,
        }
    }

    /// The tab Rex has active, else the first.
    pub fn active_tab(&self) -> Option<&Window> {
        let mut tabs = self.windows.iter();
        let active = tabs.find(|w| Some(&w.id) == self.active_window.as_ref());
        active.or(self.windows.first())
    }

    /// The host every terminal block runs on, when that is one other host.
    pub fn runs_on(&self) -> Option<&str> {
        let mut blocks = self.blocks();
        let host = self.relayed.get(blocks.next()?)?;
        blocks
            .all(|b| self.relayed.get(b) == Some(host))
            .then_some(host.as_str())
    }
}

/// A window's tiled layout of the blocks that can be shown, from its first tiled layer that has
/// one.
fn shown_tree(window: &ViewWindow, programs: &Programs) -> Option<Tree> {
    window
        .layers
        .iter()
        .filter(|layer| layer.kind == TILED)
        .find_map(|layer| Tree::prune(layer.layout.as_ref()?, &|id| layer.shows(id, programs)))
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

/// The workspace for a Rex window: `rex-<session>-<window>`, from the random tail
/// of each ID, so it stays the same when either is renamed.
pub fn workspace(session: &str, window: &str) -> String {
    format!("{WORKSPACE_PREFIX}{}-{}", tail(session), tail(window))
}

/// Whether a workspace is a Rex window's or the [`SHELF`], by its name.
pub fn is_workspace(name: &str) -> bool {
    if name == SHELF {
        return true;
    }
    let tails = name.strip_prefix(WORKSPACE_PREFIX);
    let Some((session, window)) = tails.and_then(|t| t.split_once('-')) else {
        return false;
    };
    let is_tail = |t: &str| t.len() == ID_TAIL && t.bytes().all(|b| b.is_ascii_hexdigit());
    is_tail(session) && is_tail(window)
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
    /// The focused block, if zoomed.
    #[serde(default)]
    pub zoomed_block_id: Option<String>,
    /// The zoomed block of the tiled layer, focused or not.
    #[serde(default)]
    pub tiled_zoomed_block_id: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct Layer {
    #[serde(default)]
    pub layer_id: String,
    pub kind: String,
    /// Left out for a normal one.
    #[serde(default)]
    pub state: Option<String>,
    pub layout: Option<Node>,
    #[serde(default)]
    pub blocks: Vec<BlockInfo>,
}

#[derive(Debug, Deserialize)]
pub struct Node {
    /// Its part of the tab.
    pub rect: Option<Area>,
    pub block_id: Option<String>,
    pub split: Option<Box<ViewSplit>>,
}

impl Layer {
    /// Whether a block in it can be shown.
    fn shows(&self, id: &str, programs: &Programs) -> bool {
        let mut blocks = self.blocks.iter();
        blocks.any(|b| b.block_id == id && (b.is_terminal() || b.program(programs).is_some()))
    }

    /// Its blocks that can be shown, each where the layer has it.
    fn floats(&self, programs: &Programs) -> Vec<Float> {
        let mut floats = Vec::new();
        let mut left: Vec<&Node> = self.layout.iter().collect();
        while let Some(node) = left.pop() {
            if let Some(split) = &node.split {
                left.extend([&split.after, &split.before]);
            }
            let (Some(block), Some(area)) = (&node.block_id, node.rect) else {
                continue;
            };
            if self.shows(block, programs) {
                let block = block.clone();
                let layer = self.layer_id.clone();
                floats.push(Float { block, area, layer });
            }
        }
        floats
    }

    fn is_minimized(&self) -> bool {
        self.state.as_deref() == Some(MINIMIZED)
    }
}

#[derive(Debug, Deserialize)]
pub struct ViewSplit {
    pub direction: Direction,
    pub ratio: f64,
    pub before: Node,
    pub after: Node,
}

#[derive(Debug, Deserialize)]
pub struct BlockInfo {
    pub block_id: String,
    #[serde(default)]
    pub label: String,
    pub creator_name: String,
    /// Its type, such as `com.superlogical.fs.browser`.
    #[serde(default)]
    pub flavor: String,
    /// The host it runs on, when not its server.
    #[serde(default)]
    pub host: Option<String>,
    /// The kinds of interface it has. Older Rex servers leave it out.
    #[serde(default)]
    pub ui: Option<Vec<String>>,
}

impl BlockInfo {
    /// Whether it is drawn as a terminal: a shell, or another block such as a file viewer.
    fn is_terminal(&self) -> bool {
        match &self.ui {
            Some(kinds) => kinds.iter().any(|kind| kind == TERMINAL_UI),
            None => self.creator_name == TERMINAL_CREATOR,
        }
    }

    fn program<'a>(&self, programs: &'a Programs) -> Option<&'a String> {
        programs.get(&self.flavor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> View {
        let path = format!("{}/../../fixtures/{name}.json", env!("CARGO_MANIFEST_DIR"));
        serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
    }

    #[test]
    fn from_view_reads_each_tab_and_its_blocks() {
        let session = Session::from_view(&fixture("view-tabs"), &Programs::new());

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
        let session = Session::from_view(&fixture("view-deep"), &Programs::new());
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
    fn from_view_keeps_the_split_tree() {
        // (h 0.3 A (v 0.5 (h 0.75 B C) D))
        let session = Session::from_view(&fixture("view-deep"), &Programs::new());
        let window = &session.windows[0];
        let [a, b, c, d] = [0, 1, 2, 3].map(|i| Tree::Leaf(window.blocks[i].clone()));
        let split = |direction, ratio, before, after| {
            Tree::Split(Box::new(Split {
                direction,
                ratio,
                before,
                after,
            }))
        };
        let expected = split(
            Direction::Horizontal,
            0.3,
            a,
            split(
                Direction::Vertical,
                0.5,
                split(Direction::Horizontal, 0.75, b, c),
                d,
            ),
        );
        assert_eq!(window.tree, Some(expected));
    }

    #[test]
    fn from_view_prunes_other_block_kinds_from_the_tree() {
        let mut view = fixture("view-right");
        view.windows[0].layers[0].blocks[0].ui = Some(vec!["web".into()]);
        let session = Session::from_view(&view, &Programs::new());
        let kept = session.windows[0].blocks[0].clone();
        assert_eq!(session.windows[0].tree, Some(Tree::Leaf(kept)));
    }

    /// `view-floats` has, over a tiled A: B and C side by side, D minimized, and E in front.
    #[test]
    fn from_view_floats_the_blocks_of_other_layers() {
        let session = Session::from_view(&fixture("view-floats"), &Programs::new());
        let window = &session.windows[0];
        let [a, b, c, d, e] = &window.blocks[..] else {
            panic!("{:?}", window.blocks);
        };

        assert_eq!(window.tree, Some(Tree::Leaf(a.clone())));
        let layers = &fixture("view-floats").windows[0].layers;
        let float = |layer: usize, block: &String, area: [f64; 4]| Float {
            block: block.clone(),
            area: area.into(),
            layer: layers[layer].layer_id.clone(),
        };
        assert_eq!(
            window.floats,
            [
                float(1, b, [0.1, 0.2, 0.25, 0.5]),
                float(1, c, [0.35, 0.2, 0.25, 0.5]),
                float(3, e, [0.3, 0.3, 0.6, 0.6]),
            ]
        );
        assert_eq!(window.minimized, [float(2, d, [0.5, 0.5, 0.5, 0.5])]);
        assert_eq!(window.drawn().collect::<Vec<_>>(), [a, b, c, e]);
    }

    #[test]
    fn from_view_floats_no_other_block_kinds() {
        let mut view = fixture("view-floats");
        let blocks = &mut view.windows[0].layers[1].blocks;
        blocks[0].ui = Some(vec!["web".into()]);
        let (skipped, kept) = (blocks[0].block_id.clone(), blocks[1].block_id.clone());

        let window = &Session::from_view(&view, &Programs::new()).windows[0];
        assert!(!window.blocks.contains(&skipped));
        // Not grown into the other's space, unlike a tiled one.
        assert_eq!(window.floats[0].block, kept);
        assert_eq!(window.floats[0].area, [0.35, 0.2, 0.25, 0.5].into());
    }

    /// A block says how to draw it; one from a Rex that doesn't say goes by its creator.
    #[hegel::test]
    fn a_block_drawn_as_a_terminal_is_kept(tc: hegel::TestCase) {
        use hegel::generators::{optional, sampled_from, vecs};
        const VIEWER: &str = "com.superlogical.viewer";

        let creator = tc.draw(sampled_from(vec![TERMINAL_CREATOR, VIEWER]));
        let ui = tc.draw(optional(vecs(sampled_from(vec!["web", "terminal"]))));
        let block: BlockInfo = serde_json::from_value(serde_json::json!({
            "block_id": "block:1", "creator_name": creator, "ui": ui,
        }))
        .unwrap();

        let expected = match &ui {
            Some(ui) => ui.contains(&"terminal"),
            None => creator == TERMINAL_CREATOR,
        };
        assert_eq!(block.is_terminal(), expected);
    }

    #[test]
    fn from_view_skips_other_block_kinds() {
        let mut view = fixture("view-right");
        view.windows[0].layers[0].blocks[0].ui = Some(vec!["web".into()]);
        let skipped = view.windows[0].layers[0].blocks[0].block_id.clone();

        let session = Session::from_view(&view, &Programs::new());
        assert!(!session.windows[0].blocks.contains(&skipped));
        assert_eq!(session.windows[0].blocks.len(), 1);
    }

    /// A program shows its type of block, whatever the kind of interface.
    #[test]
    fn from_view_keeps_a_block_a_program_shows() {
        const CANVAS: &str = "com.example.canvas.page";
        let mut view = fixture("view-right");
        let block = &mut view.windows[0].layers[0].blocks[0];
        block.ui = Some(vec!["web".into()]);
        block.flavor = CANVAS.into();
        let id = block.block_id.clone();

        let programs = Programs::from([(CANVAS.into(), "my-canvas".into())]);
        let session = Session::from_view(&view, &programs);
        assert_eq!(session.windows[0].blocks.len(), 2);
        assert_eq!(session.programs, BTreeMap::from([(id, "my-canvas".into())]));
    }

    /// A session runs on a host when every terminal block of it does; each block on another
    /// host is kept with that host.
    #[hegel::test]
    fn a_session_runs_on_the_host_all_its_blocks_run_on(tc: hegel::TestCase) {
        use hegel::generators::sampled_from;
        const ATTIC: &str = "host:01a293f3-4180-7fe9-b3b1-44ebb34e044f";
        const STUDIO: &str = "host:01a293f3-4180-7fe9-b3b1-44ebb34e0450";

        let mut view = fixture("view-tabs");
        let blocks = view
            .windows
            .iter_mut()
            .flat_map(|w| &mut w.layers)
            .flat_map(|l| &mut l.blocks);
        let mut hosts = Vec::new();
        for block in blocks {
            block.host = tc
                .draw(sampled_from(vec![None, Some(ATTIC), Some(STUDIO)]))
                .map(Into::into);
            hosts.push((block.block_id.clone(), block.host.clone()));
        }

        let session = Session::from_view(&view, &Programs::new());
        let first = hosts[0].1.clone();
        let one = hosts.iter().all(|(_, host)| *host == first);
        let expected = if one { first.as_deref() } else { None };
        assert_eq!(session.runs_on(), expected, "{hosts:?}");
        for (block, host) in &hosts {
            assert_eq!(session.relayed.get(block), host.as_ref(), "{hosts:?}");
        }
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
        assert!(is_workspace(&name));
    }

    #[test]
    fn the_users_workspaces_are_not_rex_windows() {
        for name in [
            "",
            "1",
            "rex",
            "rex-notes",
            "rex-3016540f",
            "rex-3016540f-6b7b30be-x",
        ] {
            assert!(!is_workspace(name), "{name}");
        }
    }

    fn draw_area(tc: &hegel::TestCase, sizes: std::ops::RangeInclusive<i32>) -> Area {
        use hegel::generators::integers;
        let share = |low, high| {
            let drawn = tc.draw(integers::<i32>().min_value(low).max_value(high));
            f64::from(drawn) / 1000.0
        };
        let (low, high) = (*sizes.start(), *sizes.end());
        Area {
            x: share(-1000, 1000),
            y: share(-1000, 1000),
            width: share(low, high),
            height: share(low, high),
        }
    }

    /// Rex refuses one that isn't, even by a rounding error.
    #[hegel::test]
    fn a_fitted_area_is_inside_the_tab(tc: hegel::TestCase) {
        let area = draw_area(&tc, 1..=2000);
        let fitted = area.fitted();
        assert!(
            fitted.x >= 0.0 && fitted.x + fitted.width <= 1.0,
            "{fitted:?}"
        );
        assert!(
            fitted.y >= 0.0 && fitted.y + fitted.height <= 1.0,
            "{fitted:?}"
        );
        assert_eq!(fitted.fitted(), fitted);
    }

    /// Whole areas go exactly where they were dragged; one with others keeps its part of them.
    #[hegel::test]
    fn a_layer_follows_its_part(tc: hegel::TestCase) {
        let [was, now, other] = std::array::from_fn(|_| draw_area(&tc, 1..=1000));
        assert_eq!(was.follow(was, now), now);

        let whole = was.with(other);
        let moved = whole.follow(was, now);
        let part = |of: Area, area: Area| {
            [
                (area.x - of.x) / of.width,
                (area.y - of.y) / of.height,
                area.width / of.width,
                area.height / of.height,
            ]
        };
        for (before, after) in part(whole, was).into_iter().zip(part(moved, now)) {
            assert!((before - after).abs() < 1e-6, "{moved:?}");
        }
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
        assert_eq!(class_block("dev.rextile.b"), None);
        assert_eq!(class_block(PROMPT_CLASS), None);
    }
}
