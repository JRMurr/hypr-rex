//! Blocks that Rex floats over a tab's layout, floated here.

use std::collections::{BTreeMap, BTreeSet};

use super::Daemon;
use crate::model::{Area, class_block, workspace};

/// The windows floated, as Rex last had them. One is placed again only once Rex moves it: the
/// user may have put it elsewhere since.
#[derive(Default)]
pub(super) struct Floated {
    /// The tab and place given to each window, by address.
    placed: BTreeMap<String, (String, Area)>,
    /// The addresses of each tab's floating windows, from back to front.
    stacked: BTreeMap<String, Vec<String>>,
}

impl Daemon {
    /// Float the windows whose blocks Rex floats, and tile those it tiles again.
    pub(super) async fn float(&mut self) {
        let addresses: BTreeSet<&String> = self.windows.iter().map(|w| &w.address).collect();
        self.floated.placed.retain(|a, _| addresses.contains(a));

        self.tile().await;
        let floats = self.floats();
        self.floated
            .stacked
            .retain(|tab, _| floats.contains_key(tab));
        for (tab, floats) in floats {
            self.put(&tab, &floats).await;
            let order = floats.into_iter().map(|(address, _)| address).collect();
            self.stack(tab, order).await;
        }
    }

    async fn tile(&mut self) {
        let tiled: BTreeSet<&str> = self
            .sessions
            .tabs()
            .filter_map(|(_, w)| w.tree.as_ref())
            .flat_map(|tree| tree.leaves())
            .collect();
        let again: Vec<String> = self
            .windows
            .iter()
            .filter(|w| self.floated.placed.contains_key(&w.address))
            .filter(|w| class_block(&w.class).is_some_and(|b| tiled.contains(b.as_str())))
            .map(|w| w.address.clone())
            .collect();

        for address in again {
            match self.wm.tile(&address).await {
                Ok(()) => drop(self.floated.placed.remove(&address)),
                Err(err) => eprintln!("rextile: {err:#}"),
            }
        }
    }

    /// The windows to float in each tab and where, from back to front. One that the user took
    /// out of its tab is theirs to place.
    fn floats(&self) -> BTreeMap<String, Vec<(String, Area)>> {
        let mut floats: BTreeMap<String, Vec<(String, Area)>> = BTreeMap::new();
        for (session, window) in self.sessions.tabs() {
            let tab = workspace(&session.id, &window.id);
            for float in &window.floats {
                let shown = self.windows.iter().find(|w| {
                    w.hidden.as_ref() == Some(&tab)
                        && class_block(&w.class).as_ref() == Some(&float.block)
                });
                let Some(shown) = shown else {
                    continue;
                };
                let place = (shown.address.clone(), float.area);
                floats.entry(tab.clone()).or_default().push(place);
            }
        }
        floats
    }

    async fn put(&mut self, tab: &str, floats: &[(String, Area)]) {
        for (address, area) in floats {
            let wanted = (tab.to_string(), *area);
            if self.floated.placed.get(address) == Some(&wanted) {
                continue;
            }
            match self.wm.float(address, tab, *area).await {
                Ok(()) => {
                    self.floated.placed.insert(address.clone(), wanted);
                    // It may be in front of others now.
                    self.floated.stacked.remove(tab);
                }
                Err(err) => eprintln!("rextile: {err:#}"),
            }
        }
    }

    async fn stack(&mut self, tab: String, order: Vec<String>) {
        if self.floated.stacked.get(&tab) == Some(&order) {
            return;
        }
        match self.wm.stack(&tab, &order).await {
            Ok(()) => drop(self.floated.stacked.insert(tab, order)),
            Err(err) => eprintln!("rextile: {err:#}"),
        }
    }
}
