//! What the server knows of the files of a client, and for how long. It asks
//! nobody and touches no disk.
//!
//! Each fact comes with its order from the client ([`Answer::encode`]). A fact
//! never replaces a newer one, in whatever order the two arrive (D10). What
//! another program changed at the client shows by the version of the file that
//! was there before each own change.
//!
//! [`Answer::encode`]: crate::client_files::message::Answer::encode

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::hash::{Hash as _, Hasher as _};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use rustix::io::Errno;
use tokio::sync::Notify;
use tokio::time::Instant;

use super::files::Handle;
use crate::client_files::message::{Attributes, FileKind, Now, Time, Version};

pub(super) const ROOT: u64 = 1;

/// How long something holds that no message tells about (D1).
const SHORT: Duration = Duration::from_secs(1);

/// The same with messages. The kernel only wants some number.
const LONG: Duration = Duration::from_secs(24 * 60 * 60);

/// Names of one folder that are known to be gone. Others are asked for again.
const GONE: usize = 4096;

/// The names in a folder.
pub(super) type Names = Vec<(OsString, u64, FileKind)>;

/// What the kernel has to drop.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Job {
    Name(u64, OsString),
    Attributes(u64),
    /// The content too.
    Content(u64),
}

/// What a name leads to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum To {
    Node(u64),
    Gone,
    Unknown,
}

struct Binding {
    to: To,
    order: u64,
    /// The order from which on it leads there.
    since: u64,
    /// When it was asked for. `None` when it has to be asked for again.
    asked: Option<Instant>,
    /// The kernel can know it.
    is_shown: bool,
}

#[derive(Default)]
struct Folder {
    names: BTreeMap<OsString, Binding>,
    /// A name that is not here and is asked for with this order or an older one
    /// can have been here.
    floor: u64,
    /// When its whole list was asked for.
    listed: Option<Instant>,
    /// The era in which the client watches it, or 0.
    era: u64,
    /// The order of the message that it is not watched any more.
    unwatched: u64,
    /// A list was asked for, so that the client watches it.
    is_asked: bool,
    /// The kernel can have the whole list.
    is_cached: bool,
    /// The file that was opened last, to see that somebody reads them in turn.
    opened: Option<OsString>,
}

/// Changes of a file from one version to another, without a gap.
struct Segment {
    from: Version,
    to: Attributes,
    order: u64,
}

struct Active {
    start: u64,
    end: u64,
    append: bool,
}

/// The writes to one file that are on their way (D3).
#[derive(Default)]
pub(super) struct Writes {
    next: u64,
    active: BTreeMap<u64, Active>,
    /// One has ended.
    pub ended: Arc<Notify>,
    segments: Vec<Segment>,
    /// The newest that others said about the file in the meantime.
    noted: Option<(u64, Version)>,
    /// Errors so far, and the last one. Each open file reports it once (D4).
    pub failed: (u64, Option<Errno>),
    /// Content that a new start of the client can take away.
    pub unsynced: Option<(u64, Instant)>,
}

impl Writes {
    /// All that began before now.
    pub fn begun(&self) -> u64 {
        self.next
    }

    /// Whether one of those that began before `until` is on its way.
    pub fn are_active(&self, until: u64) -> bool {
        self.active
            .keys()
            .next()
            .is_some_and(|first| *first < until)
    }

    /// Whether this one must wait for one before it.
    pub fn must_wait(&self, number: u64) -> bool {
        let Some(own) = self.active.get(&number) else {
            return false;
        };
        self.active.range(..number).any(|(_, other)| {
            own.append || other.append || own.start < other.end && other.start < own.end
        })
    }
}

pub(super) struct Node {
    /// The kernel has it so many times.
    lookups: u64,
    pub attributes: Attributes,
    order: u64,
    asked: Option<Instant>,
    /// All its names (D11).
    names: Vec<(u64, OsString)>,
    /// The name that led to it before another program took it away.
    lost: Option<(u64, OsString)>,
    /// The name by which the kernel got it last.
    shown: Option<(u64, OsString)>,
    folder: Folder,
    /// The version whose pages the kernel can have.
    cached: Option<Version>,
    pub writes: Writes,
    pub handles: Vec<Weak<Handle>>,
}

impl Node {
    pub fn handles(&self) -> Vec<Arc<Handle>> {
        self.handles.iter().filter_map(Weak::upgrade).collect()
    }
}

