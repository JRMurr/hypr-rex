//! A session as Rex keeps it, and what Rex does to it when asked: the requests rextile makes,
//! refused where Rex refuses them. A test holds it against the real one. It knows no focus, which
//! brings a minimized layer back in Rex.

use serde_json::{Value, json};

const HORIZONTAL: &str = "horizontal";
const BEFORE: &str = "before";
const BAD_REQUEST: &str = "bad_request";
const NOT_FOUND: &str = "not_found";
const SESSION_NOT_FOUND: &str = "session_not_found";
const TERMINAL: &str = "com.superlogical.terminal";

/// A refusal's error code.
type Refusal = &'static str;

/// One session.
#[derive(Clone, Debug)]
pub struct Model {
    pub session: String,
    pub windows: Vec<Window>,
    revision: u64,
    /// Numbers the layers made here.
    layers: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Window {
    pub id: String,
    pub tiled: Option<Node>,
    /// From back to front.
    pub layers: Vec<Layer>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layer {
    pub id: String,
    pub bounds: [f64; 4],
    pub tree: Node,
    pub minimized: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    Block(String),
    Split(Box<Split>),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Split {
    pub direction: String,
    pub ratio: f64,
    pub before: Node,
    pub after: Node,
}

impl Node {
    pub fn blocks(&self) -> Vec<&str> {
        match self {
            Self::Block(block) => vec![block],
            Self::Split(split) => [split.before.blocks(), split.after.blocks()].concat(),
        }
    }

    fn holds(&self, block: &str) -> bool {
        self.blocks().contains(&block)
    }

    /// What is left without `block`: its neighbour takes its space.
    fn without(self, block: &str) -> Option<Self> {
        match self {
            Self::Block(own) => (own != block).then_some(Self::Block(own)),
            Self::Split(split) => {
                let split = *split;
                match (split.before.without(block), split.after.without(block)) {
                    (Some(before), Some(after)) => Some(Self::Split(Box::new(Split {
                        before,
                        after,
                        ..split
                    }))),
                    (before, after) => before.or(after),
                }
            }
        }
    }

    /// Replace each block by what `with` makes of it.
    fn map(self, with: &impl Fn(String) -> Self) -> Self {
        match self {
            Self::Block(block) => with(block),
            Self::Split(split) => Self::Split(Box::new(Split {
                before: split.before.map(with),
                after: split.after.map(with),
                ..*split
            })),
        }
    }

    /// The innermost split of `direction` with `before` and `after` on its two sides.
    fn border(&mut self, direction: &str, before: &str, after: &str) -> Option<&mut Split> {
        let Self::Split(split) = self else {
            return None;
        };
        let within = |side: &Node| side.holds(before) && side.holds(after);
        if within(&split.before) {
            return split.before.border(direction, before, after);
        }
        if within(&split.after) {
            return split.after.border(direction, before, after);
        }
        let theirs = split.before.holds(before) && split.after.holds(after);
        (theirs && split.direction == direction).then_some(split)
    }

    /// As a view has it, filling `rect`.
    fn json(&self, rect: [f64; 4]) -> Value {
        let split = match self {
            Self::Block(block) => return json!({"rect": rect, "block_id": block}),
            Self::Split(split) => split,
        };
        let [x, y, width, height] = rect;
        let (left, up) = (width * split.ratio, height * split.ratio);
        let (before, after) = match split.direction == HORIZONTAL {
            true => ([x, y, left, height], [x + left, y, width - left, height]),
            false => ([x, y, width, up], [x, y + up, width, height - up]),
        };
        json!({"rect": rect, "split": {
            "direction": split.direction, "ratio": split.ratio,
            "before": split.before.json(before), "after": split.after.json(after),
        }})
    }

    fn of(view: &Value) -> Option<Self> {
        if let Some(block) = view["block_id"].as_str() {
            return Some(Self::Block(block.into()));
        }
        let split = &view["split"];
        Some(Self::Split(Box::new(Split {
            direction: split["direction"].as_str()?.into(),
            ratio: split["ratio"].as_f64()?,
            before: Self::of(&split["before"])?,
            after: Self::of(&split["after"])?,
        })))
    }
}

impl Model {
    /// The session that a `session.view` gave.
    pub fn of(view: &Value) -> Self {
        let text = |value: &Value| value.as_str().expect("a string").to_string();
        let layers = |window: &Value| window["layers"].as_array().expect("layers").clone();
        let windows = view["windows"].as_array().expect("windows").iter();
        let windows = windows.map(|window| {
            let layers = layers(window);
            let (tiled, floating): (Vec<_>, Vec<_>) =
                layers.iter().partition(|layer| layer["kind"] == "tiled");
            Window {
                id: text(&window["window_id"]),
                tiled: tiled.first().and_then(|layer| Node::of(&layer["layout"])),
                layers: floating
                    .into_iter()
                    .map(|layer| Layer {
                        id: text(&layer["layer_id"]),
                        bounds: bounds(&layer["layout"]["rect"]).expect("bounds"),
                        tree: Node::of(&layer["layout"]).expect("a layout"),
                        minimized: layer["state"] == "minimized",
                    })
                    .collect(),
            }
        });
        Self {
            session: text(&view["session_id"]),
            windows: windows.collect(),
            revision: view["revision"].as_u64().unwrap_or(1),
            layers: 0,
        }
    }

    /// Answer a request about the session, as Rex would.
    pub fn call(&mut self, method: &str, args: &Value) -> Result<Value, Refusal> {
        if args["session_id"] != self.session.as_str() {
            return Err(SESSION_NOT_FOUND);
        }
        let block = |key: &str| args[key].as_str().unwrap_or("").to_string();
        match method {
            "session.view" => return Ok(self.view()),
            "session.move_block" => self.move_block(
                &block("block_id"),
                &block("anchor_block_id"),
                args["direction"].as_str().unwrap_or(HORIZONTAL),
                args["side"].as_str() == Some(BEFORE),
                // Rex takes 0 for none.
                args["ratio"].as_f64().filter(|r| *r != 0.0).unwrap_or(0.5),
            )?,
            "session.swap_blocks" => self.swap(&block("block_id"), &block("other_block_id"))?,
            "session.resize_pane" => self.resize_pane(args)?,
            "session.float_block" => self.float_block(&block("block_id"), &args["bounds"])?,
            "session.resize_layer" => {
                let bounds = bounds(&args["bounds"])?;
                self.layer(args)?.bounds = bounds;
            }
            "session.raise_layer" => self.raise(args)?,
            "session.set_layer_state" => {
                let minimize = args["state"] == "minimized";
                let front = args["focus"] == true || args["raise"] == true;
                if minimize && front {
                    return Err(BAD_REQUEST);
                }
                let layer = self.layer(args)?.id.clone();
                if minimize && self.is_last_shown(&layer) {
                    return Err(BAD_REQUEST);
                }
                self.layer(args)?.minimized = minimize;
                if front {
                    self.raise(args)?;
                }
            }
            _ => return Err("method_not_found"),
        }
        self.revision += 1;
        Ok(json!({"revision": self.revision}))
    }

    /// What Rex tells its clients after a change.
    pub fn changed(&self) -> Value {
        json!({"type": "session_event", "payload": {
            "session_id": self.session,
            "event": {"type": "session_view_changed", "payload": {"revision": self.revision}},
        }})
    }

    pub fn view(&self) -> Value {
        let info = |node: &Node| -> Vec<Value> {
            let named =
                |block| json!({"block_id": block, "label": "shell", "creator_name": TERMINAL});
            node.blocks().into_iter().map(named).collect()
        };
        let windows = self.windows.iter().map(|window| {
            let tiled = window.tiled.as_ref();
            let mut layers = vec![json!({
                "kind": "tiled", "layer_id": format!("{}-tiled", window.id),
                "layout": tiled.map(|tree| tree.json([0.0, 0.0, 1.0, 1.0])),
                "blocks": tiled.map(info).unwrap_or_default(),
            })];
            layers.extend(window.layers.iter().map(|layer| {
                let state = layer.minimized.then_some("minimized");
                json!({
                    "kind": "floating", "layer_id": layer.id, "state": state,
                    "layout": layer.tree.json(layer.bounds), "blocks": info(&layer.tree),
                })
            }));
            json!({"window_id": window.id, "label": "tab", "layers": layers})
        });
        json!({
            "session_id": self.session, "label": "work", "revision": self.revision,
            "active_window_id": self.windows.first().map(|w| &w.id),
            "windows": windows.collect::<Vec<_>>(),
        })
    }

    fn layer(&mut self, args: &Value) -> Result<&mut Layer, Refusal> {
        let mut layers = self.windows.iter_mut().flat_map(|w| &mut w.layers);
        layers
            .find(|l| args["layer_id"] == l.id.as_str())
            .ok_or(NOT_FOUND)
    }

    fn raise(&mut self, args: &Value) -> Result<(), Refusal> {
        for window in &mut self.windows {
            let at = window
                .layers
                .iter()
                .position(|l| args["layer_id"] == l.id.as_str());
            if let Some(at) = at {
                let layer = window.layers.remove(at);
                window.layers.push(layer);
                return Ok(());
            }
        }
        Err(NOT_FOUND)
    }

    /// Whether a tab shows this layer and nothing else.
    fn is_last_shown(&self, layer: &str) -> bool {
        self.windows.iter().any(|window| {
            let mut shown = window.layers.iter().filter(|l| !l.minimized);
            let one = shown.next().is_some_and(|l| l.id == layer);
            window.tiled.is_none() && one && shown.next().is_none()
        })
    }

    fn trees(&mut self) -> impl Iterator<Item = &mut Node> {
        self.windows.iter_mut().flat_map(|window| {
            let layers = window.layers.iter_mut().map(|layer| &mut layer.tree);
            window.tiled.iter_mut().chain(layers)
        })
    }

    fn holds(&mut self, block: &str) -> Result<(), Refusal> {
        let held = self.trees().any(|tree| tree.holds(block));
        held.then_some(()).ok_or(NOT_FOUND)
    }

    /// Take a block out. A layer that empties goes, and so does a window.
    fn take(&mut self, block: &str) {
        for window in &mut self.windows {
            window.tiled = window.tiled.take().and_then(|tree| tree.without(block));
            let layers = std::mem::take(&mut window.layers).into_iter();
            let left = layers.filter_map(|layer| {
                let tree = layer.tree.without(block)?;
                Some(Layer { tree, ..layer })
            });
            window.layers = left.collect();
        }
        self.windows
            .retain(|window| window.tiled.is_some() || !window.layers.is_empty());
    }

    fn put(&mut self, with: impl Fn(String) -> Node) {
        for tree in self.trees() {
            let old = std::mem::replace(tree, Node::Block(String::new()));
            *tree = old.map(&with);
        }
    }

    fn move_block(
        &mut self,
        block: &str,
        anchor: &str,
        direction: &str,
        before: bool,
        ratio: f64,
    ) -> Result<(), Refusal> {
        if block == anchor || !(ratio > 0.0 && ratio < 1.0) {
            return Err(BAD_REQUEST);
        }
        self.holds(block)?;
        self.holds(anchor)?;

        self.take(block);
        self.put(|own| {
            if own != anchor {
                return Node::Block(own);
            }
            let (moved, own) = (Node::Block(block.into()), Node::Block(own));
            let (before, after) = if before { (moved, own) } else { (own, moved) };
            Node::Split(Box::new(Split {
                direction: direction.into(),
                ratio,
                before,
                after,
            }))
        });
        self.show_some();
        Ok(())
    }

    /// Bring back the rearmost layer of a tab that shows nothing.
    fn show_some(&mut self) {
        for window in &mut self.windows {
            if window.tiled.is_some() || window.layers.iter().any(|l| !l.minimized) {
                continue;
            }
            window.layers[0].minimized = false;
        }
    }

    fn swap(&mut self, block: &str, other: &str) -> Result<(), Refusal> {
        if block == other {
            return Err(BAD_REQUEST);
        }
        self.holds(block)?;
        self.holds(other)?;
        self.put(|own| {
            Node::Block(match own {
                _ if own == block => other.into(),
                _ if own == other => block.into(),
                _ => own,
            })
        });
        Ok(())
    }

    fn resize_pane(&mut self, args: &Value) -> Result<(), Refusal> {
        let text = |key: &str| args[key].as_str().unwrap_or("");
        let ratio = args["ratio"].as_f64().unwrap_or(0.0);
        if !(ratio > 0.0 && ratio < 1.0) {
            return Err(BAD_REQUEST);
        }
        let (before, after) = (text("before_block_id"), text("after_block_id"));
        if before == after {
            return Err(BAD_REQUEST);
        }
        self.holds(before)?;
        self.holds(after)?;
        let border = self
            .trees()
            .find_map(|tree| tree.border(text("direction"), before, after));
        border.ok_or(BAD_REQUEST)?.ratio = ratio;
        Ok(())
    }

    fn float_block(&mut self, block: &str, at: &Value) -> Result<(), Refusal> {
        let bounds = bounds(at)?;
        self.holds(block)?;
        let tiled = |window: &Window| window.tiled.as_ref().is_some_and(|tree| tree.holds(block));
        let window = self.windows.iter().position(tiled).ok_or(BAD_REQUEST)?;

        self.layers += 1;
        let window = &mut self.windows[window];
        window.tiled = window.tiled.take().and_then(|tree| tree.without(block));
        window.layers.push(Layer {
            id: format!("layer:made-{}", self.layers),
            bounds,
            tree: Node::Block(block.into()),
            minimized: false,
        });
        Ok(())
    }
}

/// Bounds that Rex takes: some of the tab, and none of it outside.
fn bounds(value: &Value) -> Result<[f64; 4], Refusal> {
    let read: Option<Vec<f64>> = value
        .as_array()
        .and_then(|all| all.iter().map(Value::as_f64).collect());
    let [x, y, width, height] = read
        .and_then(|all| all.try_into().ok())
        .ok_or(BAD_REQUEST)?;
    let fits = x >= 0.0 && y >= 0.0 && x + width <= 1.0 && y + height <= 1.0;
    match fits && width > 0.0 && height > 0.0 {
        true => Ok([x, y, width, height]),
        false => Err(BAD_REQUEST),
    }
}
