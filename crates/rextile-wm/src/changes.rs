//! What the user changed about a tab's windows, as the requests that make Rex's tree follow.

use std::collections::BTreeSet;

use crate::model::{Half, Intent, Tree};

/// The changes to `rex`, Rex's tree, once the windows went from `was` to `now`. None if the two
/// hold other blocks than Rex does, unless only sizes changed.
pub fn changes(rex: &Tree, was: &Tree, now: &Tree) -> Vec<Intent> {
    if was.nested_as(now) && was.leaves() == now.leaves() {
        return resizes(was, now);
    }
    if set(rex) != set(now) {
        return Vec::new();
    }
    if !rex.nested_as(now) {
        return moves(now);
    }

    let mut intents = swaps(rex, now);
    let before = if was.nested_as(now) { was } else { rex };
    intents.extend(resizes(before, now));
    intents
}

fn set(tree: &Tree) -> BTreeSet<&str> {
    tree.leaves().into_iter().collect()
}

/// The new ratios in `now`, which is nested as `was`.
fn resizes(was: &Tree, now: &Tree) -> Vec<Intent> {
    let (Tree::Split(was), Tree::Split(now)) = (was, now) else {
        return Vec::new();
    };
    let mut intents = Vec::new();
    if was.ratio != now.ratio {
        intents.push(Intent::Resize {
            direction: now.direction,
            before: now.before.first().into(),
            after: now.after.first().into(),
            ratio: now.ratio,
        });
    }
    intents.extend(resizes(&was.before, &now.before));
    intents.extend(resizes(&was.after, &now.after));
    intents
}

/// The swaps that put the blocks of `from` where `to`, which is nested alike, has them.
fn swaps(from: &Tree, to: &Tree) -> Vec<Intent> {
    let mut placed = from.leaves();
    let mut intents = Vec::new();
    for (place, wanted) in to.leaves().into_iter().enumerate() {
        let block = placed[place];
        if block == wanted {
            continue;
        }
        let other = placed.iter().position(|b| *b == wanted);
        placed.swap(place, other.expect("the same blocks"));
        intents.push(Intent::Swap {
            block: block.into(),
            other: wanted.into(),
        });
    }
    intents
}