pub(super) struct Tree {
    nodes: HashMap<u64, Node>,
    /// The present one of the client, or 0.
    era: u64,
    /// Goes up with each rename.
    pub moves: u64,
    /// Renames that are on their way.
    pub moving: usize,
    jobs: Vec<Job>,
}

/// The number of a file here and for the programs. It is the same after a new
/// start of the server, because `git` compares it.
pub(super) fn number(of: &Attributes) -> u64 {
    // Fixed keys, unlike those of a map.
    let mut hasher = std::hash::DefaultHasher::new();
    (
        of.device,
        of.inode,
        of.created.seconds,
        of.created.nanoseconds,
    )
        .hash(&mut hasher);
    // 0 and 1 have a meaning in FUSE, and some programs take it as signed.
    (hasher.finish() >> 1).max(ROOT + 1)
}

fn root() -> Attributes {
    Attributes {
        kind: FileKind::Folder,
        mode: 0o555,
        links: 2,
        size: 0,
        blocks: 0,
        device: 0,
        inode: 0,
        accessed: Time::default(),
        modified: Time::default(),
        changed: Time::default(),
        created: Time::default(),
    }
}

fn new_node(attributes: Attributes, order: u64, asked: Instant) -> Node {
    Node {
        lookups: 0,
        attributes,
        order,
        asked: Some(asked),
        names: Vec::new(),
        lost: None,
        shown: None,
        folder: Folder::default(),
        cached: None,
        writes: Writes::default(),
        handles: Vec::new(),
    }
}

impl Tree {
    pub fn new() -> Self {
        Self {
            nodes: HashMap::from([(ROOT, new_node(root(), u64::MAX, Instant::now()))]),
            era: 0,
            moves: 0,
            moving: 0,
            jobs: Vec::new(),
        }
    }

    pub fn take_jobs(&mut self) -> Vec<Job> {
        std::mem::take(&mut self.jobs)
    }

    pub fn node(&mut self, number: u64) -> Option<&mut Node> {
        self.nodes.get_mut(&number)
    }

    #[cfg(test)]
    pub fn count(&self) -> usize {
        self.nodes.len()
    }

    fn is_watched(&self, folder: u64) -> bool {
        self.era != 0
            && self
                .nodes
                .get(&folder)
                .is_some_and(|of| of.folder.era == self.era)
    }

    /// The path at the client. `None` when it has no name any more.
    pub fn path(&self, number: u64) -> Option<PathBuf> {
        let mut names = Vec::new();
        let mut at = number;
        while at != ROOT {
            let (parent, name) = self.nodes.get(&at)?.names.first()?;
            names.push(name);
            at = *parent;
            // Two folders that were moved into each other in between.
            if names.len() > 4096 {
                return None;
            }
        }
        let mut path = PathBuf::from("/");
        path.extend(names.into_iter().rev());
        Some(path)
    }

    /// The folder with this path, and the order from which on the path leads there.
    fn at(&self, path: &Path) -> Option<(u64, u64)> {
        path.components().try_fold((ROOT, 0), |at, part| {
            let name = match part {
                Component::RootDir => return Some(at),
                Component::Normal(name) => name,
                _ => return None,
            };
            let binding = self.nodes.get(&at.0)?.folder.names.get(name)?;
            match binding.to {
                To::Node(number) => Some((number, at.1.max(binding.since))),
                To::Gone | To::Unknown => None,
            }
        })
    }

    // ---- What is known ---------------------------------------------------

    /// How much longer something is good that was asked for then.
    fn left(is_watched: bool, asked: Option<Instant>) -> Option<Duration> {
        let asked = asked?;
        if is_watched {
            return Some(LONG);
        }
        Some(SHORT.saturating_sub(asked.elapsed())).filter(|left| !left.is_zero())
    }

    /// The attributes, when nobody has to be asked, and how long they are good.
    pub fn known(&self, number: u64) -> Option<(Attributes, Duration)> {
        let node = self.nodes.get(&number)?;
        if number == ROOT {
            return Some((node.attributes, LONG));
        }
        if !node.writes.active.is_empty() {
            return None;
        }
        let is_folder = node.attributes.kind == FileKind::Folder;
        // A change through another name can happen where nobody watches.
        let is_watched = (is_folder && self.is_watched(number)
            || !is_folder && node.attributes.links == 1)
            && !node.names.is_empty()
            && node
                .names
                .iter()
                .all(|(parent, _)| self.is_watched(*parent));
        let left = Self::left(is_watched, node.asked)?;
        Some((node.attributes, left))
    }

