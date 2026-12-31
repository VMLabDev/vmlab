//! The list of allowed paths of one lab (F8). The client makes it out of the
//! lab file on its own disk, with the code that reads the file for a local lab.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

pub(crate) use super::message::Right;
use crate::client_ports::{self, Port};
use crate::config::{LabFile, host_paths};
use crate::labd::share_plan::resolve_share_host;

/// Links on the way of one path, as in the kernel.
const LINKS: usize = 40;

/// Paths of one lab. Far more than a lab file has.
const PATHS: usize = 4096;

/// What one lab may use. All paths in it are real ones: no part of them was a
/// link when the list was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct List {
    /// The folder of the lab file.
    pub lab: PathBuf,
    /// The name that the lab runs under, with its instance.
    #[serde(default)]
    pub name: String,
    /// What `~` is.
    pub home: PathBuf,
    pub paths: BTreeMap<PathBuf, Allowed>,
    /// The links on the way of the paths in the lab file, and what they say.
    /// The server needs them to find the real path.
    pub links: BTreeMap<PathBuf, PathBuf>,
    /// Paths outside of the lab folder that the lab file names and that are not
    /// there. They are not allowed, and the server learns only that they are
    /// missing.
    pub missing: BTreeSet<PathBuf>,
    /// Never served, whatever allows it: the folders of vmlab itself.
    pub hidden: BTreeSet<PathBuf>,
    /// The links on the way to the hidden folders. The server cannot change them,
    /// or vmlab would look for its folders at another place.
    pub held: BTreeSet<PathBuf>,
    /// What its port forwards ask for on this machine (PF3).
    #[serde(default)]
    pub ports: BTreeSet<Port>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Allowed {
    pub right: Right,
    /// What names it in the lab file, for the question.
    pub by: String,
}

impl List {
    /// Explain refusals before the command sees a missing file or a mount
    /// error. The file server still checks each operation independently.
    pub fn check_operand(&self, path: &Path, need: Right) -> Result<()> {
        use super::tree::{Access, Tree};

        let real = resolve(path)?.real;
        let tree = Tree::new(std::iter::once(self));
        let why = match tree.access(&real) {
            Access::Allowed(right) if right >= need => return Ok(()),
            Access::Allowed(_) => "is read-only",
            _ => "is not served",
        };
        bail!(
            "{} {why}. Only the lab folder and accepted paths are served. \
             Choose a path in {} or use a path declared in vmlab.wcl and accepted \
             with the required access.",
            path.display(),
            self.lab.display()
        )
    }

    /// The paths that need a yes of the user (F10).
    pub fn outside(&self) -> impl Iterator<Item = (&PathBuf, &Allowed)> {
        let is_outside = |(path, _): &(&PathBuf, &Allowed)| !path.starts_with(&self.lab);
        self.paths.iter().filter(is_outside)
    }

    /// Never serves this folder of vmlab, whatever links lead to it.
    pub fn hide(&mut self, folder: &Path) -> Result<()> {
        let found = resolve(&std::path::absolute(folder)?)
            .with_context(|| format!("looking for {}", folder.display()))?;
        self.held
            .extend(found.links.into_iter().map(|(link, _)| link));
        self.hidden.insert(found.real);
        Ok(())
    }
}

/// The list of the lab in this folder, for the user who runs this.
pub(crate) fn of_lab(root: &Path) -> Result<List> {
    let work = crate::paths::work_base();
    of_lab_with_work(root, &crate::paths::home(), work.as_deref())
}

/// `work` is the folder for the working data of all labs, when there is one. All
/// of it is hidden, because the other labs have their disks there too.
pub(super) fn of_lab_with_work(root: &Path, home: &Path, work: Option<&Path>) -> Result<List> {
    let mut own = own_folders();
    own.extend(work.map(Path::to_owned));
    own.push(crate::paths::lab_local_dir_in(work, root));
    of_lab_in(root, home, &own)
}

/// The same with this home folder and these folders of vmlab.
pub(crate) fn of_lab_in(root: &Path, home: &Path, own: &[PathBuf]) -> Result<List> {
    let (mut file, imports) = crate::config::load_lab_root_with_imports(root)?;
    crate::instance::apply(&mut file, root)?;
    of_file(&file, &imports, home, own)
}

/// The folders of vmlab on this machine. They have the keys, the accepted paths
/// and the sockets. Any of them can be a link.
pub(super) fn own_folders() -> Vec<PathBuf> {
    vec![
        crate::paths::config_dir(),
        crate::paths::config_dir().join("servers"),
        crate::paths::data_dir(),
        crate::paths::state_dir(),
        crate::paths::runtime_dir(),
    ]
}

