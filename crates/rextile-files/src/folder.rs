//! What a folder holds, as shown. Paths are the server's, which may be another machine: they are
//! text, and `/` separates them.

use std::path::Path;
use std::time::SystemTime;

use serde::Deserialize;

/// `list_dir`'s answer.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Listing {
    /// The folder listed, as an absolute path.
    pub path: String,
    pub status: String,
    #[serde(default)]
    pub entries: Vec<Entry>,
    /// Whether the server left entries out.
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Anything but a folder, or a link to one.
    #[serde(default)]
    pub file: bool,
    #[serde(default)]
    pub symlink: bool,
    #[serde(skip)]
    pub details: Details,
}

/// What Rex doesn't tell of an entry.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Details {
    /// A regular file's, in bytes.
    pub size: Option<u64>,
    pub modified: Option<SystemTime>,
    /// Where a link leads.
    pub target: Option<String>,
}

impl Details {
    /// Those of a path on this machine; of a link, its own.
    fn of(path: &Path) -> Self {
        let Ok(metadata) = path.symlink_metadata() else {
            return Self::default();
        };
        Self {
            size: metadata.is_file().then_some(metadata.len()),
            modified: metadata.modified().ok(),
            target: path
                .read_link()
                .ok()
                .map(|to| to.to_string_lossy().into_owned()),
        }
    }
}

/// Whether files whose names start with a dot are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Hidden {
    Shown,
    #[default]
    Left,
}

impl Listing {
    /// Look up the entries' details on this machine.
    pub fn detail(&mut self) {
        for entry in &mut self.entries {
            entry.details = Details::of(Path::new(&join(&self.path, &entry.name)));
        }
    }

    /// The entries to show, of those whose names hold `filter`: folders first, each kind by name.
    pub fn shown(&self, hidden: Hidden, filter: &str) -> Vec<Entry> {
        let filter = filter.to_lowercase();
        let mut shown: Vec<Entry> = self
            .entries
            .iter()
            .filter(|entry| hidden == Hidden::Shown || !entry.name.starts_with('.'))
            .filter(|entry| entry.name.to_lowercase().contains(&filter))
            .cloned()
            .collect();
        shown.sort_by_cached_key(|entry| {
            (entry.file, entry.name.to_lowercase(), entry.name.clone())
        });
        shown
    }

    /// How many entries start with a dot.
    pub fn hidden(&self) -> usize {
        self.entries
            .iter()
            .filter(|entry| entry.name.starts_with('.'))
            .count()
    }

    pub fn holds(&self, name: &str) -> bool {
        self.entries.iter().any(|entry| entry.name == name)
    }
}

pub fn join(folder: &str, name: &str) -> String {
    format!("{}/{name}", folder.trim_end_matches('/'))
}

/// The folder that holds `path`, and `path`'s name in it; `None` for the root.
pub fn split(path: &str) -> Option<(&str, &str)> {
    let (parent, name) = path.trim_end_matches('/').rsplit_once('/')?;
    Some((if parent.is_empty() { "/" } else { parent }, name))
}

#[cfg(test)]
mod tests {
    use hegel::generators::{booleans, from_regex, sampled_from, vecs};

    use super::*;

    #[hegel::test]
    fn a_path_splits_into_what_it_was_joined_from(tc: hegel::TestCase) {
        let name = || from_regex("[^/\\x00]{1,8}").fullmatch(true);
        let folders = tc.draw(vecs(name()).max_size(4));
        let folder = format!("/{}", folders.join("/"));
        let name = tc.draw(name());

        let path = join(&folder, &name);
        assert_eq!(split(&path), Some((folder.as_str(), name.as_str())));
    }

    #[test]
    fn nothing_holds_the_root() {
        assert_eq!(split("/"), None);
    }

    #[hegel::test]
    fn folders_come_first_and_each_kind_by_name(tc: hegel::TestCase) {
        let names = tc.draw(vecs(from_regex("[.]?[a-cA-C]{1,3}").fullmatch(true)).unique(true));
        let listing = Listing {
            entries: names
                .into_iter()
                .map(|name| Entry {
                    name,
                    file: tc.draw(booleans()),
                    symlink: false,
                    details: Details::default(),
                })
                .collect(),
            ..Listing::default()
        };
        let hidden = tc.draw(sampled_from(vec![Hidden::Shown, Hidden::Left]));

        let filter = tc.draw(from_regex("[a-cA-C]{0,2}").fullmatch(true));

        let shown = listing.shown(hidden, &filter);
        for entry in &listing.entries {
            let named = entry.name.to_lowercase().contains(&filter.to_lowercase());
            let expected = named && (hidden == Hidden::Shown || !entry.name.starts_with('.'));
            assert_eq!(shown.contains(entry), expected, "{entry:?}");
        }
        for pair in shown.windows(2) {
            let key = |entry: &Entry| (entry.file, entry.name.to_lowercase());
            assert!(key(&pair[0]) <= key(&pair[1]), "{pair:?}");
        }
    }

    #[test]
    fn details_are_an_entrys_own() {
        let folder = rex_fake::scratch("details");
        std::fs::write(folder.join("notes"), "milk").unwrap();
        std::os::unix::fs::symlink("notes", folder.join("link")).unwrap();

        let notes = Details::of(&folder.join("notes"));
        assert_eq!((notes.size, notes.target), (Some(4), None));
        assert!(notes.modified.is_some());
        let link = Details::of(&folder.join("link"));
        assert_eq!((link.size, link.target.as_deref()), (None, Some("notes")));
        assert_eq!(Details::of(&folder.join("gone")), Details::default());
    }
}