    /// A message will tell when this changes.
    pub fn is_sure(&self, number: u64) -> bool {
        self.known(number).is_some_and(|(_, left)| left == LONG)
    }

    /// What this name leads to, and how long that is good. `Unknown` when the
    /// client has to be asked.
    pub fn find(&self, parent: u64, name: &OsStr) -> (To, Duration) {
        let unknown = (To::Unknown, Duration::ZERO);
        let Some(node) = self.nodes.get(&parent) else {
            return unknown;
        };
        let is_watched = self.is_watched(parent);
        let (to, asked) = match node.folder.names.get(name) {
            Some(binding) => (binding.to, binding.asked),
            None => (To::Gone, node.folder.listed),
        };
        match Self::left(is_watched, asked) {
            Some(left) if to != To::Unknown => (to, left),
            _ => unknown,
        }
    }

    /// The names of a folder, when its whole list is known.
    pub fn list(&self, folder: u64) -> Option<Names> {
        let is_watched = self.is_watched(folder);
        Self::left(is_watched, self.nodes.get(&folder)?.folder.listed)?;
        self.names(folder)
    }

    /// The names that were there when the folder was asked for, however long ago.
    pub fn names(&self, folder: u64) -> Option<Names> {
        let of = &self.nodes.get(&folder)?.folder;
        let mut all = Vec::with_capacity(of.names.len());
        for (name, binding) in &of.names {
            match binding.to {
                To::Node(number) => {
                    let kind = self.nodes.get(&number)?.attributes.kind;
                    all.push((name.clone(), number, kind));
                }
                To::Gone => {}
                To::Unknown => return None,
            }
        }
        Some(all)
    }

    /// Whether to ask for the list of this folder, one time, so that the client
    /// watches it.
    pub fn should_list(&mut self, folder: u64) -> bool {
        let is_watched = self.is_watched(folder);
        let has_era = self.era != 0;
        self.nodes.get_mut(&folder).is_some_and(|of| {
            has_era && !is_watched && !std::mem::replace(&mut of.folder.is_asked, true)
        })
    }

    /// The small files after this one, when the files of the folder are opened
    /// in the order of their names.
    pub fn next_files(&mut self, file: u64, most: u64, count: usize) -> Vec<u64> {
        let Some((parent, name)) = self
            .nodes
            .get(&file)
            .and_then(|of| of.names.first().cloned())
        else {
            return Vec::new();
        };
        let Some(folder) = self.nodes.get_mut(&parent) else {
            return Vec::new();
        };
        let before = folder.folder.opened.replace(name.clone());
        if before.is_none_or(|before| before >= name) {
            return Vec::new();
        }
        let after = (std::ops::Bound::Excluded(name), std::ops::Bound::Unbounded);
        let next = self.nodes[&parent].folder.names.range(after);
        next.filter_map(|(_, binding)| match binding.to {
            To::Node(number) => Some(number),
            To::Gone | To::Unknown => None,
        })
        .take(count)
        .filter(|number| {
            let of = &self.nodes[number].attributes;
            of.kind == FileKind::File && (1..=most).contains(&of.size) && self.is_sure(*number)
        })
        .collect()
    }

    // ---- What the client says --------------------------------------------

    /// The attributes that the client gave. Gives the number of the file.
    pub fn learn(&mut self, attributes: Attributes, order: u64, asked: Instant) -> u64 {
        let number = number(&attributes);
        let node = self
            .nodes
            .entry(number)
            .or_insert_with(|| new_node(attributes, order, asked));
        if !node.writes.active.is_empty() {
            // The last write says if this was another program.
            if node.writes.noted.is_none_or(|(noted, _)| noted <= order) {
                node.writes.noted = Some((order, attributes.version()));
            }
            return number;
        }
        if order < node.order {
            return number;
        }
        let is_same = node.attributes.version() == attributes.version();
        let has_same_look = is_same
            && (node.attributes.mode, node.attributes.links) == (attributes.mode, attributes.links);
        node.order = order;
        node.attributes = attributes;
        node.asked = Some(asked);
        if node.cached != Some(attributes.version()) {
            node.cached = None;
        }
        if node.lookups > 0 && !has_same_look {
            self.jobs.push(match is_same {
                true => Job::Attributes(number),
                false => Job::Content(number),
            });
        }
        number
    }