fn of_file(file: &LabFile, imports: &[PathBuf], home: &Path, own: &[PathBuf]) -> Result<List> {
    let root = resolve(&std::path::absolute(&file.root)?)?.real;
    let mut maker = Maker {
        root: &file.root,
        home,
        list: List {
            lab: root.clone(),
            name: file.lab.name.clone(),
            home: home.to_owned(),
            paths: BTreeMap::new(),
            links: BTreeMap::new(),
            missing: BTreeSet::new(),
            hidden: BTreeSet::new(),
            held: BTreeSet::new(),
            ports: client_ports::declared(&file.lab).collect(),
        },
    };
    for folder in own {
        maker.list.hide(folder)?;
    }
    // It can be a link to another disk. Then neither of the two is served.
    let local = root.join(crate::paths::LAB_DIR);
    maker.list.hide(&local)?;
    maker.list.hidden.insert(local);
    maker.add(&root, Right::Write, "the lab folder")?;
    for import in imports {
        maker.add(import, Right::Read, "import")?;
    }
    maker.named(file)?;
    ensure!(
        maker.list.paths.len() + maker.list.missing.len() <= PATHS,
        "the lab file names more than {PATHS} paths"
    );
    Ok(maker.list)
}

struct Maker<'a> {
    root: &'a Path,
    home: &'a Path,
    list: List,
}

impl Maker<'_> {
    /// Adds a path as the lab file has it.
    fn add(&mut self, path: &Path, right: Right, by: &str) -> Result<()> {
        // As the code that opens it: an absolute path takes the place of the root.
        let path = std::path::absolute(self.root.join(path))?;
        let found = resolve(&path).with_context(|| format!("looking for {}", path.display()))?;
        let list = &mut self.list;
        for path in found
            .links
            .iter()
            .map(|(link, _)| link)
            .chain([&found.real])
        {
            ensure!(
                path.to_str().is_some(),
                "{}: the name of {} is no UTF-8 text, and server mode needs one",
                by,
                path.display()
            );
        }
        if let Some(own) = list.hidden.iter().find(|own| found.real.starts_with(own)) {
            bail!(
                "{by}: {} is in {}, a folder of vmlab itself. A server never gets files from \
                 there. Put it into another folder.",
                found.real.display(),
                own.display()
            );
        }
        list.links.extend(found.links);
        if !found.exists && !found.real.starts_with(&list.lab) {
            list.missing.insert(found.real);
            return Ok(());
        }
        let new = Allowed {
            right,
            by: by.to_owned(),
        };
        let entry = list.paths.entry(found.real).or_insert_with(|| new.clone());
        // Two names for one path: what one of them needs is allowed.
        if entry.right < right {
            *entry = new;
        }
        Ok(())
    }

    /// All paths of the lab file, and of the definitions beside the lab: vmlab
    /// checks their files with each command that reads the lab file.
    fn named(&mut self, file: &LabFile) -> Result<()> {
        let mut done = Ok(());
        host_paths::each(&mut file.clone(), &mut |named| {
            if done.is_err() {
                return;
            }
            let home = named.has_home.then_some(self.home);
            let path = resolve_share_host(self.root, home, named.path);
            done = self.add(&path, named.right, &named.by);
        });
        done
    }
}

pub(crate) struct Resolved {
    pub real: PathBuf,
    /// Each link that was followed, by its real path, and what it says.
    links: Vec<(PathBuf, PathBuf)>,
    exists: bool,
}

/// Follows an absolute path as the kernel does. The part that is not there is
/// taken as it is written.
fn resolve(path: &Path) -> Result<Resolved> {
    resolve_in(Path::new("/"), path)
}

/// The same with this folder as `/`: neither an absolute link nor `..` leaves
/// it. The paths that it gives begin there too.
pub(crate) fn resolve_in(root: &Path, path: &Path) -> Result<Resolved> {
    enum Part {
        Root,
        Up,
        Name(OsString),
    }
    let parts = |path: &Path| -> Vec<Part> {
        let part = |part| match part {
            Component::RootDir => Some(Part::Root),
            Component::ParentDir => Some(Part::Up),
            Component::Normal(name) => Some(Part::Name(name.to_owned())),
            Component::CurDir | Component::Prefix(_) => None,
        };
        path.components().filter_map(part).collect()
    };
    let mut found = Resolved {
        real: PathBuf::from("/"),
        links: Vec::new(),
        exists: true,
    };
    let mut rest = VecDeque::from(parts(path));
    while let Some(part) = rest.pop_front() {
        let name = match part {
            Part::Root => {
                found.real = PathBuf::from("/");
                continue;
            }
            Part::Up => {
                found.real.pop();
                continue;
            }
            Part::Name(name) => name,
        };
        let next = found.real.join(name);
        if found.exists {
            let here = root.join(next.strip_prefix("/").unwrap_or(&next));
            let target = match root.parent() {
                None => std::fs::read_link(here),
                Some(_) => crate::client_paths::read_link(&here),
            };
            match target {
                Ok(target) => {
                    ensure!(found.links.len() < LINKS, "too many links");
                    for part in parts(&target).into_iter().rev() {
                        rest.push_front(part);
                    }
                    found.links.push((next, target));
                    continue;
                }
                Err(error) => {
                    // Any other error is one that the server gets with its
                    // request (F14). No link is the usual one.
                    use io::ErrorKind::{NotADirectory, NotFound};
                    found.exists = !matches!(error.kind(), NotFound | NotADirectory);
                }
            }
        }
        found.real = next;
    }
    Ok(found)
}
