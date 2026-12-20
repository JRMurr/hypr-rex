//! What programs in terminal blocks report about themselves: OSC 7501 status records and the
//! terminal title.

use std::collections::BTreeMap;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

use crate::model::TERMINAL_CREATOR;

/// What a program says it is doing, least urgent first.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    Idle,
    Done,
    Working,
    Error,
    Blocked,
}

/// What a blocked program waits for, least urgent first.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Question,
    Permission,
    /// A password or other credential.
    Auth,
}

/// A value, or its default if this client doesn't know it: a newer server raises no alarm.
fn known<'de, T, D>(deserializer: D) -> Result<T, D::Error>
where
    T: DeserializeOwned + Default,
    D: Deserializer<'de>,
{
    let value = Value::deserialize(deserializer)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

/// One program's report, as Rex holds it.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Record {
    /// Parents before children, as in `build/test`. Empty for the root record.
    #[serde(default)]
    pub id: String,
    #[serde(deserialize_with = "known")]
    pub state: State,
    #[serde(default, deserialize_with = "known")]
    pub kind: Option<Kind>,
    #[serde(rename(deserialize = "effective_app"))]
    pub app: Option<String>,
    pub title: Option<String>,
    pub msg: Option<String>,
    pub progress: Option<u8>,
    /// RFC 3339, by the server's clock.
    pub updated_at: String,
}

/// The most urgent of some records.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd, Serialize)]
pub struct Status {
    pub state: State,
    pub kind: Option<Kind>,
}

impl Status {
    /// The most urgent record's status; idle without records.
    pub fn of<'a>(records: impl IntoIterator<Item = &'a Record>) -> Self {
        records
            .into_iter()
            .map(|record| Status {
                state: record.state,
                kind: record.kind.filter(|_| record.state == State::Blocked),
            })
            .max()
            .unwrap_or_default()
    }
}

/// What a block's programs last reported.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reports {
    pub title: String,
    /// By record ID.
    pub records: BTreeMap<String, Record>,
}

impl Reports {
    /// From the results of the terminal's `title` and `program_status` methods.
    pub fn read(title: &Value, status: &Value) -> Self {
        let records = status["records"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|record| Record::deserialize(record).ok())
            .map(|record| (record.id.clone(), record))
            .collect();
        Reports {
            title: title["title"].as_str().unwrap_or_default().to_string(),
            records,
        }
    }

    pub fn apply(&mut self, report: Report) {
        match report {
            Report::Title(title) => self.title = title,
            Report::Changed(record) => {
                self.records.insert(record.id.clone(), record);
            }
            Report::Removed(ids) => self.records.retain(|id, _| !ids.contains(id)),
        }
    }
}

/// A change to a block's reports.
#[derive(Debug, PartialEq)]
pub enum Report {
    Title(String),
    /// Replaces the record with the same ID.
    Changed(Record),
    Removed(Vec<String>),
}

impl Report {
    /// The block a `block_event`'s payload is about and what changed, if a terminal reported.
    pub fn parse(event: &Value) -> Option<(&str, Self)> {
        if event["creator_name"] != TERMINAL_CREATOR {
            return None;
        }
        let payload = &event["payload"];
        let report = match event["name"].as_str()? {
            "title_changed" => Report::Title(payload["title"].as_str()?.to_string()),
            "program_status_changed" => {
                Report::Changed(Record::deserialize(&payload["record"]).ok()?)
            }
            "program_status_removed" => Report::Removed(Vec::deserialize(&payload["ids"]).ok()?),
            _ => return None,
        };
        Some((event["block_id"].as_str()?, report))
    }
}

#[cfg(test)]
mod tests {
    use hegel::generators::{sampled_from, vecs};
    use serde_json::json;

    use super::*;

    const STATES: [State; 5] = [
        State::Idle,
        State::Done,
        State::Working,
        State::Error,
        State::Blocked,
    ];
    const KINDS: [Option<Kind>; 4] = [
        None,
        Some(Kind::Question),
        Some(Kind::Permission),
        Some(Kind::Auth),
    ];