    /// An own change of a file is done: these are the versions before and after
    /// it. No write is on its way.
    pub fn changed(&mut self, number: u64, before: Version, after: Attributes, order: u64) {
        let Some(node) = self.nodes.get_mut(&number) else {
            return;
        };
        node.writes.segments.push(Segment {
            from: before,
            to: after,
            order,
        });
        if node.writes.active.is_empty() {
            self.settle(number);
        }
    }

    /// The attributes of a file that was just made or made empty.
    pub fn made(&mut self, attributes: Attributes, order: u64, asked: Instant) -> u64 {
        let number = number(&attributes);
        if let Some(node) = self.nodes.get_mut(&number)
            && node.order == order
            && node.attributes.version() != attributes.version()
        {
            // This was read after it.
            node.asked = None;
            return number;
        }
        self.learn(attributes, order, asked);
        let node = self.nodes.get_mut(&number).expect("it was just learned");
        if node.order == order {
            node.cached = Some(attributes.version());
        }
        number
    }

    /// The attributes of this one have to be asked for again. Facts older than
    /// `order` say nothing about it any more.
    fn outdate(&mut self, number: u64, order: u64) {
        if number == ROOT {
            return;
        }
        if let Some(node) = self.nodes.get_mut(&number)
            && node.order <= order
        {
            node.order = order;
            node.asked = None;
            if node.lookups > 0 {
                self.jobs.push(Job::Attributes(number));
            }
        }
    }

    /// What this name leads to since `order`. Without `asked` it has to be asked
    /// for again. `is_own` says that the kernel knows of the change.
    pub fn bind(
        &mut self,
        parent: u64,
        name: &OsStr,
        to: To,
        order: u64,
        asked: Option<Instant>,
        is_own: bool,
    ) {
        let Some(node) = self.nodes.get_mut(&parent) else {
            return;
        };
        let folder = &mut node.folder;
        let old = folder.names.get(name);
        // What was read with the order of an own change was read after it.
        let is_newer = |other: u64| other > order || is_own && other == order;
        if is_newer(old.map_or(folder.floor, |old| old.order)) {
            if old.is_none() {
                // Something newer is known, but not any more for which name.
                let binding = Binding {
                    to: To::Unknown,
                    order: folder.floor,
                    since: folder.floor,
                    asked: None,
                    is_shown: false,
                };
                folder.names.insert(name.to_owned(), binding);
            }
            return;
        }
        let was_listed = folder.listed.is_some();
        let (before, is_shown) = match old {
            Some(old) => (old.to, old.is_shown),
            None if was_listed => (To::Gone, false),
            None => (To::Unknown, false),
        };
        let has_changed = before != to;
        let since = old.filter(|_| !has_changed).map_or(order, |old| old.since);
        let binding = Binding {
            to,
            order,
            since,
            asked,
            is_shown: is_shown && !has_changed,
        };
        folder.names.insert(name.to_owned(), binding);
        if to == To::Gone && folder.names.len() > GONE {
            prune(folder);
        }
        if !has_changed {
            return;
        }
        let place = (parent, name.to_owned());
        for to in [before, to] {
            if let To::Node(number) = to {
                self.moved(number);
            }
        }
        if let To::Node(old) = before {
            if let Some(node) = self.nodes.get_mut(&old) {
                node.names.retain(|of| *of != place);
                node.lost = (!is_own).then(|| place.clone());
            }
            self.outdate(old, order);
            self.tidy(old);
        }
        if let To::Node(new) = to
            && let Some(node) = self.nodes.get_mut(&new)
            && !node.names.contains(&place)
        {
            // A folder has one name. The message about the old one comes later.
            if node.attributes.kind == FileKind::Folder {
                let old = std::mem::take(&mut node.names);
                for (parent, name) in old {
                    self.unbind(parent, &name, new);
                }
            }
            let node = self.nodes.get_mut(&new).expect("it was there");
            node.names.push(place);
        }
        if !is_own {
            if is_shown {
                self.jobs.push(Job::Name(parent, name.to_owned()));
            }
            // After an own change the kernel drops its list by itself.
            self.drop_list(parent);
        }
        if before != To::Unknown {
            self.outdate(parent, order);
        }
    }

