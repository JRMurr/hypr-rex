//! Placement by a Hyprland Lua layout: `arrange.lua` places each window where its block sits in
//! Rex's split tree, and reports moves made in Hyprland as `custom>>rextile>>...` events for the
//! daemon to apply to Rex.

use std::collections::BTreeMap;
use std::path::PathBuf;

use anyhow::{Context, Result};
use serde_json::{Value, json};

use super::Daemon;
use crate::hypr::{self, lua_string};
use crate::model::{Direction, Tree, block_class, class_block};

/// The layout, loaded into Hyprland with `hyprctl eval`.
const SCRIPT: &str = include_str!("arrange.lua");
const SCRIPT_FILE: &str = "rextile-layout.lua";
const EVENT_PREFIX: &str = "rextile>>";

/// Which part of a split a moved block takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Half {
    Before,
    After,
}

/// A change made in Hyprland, for Rex to apply.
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
    },
}

impl Intent {
    /// Read a `custom` event's data; `None` if it isn't ours.
    pub fn parse(data: &str) -> Option<Self> {
        let words: Vec<&str> = data.strip_prefix(EVENT_PREFIX)?.split(' ').collect();
        let intent = match words[..] {
            ["swap", block, other] => Intent::Swap {
                block: class_block(block)?,
                other: class_block(other)?,
            },
            ["resize", direction, before, after, ratio] => Intent::Resize {
                direction: parse_direction(direction)?,
                before: class_block(before)?,
                after: class_block(after)?,
                ratio: ratio.parse().ok().filter(|r| *r > 0.0 && *r < 1.0)?,
            },
            ["move", block, anchor, direction, half] => Intent::Move {
                block: class_block(block)?,
                anchor: class_block(anchor)?,
                direction: parse_direction(direction)?,
                half: match half {
                    BEFORE => Half::Before,
                    AFTER => Half::After,
                    _ => return None,
                },
            },
            _ => return None,
        };
        Some(intent)
    }

    /// The Rex method and its arguments.
    pub fn request(&self, session: &str) -> (&'static str, Value) {
        match self {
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

    /// The blocks it names.
    pub fn blocks(&self) -> Vec<&str> {
        match self {
            Intent::Swap { block, other } => vec![block, other],
            Intent::Resize { before, after, .. } => vec![before, after],
            Intent::Move { block, anchor, .. } => vec![block, anchor],
        }
    }
}

const HORIZONTAL: &str = "horizontal";
const VERTICAL: &str = "vertical";
pub(super) const BEFORE: &str = "before";
pub(super) const AFTER: &str = "after";

fn parse_direction(word: &str) -> Option<Direction> {
    match word {
        HORIZONTAL => Some(Direction::Horizontal),
        VERTICAL => Some(Direction::Vertical),
        _ => None,
    }
}

pub(super) fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::Horizontal => HORIZONTAL,
        Direction::Vertical => VERTICAL,
    }
}

impl Daemon {
    /// Load the layout into Hyprland, which forgets it on a config reload.
    pub(super) async fn install(&mut self) -> Result<()> {
        let path = path()?;
        std::fs::write(&path, SCRIPT).with_context(|| format!("writing {}", path.display()))?;
        self.hypr
            .eval(&load(&path.to_string_lossy()))
            .await
            .context("loading the Lua layout; Hyprland 0.57 with a Lua config is needed")?;
        self.pushed.clear();
        eprintln!("rextile: loaded the Lua layout");
        Ok(())
    }

    /// Tell the layout each tab's tree, where it changed.
    pub(super) async fn push(&mut self) {
        let wanted: BTreeMap<String, String> = self
            .trees()
            .into_iter()
            .map(|(name, tree)| {
                let workspace = hypr::special(&name);
                let code = set(&workspace, Some(&tree));
                (workspace, code)
            })
            .collect();
        let gone: Vec<String> = self
            .pushed
            .keys()
            .filter(|w| !wanted.contains_key(*w))
            .cloned()
            .collect();

        for workspace in gone {
            match self.hypr.eval(&set(&workspace, None)).await {
                Ok(()) => drop(self.pushed.remove(&workspace)),
                Err(err) => eprintln!("rextile: {err:#}"),
            }
        }
        for (workspace, code) in wanted {
            if self.pushed.get(&workspace) == Some(&code) {
                continue;
            }
            match self.hypr.eval(&code).await {
                Ok(()) => drop(self.pushed.insert(workspace, code)),
                Err(err) => eprintln!("rextile: {err:#}"),
            }
        }
    }

