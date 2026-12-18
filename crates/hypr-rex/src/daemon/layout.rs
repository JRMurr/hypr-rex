//! Where new windows go so that Hyprland's dwindle tree mirrors a Rex tab's split tree. Pure: the
//! daemon runs the steps.
//!
//! Dwindle splits the focused window. Building a split tree top down, each split is placed while
//! both of its sides are still one window each, so dwindle can mirror it exactly.

use std::collections::BTreeSet;

use std::collections::BTreeMap;

use super::plan::Pane;
use crate::model::{Direction, Side, Tree};

/// Open one block's window: next to `anchor` if given, else alone.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub block: String,
    pub anchor: Option<Anchor>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Anchor {
    /// The open block whose window is split.
    pub block: String,
    /// Where the new window goes, beside the anchor.
    pub side: Side,
    /// The share of the split's left or top side, as Rex gives it.
    pub ratio: f64,
}

/// Which side of a split a new window lands on.
#[derive(Clone, Copy)]
enum Half {
    Before,
    After,
}

impl Side {
    fn of(direction: Direction, half: Half) -> Self {
        match (direction, half) {
            (Direction::Horizontal, Half::Before) => Side::Left,
            (Direction::Horizontal, Half::After) => Side::Right,
            (Direction::Vertical, Half::Before) => Side::Up,
            (Direction::Vertical, Half::After) => Side::Down,
        }
    }
}

/// The steps that open `tree`'s blocks missing from `open`, in order.
pub fn steps(tree: &Tree, open: &BTreeSet<String>) -> Vec<Step> {
    let mut open = open.clone();
    let mut out = Vec::new();

    if !any_open(tree, &open) {
        let first = tree.first().to_string();
        out.push(Step {
            block: first.clone(),
            anchor: None,
        });
        open.insert(first);
    }
    walk(tree, &mut open, &mut out);
    out
}

/// Place each split under `tree` whose one side has no window yet, top down.
fn walk(tree: &Tree, open: &mut BTreeSet<String>, out: &mut Vec<Step>) {
    let Tree::Split(split) = tree else {
        return;
    };

    let placed = match (any_open(&split.before, open), any_open(&split.after, open)) {
        // The anchor is the open window nearest the new side.
        (true, false) => Some((&split.after, last_open(&split.before, open), Half::After)),
        (false, true) => Some((&split.before, first_open(&split.after, open), Half::Before)),
        _ => None,
    };
    if let Some((new, anchor, half)) = placed {
        let block = new.first().to_string();
        out.push(Step {
            block: block.clone(),
            anchor: Some(Anchor {
                block: anchor,
                side: Side::of(split.direction, half),
                ratio: split.ratio,
            }),
        });
        open.insert(block);
    }

    walk(&split.before, open, out);
    walk(&split.after, open, out);
}

/// A pane window to open now, beside `anchor` if given.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub pane: Pane,
    pub anchor: Option<Anchor>,
}

/// What decides when and where windows open.
pub struct Context<'a> {
    /// The special workspace on screen.
    pub shown: Option<&'a str>,
    /// Each workspace's split tree.
    pub trees: &'a BTreeMap<String, Tree>,
    /// Blocks that have a window.
    pub open: &'a BTreeSet<String>,
    /// Workspaces whose placement timed out: their windows open without steering.
    pub fallback: &'a BTreeSet<String>,
    /// A steered window is on its way; the next waits for it.
    pub busy: bool,
}

/// Which of the planned spawns to launch now. A hidden workspace's wait until it shows, since
/// steering focuses windows, which shows their workspace. The shown workspace's open one at a
/// time, each placed by [`steps`].
pub fn schedule(spawns: Vec<Pane>, context: &Context) -> Vec<Launch> {
    let mut launches = Vec::new();
    let mut steered = Vec::new();
    for pane in spawns {
        if context.fallback.contains(&pane.workspace) {
            launches.push(Launch { pane, anchor: None });
        } else if context.shown == Some(pane.workspace.as_str()) {
            steered.push(pane);
        }
    }
    if context.busy {
        return launches;
    }

    let Some(first) = steered.first() else {
        return launches;
    };
    let Some(tree) = context.trees.get(&first.workspace) else {
        return launches;
    };
    // The first step the planner wants, if its block is ready to spawn.
    let Some(step) = steps(tree, context.open).into_iter().next() else {
        return launches;
    };
    if let Some(pane) = steered.into_iter().find(|p| p.block == step.block) {
        launches.push(Launch {
            pane,
            anchor: step.anchor,
        });
    }
    launches
}

fn any_open(tree: &Tree, open: &BTreeSet<String>) -> bool {
    tree.leaves().iter().any(|b| open.contains(*b))
}

