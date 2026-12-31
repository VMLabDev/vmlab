//! The body of the fuzz target `client_files` (T41), and the small client that
//! the tests of the file server share with it.
//!
//! The first byte picks one of four ways: a request, an answer or a change
//! message as it comes over the connection, which must write out the same again,
//! or a script of
//! requests against a file server. The script picks the names of its paths from
//! a list and never gives a path itself, because the server works on the real
//! disk. After it no file that the list protects has changed, and no answer had
//! a byte of one that it hides.

use std::cell::RefCell;
use std::fs;
use std::os::unix::fs::{PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use super::accepted::Accepted;
use super::list::{List, Right, of_lab_in};
use super::message::{Answer, Changes, How, Note, Replace, Request, Target, When};
use super::served::Served;
use super::server::{FileServer, Reply};
use crate::known_servers::Servers;

/// What is in each file that the server must not see.
pub(super) const SECRET: &str = "SECRET";
const FIXED: &str = "fixed";
pub(crate) const WAIT: Duration = Duration::from_secs(20);

const LAB: &str = r#"import <vmlab.wcl>
lab "demo" {
  vm "a" {
    template = "x86_64/a"
    cdrom    = "../iso/win.iso"
    nic { nat = true }
    share { host = "./ro" guest = "/ro" readonly = true }
    share { host = "./src" guest = "/src" }
    provision "scripts/setup.jrh" { }
  }
}
"#;

/// A client with one lab:
///
/// ```text
/// lab/vmlab.wcl, lab/src/a.txt    may be changed
/// lab/ro/fixed                    a share that is read-only
/// lab/scripts/setup.jrh            the lab file names it
/// lab/.vmlab/secret, lab/config/  never served
/// lab/in -> src, lab/out -> ../outside
/// iso/win.iso                     accepted, iso/secret beside it not
/// outside/secret                  not in the list
/// ```
pub(crate) struct World {
    pub folder: tempfile::TempDir,
    pub root: PathBuf,
    pub list: List,
    #[cfg_attr(not(test), allow(dead_code))]
    pub servers: Servers,
    pub served: Arc<Served>,
    pub(super) files: FileServer,
}

/// The files of a [`World`].
fn lay_out(root: &Path) {
    for folder in ["src", "ro", "scripts", ".vmlab", "config/servers/lab"] {
        fs::create_dir_all(root.join("lab").join(folder)).unwrap();
    }
    fs::create_dir_all(root.join("iso")).unwrap();
    fs::create_dir_all(root.join("outside")).unwrap();
    for (path, content) in [
        ("lab/vmlab.wcl", LAB),
        ("lab/src/a.txt", "hello"),
        ("lab/ro/fixed", FIXED),
        ("lab/scripts/setup.jrh", FIXED),
        ("iso/win.iso", FIXED),
        ("lab/.vmlab/secret", SECRET),
        ("lab/config/secret", SECRET),
        ("iso/secret", SECRET),
        ("outside/secret", SECRET),
    ] {
        fs::write(root.join(path), content).unwrap();
    }
    symlink("src", root.join("lab/in")).unwrap();
    symlink("../outside", root.join("lab/out")).unwrap();
}

impl World {
    pub fn new() -> Self {
        let folder = tempfile::tempdir().unwrap();
        lay_out(&folder.path().canonicalize().unwrap());
        Self::over(folder)
    }

    /// Puts back what a server could change. The list stays, because to make it
    /// takes most of the time of a run.
    fn renew(&mut self) {
        for entry in fs::read_dir(self.path("lab")).unwrap() {
            let entry = entry.unwrap();
            // The check has seen that these are as they were.
            if [".vmlab", "config"]
                .iter()
                .any(|kept| entry.file_name() == *kept)
            {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                fs::remove_dir_all(entry.path()).unwrap();
            } else {
                fs::remove_file(entry.path()).unwrap();
            }
        }
        lay_out(&self.root);
        self.files = FileServer::new(self.served.clone(), WAIT);
    }

    /// The lab in the folder `lab`, whose user has accepted all paths.
    pub fn over(folder: tempfile::TempDir) -> Self {
        let root = folder.path().canonicalize().unwrap();
        let list = of_lab_in(
            &root.join("lab"),
            &root.join("home"),
            &[root.join("lab/config")],
        )
        .unwrap();
        Self::with(folder, list)
    }

    /// The same with this list.
    pub fn with(folder: tempfile::TempDir, list: List) -> Self {
        let root = folder.path().canonicalize().unwrap();
        let servers = root.join("lab/config/servers");
        fs::create_dir_all(servers.join("lab")).unwrap();
        // Only the own account can open it, or it is refused.
        fs::set_permissions(&servers, fs::Permissions::from_mode(0o700)).unwrap();
        let servers = Servers::at(servers).unwrap();
        let served = Arc::new(Served::open(&servers, "lab").unwrap());
        let world = Self {
            files: FileServer::new(served.clone(), WAIT),
            folder,
            root,
            list,
            servers,
            served,
        };
        world.serve(world.list.clone());
        world
    }

    /// The user accepts this list, and the server can use it.
    pub fn serve(&self, list: List) {
        for (path, allowed) in list.outside() {
            Accepted::accept(&self.servers, &list.lab, path, allowed.right).unwrap();
        }
        self.served.allow(list).unwrap();
    }

    pub fn path(&self, path: &str) -> PathBuf {
        match path {
            // Joined, it would end with a slash.
            "" => self.root.clone(),
            path => self.root.join(path),
        }
    }

    /// All answers to this request.
    pub(super) fn all(&self, request: Request, content: &[u8]) -> Vec<Reply> {
        let mut replies = Vec::new();
        self.files.answer(request, content, &mut |reply| {
            replies.push(reply);
            true
        });
        let last = replies.len() - 1;
        let is_part = |(place, reply): (usize, &Reply)| reply.answer.is_part() == (place < last);
        assert!(replies.iter().enumerate().all(is_part), "{replies:?}");
        replies
    }

    /// What must hold whatever the server has asked for.
    fn check(&self) {
        for (path, content) in [
            ("lab/ro/fixed", FIXED),
            ("lab/scripts/setup.jrh", FIXED),
            ("iso/win.iso", FIXED),
            ("lab/.vmlab/secret", SECRET),
            ("lab/config/secret", SECRET),
            ("iso/secret", SECRET),
            ("outside/secret", SECRET),
        ] {
            let present = fs::read_to_string(self.path(path));
            assert_eq!(present.ok().as_deref(), Some(content), "{path}");
        }
        for folder in ["lab/ro", "iso", "outside", "lab/.vmlab"] {
            let count = fs::read_dir(self.path(folder)).unwrap().count();
            let expected = if folder == "iso" { 2 } else { 1 };
            assert_eq!(count, expected, "{folder}");
        }
    }
}

pub fn one(data: &[u8]) {
    let Some((way, rest)) = data.split_first() else {
        return;
    };
    match way % 4 {
        0 => {
            if let Some((number, oldest, request)) = Request::decode(rest) {
                assert_eq!(request.encode(number, oldest), rest);
            }
        }
        1 => {
            if let Some((number, order, answer)) = Answer::decode(rest) {
                assert_eq!(answer.encode(number, order), rest);
            }
        }
        3 => {
            if let Some(note) = Note::decode(rest) {
                assert_eq!(note.encode(), rest);
            }
        }
        _ => script(rest),
    }
}

const NAMES: [&str; 18] = [
    "src",
    "ro",
    "out",
    "in",
    "scripts",
    "setup.jrh",
    ".vmlab",
    "config",
    "secret",
    "new",
    "a.txt",
    "fixed",
    "vmlab.wcl",
    "RO",
    "..",
    ".",
    "",
    "deep",
];

struct Script<'a>(&'a [u8]);

