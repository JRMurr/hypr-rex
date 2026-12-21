//! The sessions the daemon holds, by ID, and how to find one of them or a tab.

use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

use anyhow::{Context, Result, anyhow, ensure};

use crate::model::{Session, Window, workspace};

#[derive(Default)]
pub struct Sessions(BTreeMap<String, Session>);

impl Deref for Sessions {
    type Target = BTreeMap<String, Session>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl DerefMut for Sessions {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

impl Sessions {
    /// Every tab, with its session.
    pub fn tabs(&self) -> impl Iterator<Item = (&Session, &Window)> {
        self.values()
            .flat_map(|s| s.windows.iter().map(move |w| (s, w)))
    }

    /// The tab with this ID.
    pub fn tab(&self, id: &str) -> Option<(&Session, &Window)> {
        self.tabs().find(|(_, w)| w.id == id)
    }

    /// The tab that holds `block`.
    pub fn holding(&self, block: &str) -> Option<(&Session, &Window)> {
        self.tabs()
            .find(|(_, w)| w.blocks.iter().any(|b| b == block))
    }

    /// The tab whose workspace is `name`.
    pub fn at(&self, name: &str) -> Option<(&Session, &Window)> {
        self.tabs().find(|(s, w)| workspace(&s.id, &w.id) == name)
    }

    /// The session a target names: by its ID or label, or by a tab's ID.
    pub fn find(&self, target: &str) -> Result<&Session> {
        let tab = self.tab(target).map(|(session, _)| session);
        tab.or_else(|| self.get(target))
            .or_else(|| self.values().find(|s| s.label == target))
            .ok_or_else(|| anyhow!("no session or tab {target}"))
    }

    /// The tab a target names: by its ID, or a session's active tab, by the session's ID or
    /// label.
    pub fn find_tab(&self, target: &str) -> Result<(&Session, &Window)> {
        if let Some(tab) = self.tab(target) {
            return Ok(tab);
        }

        let session = self.find(target)?;
        let active = session
            .windows
            .iter()
            .find(|w| Some(&w.id) == session.active_window.as_ref());
        let window = active.or(session.windows.first());
        Ok((
            session,
            window.with_context(|| format!("no session or tab {target}"))?,
        ))
    }

    /// The workspace of the tab a target names. Without a target, `last`, the last shown tab's,
    /// if that still exists.
    pub fn resolve(&self, target: Option<&str>, last: Option<&str>) -> Result<String> {
        let Some(target) = target else {
            let last = last.context("no tab shown yet")?;
            ensure!(self.at(last).is_some(), "the last shown tab is gone");
            return Ok(last.to_string());
        };

        let (session, window) = self.find_tab(target)?;
        Ok(workspace(&session.id, &window.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(sessions: &[&Session]) -> Sessions {
        let by_id = sessions.iter().map(|&s| (s.id.clone(), s.clone()));
        Sessions(by_id.collect())
    }

    fn session(id: &str, label: &str, tabs: &[&str], active: Option<&str>) -> Session {
        Session {
            id: id.into(),
            host: crate::model::LOCAL.into(),
            label: label.into(),
            revision: 1,
            active_window: active.map(str::to_string),
            windows: tabs
                .iter()
                .map(|t| Window {
                    id: t.to_string(),
                    label: String::new(),
                    blocks: vec![],
                    tree: None,
                })
                .collect(),
            relayed: Default::default(),
        }
    }

    #[test]
    fn finds_tabs_by_session_label_or_id() {
        let work = session(
            "session:a",
            "work",
            &["window:1", "window:2"],
            Some("window:2"),
        );
        let play = session("session:b", "play", &["window:3"], None);
        let sessions = held(&[&work, &play]);
        let tab = |target| {
            sessions
                .find_tab(target)
                .ok()
                .map(|(s, w)| (s.id.clone(), w.id.clone()))
        };

        assert_eq!(tab("work"), Some(("session:a".into(), "window:2".into())));
        assert_eq!(
            tab("session:a"),
            Some(("session:a".into(), "window:2".into()))
        );
        assert_eq!(
            tab("window:1"),
            Some(("session:a".into(), "window:1".into()))
        );
        assert_eq!(tab("play"), Some(("session:b".into(), "window:3".into())));
        assert_eq!(tab("nope"), None);
    }

    #[test]
    fn no_target_means_the_last_shown_tab_while_it_exists() {
        let work = session("session:a", "work", &["window:1"], None);
        let sessions = held(&[&work]);
        let last = workspace("session:a", "window:1");

        assert_eq!(sessions.resolve(None, Some(&last)).ok(), Some(last.clone()));
        assert_eq!(sessions.resolve(Some("work"), None).ok(), Some(last));
        assert!(sessions.resolve(None, None).is_err());

        let gone = workspace("session:b", "window:9");
        assert!(sessions.resolve(None, Some(&gone)).is_err());
    }

    #[test]
    fn finds_the_session_holding_a_block() {
        let mut work = session("session:a", "work", &["window:1"], None);
        work.windows[0].blocks = vec!["block:1".into()];
        let mut play = session("session:b", "play", &["window:2", "window:3"], None);
        play.windows[1].blocks = vec!["block:2".into(), "block:3".into()];
        let sessions = held(&[&work, &play]);

        assert_eq!(
            sessions.holding("block:3").map(|(s, _)| &s.id),
            Some(&play.id)
        );
        assert_eq!(
            sessions.holding("block:1").map(|(s, _)| &s.id),
            Some(&work.id)
        );
        assert!(sessions.holding("block:9").is_none());
    }
}
