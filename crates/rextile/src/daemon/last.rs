//! The tab shown last, kept on disk: it outlasts the daemon and a reboot, as Rex's sessions do.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

const FILE: &str = "rextile/last-tab";

pub struct Last {
    path: PathBuf,
    /// By workspace.
    tab: Option<String>,
}

impl Last {
    pub fn load() -> Result<Self> {
        let base = match std::env::var_os("XDG_STATE_HOME") {
            Some(base) if !base.is_empty() => PathBuf::from(base),
            _ => PathBuf::from(std::env::var_os("HOME").context("HOME is not set")?)
                .join(".local/state"),
        };
        Ok(Self::read(base.join(FILE)))
    }

    pub(super) fn read(path: PathBuf) -> Self {
        let tab = std::fs::read_to_string(&path).ok();
        Self { path, tab }
    }

    pub fn get(&self) -> Option<&str> {
        self.tab.as_deref()
    }

    pub fn set(&mut self, tab: &str) {
        if self.get() == Some(tab) {
            return;
        }
        self.tab = Some(tab.to_string());

        // Still known until the daemon stops.
        if let Err(err) = write(&self.path, tab) {
            eprintln!("rextile: keeping the last tab: {err:#}");
        }
    }
}

fn write(path: &Path, tab: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, tab).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tab_set_last_is_read_back() {
        let dir = std::env::temp_dir().join(format!("rextile-last-{}", std::process::id()));
        let path = dir.join(FILE);

        let mut last = Last::read(path.clone());
        assert_eq!(last.get(), None);
        last.set("rex-a-1");
        last.set("rex-b-2");
        assert_eq!(Last::read(path).get(), Some("rex-b-2"));

        std::fs::remove_dir_all(dir).unwrap();
    }
}
