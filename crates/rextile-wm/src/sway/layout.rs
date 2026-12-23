//! Rex's split tree as sway containers: how to build it out of a tab's panes, and how to size it.
//! Sway keeps nested containers of its own, so nothing lays the windows out but these commands.

use std::collections::{BTreeMap, BTreeSet};

use super::{Node, Rect};
use crate::model::{Area, Direction, Split, Tree, class_block, workspace};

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

/// How many pixels a border may be off by without the user having moved it: sizes are whole.
const ROUNDING: f64 = 2.0;

/// The size of a container, title bar included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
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

    pub fn area(&self) -> Size {
        Size::of(self.node)
    }

    /// Its panes as a split tree; `None` where some are tabbed or stacked. Sway puts any number
    /// side by side: those after the first are taken for a split of their own.
    pub fn read(&self) -> Option<Tree> {
        let inner = self.inner();
        if let Some(block) = &inner.block {
            return Some(Tree::Leaf(block.clone()));
        }

        let direction = [Direction::Horizontal, Direction::Vertical]
            .into_iter()
            .find(|direction| layout(*direction) == inner.node.layout)?;
        let along = |held: &Self| Size::of(held.node).along(direction);
        let sizes: f64 = inner.inside.iter().map(along).sum();
        let gaps = (along(inner) - sizes) / (inner.inside.len() - 1) as f64;

        let (last, rest) = inner.inside.split_last()?;
        let mut tree = last.read()?;
        let mut length = along(last);
        for side in rest.iter().rev() {
            let shared = along(side) + length;
            tree = Tree::Split(Box::new(Split {
                direction,
                ratio: along(side) / shared,
                before: side.read()?,
                after: tree,
            }));
            length = shared + gaps;
        }
        Some(tree)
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

/// `now` with the ratios of `was` where they differ by a rounding only, in a tab of size `area`.
pub fn settle(now: Tree, was: &Tree, area: Size) -> Tree {
    let split = match (now, was) {
        (Tree::Split(now), Tree::Split(was)) if now.direction == was.direction => (now, was),
        (now, _) => return now,
    };
    let (mut now, was) = split;
    let length = area.along(now.direction);
    let [before, after] =
        [now.ratio, 1.0 - now.ratio].map(|share| area.with(now.direction, length * share));
    if (now.ratio - was.ratio).abs() * length <= ROUNDING {
        now.ratio = was.ratio;
    }
    now.before = settle(now.before, &was.before, before);
    now.after = settle(now.after, &was.after, after);
    Tree::Split(now)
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

/// The commands that float a window of a tab in `area` of it; the tab is at `rect`.
pub fn float(window: i64, tab: &str, rect: &Rect, area: Area) -> String {
    let whole = |share: f64, length: f64| (share * length).round();
    let resize = format!(
        "[con_id={window}] floating enable, resize set {} px {} px",
        whole(area.width, rect.width),
        whole(area.height, rect.height),
    );
    let x = rect.x + whole(area.x, rect.width);
    let y = rect.y + whole(area.y, rect.height);
    format!("{resize}; {}", put(window, tab, x, y))
}

/// The command that gives a floating window its size in a workspace at `rect`, its top left corner
/// staying; `None` if it has it.
pub fn grow(window: &Node, rect: &Rect, area: Area) -> Option<String> {
    let is = Size::of(window);
    let missing = [
        ("right", area.width * rect.width - is.width),
        ("down", area.height * rect.height - is.height),
    ];
    let steps: Vec<String> = missing
        .into_iter()
        .filter(|(_, by)| by.abs() > ROUNDING)
        .map(|(side, by)| {
            let verb = if by > 0.0 { "grow" } else { "shrink" };
            format!("resize {verb} {side} {} px", by.abs().round())
        })
        .collect();
    (!steps.is_empty()).then(|| format!("[con_id={}] {}", window.id, steps.join(", ")))
}

/// The commands that move a floating window of a tab. Sway takes one it moves to the workspace on
/// screen there: it goes back, in front of the others.
fn put(window: i64, tab: &str, x: f64, y: f64) -> String {
    let back = to_workspace(window, tab);
    format!("[con_id={window}] move absolute position {x} px {y} px; {back}")
}

/// The commands that put a tab's floating windows over one another, from back to front. Sway
/// puts one that comes to a workspace in front; focusing would too, but shows the workspace.
pub fn stack(tab: &str, windows: &[&Node]) -> String {
    let room = waiting_room();
    let mut commands = Vec::new();
    for window in windows {
        let (x, y) = (window.rect.x, window.rect.y - window.deco_rect.height);
        commands.extend([
            to_workspace(window.id, &room),
            to_workspace(window.id, tab),
            // Sway centers one that comes from another output.
            put(window.id, tab, x, y),
        ]);
    }
    let focused = windows.iter().find(|window| window.focused);
    commands.extend(focused.map(|window| format!("[con_id={}] focus", window.id)));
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
    let nearest = if shared >= 2.0 * least {
        wanted.clamp(least, (shared - least).floor())
    } else {
        has
    };
    // A move can leave a pane smaller than a command may make it: that may be nearer.
    let nearer = (nearest - wanted).abs() < (has - wanted).abs();
    let gets = if nearer { nearest } else { has };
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
