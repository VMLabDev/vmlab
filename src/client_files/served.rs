//! The lists of the labs that use one server, for as long as they run (F9).
//!
//! They are on the disk before the server gets anything of them, so that a new
//! client program serves the same paths to a lab that still runs.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::accepted::Accepted;
use super::list::{List, own_folders};
use super::tree::Tree;
use crate::client_ports::client::Allowed;
use crate::known_servers::Servers;

const FILE: &str = "served.json";

/// What is on the disk.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Labs {
    /// The newest stamp. None comes twice.
    last: u64,
    pub labs: BTreeMap<PathBuf, Lab>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Lab {
    /// Another one for each new list.
    pub stamp: u64,
    pub list: List,
}

/// The present lists, and what they say together.
#[derive(Debug, Default)]
pub(super) struct View {
    pub labs: Labs,
    pub tree: Tree,
    /// Device and number of the hidden folders, to know them by another path
    /// too, such as a second mount of the same disk.
    pub hidden: HashSet<Id>,
    /// For the same reason the folders above them and the links on the way, and the
    /// names in these folders that lead there. A name can be of something that is
    /// not there yet.
    above: HashMap<Id, HashSet<OsString>>,
}

/// Device and number.
type Id = (u64, u64);

impl View {
    fn new(labs: Labs) -> Self {
        let tree = Tree::new(labs.labs.values().map(|lab| &lab.list));
        let id = |path: &Path| {
            let found = std::fs::symlink_metadata(path).ok()?;
            Some((found.dev(), found.ino()))
        };
        let hidden = tree.hidden.iter().filter_map(|path| id(path)).collect();
        let mut above: HashMap<Id, HashSet<OsString>> = HashMap::new();
        for path in tree.hidden.iter().chain(&tree.held) {
            if let Some(id) = id(path) {
                above.entry(id).or_default();
            }
            for path in path.ancestors() {
                if let (Some(folder), Some(name)) = (path.parent(), path.file_name())
                    && let Some(id) = id(folder)
                {
                    above.entry(id).or_default().insert(name.to_owned());
                }
            }
        }
        Self {
            labs,
            tree,
            hidden,
            above,
        }
    }

    /// This leads to a folder of vmlab, by whatever path it was found. `node` is
    /// what has the name now.
    pub fn is_above_own(&self, folder: Id, name: &OsStr, node: Option<Id>) -> bool {
        node.is_some_and(|node| self.above.contains_key(&node))
            || self
                .above
                .get(&folder)
                .is_some_and(|names| names.contains(name))
    }
}

pub(crate) struct Served {
    servers: Servers,
    file: PathBuf,
    present: watch::Sender<Arc<View>>,
    /// The ports that these labs ask for.
    ports: watch::Sender<Allowed>,
}

impl Served {
    /// The labs that used the server `name` when the last client program ended.
    pub fn open(servers: &Servers, name: &str) -> Result<Self> {
        let file = servers.folder().join(name).join(FILE);
        let mut labs = match std::fs::read(&file) {
            Ok(text) => serde_json::from_slice::<Labs>(&text)
                .with_context(|| format!("reading {}", file.display()))?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Labs::default(),
            Err(error) => {
                return Err(error).with_context(|| format!("reading {}", file.display()));
            }
        };
        if !labs.labs.is_empty() {
            let accepted = Accepted::load(servers)?;
            let own = own_folders();
            for lab in labs.labs.values_mut() {
                check(&mut lab.list, &accepted, &own)?;
            }
        }
        Ok(Self {
            servers: servers.clone(),
            file,
            ports: watch::Sender::new(ports_of(&labs)),
            present: watch::Sender::new(Arc::new(View::new(labs))),
        })
    }

    pub(super) fn view(&self) -> Arc<View> {
        self.present.borrow().clone()
    }

    /// Says when a list was changed after now.
    pub(super) fn changes(&self) -> watch::Receiver<Arc<View>> {
        self.present.subscribe()
    }

    /// The ports that the labs may open, and each change of that.
    pub fn ports(&self) -> watch::Receiver<Allowed> {
        self.ports.subscribe()
    }

    pub fn is_empty(&self) -> bool {
        self.present.borrow().labs.labs.is_empty()
    }

