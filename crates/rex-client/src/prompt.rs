//! What a Rex action asks the user with `rex.ui`, and what it takes for an answer.

use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Prompt {
    pub title: String,
    /// Shown while the text is empty.
    #[serde(default)]
    pub placeholder: String,
    /// What the text starts as.
    #[serde(default)]
    pub value: String,
    /// The words for submitting.
    pub confirm: Option<String>,
    #[serde(flatten)]
    pub kind: Kind,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Kind {
    /// A line of text.
    Input,
    /// One of some items, or several.
    Pick(Pick),
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Pick {
    /// Any number of items may be picked, also none.
    #[serde(default)]
    pub multiple: bool,
    /// Text may be typed instead of picking an item.
    #[serde(default)]
    pub allow_other: bool,
    pub items: Option<Vec<Item>>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(default)]
    pub subtitle: String,
    /// Short, for the far end of the row.
    #[serde(default)]
    pub detail: String,
    /// Picked to begin with, where several may be.
    #[serde(default)]
    pub selected: bool,
}

/// Reads as the `result` that Rex takes.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Answer {
    Text(String),
    /// The IDs of the items picked, in the order Rex gave them.
    Ids(Vec<String>),
}