    fn draw_records(tc: &hegel::TestCase) -> Vec<Record> {
        let picks: Vec<usize> = tc.draw(vecs(sampled_from(
            (0..STATES.len() * KINDS.len()).collect::<Vec<_>>(),
        )));
        picks
            .into_iter()
            .map(|pick| Record {
                state: STATES[pick % STATES.len()],
                kind: KINDS[pick / STATES.len()],
                ..Record::default()
            })
            .collect()
    }

    #[hegel::test]
    fn status_is_the_most_urgent_state(tc: hegel::TestCase) {
        let records = draw_records(&tc);
        let status = Status::of(&records);

        assert!(records.iter().all(|r| r.state <= status.state));
        assert!(
            records.iter().any(|r| r.state == status.state)
                || records.is_empty() && status.state == State::Idle
        );
    }

    #[hegel::test]
    fn status_ignores_order(tc: hegel::TestCase) {
        let mut records = draw_records(&tc);
        let status = Status::of(&records);
        records.reverse();
        assert_eq!(Status::of(&records), status);
    }

    #[hegel::test]
    fn only_a_blocked_status_has_a_kind(tc: hegel::TestCase) {
        let status = Status::of(&draw_records(&tc));
        assert!(status.kind.is_none() || status.state == State::Blocked);
    }

    /// A `block_event` payload, shaped as Rex sends it.
    fn event(name: &str, payload: Value) -> Value {
        json!({"block_id": "block:1", "creator_name": TERMINAL_CREATOR, "name": name, "payload": payload})
    }

    fn apply(reports: &mut Reports, event: &Value) {
        let (block, report) = Report::parse(event).unwrap();
        assert_eq!(block, "block:1");
        reports.apply(report);
    }

    #[test]
    fn events_replace_and_remove_records() {
        let status = json!({"records": [
            {"state": "working", "effective_app": "claude-code", "updated_at": "2026-12-20T00:41:39-05:00"},
            {"id": "build/test", "state": "blocked", "kind": "auth", "updated_at": "2026-12-20T00:41:39-05:00"},
        ]});
        let mut reports = Reports::read(&json!({"title": "fish"}), &status);
        assert_eq!(
            Status::of(reports.records.values()),
            Status {
                state: State::Blocked,
                kind: Some(Kind::Auth)
            }
        );

        apply(
            &mut reports,
            &event(
                "program_status_removed",
                json!({"ids": ["build/test"], "reason": "clear"}),
            ),
        );
        assert_eq!(Status::of(reports.records.values()).state, State::Working);

        // The root record has no ID of its own.
        let done = json!({"state": "done", "updated_at": "2026-12-20T00:42:00-05:00"});
        apply(
            &mut reports,
            &event(
                "program_status_changed",
                json!({"id": "", "record": done, "reason": "report"}),
            ),
        );
        assert_eq!(reports.records.len(), 1);
        assert_eq!(reports.records[""].state, State::Done);
        assert_eq!(reports.records[""].app, None);

        apply(
            &mut reports,
            &event("title_changed", json!({"title": "vim"})),
        );
        assert_eq!(reports.title, "vim");

        apply(
            &mut reports,
            &event(
                "program_status_removed",
                json!({"ids": [""], "reason": "prompt"}),
            ),
        );
        assert_eq!(Status::of(reports.records.values()), Status::default());
    }

    #[test]
    fn states_and_kinds_from_a_newer_server_are_tolerated() {
        let status = json!({"records": [
            {"state": "dreaming", "updated_at": "t"},
            {"id": "a", "state": "blocked", "kind": "coffee", "updated_at": "t"},
        ]});
        let reports = Reports::read(&Value::Null, &status);
        assert_eq!(reports.records[""].state, State::Idle);
        assert_eq!(reports.records["a"].state, State::Blocked);
        assert_eq!(reports.records["a"].kind, None);
    }

    #[test]
    fn other_events_are_no_report() {
        assert_eq!(Report::parse(&event("bell", json!({}))), None);

        let mut other = event("title_changed", json!({"title": "x"}));
        other["creator_name"] = json!("com.example.browser");
        assert_eq!(Report::parse(&other), None);
    }
}