    /// This folder has another path now, and all below it. The client says so for
    /// each folder that it watches, but not when it does not watch the one that was
    /// moved. Then its messages about those below have the old path.
    fn moved(&mut self, number: u64) {
        if self.is_watched(number) {
            return;
        }
        let mut rest = vec![number];
        let mut seen = std::collections::HashSet::new();
        while let Some(number) = rest.pop() {
            // Folders can be in each other between two messages.
            let Some(node) = self.nodes.get(&number).filter(|_| seen.insert(number)) else {
                continue;
            };
            rest.extend(node.folder.names.values().filter_map(|of| match of.to {
                To::Node(below) => Some(below),
                To::Gone | To::Unknown => None,
            }));
            if node.folder.era != 0 {
                self.forget_folder(number);
            }
        }
    }

    /// The name that [`Tree::path`] takes leads to another file by now.
    pub fn lose_name(&mut self, number: u64) {
        let name = self
            .nodes
            .get(&number)
            .and_then(|node| node.names.first().cloned());
        if let Some((parent, name)) = name {
            self.unbind(parent, &name, number);
            if let Some(node) = self.nodes.get_mut(&number) {
                node.names.remove(0);
                node.lost = Some((parent, name));
                node.asked = None;
            }
        }
    }

    /// A name of it, or the one that it had.
    pub fn place(&self, number: u64) -> Option<(u64, OsString)> {
        let node = self.nodes.get(&number)?;
        node.names.first().or(node.lost.as_ref()).cloned()
    }

    /// The name by which the kernel got it last. It looks up this one again when an
    /// `open` finds nothing.
    pub fn shown_place(&self, number: u64) -> Option<(u64, OsString)> {
        self.nodes.get(&number)?.shown.clone()
    }

    /// Nothing is known of this name of a node any more.
    fn unbind(&mut self, parent: u64, name: &OsStr, number: u64) {
        let Some(node) = self.nodes.get_mut(&parent) else {
            return;
        };
        if let Some(binding) = node.folder.names.get_mut(name)
            && binding.to == To::Node(number)
        {
            (binding.to, binding.asked) = (To::Unknown, None);
            if std::mem::take(&mut binding.is_shown) {
                self.jobs.push(Job::Name(parent, name.to_owned()));
            }
            self.drop_list(parent);
        }
    }

    /// A program opens this folder. `true` when the kernel can keep its list and
    /// use the one that it has.
    pub fn open_folder(&mut self, folder: u64) -> bool {
        let is_watched = self.is_watched(folder);
        let Some(node) = self.nodes.get_mut(&folder) else {
            return false;
        };
        let of = &mut node.folder;
        let is_known = is_watched
            && of.listed.is_some()
            && of.names.values().all(|binding| binding.to != To::Unknown);
        of.is_cached |= is_known;
        is_known
    }

    fn drop_list(&mut self, folder: u64) {
        // It stays `true`: an open folder can still fill the list again.
        if self
            .nodes
            .get(&folder)
            .is_some_and(|node| node.folder.is_cached)
        {
            self.jobs.push(Job::Content(folder));
        }
    }

    /// The whole list of a folder. `false` when it is that of another folder.
    pub fn listed(
        &mut self,
        folder: u64,
        names: Vec<(OsString, Attributes)>,
        era: u64,
        own: Attributes,
        order: u64,
        asked: Instant,
    ) -> bool {
        if !self.nodes.contains_key(&folder) {
            return false;
        }
        // It can be another folder by now, with the same path.
        if folder != ROOT && self.learn(own, order, asked) != folder {
            return false;
        }
        let mut found: BTreeMap<OsString, To> = BTreeMap::new();
        for (name, attributes) in names {
            let number = self.learn(attributes, order, asked);
            found.insert(name, To::Node(number));
        }
        let known = &self.nodes[&folder].folder.names;
        let gone: Vec<_> = known
            .keys()
            .filter(|name| !found.contains_key(*name))
            .cloned()
            .collect();
        for name in gone {
            self.bind(folder, &name, To::Gone, order, Some(asked), false);
        }
        for (name, to) in found {
            self.bind(folder, &name, to, order, Some(asked), false);
        }
        let node = self.nodes.get_mut(&folder).expect("it was there");
        let of = &mut node.folder;
        of.floor = of.floor.max(order);
        of.listed = Some(asked);
        of.era = if order >= of.unwatched { era } else { 0 };
        // The changes in the list are in its own attributes already.
        if node.order <= order && folder != ROOT {
            node.asked = Some(asked);
        }
        true
    }

