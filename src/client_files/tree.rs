//! What the lists of all labs together say about a path. It touches no disk.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use super::list::{List, Right};

/// What a path is for the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Access<'a> {
    Allowed(Right),
    /// A folder on the way to an allowed path. It shows only the names that lead
    /// there and cannot be changed (F1).
    Way,
    /// A link on the way, and what it said when the list was made.
    Link(&'a Path),
    /// The lab file names it, and it was not there.
    Missing,
    Refused,
}

#[derive(Debug, Default)]
pub(super) struct Tree {
    paths: BTreeMap<PathBuf, Right>,
    links: BTreeMap<PathBuf, PathBuf>,
    missing: BTreeSet<PathBuf>,
    pub hidden: BTreeSet<PathBuf>,
    pub held: BTreeSet<PathBuf>,
    way: HashSet<PathBuf>,
    /// For each folder with a path of its own below it, the names that lead
    /// there. The path can have a right of its own or be hidden.
    names: HashMap<PathBuf, BTreeSet<OsString>>,
}

impl Tree {
    pub fn new<'a>(lists: impl Iterator<Item = &'a List>) -> Self {
        let mut tree = Self::default();
        for list in lists {
            for (path, allowed) in &list.paths {
                let right = tree.paths.entry(path.clone()).or_insert(allowed.right);
                *right = allowed.right.max(*right);
            }
            tree.links.extend(list.links.clone());
            tree.missing.extend(list.missing.iter().cloned());
            tree.hidden.extend(list.hidden.iter().cloned());
            tree.held.extend(list.held.iter().cloned());
        }
        let ways = tree.paths.keys().chain(tree.links.keys());
        let ways: Vec<PathBuf> = ways.chain(&tree.missing).cloned().collect();
        for path in &ways {
            tree.way
                .extend(path.ancestors().skip(1).map(Path::to_owned));
        }
        for path in ways.iter().chain(&tree.hidden).chain(&tree.held) {
            for path in path.ancestors() {
                if let (Some(folder), Some(name)) = (path.parent(), path.file_name()) {
                    let names = tree.names.entry(folder.to_owned()).or_default();
                    names.insert(name.to_owned());
                }
            }
        }
        tree
    }

    /// The longest entry decides (F8), and what is hidden stays so.
    pub fn access(&self, path: &Path) -> Access<'_> {
        if path.ancestors().any(|path| self.hidden.contains(path)) {
            return Access::Refused;
        }
        if let Some(right) = path.ancestors().find_map(|path| self.paths.get(path)) {
            return Access::Allowed(*right);
        }
        if let Some(target) = self.links.get(path) {
            return Access::Link(target);
        }
        if path.ancestors().any(|path| self.missing.contains(path)) {
            return Access::Missing;
        }
        match self.way.contains(path) {
            true => Access::Way,
            false => Access::Refused,
        }
    }

    /// The names in this folder that lead to a path of its own.
    pub fn names(&self, folder: &Path) -> impl Iterator<Item = &OsStr> {
        let names = self.names.get(folder).into_iter().flatten();
        names.map(OsString::as_os_str)
    }

    /// A path of its own is this one or is below it. If it moved away, its
    /// content would get the right of another place.
    pub fn is_fixed(&self, path: &Path) -> bool {
        self.names.contains_key(path)
            || self.paths.contains_key(path)
            || self.missing.contains(path)
            || self.hidden.contains(path)
            || self.held.contains(path)
    }
}
