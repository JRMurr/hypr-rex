//! The files of a drag. What the drag tells of them is known at once; anything more needs the
//! copies.

use std::ffi::OsString;
use std::fs::{self, File, Metadata};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Result, ensure};
use serde::Deserialize;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    Directory,
}

/// A dragged file or folder.
#[derive(Clone, Debug, Deserialize)]
pub struct Item {
    pub kind: Kind,
    /// On its own machine.
    pub path: String,
    /// Rex leaves out a folder's.
    #[serde(default)]
    pub size: u64,
}

/// What is known of a file.
pub enum Known {
    /// Before it is copied.
    Dragged(Kind, u64),
    Copied(Metadata),
}

pub struct Tree {
    items: Vec<(OsString, Item)>,
    copies: PathBuf,
    copy: Box<dyn Fn() -> Result<()> + Send + Sync>,
    copied: OnceLock<bool>,
    used: Mutex<Use>,
}

struct Use {
    last: Instant,
    /// How many are reading, or waiting for the copies.
    busy: usize,
}

/// Keeps the tree from being idle.
pub struct Busy(Arc<Tree>);

impl Drop for Busy {
    fn drop(&mut self) {
        let mut used = self.0.used.lock().unwrap();
        used.busy -= 1;
        used.last = Instant::now();
    }
}

impl Tree {
    /// Items that `copy` puts in `copies`.
    pub fn new(
        items: Vec<Item>,
        copies: PathBuf,
        copy: impl Fn() -> Result<()> + Send + Sync + 'static,
    ) -> Result<Arc<Self>> {
        let named = items.into_iter().filter_map(|item| {
            let name = Path::new(&item.path).file_name()?.to_owned();
            Some((name, item))
        });
        let items: Vec<_> = named.collect();
        ensure!(!items.is_empty(), "nothing to show");

        let used = Use {
            last: Instant::now(),
            busy: 0,
        };
        Ok(Arc::new(Self {
            items,
            copies,
            copy: Box::new(copy),
            copied: OnceLock::new(),
            used: Mutex::new(used),
        }))
    }

    pub fn busy(self: &Arc<Self>) -> Busy {
        self.used.lock().unwrap().busy += 1;
        Busy(self.clone())
    }

    /// For how long nothing has used the files.
    pub fn idle(&self) -> Duration {
        let used = self.used.lock().unwrap();
        match used.busy {
            0 => used.last.elapsed(),
            _ => Duration::ZERO,
        }
    }

    /// Whether [`Tree::copied`] would have to wait.
    pub fn is_pending(&self) -> bool {
        self.copied.get().is_none()
    }

    /// Whether the copies are here, once that is known. Only the first call copies.
    fn copied(&self) -> bool {
        *self.copied.get_or_init(|| (self.copy)().is_ok())
    }

    /// The names at the top.
    pub fn names(&self) -> Vec<OsString> {
        self.items.iter().map(|(name, _)| name.clone()).collect()
    }

    /// What is at `path`, from the top. Waits for the copies if it is in a dragged folder.
    pub fn look(&self, path: &Path) -> Option<Known> {
        if let Some((_, item)) = self.items.iter().find(|(name, _)| path == Path::new(name)) {
            let copied = self.copied.get() == Some(&true);
            let copied = copied.then(|| fs::symlink_metadata(self.copies.join(path)));
            return match copied {
                Some(Ok(metadata)) => Some(Known::Copied(metadata)),
                _ => Some(Known::Dragged(item.kind, item.size)),
            };
        }

        let metadata = fs::symlink_metadata(self.copy_of(path)?).ok()?;
        Some(Known::Copied(metadata))
    }

    pub fn open(&self, path: &Path) -> Option<File> {
        File::open(self.copy_of(path)?).ok()
    }

    pub fn link(&self, path: &Path) -> Option<PathBuf> {
        fs::read_link(self.copy_of(path)?).ok()
    }