    /// A message about a name in the folder with this path.
    pub fn told(&mut self, order: u64, folder: &Path, name: &OsStr, now: Now) {
        let Some((parent, since)) = self.at(folder) else {
            return;
        };
        // Else another folder had the path then, and this one is asked.
        let is_about_it = since <= order;
        let asked = Instant::now();
        match now {
            Now::There(attributes) => {
                let number = self.learn(attributes, order, asked);
                let (to, asked) = match is_about_it {
                    true => (To::Node(number), Some(asked)),
                    false => (To::Unknown, None),
                };
                self.bind(parent, name, to, order, asked, false);
                self.tidy(number);
            }
            Now::Gone if is_about_it => {
                self.bind(parent, name, To::Gone, order, Some(asked), false);
            }
            Now::Gone | Now::Unknown => {
                let names = &self.nodes[&parent].folder.names;
                let old = names.get(name).map(|binding| binding.to);
                self.bind(parent, name, To::Unknown, order, None, false);
                if let Some(To::Node(old)) = old {
                    self.outdate(old, order);
                    self.jobs.push(Job::Content(old));
                }
            }
        }
    }

    /// The client does not watch this folder any more.
    pub fn unwatched(&mut self, order: u64, device: u64, inode: u64) {
        let is_it = |of: &Attributes| (of.device, of.inode) == (device, inode);
        let found = self.nodes.iter().find(|(number, node)| {
            **number != ROOT && node.attributes.kind == FileKind::Folder && is_it(&node.attributes)
        });
        if let Some((number, _)) = found.map(|(number, node)| (*number, node.order)) {
            let folder = &mut self.nodes.get_mut(&number).expect("found").folder;
            folder.unwatched = folder.unwatched.max(order);
            self.forget_folder(number);
        }
    }

    /// Nothing is known any more of what is in this folder.
    fn forget_folder(&mut self, number: u64) {
        let node = self.nodes.get_mut(&number).expect("the caller found it");
        node.folder.listed = None;
        node.folder.era = 0;
        node.folder.is_asked = false;
        let mut below = Vec::new();
        for (name, binding) in &mut node.folder.names {
            binding.asked = None;
            if std::mem::take(&mut binding.is_shown) {
                self.jobs.push(Job::Name(number, name.clone()));
            }
            if let To::Node(node) = binding.to {
                below.push(node);
            }
        }
        prune(&mut node.folder);
        self.drop_list(number);
        below.push(number);
        for number in below {
            self.doubt(number);
        }
    }

    /// Nothing is known of these attributes, and this can be another content.
    fn doubt(&mut self, number: u64) {
        let Some(node) = self.nodes.get_mut(&number).filter(|_| number != ROOT) else {
            return;
        };
        node.asked = None;
        if node.lookups > 0 {
            // A file that is not open now compares its version when it is opened.
            let is_open = node.handles.iter().any(|handle| handle.strong_count() > 0);
            self.jobs.push(match is_open {
                true => Job::Content(number),
                false => Job::Attributes(number),
            });
        }
    }

    /// There was a gap in the messages, so nothing is known any more (D1).
    pub fn forget(&mut self, era: u64) {
        self.era = era;
        let all: Vec<u64> = self.nodes.keys().copied().collect();
        for number in all {
            if !self.nodes[&number].folder.names.is_empty()
                || self.nodes[&number].folder.listed.is_some()
            {
                self.forget_folder(number);
            }
            self.doubt(number);
        }
        // A folder gives two jobs for the same file.
        let mut seen = std::collections::HashSet::new();
        self.jobs.retain(|job| seen.insert(job.clone()));
    }

    // ---- Own changes of names --------------------------------------------

    /// What this name leads to, as far as it was ever known.
    pub fn leads_to(&self, (folder, name): (u64, &OsStr)) -> To {
        let names = self.nodes.get(&folder).map(|of| &of.folder.names);
        names
            .and_then(|names| names.get(name))
            .map_or(To::Unknown, |of| of.to)
    }