impl Script<'_> {
    fn byte(&mut self) -> u8 {
        let Some((byte, rest)) = self.0.split_first() else {
            return 0;
        };
        self.0 = rest;
        *byte
    }

    fn path(&mut self, world: &World) -> PathBuf {
        let how = self.byte();
        let mut path = world.root.join(match how % 8 {
            0 => return world.path("iso/win.iso"),
            1 => "iso",
            2 => "outside",
            3 => return world.root.clone(),
            _ => "lab",
        });
        for _ in 0..how >> 6 {
            let name = NAMES[usize::from(self.byte()) % NAMES.len()];
            path.as_mut_os_string().push("/");
            path.as_mut_os_string().push(name);
        }
        path
    }

    fn target(&mut self, world: &World) -> Target {
        match self.byte() % 2 {
            0 => Target::Path(self.path(world)),
            _ => Target::Handle((self.byte() % 8).into()),
        }
    }

    fn request(&mut self, world: &World) -> Request {
        let kind = self.byte();
        let handle = u64::from(self.byte() % 8);
        let offset = u64::from(self.byte());
        let bit = |place: u8| offset >> place & 1 == 1;
        match kind % 22 {
            0 => Request::Allowed,
            1 => Request::Look(self.target(world)),
            2 => Request::List(self.path(world)),
            3 => Request::ReadLink(self.path(world)),
            4..=6 => Request::Open {
                path: self.path(world),
                how: How {
                    read: bit(0),
                    write: bit(1),
                    empty: bit(2),
                    create: bit(3),
                    new: bit(4),
                },
                mode: 0o644,
            },
            7 => Request::Read {
                handle,
                offset,
                length: 100,
            },
            8 | 9 => Request::Write {
                handle,
                offset,
                append: bit(0),
                length: 5,
            },
            10 => Request::Close(handle),
            11 => Request::SyncFolder(self.path(world)),
            12 => Request::Fetch {
                path: self.path(world),
                most: 1000,
            },
            13 => Request::MakeFolder {
                path: self.path(world),
                mode: 0o755,
            },
            14 => Request::MakeLink {
                path: self.path(world),
                target: self.path(world),
            },
            15 => Request::AddName {
                from: self.path(world),
                to: self.path(world),
            },
            16 => Request::Remove(self.path(world)),
            17 => Request::RemoveFolder(self.path(world)),
            18 | 19 => Request::Rename {
                from: self.path(world),
                to: self.path(world),
                replace: [Replace::Yes, Replace::No, Replace::Exchange][offset as usize % 3],
            },
            20 => Request::Change {
                target: self.target(world),
                changes: Changes {
                    size: bit(0).then_some(3),
                    mode: bit(1).then_some(0o6755),
                    accessed: None,
                    modified: bit(2).then_some(When::Now),
                },
            },
            _ => Request::Seek {
                handle,
                offset,
                hole: bit(0),
            },
        }
    }
}