fn first_open(tree: &Tree, open: &BTreeSet<String>) -> String {
    let leaves = tree.leaves();
    let found = leaves.iter().find(|b| open.contains(**b));
    found.copied().unwrap_or(tree.first()).to_string()
}

fn last_open(tree: &Tree, open: &BTreeSet<String>) -> String {
    let leaves = tree.leaves();
    let found = leaves.iter().rev().find(|b| open.contains(**b));
    found.copied().unwrap_or(tree.first()).to_string()
}

#[cfg(test)]
mod tests {
    use hegel::generators as gs;

    use super::*;
    use crate::model::Split;

    fn leaf(n: usize) -> Tree {
        Tree::Leaf(format!("block:{n}"))
    }

    fn split(direction: Direction, ratio: f64, before: Tree, after: Tree) -> Tree {
        Tree::Split(Box::new(Split {
            direction,
            ratio,
            before,
            after,
        }))
    }

    /// Dwindle, as far as placement goes: a step's window splits its anchor's window.
    fn dwindle(windows: Option<Tree>, step: &Step) -> Tree {
        let new = Tree::Leaf(step.block.clone());
        let (Some(windows), Some(anchor)) = (windows, &step.anchor) else {
            return new;
        };
        split_leaf(windows, anchor, new)
    }

    fn split_leaf(tree: Tree, anchor: &Anchor, new: Tree) -> Tree {
        match tree {
            Tree::Leaf(block) if block == anchor.block => {
                let old = Tree::Leaf(block);
                let (direction, before, after) = match anchor.side {
                    Side::Left => (Direction::Horizontal, new, old),
                    Side::Right => (Direction::Horizontal, old, new),
                    Side::Up => (Direction::Vertical, new, old),
                    Side::Down => (Direction::Vertical, old, new),
                };
                split(direction, anchor.ratio, before, after)
            }
            Tree::Leaf(block) => Tree::Leaf(block),
            Tree::Split(s) => {
                let s = *s;
                split(
                    s.direction,
                    s.ratio,
                    split_leaf(s.before, anchor, new.clone()),
                    split_leaf(s.after, anchor, new),
                )
            }
        }
    }

    fn build(steps: &[Step], from: Option<Tree>) -> Option<Tree> {
        steps
            .iter()
            .fold(from, |windows, step| Some(dwindle(windows, step)))
    }

    /// A tree of distinct blocks, up to `depth` splits deep.
    fn draw_tree(tc: &hegel::TestCase, depth: usize, next: &mut usize) -> Tree {
        if depth == 0 || tc.draw(gs::booleans()) {
            *next += 1;
            return leaf(*next);
        }
        let direction = tc.draw(gs::sampled_from(vec![
            Direction::Horizontal,
            Direction::Vertical,
        ]));
        let ratio = tc.draw(gs::integers::<u8>().min_value(1).max_value(9)) as f64 / 10.0;
        let before = draw_tree(tc, depth - 1, next);
        let after = draw_tree(tc, depth - 1, next);
        split(direction, ratio, before, after)
    }

    const DEPTH: usize = 4;

    /// Built from nothing, the windows mirror the tree.
    #[hegel::test]
    fn builds_the_tree_from_nothing(tc: hegel::TestCase) {
        let tree = draw_tree(&tc, DEPTH, &mut 0);
        let steps = steps(&tree, &BTreeSet::new());
        tc.note(&format!("{steps:#?}"));
        assert_eq!(build(&steps, None), Some(tree));
    }

    /// A block split off another in a mirrored tree takes one step, which mirrors it too.
    #[hegel::test]
    fn mirrors_a_new_split(tc: hegel::TestCase) {
        let mut next = 0;
        let tree = draw_tree(&tc, DEPTH, &mut next);
        let leaves: Vec<String> = tree.leaves().into_iter().map(str::to_string).collect();
        let target = tc.draw(gs::sampled_from(leaves.clone()));
        let direction = tc.draw(gs::sampled_from(vec![
            Direction::Horizontal,
            Direction::Vertical,
        ]));
        let new_first = tc.draw(gs::booleans());
        let new = leaf(next + 1);

        let grown = replace(&tree, &target, &|old| {
            if new_first {
                split(direction, 0.4, new.clone(), old)
            } else {
                split(direction, 0.4, old, new.clone())
            }
        });
        let steps = steps(&grown, &leaves.into_iter().collect());
        tc.note(&format!("{steps:#?}"));
        assert_eq!(steps.len(), 1);
        assert_eq!(
            steps[0].anchor.as_ref().map(|a| a.block.as_str()),
            Some(target.as_str())
        );
        assert_eq!(build(&steps, Some(tree)), Some(grown));
    }