    /// The folder of the lab that runs under this name, when there is only one.
    pub fn folder_of(&self, name: &str) -> Option<PathBuf> {
        let view = self.present.borrow();
        let mut labs = view.labs.labs.values().filter(|lab| lab.list.name == name);
        let folder = labs.next()?.list.lab.clone();
        labs.next().is_none().then_some(folder)
    }

    /// Waits until some lab needs files, or until none does.
    pub async fn wait(&self, is_needed: bool) {
        let mut present = self.present.subscribe();
        let is_so = |view: &Arc<View>| view.labs.labs.is_empty() != is_needed;
        let _ = present.wait_for(is_so).await;
    }

    /// Changes the lists: first on the disk, then for the server.
    fn change<T>(&self, change: impl FnOnce(&mut Labs) -> Result<T>) -> Result<T> {
        let mut result = None;
        self.present.send_if_modified(|view| {
            let mut labs = view.labs.clone();
            let done = change(&mut labs).and_then(|value| {
                // Of a server that was forgotten just now nothing may come back.
                let is_there = self.file.parent().is_some_and(Path::is_dir);
                ensure!(
                    is_there,
                    "this machine is not paired with the server any more"
                );
                crate::durable_json::save(&self.file, &labs)?;
                Ok(value)
            });
            let is_done = done.is_ok();
            if is_done {
                *view = Arc::new(View::new(labs));
            }
            result = Some(done);
            is_done
        });
        let ports = ports_of(&self.view().labs);
        self.ports.send_if_modified(|old| {
            let is_other = *old != ports;
            *old = ports;
            is_other
        });
        result.expect("it was called")
    }

    /// Serves this lab. A path that the user has not accepted stops it, so no
    /// caller can leave the question out.
    pub fn allow(&self, mut list: List) -> Result<()> {
        let accepted = Accepted::load(&self.servers)?;
        if let Some((path, _)) = accepted.open(&list).first() {
            bail!(
                "{} is outside of the lab folder and not accepted",
                path.display()
            );
        }
        let own = own_folders();
        self.change(|labs| {
            // The lab can still run, with what it was started with (F9).
            if let Some(old) = labs.labs.remove(&list.lab) {
                keep(&mut list, old.list);
            }
            check(&mut list, &accepted, &own)?;
            labs.last += 1;
            let stamp = labs.last;
            labs.labs.insert(list.lab.clone(), Lab { stamp, list });
            Ok(())
        })
    }

    /// The lab is down. Nothing happens when `stamp` is the one of an older list.
    pub(super) fn release(&self, lab: &Path, stamp: u64) -> Result<()> {
        let is_present = |labs: &Labs| labs.labs.get(lab).is_some_and(|lab| lab.stamp == stamp);
        if !is_present(&self.view().labs) {
            return Ok(());
        }
        self.change(|labs| {
            if is_present(labs) {
                labs.labs.remove(lab);
            }
            Ok(())
        })
    }
}

fn ports_of(labs: &Labs) -> Allowed {
    let labs = labs.labs.iter();
    labs.map(|(folder, lab)| (folder.clone(), lab.list.ports.clone()))
        .collect()
}

/// Adds the entries of an older list of the same lab.
fn keep(list: &mut List, old: List) {
    for (path, allowed) in old.paths {
        let entry = list.paths.entry(path).or_insert_with(|| allowed.clone());
        if entry.right < allowed.right {
            *entry = allowed;
        }
    }
    for (link, target) in old.links {
        list.links.entry(link).or_insert(target);
    }
    list.hidden.extend(old.hidden);
    list.held.extend(old.held);
    list.ports.extend(old.ports);
}

/// Takes out what the user has not accepted, or not any more.
fn check(list: &mut List, accepted: &Accepted, own: &[PathBuf]) -> Result<()> {
    let open: Vec<PathBuf> = accepted
        .open(list)
        .into_iter()
        .map(|(p, _)| p.clone())
        .collect();
    // The folders first, so what is above a path is known by then.
    for path in open {
        let taken = list.paths.remove(&path);
        // Below a folder with a larger right it would get that one.
        let above = path.ancestors().find_map(|path| list.paths.get(path));
        if let (Some(taken), Some(above)) = (taken, above)
            && taken.right < above.right
        {
            list.paths.insert(path, taken);
        }
    }
    own.iter().try_for_each(|folder| list.hide(folder))
}