    /// An own rename is done. `before` is what both names led to when it was asked
    /// for.
    pub fn renamed(
        &mut self,
        (from, name): (u64, &OsStr),
        (to, new_name): (u64, &OsStr),
        before: (To, To),
        is_exchange: bool,
        order: u64,
    ) {
        let now = Some(Instant::now());
        // A message or a list can have come before the answer, also about only one
        // of the names. `bind` sees by the order which one is right already. What was
        // moved is what was there before then, or it would have no name any more.
        let node = |to| match to {
            To::Node(_) => to,
            To::Gone | To::Unknown => To::Unknown,
        };
        let mut moved = node(self.leads_to((from, name)));
        let mut other = node(self.leads_to((to, new_name)));
        if is_exchange && (moved, other) == (before.1, before.0) {
            (moved, other) = before;
        } else if moved == To::Unknown {
            moved = node(before.0);
            if other == moved {
                other = node(before.1);
            }
        }
        if moved == other {
            // Two names of one file: such a rename does nothing. Or only one of
            // the names is right already.
            self.bind(from, name, To::Unknown, order, None, true);
            self.bind(to, new_name, To::Unknown, order, None, true);
            self.jobs.push(Job::Name(from, name.to_owned()));
            self.jobs.push(Job::Name(to, new_name.to_owned()));
        } else {
            let left = if is_exchange { other } else { To::Gone };
            self.bind(from, name, left, order, now, true);
            self.bind(to, new_name, moved, order, now, true);
        }
        for node in [moved, other] {
            if let To::Node(number) = node {
                self.outdate(number, order);
            }
        }
    }

    // ---- Writes ----------------------------------------------------------

    /// A write begins. Gives its number.
    pub fn begin_write(&mut self, file: u64, start: u64, length: u64, append: bool) -> Option<u64> {
        let writes = &mut self.nodes.get_mut(&file)?.writes;
        let number = writes.next;
        writes.next += 1;
        writes.active.insert(
            number,
            Active {
                start,
                end: start.saturating_add(length),
                append,
            },
        );
        Some(number)
    }

    /// A write has ended: the versions before and after it, and the order.
    pub fn end_write(
        &mut self,
        file: u64,
        number: u64,
        result: Result<(Version, Attributes, u64), Errno>,
    ) {
        let Some(node) = self.nodes.get_mut(&file) else {
            return;
        };
        node.writes.active.remove(&number);
        match result {
            Ok((from, to, order)) => {
                add_segment(&mut node.writes.segments, Segment { from, to, order });
                node.writes.unsynced = Some((node.writes.next, Instant::now()));
            }
            Err(error) => self.fail(file, error),
        }
        let writes = &mut self.nodes.get_mut(&file).expect("it was there").writes;
        writes.ended.notify_waiters();
        if writes.active.is_empty() {
            self.settle(file);
        }
    }

    /// Content of this file is lost. Each open file reports it, and the kernel
    /// must not keep what the client does not have (D4).
    pub fn fail(&mut self, file: u64, error: Errno) {
        if let Some(node) = self.nodes.get_mut(&file) {
            node.writes.failed = (node.writes.failed.0 + 1, Some(error));
            (node.asked, node.cached) = (None, None);
            self.jobs.push(Job::Content(file));
        }
    }

    /// The last change on its way has ended. When the versions before and after
    /// the changes make one chain, nobody else has changed the file.
    fn settle(&mut self, file: u64) {
        let node = self.nodes.get_mut(&file).expect("the caller found it");
        let segments = std::mem::take(&mut node.writes.segments);
        let noted = node.writes.noted.take();
        let is_whole = segments.len() == 1;
        let from = segments.first().map(|segment| segment.from);
        let Some(last) = segments.into_iter().max_by_key(|segment| segment.order) else {
            node.asked = None;
            return;
        };
        let other =
            noted.filter(|(order, version)| *order >= last.order && *version != last.to.version());
        if last.order <= node.order {
            // Something newer than the changes is known, but not from which
            // version it comes.
            node.asked = None;
        } else {
            node.attributes = last.to;
            node.order = last.order;
            node.asked = other.is_none().then(Instant::now);
        }
        if is_whole && other.is_none() && node.cached.is_some() && node.cached == from {
            node.cached = Some(last.to.version());
        } else {
            node.cached = None;
            self.jobs.push(Job::Content(file));
        }
    }

    // ---- The kernel ------------------------------------------------------

    /// The kernel gets this node by a name, or gets its attributes in a list. A
    /// message can have taken the node away since the answer was made.
    pub fn show(&mut self, number: u64, attributes: Attributes, place: (u64, &OsStr)) {
        let node = self.nodes.entry(number).or_insert_with(|| Node {
            asked: None,
            ..new_node(attributes, 0, Instant::now())
        });
        node.lookups += 1;
        let place = (place.0, place.1.to_owned());
        if node.names.is_empty() {
            node.lost = Some(place.clone());
        }
        node.shown = Some(place);
    }