    fn replace(tree: &Tree, target: &str, with: &dyn Fn(Tree) -> Tree) -> Tree {
        match tree {
            Tree::Leaf(block) if block == target => with(tree.clone()),
            Tree::Leaf(_) => tree.clone(),
            Tree::Split(s) => split(
                s.direction,
                s.ratio,
                replace(&s.before, target, with),
                replace(&s.after, target, with),
            ),
        }
    }

    /// Whatever is open already, each missing block opens once, next to a window that exists.
    #[hegel::test]
    fn opens_each_missing_block_once(tc: hegel::TestCase) {
        let tree = draw_tree(&tc, DEPTH, &mut 0);
        let leaves: Vec<String> = tree.leaves().into_iter().map(str::to_string).collect();
        let open: BTreeSet<String> = leaves
            .iter()
            .filter(|_| tc.draw(gs::booleans()))
            .cloned()
            .collect();

        let steps = steps(&tree, &open);
        let mut seen = open.clone();
        for step in &steps {
            if let Some(anchor) = &step.anchor {
                assert!(seen.contains(&anchor.block), "{steps:#?}");
            } else {
                assert!(seen.is_empty(), "{steps:#?}");
            }
            assert!(seen.insert(step.block.clone()), "{steps:#?}");
        }
        assert_eq!(seen, leaves.into_iter().collect());
    }

    fn pane(n: usize, workspace: &str) -> Pane {
        Pane {
            session: "session:a".into(),
            block: format!("block:{n}"),
            workspace: workspace.into(),
        }
    }

    fn launched(launches: &[Launch]) -> Vec<(String, Option<String>)> {
        launches
            .iter()
            .map(|l| {
                (
                    l.pane.block.clone(),
                    l.anchor.as_ref().map(|a| a.block.clone()),
                )
            })
            .collect()
    }

    /// Workspace `a` shows (h 1 2); `b` is hidden with block 3.
    fn context<'a>(
        trees: &'a BTreeMap<String, Tree>,
        open: &'a BTreeSet<String>,
        fallback: &'a BTreeSet<String>,
        busy: bool,
    ) -> Context<'a> {
        Context {
            shown: Some("a"),
            trees,
            open,
            fallback,
            busy,
        }
    }

    fn trees() -> BTreeMap<String, Tree> {
        BTreeMap::from([
            (
                "a".into(),
                split(Direction::Horizontal, 0.5, leaf(1), leaf(2)),
            ),
            ("b".into(), leaf(3)),
        ])
    }

    #[test]
    fn places_one_window_at_a_time_in_the_shown_workspace() {
        let trees = trees();
        let none = BTreeSet::new();
        let spawns = vec![pane(1, "a"), pane(2, "a"), pane(3, "b")];

        let launches = schedule(spawns.clone(), &context(&trees, &none, &none, false));
        assert_eq!(launched(&launches), [("block:1".into(), None)]);

        let open = BTreeSet::from(["block:1".to_string()]);
        let launches = schedule(spawns[1..].to_vec(), &context(&trees, &open, &none, false));
        assert_eq!(
            launched(&launches),
            [("block:2".into(), Some("block:1".into()))]
        );

        let launches = schedule(spawns[1..].to_vec(), &context(&trees, &open, &none, true));
        assert_eq!(launched(&launches), []);
    }

    #[test]
    fn after_a_timeout_spawns_the_rest_at_once() {
        let trees = trees();
        let none = BTreeSet::new();
        let fallback = BTreeSet::from(["a".to_string()]);
        let spawns = vec![pane(1, "a"), pane(2, "a"), pane(3, "b")];

        let launches = schedule(spawns, &context(&trees, &none, &fallback, true));
        assert_eq!(
            launched(&launches),
            [("block:1".into(), None), ("block:2".into(), None)]
        );
    }

    #[test]
    fn one_pane_on_the_left_two_stacked_on_the_right() {
        // (h 0.5 A (v 0.5 B C))
        let tree = split(
            Direction::Horizontal,
            0.5,
            leaf(1),
            split(Direction::Vertical, 0.5, leaf(2), leaf(3)),
        );
        let anchors: Vec<_> = steps(&tree, &BTreeSet::new())
            .into_iter()
            .map(|s| (s.block, s.anchor.map(|a| (a.block, a.side))))
            .collect();
        assert_eq!(
            anchors,
            [
                ("block:1".into(), None),
                ("block:2".into(), Some(("block:1".into(), Side::Right))),
                ("block:3".into(), Some(("block:2".into(), Side::Down))),
            ]
        );
    }
}
