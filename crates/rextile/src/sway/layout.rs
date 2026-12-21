//! Rex's split tree as sway containers: how to build it out of a tab's panes, and how to size it.
//! Sway keeps nested containers of its own, so nothing lays the windows out but these commands.

use std::collections::{BTreeMap, BTreeSet};

use super::Node;
use crate::model::{Direction, Split, Tree, class_block, workspace};

/// Marks where the next pane goes. Sway shows no mark that starts with `_`.
const MARK: &str = "_rextile";
/// Sway shrinks no window below this by a command, and then does nothing at all.
const NARROWEST: f64 = 100.0;
const LOWEST: f64 = 60.0;

/// Where panes wait while their tab is built. It is named as a tab: a pane left there, by
/// another closing halfway, is one in the wrong tab, which the daemon brings home.
fn waiting_room() -> String {
    workspace("00000000", "00000000")
}

/// The size of a container, title bar included.
#[derive(Clone, Copy)]
struct Size {
    width: f64,
    height: f64,
}

impl Size {
    fn of(node: &Node) -> Self {
        Self {
            width: node.rect.width,
            height: node.rect.height + node.deco_rect.height,
        }
    }

    fn along(self, direction: Direction) -> f64 {
        match direction {
            Direction::Horizontal => self.width,
            Direction::Vertical => self.height,
        }
    }

    fn with(self, direction: Direction, length: f64) -> Self {
        match direction {
            Direction::Horizontal => Self {
                width: length,
                ..self
            },
            Direction::Vertical => Self {
                height: length,
                ..self
            },
        }
    }
}

/// A container that holds panes of a tree, with only what holds more of them in it: the user's
/// own windows, and panes that are about to close, are passed over.
pub struct Held<'a> {
    node: &'a Node,
    /// The block of a pane.
    block: Option<String>,
    inside: Vec<Held<'a>>,
}

impl<'a> Held<'a> {
    /// `None` if nothing tiled under `node` is of `tree`.
    pub fn of(node: &'a Node, tree: &Tree) -> Option<Self> {
        let blocks: BTreeSet<&str> = tree.leaves().into_iter().collect();
        Self::among(node, &blocks)
    }

    fn among(node: &'a Node, blocks: &BTreeSet<&str>) -> Option<Self> {
        let block = pane(node).filter(|block| blocks.contains(block.as_str()));
        let inside = node.nodes.iter();
        let inside: Vec<Self> = inside.filter_map(|n| Self::among(n, blocks)).collect();
        (block.is_some() || !inside.is_empty()).then_some(Self {
            node,
            block,
            inside,
        })
    }

    /// The containers of its panes, by block.
    pub fn panes(&self) -> BTreeMap<&str, &'a Node> {
        let own = self.block.as_deref().map(|block| (block, self.node));
        let inside = self.inside.iter().flat_map(Held::panes);
        own.into_iter().chain(inside).collect()
    }

    /// Itself, or what is in it where it holds only one thing.
    fn inner(&self) -> &Self {
        match &self.inside[..] {
            [only] => only.inner(),
            _ => self,
        }
    }

    /// Its two sides, if it is split as `split` is.
    fn sides(&self, split: &Split) -> Option<(&Self, &Self)> {
        let [before, after] = &self.inside[..] else {
            return None;
        };
        (self.node.layout == layout(split.direction)).then_some((before, after))
    }

    /// Whether its panes are nested as in `tree`, whatever their sizes.
    pub fn matches(&self, tree: &Tree) -> bool {
        let inner = self.inner();
        match tree {
            Tree::Leaf(block) => inner.block.as_ref() == Some(block),
            Tree::Split(split) => inner.sides(split).is_some_and(|(before, after)| {
                before.matches(&split.before) && after.matches(&split.after)
            }),
        }
    }
}

fn pane(node: &Node) -> Option<String> {
    node.pid?;
    class_block(node.class()?)
}

/// The blocks of the panes tiled under `node`.
pub fn tiled(node: &Node) -> BTreeSet<String> {
    let mut blocks: BTreeSet<String> = node.nodes.iter().flat_map(tiled).collect();
    blocks.extend(pane(node));
    blocks
}

/// Sway's name for a container split so.
fn layout(direction: Direction) -> &'static str {
    match direction {
        Direction::Horizontal => "splith",
        Direction::Vertical => "splitv",
    }
}

/// The commands that nest a tab's panes as in `tree`: `panes` has just its blocks.
pub fn build(tab: &str, tree: &Tree, panes: &BTreeMap<&str, &Node>) -> String {
    let id = |tree: &Tree| panes[tree.leaves()[0]].id;
    let room = waiting_room();

    // Out of the tab first, so that nothing of the old nesting stays.
    let mut commands: Vec<String> = panes
        .values()
        .map(|pane| to_workspace(pane.id, &room))
        .collect();
    commands.push(to_workspace(id(tree), tab));

    // Each split starts as the first pane of its sides, side by side.
    let mut left = vec![tree];
    while let Some(tree) = left.pop() {
        let Tree::Split(split) = tree else {
            continue;
        };
        let (before, after) = (id(&split.before), id(&split.after));
        commands.extend([
            format!("[con_id={before}] {}", layout(split.direction)),
            format!("[con_id={before}] mark --add {MARK}"),
            format!("[con_id={after}] move container to mark {MARK}"),
            format!("[con_id={before}] unmark {MARK}"),
        ]);
        left.extend([&split.before, &split.after]);
    }

    let focused = panes.values().find(|pane| pane.focused);
    commands.extend(focused.map(|pane| format!("[con_id={}] focus", pane.id)));
    commands.join("; ")
}

fn to_workspace(window: i64, workspace: &str) -> String {
    format!("[con_id={window}] move --no-auto-back-and-forth container to workspace {workspace}")
}

/// The commands that give the panes in `held`, nested as in `tree`, their sizes: none if they
/// have them.
pub fn resize(held: &Held, tree: &Tree) -> Vec<String> {
    let mut commands = Vec::new();
    size(held, Size::of(held.node), tree, &mut commands);
    commands
}

/// Size what is in `held`, which will be `becomes` by the time these commands run.
fn size(held: &Held, becomes: Size, tree: &Tree, commands: &mut Vec<String>) {
    let Tree::Split(split) = tree else {
        return;
    };
    // What is in it grows and shrinks with it.
    let inner = held.inner();
    let (whole, part) = (Size::of(held.node), Size::of(inner.node));
    let becomes = Size {
        width: part.width * becomes.width / whole.width,
        height: part.height * becomes.height / whole.height,
    };
    let Some((before, after)) = inner.sides(split) else {
        return;
    };

    let along = split.direction;
    let (dimension, least) = match along {
        Direction::Horizontal => ("width", NARROWEST),
        Direction::Vertical => ("height", LOWEST),
    };
    let [first, second] = [before, after].map(|side| Size::of(side.node).along(along));
    // Gaps keep their size.
    let gap = part.along(along) - first - second;
    let shared = becomes.along(along) - gap;
    let has = (first * shared / (first + second)).round();

    let wanted = (shared * split.ratio).round();
    let fits = shared >= 2.0 * least;
    let gets = if fits {
        wanted.clamp(least, (shared - least).floor())
    } else {
        has
    };
    if gets != has {
        commands.push(format!(
            "[con_id={}] resize set {dimension} {gets} px",
            before.node.id
        ));
    }

    size(before, becomes.with(along, gets), &split.before, commands);
    let rest = shared - gets;
    size(after, becomes.with(along, rest), &split.after, commands);
}