/// The moves that make any tree of the same blocks `to`. Rex puts a block beside one other
/// only, so each split starts as the first blocks of its sides, the outer splits first. All but
/// the very first block move, and nothing is left of the old tree.
fn moves(to: &Tree) -> Vec<Intent> {
    let Tree::Split(split) = to else {
        return Vec::new();
    };
    let mut intents = vec![Intent::Move {
        block: split.after.first().into(),
        anchor: split.before.first().into(),
        direction: split.direction,
        half: Half::After,
        ratio: Some(split.ratio),
    }];
    intents.extend(moves(&split.before));
    intents.extend(moves(&split.after));
    intents
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::model::{Direction, Split};
    use crate::testing::draw_tree;

    /// What Rex does to its tree when asked.
    fn apply(tree: Tree, intent: &Intent) -> Tree {
        match intent {
            Intent::Swap { block, other } => rename(tree, &|leaf| match leaf {
                _ if leaf == block => other.clone(),
                _ if leaf == other => block.clone(),
                _ => leaf.into(),
            }),
            Intent::Resize {
                direction,
                before,
                after,
                ratio,
            } => resize(tree, *direction, [before, after], *ratio),
            Intent::Move {
                block,
                anchor,
                direction,
                half,
                ratio,
            } => {
                let rest = tree.only(&|leaf| leaf != block).expect("the anchor");
                let moved = Tree::Leaf(block.clone());
                beside(rest, anchor, &|anchor| {
                    let (before, after) = match half {
                        Half::Before => (moved.clone(), anchor),
                        Half::After => (anchor, moved.clone()),
                    };
                    Tree::Split(Box::new(Split {
                        direction: *direction,
                        ratio: ratio.unwrap_or(0.5),
                        before,
                        after,
                    }))
                })
            }
        }
    }

    fn rename(tree: Tree, name: &impl Fn(&str) -> String) -> Tree {
        match tree {
            Tree::Leaf(leaf) => Tree::Leaf(name(&leaf)),
            Tree::Split(split) => Tree::Split(Box::new(Split {
                before: rename(split.before, name),
                after: rename(split.after, name),
                ..*split
            })),
        }
    }

    fn beside(tree: Tree, anchor: &str, put: &impl Fn(Tree) -> Tree) -> Tree {
        match tree {
            Tree::Leaf(leaf) if leaf == anchor => put(Tree::Leaf(leaf)),
            Tree::Leaf(_) => tree,
            Tree::Split(split) => Tree::Split(Box::new(Split {
                before: beside(split.before, anchor, put),
                after: beside(split.after, anchor, put),
                ..*split
            })),
        }
    }

    /// The innermost split in `direction` with the two blocks on its two sides gets `ratio`.
    fn resize(tree: Tree, direction: Direction, blocks: [&String; 2], ratio: f64) -> Tree {
        let Tree::Split(mut split) = tree else {
            panic!("no split between {blocks:?}");
        };
        let sides = blocks.map(|b| split.before.leaves().contains(&b.as_str()));
        match sides {
            [true, false] => {
                assert_eq!(split.direction, direction);
                split.ratio = ratio;
            }
            [true, true] => split.before = resize(split.before, direction, blocks, ratio),
            [false, false] => split.after = resize(split.after, direction, blocks, ratio),
            [false, true] => panic!("{blocks:?} the wrong way round"),
        }
        Tree::Split(split)
    }

    /// Rex's tree after these requests.
    pub fn follow(rex: Tree, intents: &[Intent]) -> Tree {
        intents.iter().fold(rex, apply)
    }

    fn blocks(count: usize) -> Vec<String> {
        (0..count).map(|n| format!("block:{n}")).collect()
    }

    /// Whatever the user makes of the windows, Rex ends up with it.
    #[hegel::test]
    fn rex_follows_any_change(tc: hegel::TestCase) {
        use hegel::generators::{integers, permutations};

        let count = tc.draw(integers::<usize>().min_value(1).max_value(7));
        let rex = draw_tree(&tc, &blocks(count));
        let shuffled: Vec<String> = tc.draw(permutations(blocks(count)));
        let now = draw_tree(&tc, &shuffled);

        assert_eq!(follow(rex.clone(), &changes(&rex, &rex, &now)), now);
    }

    /// A block taken out goes back where it was, if it was beside one block; beside several, it
    /// goes next to one, in the same order.
    #[hegel::test]
    fn a_block_taken_out_goes_home(tc: hegel::TestCase) {
        use hegel::generators::sampled_from;

        fn sibling<'a>(tree: &'a Tree, block: &str) -> Option<&'a Tree> {
            let Tree::Split(split) = tree else {
                return None;
            };
            let is = |side: &Tree| *side == Tree::Leaf(block.into());
            match (is(&split.before), is(&split.after)) {
                (true, _) => Some(&split.after),
                (_, true) => Some(&split.before),
                _ => sibling(&split.before, block).or_else(|| sibling(&split.after, block)),
            }
        }

        let names = blocks(
            tc.draw(
                hegel::generators::integers::<usize>()
                    .min_value(2)
                    .max_value(7),
            ),
        );
        let tree = draw_tree(&tc, &names);
        let block = tc.draw(sampled_from(names));
        let home = tree.home(&block).expect("a neighbour");
        let rest = tree.only(&|leaf| leaf != block).expect("the others");

        let back = apply(rest, &home);
        assert_eq!(back.leaves(), tree.leaves());
        if let Some(Tree::Leaf(_)) = sibling(&tree, &block) {
            assert_eq!(back, tree);
        }
        assert_eq!(Tree::Leaf(block.clone()).home(&block), None);
    }

    /// Windows that only trade places are swapped: nothing else moves.
    #[hegel::test]
    fn trading_places_is_a_swap(tc: hegel::TestCase) {
        use hegel::generators::integers;

        let count = tc.draw(integers::<usize>().min_value(2).max_value(7));
        let rex = draw_tree(&tc, &blocks(count));
        let first = tc.draw(integers::<usize>().min_value(0).max_value(count - 2));
        let second = tc.draw(
            integers::<usize>()
                .min_value(first + 1)
                .max_value(count - 1),
        );
        let swap = Intent::Swap {
            block: format!("block:{first}"),
            other: format!("block:{second}"),
        };
        let now = apply(rex.clone(), &swap);

        assert_eq!(changes(&rex, &rex, &now), [swap]);
    }

    /// A size the window manager refused isn't a change: only what differs from what it had is.
    /// So too while a pane of the tab has no window yet.
    #[hegel::test]
    fn only_the_border_moved_is_told(tc: hegel::TestCase) {
        use hegel::generators::integers;

        let count = tc.draw(integers::<usize>().min_value(2).max_value(7));
        let shown = blocks(count);
        let was = draw_tree(&tc, &shown);
        let anchor = tc.draw(integers::<usize>().min_value(0).max_value(count - 1));
        let opening = Intent::Move {
            block: "block:opening".into(),
            anchor: shown[anchor].clone(),
            direction: Direction::Vertical,
            half: Half::After,
            ratio: None,
        };
        let rex = apply(was.clone(), &opening);
        let ratio = f64::from(tc.draw(integers::<u8>().min_value(1).max_value(99))) / 100.0;
        let last = shown.last().unwrap();
        let Tree::Split(outer) = &was else {
            unreachable!("two panes or more");
        };
        let border = [&shown[0], last];
        let now = resize(was.clone(), outer.direction, border, ratio);

        let told = changes(&rex, &was, &now);
        let expected = resize(rex.clone(), outer.direction, border, ratio);
        assert!(told.len() <= 1, "{told:?}");
        if ratio != outer.ratio {
            assert_eq!(follow(rex, &told), expected);
        }
    }

    /// With a pane missing, where the others are nested can't be told.
    #[test]
    fn nothing_moves_while_a_pane_is_missing() {
        let leaf = |block: &str| Tree::Leaf(block.into());
        let split = |direction, before, after| {
            Tree::Split(Box::new(Split {
                direction,
                ratio: 0.5,
                before,
                after,
            }))
        };
        let was = split(Direction::Horizontal, leaf("a"), leaf("b"));
        let now = split(Direction::Vertical, leaf("a"), leaf("b"));
        let rex = split(Direction::Horizontal, was.clone(), leaf("c"));
        assert_eq!(changes(&rex, &was, &now), []);
    }
}
