//! What a folder holds, as shown. Paths are the server's, which may be another machine: they are
//! text, and `/` separates them.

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
}

/// Whether files whose names start with a dot are shown.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Hidden {
    Shown,
    #[default]
    Left,
}

impl Listing {
    /// The entries to show: folders first, each kind by name.
    pub fn shown(&self, hidden: Hidden) -> Vec<Entry> {
        let mut shown: Vec<Entry> = self
            .entries
            .iter()
            .filter(|entry| hidden == Hidden::Shown || !entry.name.starts_with('.'))
            .cloned()
            .collect();
        shown.sort_by_cached_key(|entry| {
            (entry.file, entry.name.to_lowercase(), entry.name.clone())
        });
        shown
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
                })
                .collect(),
            ..Listing::default()
        };
        let hidden = tc.draw(sampled_from(vec![Hidden::Shown, Hidden::Left]));

        let shown = listing.shown(hidden);
        for entry in &listing.entries {
            let expected = hidden == Hidden::Shown || !entry.name.starts_with('.');
            assert_eq!(shown.contains(entry), expected, "{entry:?}");
        }
        for pair in shown.windows(2) {
            let key = |entry: &Entry| (entry.file, entry.name.to_lowercase());
            assert!(key(&pair[0]) <= key(&pair[1]), "{pair:?}");
        }
    }
}
