//! The Rex servers the daemon follows: the configured one, and each host in its `hosts.list`.

use std::collections::BTreeMap;

use serde::Deserialize;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::model::LOCAL;
use crate::rex::Server;
use crate::rex::control::Control;
use crate::rex::link::{Signal, link};

/// A link's signal, by the key of the host it came from.
pub type Signals = mpsc::UnboundedReceiver<(String, Signal)>;

/// One server the daemon follows.
pub struct Host {
    /// Its label in `hosts.list`; `None` for the configured server.
    pub label: Option<String>,
    /// Where to reach it, in order; panes are given the same.
    pub endpoints: Vec<String>,
    /// What identifies its machine, once it said.
    pub machine: Option<String>,
    /// `None` while it is away.
    pub control: Option<Control>,
    /// Its sessions were read at least once since the daemon started.
    pub loaded: bool,
    /// Forwards its link's signals.
    forward: JoinHandle<()>,
}

impl Drop for Host {
    fn drop(&mut self) {
        // Dropping the link's signals ends the link.
        self.forward.abort();
    }
}

/// Starts each host's link, and merges their signals.
pub struct Hosts {
    pub hosts: BTreeMap<String, Host>,
    signals: mpsc::UnboundedSender<(String, Signal)>,
}

/// A host as `hosts.list` gives it.
#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Listed {
    pub id: String,
    pub label: String,
    #[serde(default)]
    pub endpoints: Option<Vec<String>>,
}

/// How to bring the followed hosts in line with `hosts.list`.
#[derive(Debug, Default, PartialEq)]
pub struct Changes {
    /// Hosts to start following, or to follow again at new endpoints.
    pub follow: Vec<Listed>,
    /// Keys of hosts to stop following.
    pub drop: Vec<String>,
}

impl Hosts {
    /// Following the configured server at `endpoint`.
    pub fn new(endpoint: String) -> (Self, Signals) {
        let (signals, receiver) = mpsc::unbounded_channel();
        let mut hosts = Self {
            hosts: BTreeMap::new(),
            signals,
        };
        hosts.follow(LOCAL.into(), None, vec![endpoint]);
        (hosts, receiver)
    }

    /// Follow a host, in place of any earlier one with this key.
    pub fn follow(&mut self, key: String, label: Option<String>, endpoints: Vec<String>) {
        let mut signals = link(Server::any(endpoints.iter().map(String::as_str)));
        let merged = self.signals.clone();
        let tag = key.clone();
        let forward = tokio::spawn(async move {
            while let Some(signal) = signals.recv().await {
                if merged.send((tag.clone(), signal)).is_err() {
                    return;
                }
            }
        });
        let host = Host {
            label,
            endpoints,
            machine: None,
            control: None,
            loaded: false,
            forward,
        };
        self.hosts.insert(key, host);
    }

    /// The key of the host labeled or keyed `name`; never the configured server's.
    pub fn find(&self, name: &str) -> Option<&str> {
        self.hosts
            .iter()
            .find(|(key, host)| *key == name || host.label.as_deref() == Some(name))
            .map(|(key, _)| key.as_str())
            .filter(|key| *key != LOCAL)
    }

    /// What changes from following `hosts` as they are to following `listed`.
    pub fn changes(&self, listed: &[Listed]) -> Changes {
        let followed: BTreeMap<&str, (&Option<String>, &Vec<String>)> = self
            .hosts
            .iter()
            .filter(|(key, _)| key.as_str() != LOCAL)
            .map(|(key, host)| (key.as_str(), (&host.label, &host.endpoints)))
            .collect();
        changes(&followed, listed)
    }
}

fn changes(
    followed: &BTreeMap<&str, (&Option<String>, &Vec<String>)>,
    listed: &[Listed],
) -> Changes {
    let mut changes = Changes::default();
    for host in listed {
        let endpoints = host.endpoints.clone().unwrap_or_default();
        let same = followed
            .get(host.id.as_str())
            .is_some_and(|(label, at)| label.as_deref() == Some(&host.label) && **at == endpoints);
        if !same {
            changes.follow.push(host.clone());
        }
    }
    for key in followed.keys() {
        if !listed.iter().any(|h| h.id == *key) {
            changes.drop.push(key.to_string());
        }
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed(id: &str, label: &str, endpoints: &[&str]) -> Listed {
        Listed {
            id: id.into(),
            label: label.into(),
            endpoints: Some(endpoints.iter().map(|e| e.to_string()).collect()),
        }
    }

    #[test]
    fn follows_new_and_moved_hosts_and_drops_removed_ones() {
        let studio_label = Some("studio".to_string());
        let studio_at = vec!["studio.tail1234.ts.net".to_string()];
        let attic_label = Some("attic".to_string());
        let attic_at = vec!["unix:///tmp/attic.sock".to_string()];
        let followed = BTreeMap::from([
            ("host:studio", (&studio_label, &studio_at)),
            ("host:attic", (&attic_label, &attic_at)),
        ]);

        let moved = listed("host:studio", "studio", &["studio.lan"]);
        let new = listed("host:laptop", "laptop", &["laptop.tail1234.ts.net"]);
        let changes = changes(&followed, &[moved.clone(), new.clone()]);

        assert_eq!(
            changes,
            Changes {
                follow: vec![moved, new],
                drop: vec!["host:attic".into()],
            }
        );
    }

    #[test]
    fn leaves_unchanged_hosts_be() {
        let label = Some("studio".to_string());
        let at = vec!["studio.tail1234.ts.net".to_string()];
        let followed = BTreeMap::from([("host:studio", (&label, &at))]);
        let same = listed("host:studio", "studio", &["studio.tail1234.ts.net"]);
        assert_eq!(changes(&followed, &[same]), Changes::default());
    }

    #[tokio::test]
    async fn finds_a_host_by_label_or_key() {
        let (mut hosts, _signals) = Hosts::new("unix:///nowhere/rex.sock".into());
        hosts.follow(
            "host:attic".into(),
            Some("attic".into()),
            vec!["unix:///nowhere/attic.sock".into()],
        );

        assert_eq!(hosts.find("attic"), Some("host:attic"));
        assert_eq!(hosts.find("host:attic"), Some("host:attic"));
        assert_eq!(hosts.find("studio"), None);
        assert_eq!(hosts.find(LOCAL), None, "the configured server is no host");
    }
}