    /// Make a change from Hyprland in Rex, which then sends the new tree.
    pub(super) async fn relay(&mut self, intent: Intent) {
        let block = intent.blocks()[0];
        let Some(session) = self.sessions.values().find(|s| {
            s.windows
                .iter()
                .any(|w| w.blocks.iter().any(|b| b == block))
        }) else {
            return;
        };
        let (method, args) = intent.request(&session.id);
        let Ok(control) = self.rex(&session.host) else {
            return;
        };
        if let Err(err) = control.call::<Value>(method, args).await {
            eprintln!("rextile: {method}: {err:#}");
        }
    }
}

/// Where the daemon writes the script for Hyprland to load.
fn path() -> Result<PathBuf> {
    let runtime = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
    Ok(PathBuf::from(runtime).join(SCRIPT_FILE))
}

/// Lua that loads the script from `path`.
fn load(path: &str) -> String {
    format!("dofile({})", lua_string(path))
}

/// Lua that gives `workspace` its tree, or forgets it.
fn set(workspace: &str, tree: Option<&Tree>) -> String {
    let tree = tree.map_or_else(|| "nil".to_string(), literal);
    format!("rextile.set({}, {tree})", lua_string(workspace))
}

/// The tree as a Lua table, its leaves the window classes of their blocks.
fn literal(tree: &Tree) -> String {
    match tree {
        Tree::Leaf(block) => lua_string(&block_class(block)),
        Tree::Split(split) => {
            let dir = match split.direction {
                Direction::Horizontal => "h",
                Direction::Vertical => "v",
            };
            format!(
                "{{ dir = \"{dir}\", ratio = {}, before = {}, after = {} }}",
                split.ratio,
                literal(&split.before),
                literal(&split.after)
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use hegel::generators as gs;
    use mlua::{Lua, LuaSerdeExt};
    use serde::{Deserialize, Serialize};

    use super::*;
    use crate::model::Split;

    /// Enough of Hyprland's `hl` for the layout: rules, dispatches and a layout context whose
    /// helpers do what Hyprland's do.
    const FAKE_HL: &str = r#"
        fake = { rules = {}, events = {}, messages = {} }
        hl = {
            layout = { register = function(name, provider)
                assert(fake.provider == nil, "registered twice")
                fake.name, fake.provider = name, provider
            end },
            workspace_rule = function(rule) table.insert(fake.rules, rule) end,
            dsp = {
                event = function(data) return { event = data } end,
                layout = function(msg) return { layout = msg } end,
            },
            dispatch = function(d)
                if d.event then table.insert(fake.events, d.event) end
                if d.layout then table.insert(fake.messages, d.layout) end
            end,
            get_active_window = function() return fake.active end,
            get_active_special_workspace = function() return fake.shown end,
            get_cursor_pos = function() return fake.cursor end,
            timer = function(callback, opts)
                assert(opts.type == "repeat", "a drag follows the cursor until released")
                fake.timer = { callback = callback, enabled = true }
                function fake.timer:set_enabled(on) self.enabled = on end
                return fake.timer
            end,
        }

        local function box(x, y, w, h) return { x = x, y = y, w = w, h = h } end

        function fake.ctx(workspace, classes, area)
            local placed, targets = {}, {}
            for i, class in ipairs(classes) do
                targets[i] = {
                    index = i,
                    window = { class = class, workspace = { name = workspace } },
                    place = function(_, b)
                        assert(placed[class] == nil, "placed twice: " .. class)
                        placed[class] = box(b.x, b.y, b.w, b.h)
                    end,
                }
            end
            local ctx = { area = area, targets = targets }
            function ctx:split(b, side, ratio)
                ratio = math.max(0, math.min(1, ratio))
                if side == "left" then return box(b.x, b.y, b.w * ratio, b.h) end
                if side == "right" then return box(b.x + b.w * (1 - ratio), b.y, b.w * ratio, b.h) end
                if side == "top" then return box(b.x, b.y, b.w, b.h * ratio) end
                if side == "bottom" then return box(b.x, b.y + b.h * (1 - ratio), b.w, b.h * ratio) end
                error("bad side " .. side)
            end
            function ctx:column(i, n)
                local a = self.area
                return box(a.x + a.w * (i - 1) / n, a.y, a.w / n, a.h)
            end
            function ctx:row(i, n)
                local a = self.area
                return box(a.x, a.y + a.h * (i - 1) / n, a.w, a.h / n)
            end
            return ctx, placed
        end

        function fake.recalculate(workspace, classes, area)
            local ctx, placed = fake.ctx(workspace, classes, area)
            fake.provider.recalculate(ctx)
            return placed
        end

        function fake.message(workspace, classes, area, active, msg)
            fake.active = { class = active, workspace = { name = workspace } }
            local ctx = fake.ctx(workspace, classes, area)
            return fake.provider.layout_msg(ctx, msg)
        end
    "#;

    const WORKSPACE: &str = "special:rex-1-1";
    const AREA: Rect = Rect {
        x: 0.0,
        y: 0.0,
        w: 1280.0,
        h: 800.0,
    };
    /// Less than a pixel: float noise, not a real overlap.
    const NOISE: f64 = 1.0;

    #[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
    struct Rect {
        x: f64,
        y: f64,
        w: f64,
        h: f64,
    }

    impl Rect {
        /// Without float noise, such as 384.00000000000006.
        fn rounded(self) -> Self {
            let round = |v: f64| (v * 1e6).round() / 1e6;
            Rect {
                x: round(self.x),
                y: round(self.y),
                w: round(self.w),
                h: round(self.h),
            }
        }

        fn area(&self) -> f64 {
            self.w * self.h
        }

        fn overlap(&self, other: &Rect) -> f64 {
            let w = (self.x + self.w).min(other.x + other.w) - self.x.max(other.x);
            let h = (self.y + self.h).min(other.y + other.h) - self.y.max(other.y);
            w.max(0.0) * h.max(0.0)
        }
    }

    struct Hyprland {
        lua: Lua,
    }

    impl Hyprland {
        fn new() -> Self {
            let lua = Lua::new();
            lua.load(FAKE_HL).exec().unwrap();
            lua.load(SCRIPT).exec().unwrap();
            Self { lua }
        }

        fn run(&self, code: &str) {
            self.lua.load(code).exec().unwrap();
        }

        fn set(&self, tree: &Tree) {
            self.run(&set(WORKSPACE, Some(tree)));
        }

        fn show(&self, workspace: &str) {
            self.run(&format!(
                "fake.shown = {{ name = {} }}",
                lua_string(workspace)
            ));
        }

        /// Run the layout over windows of `blocks`, in that order; each block's box.
        fn arrange(&self, blocks: &[&str]) -> BTreeMap<String, Rect> {
            let classes: Vec<String> = blocks.iter().map(|b| block_class(b)).collect();
            let recalculate: mlua::Function = self.lua.load("fake.recalculate").eval().unwrap();
            let area = self.lua.to_value(&AREA).unwrap();
            let placed: mlua::Value = recalculate.call((WORKSPACE, classes, area)).unwrap();
            let placed: BTreeMap<String, Rect> = self.lua.from_value(placed).unwrap();
            placed
                .into_iter()
                .map(|(class, rect)| (class_block(&class).unwrap_or(class), rect.rounded()))
                .collect()
        }

        /// Send a layout message with `active` focused; the layout's answer.
        fn message(&self, blocks: &[&str], active: &str, msg: &str) -> mlua::Value {
            let classes: Vec<String> = blocks.iter().map(|b| block_class(b)).collect();
            let message: mlua::Function = self.lua.load("fake.message").eval().unwrap();
            let area = self.lua.to_value(&AREA).unwrap();
            message
                .call((WORKSPACE, classes, area, block_class(active), msg))
                .unwrap()
        }

        fn events(&self) -> Vec<String> {
            self.lua.load("fake.events").eval::<Vec<String>>().unwrap()
        }

        fn messages(&self) -> Vec<String> {
            self.lua
                .load("fake.messages")
                .eval::<Vec<String>>()
                .unwrap()
        }

        /// Hold the drag button at (x, y), move through `path`, and let go.
        fn drag(&self, at: (f64, f64), path: &[(f64, f64)]) {
            self.run(&format!("fake.cursor = {{ x = {}, y = {} }}", at.0, at.1));
            self.run("rextile.drag_start()");
            for (x, y) in path {
                self.run(&format!(
                    "fake.cursor = {{ x = {x}, y = {y} }}; if fake.timer and fake.timer.enabled then fake.timer.callback() end"
                ));
            }
            self.run("rextile.drag_end()");
        }

        fn timer_running(&self) -> bool {
            self.lua
                .load("fake.timer ~= nil and fake.timer.enabled")
                .eval()
                .unwrap()
        }

        fn rules(&self) -> usize {
            self.lua.load("#fake.rules").eval::<usize>().unwrap()
        }

        fn intents(&self) -> Vec<Intent> {
            self.events()
                .iter()
                .map(|e| Intent::parse(e).unwrap_or_else(|| panic!("unparsed: {e}")))
                .collect()
        }
    }

    fn leaf(name: &str) -> Tree {
        Tree::Leaf(format!("block:{name}"))
    }

    fn split(direction: Direction, ratio: f64, before: Tree, after: Tree) -> Tree {
        Tree::Split(Box::new(Split {
            direction,
            ratio,
            before,
            after,
        }))
    }

    /// One pane on the left at 30%, two stacked on the right.
    fn mirrored() -> Tree {
        split(
            Direction::Horizontal,
            0.3,
            leaf("a"),
            split(Direction::Vertical, 0.5, leaf("b"), leaf("c")),
        )
    }

    fn blocks(tree: &Tree) -> Vec<String> {
        tree.leaves().into_iter().map(str::to_string).collect()
    }

    /// A tree of distinct blocks, up to `depth` splits deep.
    fn draw_tree(tc: &hegel::TestCase, depth: usize, next: &mut usize) -> Tree {
        if depth == 0 || tc.draw(gs::booleans()) {
            *next += 1;
            return leaf(&next.to_string());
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

    fn assert_tiles(placed: &BTreeMap<String, Rect>) {
        let total: f64 = placed.values().map(Rect::area).sum();
        assert!((total - AREA.area()).abs() < NOISE, "covers {total}");
        let rects: Vec<_> = placed.iter().collect();
        for (i, (a, ra)) in rects.iter().enumerate() {
            for (b, rb) in &rects[i + 1..] {
                assert!(ra.overlap(rb) < NOISE, "{a} overlaps {b}: {ra:?} {rb:?}");
            }
        }
    }

    #[test]
    fn places_each_block_where_the_tree_puts_it() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());

        let placed = hypr.arrange(&["block:c", "block:a", "block:b"]);

        let rect = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(placed["block:a"], rect(0.0, 0.0, 384.0, 800.0));
        assert_eq!(placed["block:b"], rect(384.0, 0.0, 896.0, 400.0));
        assert_eq!(placed["block:c"], rect(384.0, 400.0, 896.0, 400.0));
    }

    /// Whatever the tree and whichever of its windows are open, the open ones tile the area.
    #[hegel::test]
    fn open_windows_tile_the_area(tc: hegel::TestCase) {
        let tree = draw_tree(&tc, DEPTH, &mut 0);
        let all = blocks(&tree);
        let open: Vec<String> = all
            .iter()
            .filter(|_| tc.draw(gs::booleans()))
            .cloned()
            .collect();
        let strays = tc.draw(gs::integers::<usize>().max_value(2));
        let mut windows: Vec<String> = open.clone();
        windows.extend((0..strays).map(|n| format!("block:stray{n}")));
        tc.assume(!windows.is_empty());

        let hypr = Hyprland::new();
        hypr.set(&tree);
        let refs: Vec<&str> = windows.iter().map(String::as_str).collect();
        let placed = hypr.arrange(&refs);

        assert_eq!(placed.keys().cloned().collect::<Vec<_>>(), {
            let mut sorted = windows.clone();
            sorted.sort();
            sorted
        });
        assert_tiles(&placed);
    }

    #[test]
    fn a_closed_block_leaves_its_space_to_its_sibling() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());

        let placed = hypr.arrange(&["block:a", "block:b"]);

        assert_eq!(placed["block:b"].h, 800.0);
        assert_eq!(placed["block:b"].w, 896.0);
    }

    #[test]
    fn sets_the_rule_once_and_refreshes_a_shown_tab() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());
        assert!(hypr.messages().is_empty(), "hidden: no refresh");

        hypr.show(WORKSPACE);
        hypr.set(&mirrored());

        assert_eq!(hypr.rules(), 1);
        assert_eq!(hypr.messages(), vec!["refresh"]);
    }

    /// Hyprland switches a workspace's layout after the call that sets its rule, so a refresh in
    /// that call would reach the old layout, which refuses it.
    #[test]
    fn a_newly_ruled_tab_is_not_refreshed() {
        let hypr = Hyprland::new();
        hypr.show(WORKSPACE);

        hypr.set(&mirrored());

        assert!(hypr.messages().is_empty(), "{:?}", hypr.messages());
    }

    #[test]
    fn loading_again_keeps_the_trees_and_registers_once() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());

        hypr.run(SCRIPT);

        let placed = hypr.arrange(&["block:a", "block:b", "block:c"]);
        assert_eq!(placed["block:a"].w, 384.0);
    }

    #[test]
    fn a_native_swap_asks_rex_to_swap() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());
        hypr.arrange(&["block:a", "block:b", "block:c"]);

        hypr.arrange(&["block:b", "block:a", "block:c"]);

        assert_eq!(
            hypr.intents(),
            vec![Intent::Swap {
                block: "block:b".into(),
                other: "block:a".into()
            }]
        );
    }

    #[test]
    fn opening_and_closing_windows_is_no_swap() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());
        hypr.arrange(&["block:a", "block:b"]);
        hypr.arrange(&["block:a", "block:b", "block:c"]);
        hypr.arrange(&["block:a", "block:c"]);

        assert!(hypr.events().is_empty());
    }

    #[test]
    fn resize_grows_the_focused_window_toward_a_side() {
        let all = ["block:a", "block:b", "block:c"];
        let hypr = Hyprland::new();
        hypr.set(&mirrored());

        hypr.message(&all, "block:a", "resize r 0.1");
        hypr.message(&all, "block:c", "resize u 0.2");

        assert_eq!(
            hypr.intents(),
            vec![
                Intent::Resize {
                    direction: Direction::Horizontal,
                    before: "block:a".into(),
                    after: "block:b".into(),
                    ratio: 0.4,
                },
                Intent::Resize {
                    direction: Direction::Vertical,
                    before: "block:b".into(),
                    after: "block:c".into(),
                    ratio: 0.3,
                },
            ]
        );
        // Shown at once, before Rex answers.
        assert_eq!(hypr.arrange(&all)["block:a"].w, 512.0);
    }

    #[test]
    fn resize_past_the_edge_does_nothing() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());

        hypr.message(
            &["block:a", "block:b", "block:c"],
            "block:a",
            "resize l 0.1",
        );

        assert!(hypr.events().is_empty());
    }

    #[test]
    fn resize_stops_short_of_closing_a_side() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());

        hypr.message(
            &["block:a", "block:b", "block:c"],
            "block:b",
            "resize l 0.9",
        );

        let [Intent::Resize { ratio, .. }] = hypr.intents()[..] else {
            panic!("{:?}", hypr.intents());
        };
        assert!(ratio > 0.0 && ratio < 0.3, "{ratio}");
    }

    #[test]
    fn move_and_swap_go_to_the_neighbour_on_that_side() {
        let all = ["block:a", "block:b", "block:c"];
        let hypr = Hyprland::new();
        hypr.set(&mirrored());
        hypr.arrange(&all);

        hypr.message(&all, "block:c", "move l");
        hypr.message(&all, "block:b", "swap d");
        hypr.message(&all, "block:a", "swap l");

        assert_eq!(
            hypr.intents(),
            vec![
                Intent::Move {
                    block: "block:c".into(),
                    anchor: "block:a".into(),
                    direction: Direction::Horizontal,
                    half: Half::After,
                },
                Intent::Swap {
                    block: "block:b".into(),
                    other: "block:c".into(),
                },
            ]
        );
    }

    #[test]
    fn dragging_near_a_border_moves_it_and_tells_rex_once() {
        let all = ["block:a", "block:b", "block:c"];
        let hypr = Hyprland::new();
        hypr.set(&mirrored());
        hypr.show(WORKSPACE);
        hypr.arrange(&all);

        // In c, nearer the border with a (x 384) than with b (y 400).
        hypr.drag((390.0, 600.0), &[(500.0, 600.0), (640.0, 610.0)]);

        assert_eq!(hypr.arrange(&all)["block:a"].w, 640.0);
        assert_eq!(
            hypr.intents(),
            vec![Intent::Resize {
                direction: Direction::Horizontal,
                before: "block:a".into(),
                after: "block:b".into(),
                ratio: 0.5,
            }]
        );
        assert!(!hypr.timer_running());
        // Refreshed as it moved, for the border to follow the cursor.
        assert!(hypr.messages().iter().filter(|m| *m == "refresh").count() >= 2);
    }

    #[test]
    fn dragging_a_nested_border_moves_only_that_border() {
        let all = ["block:a", "block:b", "block:c"];
        let hypr = Hyprland::new();
        hypr.set(&mirrored());
        hypr.show(WORKSPACE);
        hypr.arrange(&all);

        hypr.drag((900.0, 395.0), &[(900.0, 200.0)]);

        let placed = hypr.arrange(&all);
        assert_eq!(placed["block:a"].w, 384.0);
        assert_eq!(placed["block:b"].h, 200.0);
    }

    #[test]
    fn a_drag_outside_our_tabs_does_nothing() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());
        hypr.show("special:other");

        hypr.drag((390.0, 600.0), &[(640.0, 600.0)]);

        assert!(hypr.events().is_empty());
        assert!(!hypr.timer_running());
    }

    /// Wherever the drag starts and goes, the windows still tile and Rex hears one valid ratio.
    #[hegel::test]
    fn drags_keep_the_windows_tiled(tc: hegel::TestCase) {
        let tree = draw_tree(&tc, DEPTH, &mut 0);
        let all = blocks(&tree);
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        let hypr = Hyprland::new();
        hypr.set(&tree);
        hypr.show(WORKSPACE);
        hypr.arrange(&refs);

        let point = |tc: &hegel::TestCase| {
            (
                tc.draw(gs::integers::<u16>().max_value(1279)) as f64,
                tc.draw(gs::integers::<u16>().max_value(799)) as f64,
            )
        };
        let start = point(&tc);
        let path: Vec<(f64, f64)> = (0..tc.draw(gs::integers::<usize>().max_value(3)))
            .map(|_| point(&tc))
            .collect();
        hypr.drag(start, &path);

        assert_tiles(&hypr.arrange(&refs));
        let intents = hypr.intents();
        assert!(intents.len() <= 1, "{intents:?}");
        for intent in intents {
            let Intent::Resize { ratio, .. } = intent else {
                panic!("{intent:?}");
            };
            assert!(ratio > 0.0 && ratio < 1.0, "{ratio}");
        }
    }

    #[test]
    fn rejects_unknown_messages() {
        let hypr = Hyprland::new();
        hypr.set(&mirrored());

        let answer = hypr.message(&["block:a"], "block:a", "togglesplit");

        assert!(answer.is_string(), "{answer:?}");
    }

    /// Whatever is focused and asked, every event names blocks of the tree and parses.
    #[hegel::test]
    fn messages_only_name_blocks_in_the_tree(tc: hegel::TestCase) {
        let tree = draw_tree(&tc, DEPTH, &mut 0);
        let all = blocks(&tree);
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        let hypr = Hyprland::new();
        hypr.set(&tree);
        hypr.arrange(&refs);

        for _ in 0..3 {
            let active = tc.draw(gs::sampled_from(all.clone()));
            let verb = tc.draw(gs::sampled_from(vec!["resize", "move", "swap"]));
            let side = tc.draw(gs::sampled_from(vec!["l", "r", "u", "d"]));
            let amount = tc.draw(gs::sampled_from(vec!["", " 0.1", " 0.5"]));
            hypr.message(&refs, &active, &format!("{verb} {side}{amount}"));
        }

        for intent in hypr.intents() {
            for block in intent.blocks() {
                assert!(all.iter().any(|b| b == block), "{block} in {intent:?}");
            }
            if let Intent::Resize { ratio, .. } = intent {
                assert!(ratio > 0.0 && ratio < 1.0, "{ratio}");
            }
        }
    }

    #[test]
    fn rex_requests() {
        let resize = Intent::Resize {
            direction: Direction::Vertical,
            before: "block:b".into(),
            after: "block:c".into(),
            ratio: 0.25,
        };
        assert_eq!(
            resize.request("session:s"),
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
            moved.request("session:s"),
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
            swap.request("session:s"),
            (
                "session.swap_blocks",
                json!({"session_id": "session:s", "block_id": "block:a", "other_block_id": "block:b"})
            )
        );
    }

    #[test]
    fn ignores_other_custom_events() {
        assert_eq!(Intent::parse("someone>>else"), None);
        assert_eq!(Intent::parse("rextile>>swap dev.rextile.ba"), None);
        assert_eq!(Intent::parse("rextile>>swap foot dev.rextile.ba"), None);
    }
}