    /// The names in a dragged folder.
    pub fn list(&self, path: &Path) -> Option<Vec<OsString>> {
        let entries = fs::read_dir(self.copy_of(path)?).ok()?;
        let mut names: Vec<_> = entries.flatten().map(|entry| entry.file_name()).collect();
        // The kernel may ask for them in parts.
        names.sort();
        Some(names)
    }

    /// Waits for the copy. `None` if there is none.
    fn copy_of(&self, path: &Path) -> Option<PathBuf> {
        let top = path.iter().next()?;
        let dragged = self.items.iter().any(|(name, _)| name == top);
        (dragged && self.copied()).then(|| self.copies.join(path))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use anyhow::bail;
    use rex_fake::scratch;

    use super::*;

    const DISK_SIZE: u64 = 48 << 30;

    fn items() -> Vec<Item> {
        let items = r#"[{"kind": "file", "name": "disk.img", "path": "/srv/disk.img", "size": 51539607552},
            {"kind": "directory", "name": "photos", "path": "/srv/photos"}]"#;
        serde_json::from_str(items).unwrap()
    }

    /// A tree, and how often it was copied.
    fn tree(name: &str) -> (Arc<Tree>, Arc<AtomicUsize>) {
        let count = Arc::new(AtomicUsize::new(0));
        let (counted, copies) = (count.clone(), scratch(name));
        let tree = Tree::new(items(), copies.clone(), move || {
            counted.fetch_add(1, Ordering::Relaxed);
            fs::write(copies.join("disk.img"), "disk")?;
            fs::create_dir(copies.join("photos"))?;
            fs::write(copies.join("photos/beach.jpg"), "sea")?;
            Ok(())
        });
        (tree.unwrap(), count)
    }

    #[test]
    fn what_a_drag_tells_needs_no_copy() {
        let (tree, copied) = tree("mount-look");
        assert_eq!(tree.names(), ["disk.img", "photos"]);
        let disk = tree.look(Path::new("disk.img"));
        assert!(matches!(disk, Some(Known::Dragged(Kind::File, DISK_SIZE))));
        let photos = tree.look(Path::new("photos"));
        assert!(matches!(photos, Some(Known::Dragged(Kind::Directory, 0))));
        // As file managers look for in each folder.
        assert!(tree.look(Path::new(".hidden")).is_none());
        assert_eq!(copied.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn the_first_read_copies_once() {
        let (tree, copied) = tree("mount-read");
        let readers = [(); 4].map(|()| {
            let tree = tree.clone();
            std::thread::spawn(move || {
                let mut text = String::new();
                let mut disk = tree.open(Path::new("disk.img")).unwrap();
                disk.read_to_string(&mut text).unwrap();
                text
            })
        });
        for reader in readers {
            assert_eq!(reader.join().unwrap(), "disk");
        }
        assert_eq!(tree.list(Path::new("photos")).unwrap(), ["beach.jpg"]);
        assert_eq!(copied.load(Ordering::Relaxed), 1);

        // As it was when copied, which may be later than the drag.
        let Some(Known::Copied(disk)) = tree.look(Path::new("disk.img")) else {
            panic!("not copied");
        };
        assert_eq!(disk.len(), 4);
    }

    #[test]
    fn a_failed_copy_can_be_seen_but_not_read() {
        let tree = Tree::new(items(), scratch("mount-fail"), || bail!("no room")).unwrap();
        assert!(tree.open(Path::new("disk.img")).is_none());
        assert!(tree.list(Path::new("photos")).is_none());
        assert!(tree.look(Path::new("disk.img")).is_some());
    }

    #[test]
    fn a_tree_in_use_isnt_idle() {
        let (tree, _) = tree("mount-idle");
        let busy = tree.busy();
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(tree.idle(), Duration::ZERO);
        drop(busy);
        std::thread::sleep(Duration::from_millis(5));
        assert!(tree.idle() >= Duration::from_millis(5));
    }
}