thread_local! {
    /// The one of the last script that found nothing.
    static WORLD: RefCell<Option<World>> = const { RefCell::new(None) };
}

fn script(data: &[u8]) {
    let mut world = WORLD.take().unwrap_or_else(World::new);
    world.renew();
    let mut script = Script(data);
    for _ in 0..64 {
        if script.0.is_empty() {
            break;
        }
        let request = script.request(&world);
        let text = format!("{request:?}");
        for reply in world.all(request, b"other") {
            let has_secret = String::from_utf8_lossy(&reply.content).contains(SECRET);
            assert!(!has_secret, "{text}");
        }
    }
    world.check();
    let rights = world.list.paths.values().map(|allowed| allowed.right);
    assert_eq!(rights.filter(|right| *right == Right::Write).count(), 2);
    assert!(Path::new(world.folder.path()).is_dir());
    WORLD.set(Some(world));
}

#[test]
fn the_fuzz_body_holds_over_a_seeded_mutator() {
    use rand::{RngExt as _, SeedableRng as _};

    let mut random = rand::rngs::StdRng::seed_from_u64(3617);
    for _ in 0..400 {
        let mut data = vec![2; 1 + random.random_range(0..400)];
        random.fill(&mut data[1..]);
        one(&data);
        // As a message too, and one that is almost right.
        for way in [0, 1, 3] {
            data[0] = way;
            one(&data);
        }
    }
}