    /// The kernel keeps what this name leads to. `false` when it must not, because
    /// there is no room to remember that it does.
    pub fn show_name(&mut self, parent: u64, name: &OsStr) -> bool {
        let Some(node) = self.nodes.get_mut(&parent) else {
            return false;
        };
        let folder = &mut node.folder;
        if let Some(binding) = folder.names.get_mut(name) {
            binding.is_shown = true;
            return true;
        }
        if folder.names.len() > 2 * GONE {
            return false;
        }
        let binding = Binding {
            to: To::Gone,
            order: folder.floor,
            since: folder.floor,
            asked: folder.listed,
            is_shown: true,
        };
        folder.names.insert(name.to_owned(), binding);
        true
    }

    /// The kernel has let go of it so many times.
    pub fn hide(&mut self, number: u64, count: u64) {
        if let Some(node) = self.nodes.get_mut(&number) {
            node.lookups = node.lookups.saturating_sub(count);
            self.tidy(number);
        }
    }

    /// The file is opened with this version. `true` when the kernel can keep the
    /// pages that it has.
    pub fn open_version(&mut self, number: u64) -> bool {
        let Some(node) = self.nodes.get_mut(&number) else {
            return false;
        };
        let version = Some(node.attributes.version());
        // What is written now is no version.
        if !node.writes.active.is_empty() || node.asked.is_none() {
            return false;
        }
        std::mem::replace(&mut node.cached, version) == version
    }

    /// Lets go of what the kernel does not use, and of all below it.
    pub fn tidy(&mut self, number: u64) {
        let mut rest = vec![number];
        while let Some(number) = rest.pop() {
            let Some(node) = self.nodes.get_mut(&number) else {
                continue;
            };
            let is_used = number == ROOT
                || node.lookups > 0
                || !node.writes.active.is_empty()
                || node.handles.iter().any(|handle| handle.strong_count() > 0);
            if is_used {
                continue;
            }
            let folder = std::mem::take(&mut node.folder);
            // The order of what was dropped still counts.
            node.folder.floor = folder.names.values().map(|of| of.order).max().unwrap_or(0);
            node.folder.floor = node.folder.floor.max(folder.floor);
            node.folder.unwatched = folder.unwatched;
            if node.names.is_empty() {
                self.nodes.remove(&number);
            }
            for (name, binding) in folder.names {
                if let To::Node(below) = binding.to
                    && let Some(node) = self.nodes.get_mut(&below)
                {
                    node.names.retain(|of| *of != (number, name.clone()));
                    rest.push(below);
                }
            }
        }
    }

    /// The files with content that a new start of the client can have taken away,
    /// by the time that it was written.
    pub fn take_unsynced(
        &mut self,
        is_lost: impl Fn(Instant) -> bool,
    ) -> Vec<(u64, Option<PathBuf>)> {
        let mut lost = Vec::new();
        for (number, node) in &mut self.nodes {
            if let Some((_, at)) = node.writes.unsynced.take()
                && is_lost(at)
            {
                lost.push(*number);
            }
        }
        lost.into_iter()
            .map(|number| (number, self.path(number)))
            .collect()
    }
}

/// Drops names that are gone and that the kernel does not know.
fn prune(folder: &mut Folder) {
    let mut floor = folder.floor;
    folder.names.retain(|_, binding| {
        let is_kept = binding.to != To::Gone || binding.is_shown;
        if !is_kept {
            floor = floor.max(binding.order);
        }
        is_kept
    });
    folder.floor = floor;
}

/// Puts a change where it fits. The answers can come in another order than the
/// changes had.
fn add_segment(segments: &mut Vec<Segment>, mut new: Segment) {
    if let Some(place) = segments.iter().position(|of| of.to.version() == new.from) {
        let before = segments.swap_remove(place);
        new.from = before.from;
        if before.order > new.order {
            (new.to, new.order) = (before.to, before.order);
        }
    }
    if let Some(place) = segments.iter().position(|of| of.from == new.to.version()) {
        let after = segments.swap_remove(place);
        if after.order > new.order {
            (new.to, new.order) = (after.to, after.order);
        }
    }
    segments.push(new);
}
