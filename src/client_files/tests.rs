//! Each test names the rule of the design that it is for. The requests are what
//! a server could send, also one that does not keep to anything.

use std::fs;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use rustix::io::Errno;
use vmlab_link::conn::{Channel, Connection};
use vmlab_link::mux::{Kind, Side};

use super::accepted::Accepted;
use super::fuzzing::{SECRET, WAIT, World};
use super::list::{List, Right, of_lab_in, of_lab_with_work};
use super::message::{
    Answer, Attributes, CONTENT, Changes, FileKind, How, Note, Now, Replace, Request, Target, Time,
    When,
};
use super::served::Served;
use super::server::{self, FileServer};
use super::tree::Access;
use super::watch;

const READ: How = How {
    read: true,
    write: false,
    empty: false,
    create: false,
    new: false,
};
const CHANGE: How = How {
    write: true,
    ..READ
};
const CREATE: How = How {
    create: true,
    ..CHANGE
};

impl World {
    /// The last answer. Of a change only the state after it.
    fn ask(&self, request: Request) -> Answer {
        self.ask_with(request, b"")
    }

    fn ask_with(&self, request: Request, content: &[u8]) -> Answer {
        match self.all(request, content).pop().unwrap().answer {
            Answer::Written { after, .. } => Answer::Attributes(after),
            answer => answer,
        }
    }

    fn look(&self, path: &str) -> Attributes {
        match self.ask(Request::Look(Target::Path(self.path(path)))) {
            Answer::Attributes(attributes) => attributes,
            other => panic!("{path}: {other:?}"),
        }
    }

    fn open(&self, path: &str, how: How) -> u64 {
        let path = self.path(path);
        let mode = 0o644;
        match self.ask(Request::Open { path, how, mode }) {
            Answer::Opened(handle, _) => handle,
            other => panic!("{other:?}"),
        }
    }

    fn write(&self, handle: u64, offset: u64, append: bool, content: &[u8]) -> Answer {
        let length = content.len() as u32;
        let request = Request::Write {
            handle,
            offset,
            append,
            length,
        };
        self.ask_with(request, content)
    }

    fn names(&self, path: &str) -> Vec<String> {
        let mut all = Vec::new();
        for reply in self.all(Request::List(self.path(path)), b"") {
            match reply.answer {
                Answer::Names(names) => {
                    all.extend(
                        names
                            .into_iter()
                            .map(|(name, _)| name.into_string().unwrap()),
                    );
                }
                Answer::Listed(0, _) => {}
                other => panic!("{path}: {other:?}"),
            }
        }
        all.sort();
        all
    }

    fn change(&self, path: &str, changes: Changes) -> Answer {
        let target = Target::Path(self.path(path));
        self.ask(Request::Change { target, changes })
    }

    /// Every request that could change this path.
    fn changes_of(&self, path: &str) -> Vec<Request> {
        let path = self.path(path);
        let other = self.path("lab/src/other");
        let open = |how| Request::Open {
            path: path.clone(),
            how,
            mode: 0o644,
        };
        let change = |changes| Request::Change {
            target: Target::Path(path.clone()),
            changes,
        };
        let rename = |from: &PathBuf, to: &PathBuf, replace| Request::Rename {
            from: from.clone(),
            to: to.clone(),
            replace,
        };
        let there = self.path("lab/src/a.txt");
        vec![
            open(CHANGE),
            open(CREATE),
            open(How {
                empty: true,
                ..CHANGE
            }),
            change(Changes {
                size: Some(0),
                ..Changes::default()
            }),
            change(Changes {
                mode: Some(0o777),
                ..Changes::default()
            }),
            change(Changes {
                modified: Some(When::Now),
                ..Changes::default()
            }),
            Request::Remove(path.clone()),
            Request::RemoveFolder(path.clone()),
            rename(&path, &other, Replace::Yes),
            rename(&there, &path, Replace::Yes),
            rename(&there, &path, Replace::Exchange),
            rename(&path, &there, Replace::Exchange),
            Request::AddName {
                from: path.clone(),
                to: other,
            },
            Request::AddName {
                from: there,
                to: path.join("new"),
            },
            Request::MakeFolder {
                path: path.join("new"),
                mode: 0o755,
            },
            Request::MakeLink {
                path: path.join("new"),
                target: "/".into(),
            },
        ]
    }
}

fn error(errno: Errno) -> Answer {
    Answer::Error(errno.raw_os_error() as u16)
}

fn text(folder: &Path, path: &str) -> String {
    fs::read_to_string(folder.join(path)).unwrap()
}

// ---- The list ------------------------------------------------------------

fn write(folder: &Path, path: &str, content: &str) {
    let path = folder.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

/// The list of a lab file in `lab`, with the paths below this folder.
fn list_of(root: &Path, lab: &str) -> anyhow::Result<List> {
    write(root, "lab/vmlab.wcl", &format!("import <vmlab.wcl>\n{lab}"));
    of_lab_in(&root.join("lab"), &root.join("home"), &[root.join("own")])
}

fn rights(root: &Path, list: &List) -> Vec<(String, Right)> {
    let entry = |(path, allowed): (&PathBuf, &super::list::Allowed)| {
        let path = path.strip_prefix(root).unwrap();
        (path.to_str().unwrap().to_owned(), allowed.right)
    };
    list.paths.iter().map(entry).collect()
}

fn folder() -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    (folder, root)
}

#[test]
fn f8_the_list_has_what_the_lab_file_names_and_nothing_else() {
    let (_folder, root) = folder();
    for path in [
        "a.iso",
        "b.img",
        "logo.png",
        "vars.fd",
        "media/x",
        "disk/x",
        "book/playbook.wcl",
        "setup.jrh",
        "event.jrh",
        "first.jrh",
        "base.iso",
        "unused",
    ] {
        write(&root, &format!("lab/{path}"), "");
    }
    write(&root, "lab/more.wcl", "let unused = 1\n");
    write(&root, "home/shared/x", "");
    write(&root, "data/x", "");
    let more = root.join("data").display().to_string();
    let list = list_of(
        &root,
        &format!(
            r#"import "more.wcl"
lab "demo" {{
  vm "a" {{
    template = "x86_64/a"
    cdrom = "a.iso"
    floppy = "./b.img"
    boot_logo = "logo.png"
    secure_boot_vars = "vars.fd"
    nic {{ nat = true }}
    disk "d" {{ from = "disk" }}
    media {{ kind = "iso" from = "media" }}
    share {{ host = "~/shared" guest = "/s" }}
    provision "setup.jrh" {{ }}
    playbook "book" {{ play = "p" }}
  }}
  container "c" {{
    image = "x"
    volume {{ host = "{more}" target = "/d" read_only = true }}
    volume {{ name = "kept" target = "/k" }}
  }}
  on "vm.crashed" {{ run = "event.jrh" }}
}}
template "t" {{
  arch = "x86_64"
  version = "1"
  first_boot = "first.jrh"
  source "iso" {{ path = "base.iso" }}
}}
"#
        ),
    )
    .unwrap();
    let mut expected = vec![
        ("data".to_owned(), Right::Read),
        ("home/shared".to_owned(), Right::Write),
        ("lab".to_owned(), Right::Write),
    ];
    for path in [
        "a.iso",
        "b.img",
        "base.iso",
        "book",
        "disk",
        "event.jrh",
        "first.jrh",
        "logo.png",
        "media",
        "more.wcl",
        "setup.jrh",
        "vars.fd",
    ] {
        expected.push((format!("lab/{path}"), Right::Read));
    }
    assert_eq!(rights(&root, &list), expected);
    let outside: Vec<_> = list.outside().map(|(_, allowed)| &*allowed.by).collect();
    assert_eq!(outside, ["container \"c\": volume", "vm \"a\": share"]);
    assert!(list.hidden.contains(&root.join("lab/.vmlab")));
}

const LAB_WITH: fn(&str) -> String = |fields| {
    format!(r#"lab "demo" {{ vm "a" {{ template = "x86_64/a" nic {{ nat = true }} {fields} }} }}"#)
};

#[test]
fn f8_two_names_for_one_path_get_the_right_that_one_of_them_needs() {
    let (_folder, root) = folder();
    write(&root, "lab/data/x", "");
    let shares = LAB_WITH(
        r#"share { host = "data" guest = "/a" readonly = true }
           share { host = "./data/../data" guest = "/b" }
           share { host = "." guest = "/c" readonly = true }"#,
    );
    let list = list_of(&root, &shares).unwrap();
    let both = [
        ("lab".to_owned(), Right::Write),
        ("lab/data".to_owned(), Right::Write),
    ];
    assert_eq!(rights(&root, &list), both);
}

#[test]
fn f8_a_folder_of_vmlab_is_no_part_of_a_lab() {
    let (_folder, root) = folder();
    write(&root, "own/servers/lab/key", SECRET);
    symlink(root.join("own/servers"), root.join("plain")).unwrap();
    for host in ["../own", "../own/servers/lab", "../plain", ".vmlab"] {
        fs::create_dir_all(root.join("lab/.vmlab")).unwrap();
        let share = LAB_WITH(&format!(r#"share {{ host = "{host}" guest = "/a" }}"#));
        let error = list_of(&root, &share).unwrap_err().to_string();
        assert!(
            error.contains("a folder of vmlab itself"),
            "{host}: {error}"
        );
    }
}

#[test]
fn f8_the_working_data_of_the_other_labs_is_hidden_too() {
    let (folder, root) = folder();
    write(&root, "data/work/other-0123/disk.qcow2", SECRET);
    write(&root, "data/plain", "plain");
    write(&root, "lab/src/a.txt", "hello");
    symlink(root.join("data/work"), root.join("work")).unwrap();
    let share = |host| LAB_WITH(&format!(r#"share {{ host = "{host}" guest = "/a" }}"#));
    let list_of = |lab: &str, host| {
        let content = format!("import <vmlab.wcl>\n{}", share(host));
        write(&root, &format!("{lab}/vmlab.wcl"), &content);
        // As `VMLAB_WORK_DIR` has it, here through a link.
        let work = root.join("work");
        of_lab_with_work(&root.join(lab), &root.join("home"), Some(&work))
    };
    for host in ["../data/work", "../data/work/other-0123", "../work"] {
        let error = list_of("lab", host).unwrap_err().to_string();
        assert!(
            error.contains("a folder of vmlab itself"),
            "{host}: {error}"
        );
    }
    let lists = ["lab", "second"].map(|lab| list_of(lab, "../data").unwrap());
    let world = World::with(folder, lists[0].clone());
    for list in &lists {
        world.serve(list.clone());
        assert_eq!(world.names("data"), ["plain"]);
        for path in ["data/work", "data/work/other-0123/disk.qcow2"] {
            let fetch = Request::Fetch {
                path: world.path(path),
                most: 100,
            };
            assert_eq!(world.ask(fetch), error(Errno::ACCESS), "{path}");
            for request in world.changes_of(path) {
                let text = format!("{request:?}");
                assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
            }
        }
    }
    assert_eq!(text(&root, "data/work/other-0123/disk.qcow2"), SECRET);
}

/// Nothing of this folder can be read or changed.
fn is_hidden(world: &World, path: &str) {
    for path in [path.to_owned(), format!("{path}/secret")] {
        for request in [
            Request::Look(Target::Path(world.path(&path))),
            Request::List(world.path(&path)),
            Request::Fetch {
                path: world.path(&path),
                most: 100,
            },
        ]
        .into_iter()
        .chain(world.changes_of(&path))
        {
            let text = format!("{request:?}");
            assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
        }
    }
    let content = fs::read_to_string(world.path(path).join("secret"));
    assert_eq!(content.unwrap(), SECRET);
}

#[test]
fn f8_the_folder_that_a_linked_vmlab_folder_leads_to_is_hidden() {
    // On another disk, through a second link, and in the lab folder itself.
    for (target, real) in [
        ("../data/disks", "data/disks"),
        ("../short", "data/disks"),
        ("disks", "lab/disks"),
    ] {
        let (folder, root) = folder();
        write(&root, &format!("{real}/secret"), SECRET);
        write(&root, "data/plain", "plain");
        write(&root, "lab/src/a.txt", "hello");
        symlink("data/disks", root.join("short")).unwrap();
        symlink(target, root.join("lab/.vmlab")).unwrap();
        for host in [target, ".vmlab", &format!("{target}/secret")] {
            let share = LAB_WITH(&format!(r#"share {{ host = "{host}" guest = "/a" }}"#));
            let error = list_of(&root, &share).unwrap_err().to_string();
            assert!(
                error.contains("a folder of vmlab itself"),
                "{host}: {error}"
            );
        }
        let share = LAB_WITH(r#"share { host = "../data" guest = "/a" }"#);
        let list = list_of(&root, &share).unwrap();
        let world = World::with(folder, list);
        is_hidden(&world, real);
        assert_eq!(world.names("data"), ["plain"]);
        assert_eq!(world.names("lab"), ["config", "src", "vmlab.wcl"]);
        for request in world.changes_of("lab/.vmlab") {
            let text = format!("{request:?}");
            assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
        }
        assert_eq!(
            fs::read_link(root.join("lab/.vmlab")).unwrap(),
            Path::new(target)
        );
    }
}

#[test]
fn f8_a_link_on_the_way_to_a_folder_of_vmlab_stays() {
    // The lab folder is the home folder, and its `.config` is a link.
    let (folder, root) = folder();
    write(&root, "lab/dots/config/vmlab/secret", SECRET);
    write(&root, "lab/src/a.txt", "hello");
    write(
        &root,
        "lab/vmlab.wcl",
        &format!("import <vmlab.wcl>\n{}", LAB_WITH("")),
    );
    symlink("dots/config", root.join("lab/.config")).unwrap();
    let list = of_lab_in(
        &root.join("lab"),
        &root.join("lab"),
        &[root.join("lab/.config/vmlab")],
    )
    .unwrap();
    let world = World::with(folder, list);
    is_hidden(&world, "lab/dots/config/vmlab");
    let link = world.path("lab/.config");
    let other = world.path("lab/other");
    let make = Request::MakeLink {
        path: other.clone(),
        target: "src".into(),
    };
    assert!(matches!(world.ask(make), Answer::Attributes(_)));
    let rename = |from: &Path, to: &Path, replace| Request::Rename {
        from: from.into(),
        to: to.into(),
        replace,
    };
    for request in [
        Request::Remove(link.clone()),
        rename(&link, &world.path("lab/new"), Replace::No),
        rename(&other, &link, Replace::Yes),
        rename(&other, &link, Replace::Exchange),
        rename(&world.path("lab/dots"), &world.path("lab/new"), Replace::No),
    ] {
        let text = format!("{request:?}");
        assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
    }
    // It can still be read, and another link can be removed.
    let read = world.ask(Request::ReadLink(link));
    assert_eq!(read, Answer::Link("dots/config".into()));
    assert_eq!(world.ask(Request::Remove(other)), Answer::Done);
}

#[test]
fn f10_outside_is_judged_by_the_real_path_after_all_links() {
    let (_folder, root) = folder();
    write(&root, "disk/images/win.iso", "");
    symlink(root.join("disk"), root.join("lab-disk")).unwrap();
    fs::create_dir(root.join("lab")).unwrap();
    symlink("../lab-disk/images", root.join("lab/iso")).unwrap();
    let cdrom = LAB_WITH(r#"cdrom = "iso/win.iso""#);
    let list = list_of(&root, &cdrom).unwrap();
    let outside: Vec<_> = list.outside().map(|(path, _)| path.clone()).collect();
    assert_eq!(outside, [root.join("disk/images/win.iso")]);
    // The kernel of the server needs the links on the way.
    let links = [
        (root.join("lab/iso"), PathBuf::from("../lab-disk/images")),
        (root.join("lab-disk"), root.join("disk")),
    ];
    assert_eq!(list.links, links.into());

    // Another target is another path, so it needs another yes.
    write(&root, "other/images/win.iso", "");
    fs::remove_file(root.join("lab-disk")).unwrap();
    symlink(root.join("other"), root.join("lab-disk")).unwrap();
    let list = list_of(&root, &cdrom).unwrap();
    let outside: Vec<_> = list.outside().map(|(path, _)| path.clone()).collect();
    assert_eq!(outside, [root.join("other/images/win.iso")]);

    // A ring of links ends, and does not hang.
    fs::remove_file(root.join("lab-disk")).unwrap();
    symlink("lab-disk", root.join("lab-disk")).unwrap();
    let error = format!("{:#}", list_of(&root, &cdrom).unwrap_err());
    assert!(error.contains("too many links"), "{error}");
}

#[test]
fn f10_a_path_that_is_not_there_is_neither_asked_for_nor_served() {
    let (folder, root) = folder();
    fs::create_dir(root.join("disk")).unwrap();
    let lab = LAB_WITH(r#"cdrom = "../disk/new.iso" floppy = "new.img""#);
    let list = list_of(&root, &lab).unwrap();
    assert_eq!(list.outside().count(), 0);
    assert_eq!(list.missing, [root.join("disk/new.iso")].into());
    let world = World::over(folder);
    let look = |path| world.ask(Request::Look(Target::Path(world.path(path))));
    assert_eq!(look("disk/new.iso"), error(Errno::NOENT));
    assert_eq!(look("disk/other"), error(Errno::ACCESS));
    assert_eq!(world.names("disk"), [""; 0]);
    // When it comes later, nobody has accepted it.
    write(&root, "disk/new.iso", SECRET);
    assert_eq!(look("disk/new.iso"), error(Errno::NOENT));
    // One in the lab folder needs no yes.
    write(&root, "lab/new.img", "");
    world.look("lab/new.img");
}

// ---- The labs in use -----------------------------------------------------

#[test]
fn f9_a_running_lab_keeps_its_paths_until_it_is_down() {
    let world = World::new();
    let read = || world.ask(Request::Look(Target::Path(world.path("iso/win.iso"))));
    // The lab file changed, and the user ran a command again.
    let without = |right| {
        let mut list = world.list.clone();
        list.paths.remove(&world.path("iso/win.iso"));
        list.paths.get_mut(&world.path("lab/src")).unwrap().right = right;
        list
    };
    world.served.allow(without(Right::Read)).unwrap();
    assert!(matches!(read(), Answer::Attributes(_)));
    world.open("lab/src/a.txt", CHANGE);

    // So does a client program that was started again.
    let again = Served::open(&world.servers, "lab").unwrap();
    let labs = |served: &Served| {
        let view = served.view();
        let lab = &view.labs.labs[&world.list.lab];
        (lab.stamp, lab.list.clone())
    };
    assert_eq!(labs(&again), labs(&world.served));

    // An answer about an older run changes nothing.
    let (stamp, _) = labs(&world.served);
    let release = |stamp| {
        let lab = world.list.lab.clone();
        world.ask(Request::Release { lab, stamp })
    };
    assert_eq!(release(stamp - 1), Answer::Done);
    assert!(matches!(read(), Answer::Attributes(_)));

    let handle = world.open("lab/src/a.txt", CHANGE);
    assert_eq!(release(stamp), Answer::Done);
    assert_eq!(read(), error(Errno::ACCESS));
    // What was open is closed to the server too.
    assert_eq!(world.write(handle, 0, false, b"x"), error(Errno::ACCESS));
    assert!(world.served.is_empty());
    assert!(Served::open(&world.servers, "lab").unwrap().is_empty());
    // The next run has only what the lab file names now.
    world.served.allow(without(Right::Read)).unwrap();
    assert_eq!(read(), error(Errno::ACCESS));
    let path = world.path("lab/src/a.txt");
    let open = Request::Open {
        path,
        how: CHANGE,
        mode: 0,
    };
    assert_eq!(world.ask(open), error(Errno::ACCESS));
}

#[test]
fn f10_nothing_is_served_that_is_not_accepted_on_the_disk() {
    let world = World::new();
    let mut list = world.list.clone();
    let more = super::list::Allowed {
        right: Right::Write,
        by: String::new(),
    };
    // A larger right is another question.
    for path in ["iso/win.iso", "outside"] {
        let old = list.paths.insert(world.path(path), more.clone());
        let refused = world.served.allow(list.clone()).unwrap_err().to_string();
        assert!(refused.contains("not accepted"), "{refused}");
        match old {
            Some(old) => list.paths.insert(world.path(path), old),
            None => list.paths.remove(&world.path(path)),
        };
    }
    // Who takes a yes back takes it from the next program too.
    fs::remove_file(world.servers.folder().join("paths.json")).unwrap();
    let again = Served::open(&world.servers, "lab").unwrap();
    let paths = again.view().labs.labs[&list.lab].list.paths.clone();
    assert!(!paths.contains_key(&world.path("iso/win.iso")));
    assert!(paths.contains_key(&list.lab));
    // A list that cannot be read is no empty one (K3).
    fs::write(world.servers.folder().join("paths.json"), "{").unwrap();
    assert!(Accepted::load(&world.servers).is_err());
    assert!(Served::open(&world.servers, "lab").is_err());
    assert!(world.served.allow(list).is_err());
}

#[test]
fn f10_a_yes_that_is_taken_back_makes_no_right_larger() {
    let world = World::new();
    write(&world.root, "outside/ro/fixed", "fixed");
    let mut list = world.list.clone();
    for (path, right) in [("outside", Right::Write), ("outside/ro", Right::Read)] {
        let by = String::new();
        list.paths
            .insert(world.path(path), super::list::Allowed { right, by });
    }
    world.serve(list.clone());
    let file = world.servers.folder().join("paths.json");
    let mut accepted: serde_json::Value =
        serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let lab = accepted["labs"][list.lab.to_str().unwrap()]
        .as_object_mut()
        .unwrap();
    lab.remove(world.path("outside/ro").to_str().unwrap())
        .unwrap();
    fs::write(&file, accepted.to_string()).unwrap();
    let again = Served::open(&world.servers, "lab").unwrap();
    let view = again.view();
    let access = |path: &str| view.tree.access(&world.path(path)) == Access::Allowed(Right::Write);
    assert!(access("outside/secret"));
    assert!(!access("outside/ro/fixed"));
}

#[test]
fn f9_a_server_that_was_forgotten_does_not_come_back() {
    let world = World::new();
    let entry = world.servers.folder().join("lab");
    fs::remove_dir_all(&entry).unwrap();
    assert!(world.served.allow(world.list.clone()).is_err());
    assert!(!entry.exists());
}

// ---- What is allowed -----------------------------------------------------

#[test]
fn f8_the_server_can_ask_for_the_list_and_not_change_it() {
    let world = World::new();
    let replies = world.all(Request::Allowed, b"");
    let Answer::Allowed {
        lab, home, paths, ..
    } = &replies[0].answer
    else {
        panic!("{replies:?}");
    };
    assert_eq!((lab, home), (&world.list.lab, &world.path("home")));
    let expected: Vec<_> = world.list.paths.iter().collect();
    let expected = expected
        .into_iter()
        .map(|(path, of)| (path.clone(), of.right));
    assert_eq!(*paths, expected.collect::<Vec<_>>());
}

#[test]
fn f8_the_folders_of_vmlab_are_never_served() {
    let world = World::new();
    let hidden = [".vmlab", "config"].map(str::to_owned);
    assert!(!world.names("lab").iter().any(|name| hidden.contains(name)));
    for path in [
        "lab/.vmlab",
        "lab/.vmlab/secret",
        "lab/config",
        "lab/config/servers",
    ] {
        for request in [
            Request::Look(Target::Path(world.path(path))),
            Request::List(world.path(path)),
            Request::Fetch {
                path: world.path(path),
                most: 100,
            },
        ] {
            assert_eq!(world.ask(request), error(Errno::ACCESS), "{path}");
        }
        for request in world.changes_of(path) {
            let text = format!("{request:?}");
            assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
        }
    }
    // Also not when the server makes the folder first.
    fs::remove_dir_all(world.path("lab/.vmlab")).unwrap();
    let make = Request::MakeFolder {
        path: world.path("lab/.vmlab"),
        mode: 0o755,
    };
    assert_eq!(world.ask(make), error(Errno::ACCESS));
}

#[test]
fn f8_f11_the_longest_path_decides_about_writing() {
    let world = World::new();
    let before = fs::metadata(world.path("lab/ro/fixed")).unwrap();
    for path in [
        "lab/ro",
        "lab/ro/fixed",
        "lab/scripts/setup.jrh",
        "iso/win.iso",
    ] {
        for request in world.changes_of(path) {
            let text = format!("{request:?}");
            let answer = world.ask(request);
            // Below a file there is nothing.
            let is_refused = answer == error(Errno::ACCESS) || answer == error(Errno::NOTDIR);
            assert!(is_refused, "{text}: {answer:?}");
        }
    }
    let after = fs::metadata(world.path("lab/ro/fixed")).unwrap();
    assert_eq!(
        (before.ctime(), before.ctime_nsec()),
        (after.ctime(), after.ctime_nsec())
    );
    // Reading works, and so does writing beside them.
    world.open("lab/ro/fixed", READ);
    world.open("lab/scripts/new", CREATE);
}

#[test]
fn f11_a_folder_with_a_protected_path_keeps_its_name() {
    let world = World::new();
    // Under another name the file would have the right of the lab folder.
    let to = world.path("lab/moved");
    for (from, to) in [("lab/scripts", "lab/moved"), ("lab", "lab/moved")] {
        let request = Request::Rename {
            from: world.path(from),
            to: world.path(to),
            replace: Replace::Yes,
        };
        assert_eq!(world.ask(request), error(Errno::ACCESS));
    }
    // Nor may another folder take its place.
    fs::create_dir(&to).unwrap();
    for (from, to) in [("lab/moved", "lab/scripts"), ("lab/src", "lab/moved")] {
        let request = Request::Rename {
            from: world.path(from),
            to: world.path(to),
            replace: Replace::Exchange,
        };
        assert_eq!(world.ask(request), error(Errno::ACCESS));
    }
    assert!(world.path("lab/scripts/setup.jrh").exists());
}

#[test]
fn f11_only_a_folder_can_come_above_a_protected_path() {
    let world = World::new();
    // As a home folder that has no `~/.local/share` yet.
    let mut list = world.list.clone();
    list.hidden.insert(world.path("lab/local/share/vmlab"));
    world.serve(list);
    let place = || world.path("lab/local");
    for request in [
        Request::MakeLink {
            path: place(),
            target: "src".into(),
        },
        Request::AddName {
            from: world.path("lab/src/a.txt"),
            to: place(),
        },
        Request::Open {
            path: place(),
            how: CREATE,
            mode: 0o644,
        },
        Request::Rename {
            from: world.path("lab/src"),
            to: place(),
            replace: Replace::No,
        },
    ] {
        let text = format!("{request:?}");
        assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
    }
    for (path, is_made) in [
        ("lab/local", true),
        ("lab/local/share", true),
        ("lab/local/share/vmlab", false),
    ] {
        let make = Request::MakeFolder {
            path: world.path(path),
            mode: 0o755,
        };
        let answer = world.ask(make);
        assert_eq!(
            matches!(answer, Answer::Attributes(_)),
            is_made,
            "{answer:?}"
        );
    }
}

/// The disk of the home folder can have a second mount, and the lab lies in that.
#[test]
fn f8_another_path_to_the_folders_above_vmlabs_own_ones_changes_nothing() {
    let world = World::new();
    write(&world.root, "lab/home/.config/vmlab/secret", SECRET);
    write(&world.root, "lab/home/dots/state", "");
    symlink("dots", world.path("lab/home/.local")).unwrap();
    // The test cannot mount. The list has the names behind a link as they are,
    // which leads to the same folders by another path too.
    symlink("lab", world.path("first")).unwrap();
    fs::create_dir(world.path("lab/free")).unwrap();
    let mut list = world.list.clone();
    for path in ["first/home/.config/vmlab", "first/home/.new/share/vmlab"] {
        list.hidden.insert(world.path(path));
    }
    list.held.insert(world.path("first/home/.local"));
    world.serve(list);
    is_hidden(&world, "lab/home/.config/vmlab");
    let rename = |from: &str, to: &str, replace| Request::Rename {
        from: world.path(from),
        to: world.path(to),
        replace,
    };
    let link = |path: &str| Request::MakeLink {
        path: world.path(path),
        target: "src".into(),
    };
    for request in [
        rename("lab/home/.config", "lab/home/old", Replace::No),
        rename("lab/home", "lab/old", Replace::No),
        rename("lab/free", "lab/home/.config", Replace::Exchange),
        rename("lab/home/.local", "lab/home/old", Replace::No),
        rename("lab/free", "lab/home/.new", Replace::No),
        Request::Remove(world.path("lab/home/.local")),
        link("lab/home/.new"),
        // Else the next step would be a link in it.
        Request::MakeFolder {
            path: world.path("lab/home/.new"),
            mode: 0o755,
        },
    ] {
        let text = format!("{request:?}");
        assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
    }
    // What is beside them can be changed.
    assert_eq!(
        world.ask(rename("lab/home/dots", "lab/home/plain", Replace::No)),
        Answer::Done
    );
    assert!(matches!(
        world.ask(link("lab/home/other")),
        Answer::Attributes(_)
    ));
}

#[test]
fn f11_a_path_outside_of_the_list_is_refused() {
    let world = World::new();
    let paths = [
        world.path("outside/secret"),
        world.path("outside"),
        world.path("iso/secret"),
        world.path("iso/none"),
        "/etc/passwd".into(),
        world.root.with_file_name("none"),
    ];
    for path in paths {
        for request in [
            Request::Look(Target::Path(path.clone())),
            Request::List(path.clone()),
            Request::Fetch {
                path: path.clone(),
                most: 100,
            },
            Request::Open {
                path: path.clone(),
                how: CREATE,
                mode: 0o644,
            },
            Request::Space(path.clone()),
        ] {
            assert_eq!(
                world.ask(request),
                error(Errno::ACCESS),
                "{}",
                path.display()
            );
        }
    }
    // The way to an allowed path shows only what leads there (F1).
    assert_eq!(world.names("iso"), ["win.iso"]);
    let top = world.names("");
    assert_eq!(top, ["iso", "lab"]);
    assert_eq!(world.look("iso").mode & 0o222, 0);
    for request in world.changes_of("iso") {
        let text = format!("{request:?}");
        assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
    }
}

#[test]
fn f11_a_path_that_is_not_plain_is_refused() {
    let world = World::new();
    let lab = world.path("lab").display().to_string();
    let long = format!("{lab}/{}", "x/".repeat(3000));
    for (path, errno) in [
        (format!("{lab}/../outside/secret"), Errno::ACCESS),
        (format!("{lab}/src/../ro/fixed"), Errno::INVAL),
        (format!("{lab}/./src"), Errno::INVAL),
        (format!("{lab}//src"), Errno::INVAL),
        (format!("{lab}/src/"), Errno::INVAL),
        (format!("{lab}/src\0"), Errno::INVAL),
        ("lab".to_owned(), Errno::INVAL),
        (String::new(), Errno::INVAL),
        (long, Errno::NAMETOOLONG),
    ] {
        let answer = world.ask(Request::Look(Target::Path(path.clone().into())));
        let is_refused = answer == error(errno) || answer == error(Errno::INVAL);
        assert!(is_refused, "{path}: {answer:?}");
    }
}

#[test]
fn f11_a_file_that_was_opened_to_read_cannot_be_written() {
    let world = World::new();
    let handle = world.open("lab/src/a.txt", READ);
    assert_eq!(world.write(handle, 0, false, b"x"), error(Errno::BADF));
    let request = |changes| Request::Change {
        target: Target::Handle(handle),
        changes,
    };
    let size = Changes {
        size: Some(0),
        ..Changes::default()
    };
    assert_eq!(world.ask(request(size)), error(Errno::INVAL));
    // Of a read-only path also the times stay.
    let handle = world.open("lab/ro/fixed", READ);
    let changes = Changes {
        modified: Some(When::Now),
        mode: Some(0o777),
        ..Changes::default()
    };
    let target = Target::Handle(handle);
    let change = Request::Change { target, changes };
    assert_eq!(world.ask(change), error(Errno::ACCESS));
    assert_eq!(world.write(handle, 0, true, b"x"), error(Errno::BADF));
    assert_eq!(world.write(99, 0, true, b"x"), error(Errno::BADF));
    assert_eq!(text(&world.root, "lab/src/a.txt"), "hello");
}

#[test]
fn f11_an_open_file_becomes_read_only_when_its_path_does() {
    let world = World::new();
    let handle = world.open("lab/src/a.txt", CHANGE);
    assert!(matches!(
        world.write(handle, 0, false, b"H"),
        Answer::Attributes(_)
    ));
    // A new list gives the file itself only the right to read.
    let mut list = world.list.clone();
    let entry = super::list::Allowed {
        right: Right::Read,
        by: String::new(),
    };
    list.paths.insert(world.path("lab/src/a.txt"), entry);
    world.served.allow(list).unwrap();
    assert_eq!(world.write(handle, 0, false, b"x"), error(Errno::ACCESS));
    assert_eq!(text(&world.root, "lab/src/a.txt"), "Hello");
    let read = Request::Read {
        handle,
        offset: 0,
        length: 100,
    };
    assert_eq!(world.all(read, b"")[0].content, b"Hello");
}

// ---- Links ---------------------------------------------------------------

#[test]
fn f12_a_link_is_shown_and_never_followed() {
    let world = World::new();
    let link = |path| world.ask(Request::ReadLink(world.path(path)));
    assert_eq!(link("lab/in"), Answer::Link("src".into()));
    assert_eq!(link("lab/out"), Answer::Link("../outside".into()));
    assert_eq!(link("lab/src"), error(Errno::INVAL));
    assert_eq!(world.look("lab/out").kind, FileKind::Link);
    for path in ["lab/in/a.txt", "lab/out/secret"] {
        let look = Request::Look(Target::Path(world.path(path)));
        assert_eq!(world.ask(look), error(Errno::ACCESS), "{path}");
        for request in world.changes_of(path) {
            let text = format!("{request:?}");
            assert_eq!(world.ask(request), error(Errno::ACCESS), "{text}");
        }
    }
    let open = Request::Open {
        path: world.path("lab/out"),
        how: READ,
        mode: 0,
    };
    assert_eq!(world.ask(open), error(Errno::LOOP));
    // One that the server makes has the same limits.
    let make = Request::MakeLink {
        path: world.path("lab/new"),
        target: world.path("outside/secret"),
    };
    assert!(matches!(world.ask(make), Answer::Attributes(_)));
    let fetch = Request::Fetch {
        path: world.path("lab/new"),
        most: 100,
    };
    assert_eq!(world.ask(fetch), error(Errno::LOOP));
}

#[test]
fn f12_the_server_finds_a_path_that_the_lab_file_names_through_a_link() {
    let (folder, root) = folder();
    write(&root, "disk/images/win.iso", "iso");
    symlink("disk", root.join("short")).unwrap();
    write(
        &root,
        "lab/vmlab.wcl",
        &format!(
            "import <vmlab.wcl>\n{}",
            LAB_WITH(r#"cdrom = "../short/images/win.iso""#)
        ),
    );
    let world = World::over(folder);
    assert_eq!(world.names(""), ["disk", "lab", "short"]);
    let link = || world.ask(Request::ReadLink(world.path("short")));
    assert_eq!(link(), Answer::Link("disk".into()));
    assert_eq!(world.look("disk/images/win.iso").size, 3);
    // Another link in its place is not the one that was looked at.
    fs::remove_file(world.path("short")).unwrap();
    symlink("/etc", world.path("short")).unwrap();
    assert_eq!(link(), error(Errno::ACCESS));
    assert_eq!(world.names(""), ["disk", "lab"]);
}

/// A folder and a link to the folder `outside` change their places all the time,
/// as fast as they can, while the server works below the name.
#[test]
fn f12_a_link_that_is_swapped_in_during_the_access_leads_nowhere() {
    let world = World::new();
    fs::create_dir(world.path("lab/swap")).unwrap();
    fs::write(world.path("lab/swap/secret"), "plain").unwrap();
    symlink("../outside", world.path("lab/other")).unwrap();
    let is_over = AtomicBool::new(false);
    let [here, there] = ["lab/swap", "lab/other"].map(|path| world.path(path));
    let (mut plain, mut refused) = (0, 0);
    /// Ends the other thread also when a check fails.
    struct End<'a>(&'a AtomicBool);
    impl Drop for End<'_> {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    std::thread::scope(|scope| {
        let _end = End(&is_over);
        scope.spawn(|| {
            let flags = rustix::fs::RenameFlags::EXCHANGE;
            let cwd = rustix::fs::CWD;
            while !is_over.load(Ordering::Relaxed) {
                rustix::fs::renameat_with(cwd, &here, cwd, &there, flags).unwrap();
            }
        });
        let end = std::time::Instant::now() + Duration::from_secs(20);
        let mut round = 0;
        while (plain < 500 || refused < 500) && std::time::Instant::now() < end {
            round += 1;
            let path = world.path("lab/swap/secret");
            let reply = world.all(Request::Fetch { path, most: 100 }, b"").pop();
            let reply = reply.unwrap();
            match reply.answer {
                Answer::Fetched(..) => {
                    assert_eq!(reply.content, b"plain");
                    plain += 1;
                }
                // It met the link, and looked again while that was there or not.
                answer => {
                    let is_refused = [Errno::ACCESS, Errno::NOTDIR].map(error).contains(&answer);
                    assert!(is_refused, "{answer:?}");
                    refused += 1;
                }
            }
            let path = world.path("lab/swap").join(format!("new-{round}"));
            for request in [
                Request::Open {
                    path: path.clone(),
                    how: CREATE,
                    mode: 0o644,
                },
                Request::MakeFolder {
                    path: path.with_extension("folder"),
                    mode: 0o755,
                },
                Request::Rename {
                    from: path.clone(),
                    to: path.with_extension("moved"),
                    replace: Replace::Yes,
                },
                Request::Remove(path.with_extension("moved")),
                Request::Remove(world.path("lab/swap/none")),
            ] {
                if let Answer::Opened(handle, _) = world.ask(request) {
                    world.write(handle, 0, false, b"x");
                    world.ask(Request::Close(handle));
                }
            }
        }
    });
    assert!(plain > 0 && refused > 0, "{plain} {refused}");
    assert_eq!(fs::read_dir(world.path("outside")).unwrap().count(), 1);
    assert_eq!(text(&world.root, "outside/secret"), SECRET);
}

// ---- Files ---------------------------------------------------------------

#[test]
fn f13_a_socket_a_pipe_and_a_device_are_shown_and_not_opened() {
    let world = World::new();
    let mode = nix::sys::stat::Mode::from_bits_truncate(0o644);
    nix::unistd::mkfifo(&world.path("lab/pipe"), mode).unwrap();
    let _socket = std::os::unix::net::UnixListener::bind(world.path("lab/socket")).unwrap();
    for (path, kind) in [
        ("lab/pipe", FileKind::Pipe),
        ("lab/socket", FileKind::Socket),
    ] {
        assert_eq!(world.look(path).kind, kind);
        for how in [READ, CHANGE, CREATE] {
            let path = world.path(path);
            let open = Request::Open { path, how, mode: 0 };
            // To open a pipe would wait for the other end.
            assert_eq!(world.ask(open), error(Errno::ACCESS));
        }
        let fetch = Request::Fetch {
            path: world.path(path),
            most: 100,
        };
        assert_eq!(world.ask(fetch), error(Errno::ACCESS));
        let mode = Changes {
            mode: Some(0o777),
            ..Changes::default()
        };
        assert_eq!(world.change(path, mode), error(Errno::ACCESS));
    }
    let names = world.names("lab");
    assert!(
        ["pipe", "socket"]
            .iter()
            .all(|name| names.contains(&(*name).to_owned()))
    );

    // Devices are there on each system, but only root can make one.
    let (folder, root) = folder();
    let lab = LAB_WITH(r#"floppy = "/dev/zero""#);
    write(
        &root,
        "lab/vmlab.wcl",
        &format!("import <vmlab.wcl>\n{lab}"),
    );
    let world = World::over(folder);
    let path = PathBuf::from("/dev/zero");
    let look = world.ask(Request::Look(Target::Path(path.clone())));
    let Answer::Attributes(attributes) = look else {
        panic!("{look:?}");
    };
    assert_eq!(attributes.kind, FileKind::CharacterDevice);
    assert_eq!(
        world.ask(Request::Fetch { path, most: 100 }),
        error(Errno::ACCESS)
    );
}

#[test]
fn f14_what_the_client_cannot_read_is_an_error() {
    if nix::unistd::geteuid().is_root() {
        return;
    }
    let world = World::new();
    fs::create_dir(world.path("lab/closed")).unwrap();
    fs::write(world.path("lab/closed/x"), "").unwrap();
    fs::write(world.path("lab/file"), "x").unwrap();
    let mode = |path: &str, mode| {
        fs::set_permissions(world.path(path), fs::Permissions::from_mode(mode)).unwrap();
    };
    mode("lab/file", 0);
    let fetch = || Request::Fetch {
        path: world.path("lab/file"),
        most: 100,
    };
    assert_eq!(world.all(fetch(), b"").len(), 1);
    assert_eq!(world.ask(fetch()), error(Errno::ACCESS));
    // It cannot be listed, or its names can be read and its files cannot.
    for closed in [0o000, 0o400] {
        mode("lab/closed", closed);
        let list = Request::List(world.path("lab/closed"));
        assert_eq!(world.ask(list), error(Errno::ACCESS), "{closed:o}");
    }
    mode("lab/closed", 0o700);
    assert_eq!(world.names("lab/closed"), ["x"]);
    // The error of the client is the one that the server gets.
    let list = Request::List(world.path("lab/src/a.txt"));
    assert_eq!(world.ask(list), error(Errno::NOTDIR));
    let remove = Request::RemoveFolder(world.path("lab/closed"));
    assert_eq!(world.ask(remove), error(Errno::NOTEMPTY));
}

#[test]
fn f14_a_large_folder_comes_in_parts_and_is_complete() {
    let world = World::new();
    fs::create_dir(world.path("lab/many")).unwrap();
    for number in 0..3000 {
        fs::write(world.path("lab/many").join(format!("file-{number:04}")), "").unwrap();
    }
    let replies = world.all(Request::List(world.path("lab/many")), b"");
    assert!(replies.len() > 3, "{} parts", replies.len());
    let longest = replies
        .iter()
        .map(|reply| reply.answer.encode(1, 1).len())
        .max();
    assert!(longest.unwrap() < 128 * 1024, "{longest:?}");
    let names = world.names("lab/many");
    assert_eq!(names.len(), 3000);
    assert_eq!(names[2999], "file-2999");
    // Nobody wants the rest.
    let mut count = 0;
    let list = Request::List(world.path("lab/many"));
    world.files.answer(list, b"", &mut |_| {
        count += 1;
        false
    });
    assert!(count <= 2, "{count}");
}

#[test]
fn f15_a_new_file_belongs_to_the_user_and_has_the_usual_rights() {
    let world = World::new();
    let usual = {
        let options = fs::File::create(world.path("lab/usual")).unwrap();
        options.metadata().unwrap()
    };
    let open = |path: &str, mode| Request::Open {
        path: world.path(path),
        how: CREATE,
        mode,
    };
    assert!(matches!(
        world.ask(open("lab/new", 0o666)),
        Answer::Opened(..)
    ));
    let new = fs::metadata(world.path("lab/new")).unwrap();
    assert_eq!((new.mode(), new.uid()), (usual.mode(), usual.uid()));

    // No program of another right comes over the connection.
    let Answer::Opened(_, attributes) = world.ask(open("lab/tool", 0o6755)) else {
        panic!("it can be made");
    };
    assert_eq!(attributes.mode & 0o6000, 0);
    let mode = |mode| Changes {
        mode: Some(mode),
        ..Changes::default()
    };
    let Answer::Attributes(attributes) = world.change("lab/tool", mode(0o6755)) else {
        panic!("it can be changed");
    };
    assert_eq!(attributes.mode, 0o755);
    let make = Request::MakeFolder {
        path: world.path("lab/folder"),
        mode: 0o7777,
    };
    let Answer::Attributes(attributes) = world.ask(make) else {
        panic!("it can be made");
    };
    assert_eq!(attributes.mode & 0o6000, 0);
    // One that the user has set stays.
    let own = fs::Permissions::from_mode(0o2755);
    fs::set_permissions(world.path("lab/folder"), own).unwrap();
    let Answer::Attributes(attributes) = world.change("lab/folder", mode(0o6750)) else {
        panic!("it can be changed");
    };
    assert_eq!(attributes.mode, 0o2750);
}

#[test]
fn files_are_read_and_written_as_on_a_disk() {
    let world = World::new();
    let handle = world.open("lab/new", CREATE);
    let size = |answer| match answer {
        Answer::Attributes(attributes) => attributes.size,
        other => panic!("{other:?}"),
    };
    assert_eq!(
        size(world.write(handle, 1 << 20, false, b"end")),
        (1 << 20) + 3
    );
    for offset in [u64::MAX, 1 << 63] {
        let answer = world.write(handle, offset, false, b"x");
        assert_eq!(answer, error(Errno::INVAL));
    }
    // The place does not count for it (D8).
    assert_eq!(size(world.write(handle, 0, true, b"more")), (1 << 20) + 7);
    let read = |offset, length| {
        let request = Request::Read {
            handle,
            offset,
            length,
        };
        world.all(request, b"").pop().unwrap().content
    };
    assert_eq!(read(1 << 20, 100), b"endmore");
    assert_eq!(read(1 << 30, 100), b"");
    assert_eq!(read(0, 4), [0; 4]);
    let seek = |offset, hole| {
        world.ask(Request::Seek {
            handle,
            offset,
            hole,
        })
    };
    assert!(matches!(seek(0, true), Answer::Offset(_)));
    assert!(matches!(seek(1 << 20, false), Answer::Offset(at) if at == 1 << 20));
    assert_eq!(seek(1 << 30, false), error(Errno::NXIO));
    assert_eq!(seek(u64::MAX, false), error(Errno::INVAL));

    let time = Time {
        seconds: 1_000_000_000,
        nanoseconds: 5,
    };
    let changes = Changes {
        size: Some(2),
        modified: Some(When::At(time)),
        ..Changes::default()
    };
    let Answer::Attributes(attributes) = world.change("lab/new", changes) else {
        panic!("it can be changed");
    };
    assert_eq!((attributes.size, attributes.modified), (2, time));
    // A link has times of its own.
    let times = Changes {
        size: None,
        ..changes
    };
    assert!(matches!(
        world.change("lab/in", times),
        Answer::Attributes(_)
    ));
    assert_eq!(world.look("lab/in").modified, time);
    assert_ne!(world.look("lab/src").modified, time);

    for content_only in [true, false] {
        let sync = Request::Sync {
            handle,
            content_only,
        };
        assert_eq!(world.ask(sync), Answer::Done);
    }
    let folder = Request::SyncFolder(world.path("lab/src"));
    assert_eq!(world.ask(folder), Answer::Done);

    // It loses its name, and is still open (D11).
    let link = Request::AddName {
        from: world.path("lab/new"),
        to: world.path("lab/second"),
    };
    assert!(matches!(world.ask(link), Answer::Attributes(of) if of.links == 2));
    for path in ["lab/new", "lab/second"] {
        assert_eq!(world.ask(Request::Remove(world.path(path))), Answer::Done);
    }
    let look = || world.ask(Request::Look(Target::Handle(handle)));
    assert!(matches!(look(), Answer::Attributes(of) if of.links == 0));
    assert_eq!(world.ask(Request::Close(handle)), Answer::Done);
    assert_eq!(look(), error(Errno::BADF));

    let fetch = |most| {
        let path = world.path("lab/src/a.txt");
        world.all(Request::Fetch { path, most }, b"").pop().unwrap()
    };
    assert_eq!(fetch(5).content, b"hello");
    assert!(matches!(fetch(4).answer, Answer::Fetched(of, None) if of.size == 5));
    let space = world.ask(Request::Space(world.path("lab")));
    assert!(matches!(space, Answer::Space(space) if space.blocks > 0));
    let rename = Request::Rename {
        from: world.path("lab/src/a.txt"),
        to: world.path("lab/vmlab.wcl"),
        replace: Replace::No,
    };
    assert_eq!(world.ask(rename), error(Errno::EXIST));
}

// ---- The channel ---------------------------------------------------------

/// A connection with a file server at the client. The other end is a program
/// that can send anything.
async fn connected(world: &World) -> (Connection, Connection, Channel) {
    connected_to(Arc::new(FileServer::new(world.served.clone(), WAIT))).await
}

async fn connected_to(files: Arc<FileServer>) -> (Connection, Connection, Channel) {
    let (near, far) = tokio::io::duplex(1 << 16);
    let client = Connection::start(near, Side::Client);
    let server = Connection::start(far, Side::Server);
    let taken = async { server.next().await.unwrap().accept() };
    let (channel, taken) = tokio::join!(client.open(Kind::Files, b""), taken);
    tokio::spawn(server::serve(channel.unwrap(), files));
    (client, server, taken)
}

async fn begin(channel: &mut Channel, session: u8) -> bool {
    let begin = Request::Begin {
        session: [session; 16],
        given_up: Vec::new(),
    };
    send(channel, 0, begin, b"").await;
    let (0, Answer::Begun { is_known, .. }, _) = receive(channel).await else {
        panic!("the session begins");
    };
    is_known
}

async fn send(channel: &mut Channel, number: u64, request: Request, content: &[u8]) {
    use tokio::io::AsyncWriteExt as _;

    channel
        .send_message(&request.encode(number, 0))
        .await
        .unwrap();
    channel.write_all(content).await.unwrap();
}

async fn receive(channel: &mut Channel) -> (u64, Answer, Vec<u8>) {
    use tokio::io::AsyncReadExt as _;

    let message = channel.read_message().await.unwrap().unwrap();
    let (number, _, answer) = Answer::decode(&message).unwrap();
    let mut content = vec![0; answer.content()];
    channel.read_exact(&mut content).await.unwrap();
    (number, answer, content)
}

#[tokio::test]
async fn requests_and_their_content_go_over_a_channel() {
    let world = World::new();
    let (_client, _server, mut channel) = connected(&world).await;
    assert!(!begin(&mut channel, 1).await);
    let open = Request::Open {
        path: world.path("lab/large"),
        how: CREATE,
        mode: 0o644,
    };
    send(&mut channel, 1, open, b"").await;
    let (1, Answer::Opened(handle, _), _) = receive(&mut channel).await else {
        panic!("it can be made");
    };
    // Many at a time, each with as much as one can have.
    let piece = |number: u64| vec![number as u8; CONTENT];
    let (mut from, mut to) = tokio::io::split(channel);
    let writes = async {
        for number in 0..40 {
            let write = Request::Write {
                handle,
                offset: number * CONTENT as u64,
                append: false,
                length: CONTENT as u32,
            };
            let message = write.encode(100 + number, 0);
            vmlab_link::conn::send_message(&mut to, &message)
                .await
                .unwrap();
            tokio::io::AsyncWriteExt::write_all(&mut to, &piece(number))
                .await
                .unwrap();
        }
    };
    let answers = async {
        let mut numbers = Vec::new();
        for _ in 0..40 {
            let message = vmlab_link::conn::read_message(&mut from).await;
            let (number, _, answer) = Answer::decode(&message.unwrap().unwrap()).unwrap();
            assert!(matches!(answer, Answer::Written { .. }), "{answer:?}");
            numbers.push(number - 100);
        }
        numbers.sort_unstable();
        numbers
    };
    let ((), numbers) = tokio::join!(writes, answers);
    assert_eq!(numbers, (0..40).collect::<Vec<_>>());
    let mut channel = from.unsplit(to);
    for number in [39, 0, 7] {
        let read = Request::Read {
            handle,
            offset: number * CONTENT as u64,
            length: CONTENT as u32,
        };
        send(&mut channel, number, read, b"").await;
        let (back, answer, content) = receive(&mut channel).await;
        assert_eq!((back, answer), (number, Answer::Content(CONTENT as u32)));
        assert!(content == piece(number));
    }
    // It ends in order.
    tokio::io::AsyncWriteExt::shutdown(&mut channel)
        .await
        .unwrap();
    assert_eq!(channel.read_message().await.unwrap(), None);
}

/// The number, the time and the answer. The kept one is the same in all three.
async fn ask_again(channel: &mut Channel, number: u64, oldest: u64, request: &Request) -> Vec<u8> {
    let message = request.encode(number, oldest);
    channel.send_message(&message).await.unwrap();
    channel.read_message().await.unwrap().unwrap()
}

#[tokio::test]
async fn d5_a_change_that_is_asked_for_twice_runs_once() {
    let world = World::new();
    let files = Arc::new(FileServer::new(world.served.clone(), WAIT));
    let make = Request::MakeFolder {
        path: world.path("lab/src/new"),
        mode: 0o755,
    };
    let open = Request::Open {
        path: world.path("lab/src/a.txt"),
        how: READ,
        mode: 0,
    };
    let answer = |message: &[u8]| Answer::decode(message).unwrap().2;
    let (_client, _server, mut channel) = connected_to(files.clone()).await;
    assert!(!begin(&mut channel, 1).await);
    let made = ask_again(&mut channel, 5, 5, &make).await;
    assert!(matches!(answer(&made), Answer::Attributes(_)), "{made:?}");
    let opened = ask_again(&mut channel, 6, 5, &open).await;
    let Answer::Opened(handle, _) = answer(&opened) else {
        panic!("{opened:?}");
    };
    drop(channel);

    // The answers got lost, and the server asks once more on the next channel.
    let (_client, _server, mut channel) = connected_to(files.clone()).await;
    assert!(begin(&mut channel, 1).await);
    assert_eq!(ask_again(&mut channel, 5, 5, &make).await, made);
    assert_eq!(ask_again(&mut channel, 6, 5, &open).await, opened);
    // The server has them, so this is another request with the same content.
    let next = ask_again(&mut channel, 7, 7, &make).await;
    assert_eq!(answer(&next), error(Errno::EXIST));
    drop(channel);

    // Nobody waits for the file any more, so it is closed.
    let look = Request::Look(Target::Handle(handle));
    let given_up = |numbers: Vec<u64>| Request::Begin {
        session: [1; 16],
        given_up: numbers,
    };
    let (_client, _server, mut channel) = connected_to(files.clone()).await;
    ask_again(&mut channel, 0, 0, &given_up(Vec::new())).await;
    let opened = ask_again(&mut channel, 8, 8, &open).await;
    let Answer::Opened(second, _) = answer(&opened) else {
        panic!("{opened:?}");
    };
    drop(channel);
    let (_client, _server, mut channel) = connected_to(files.clone()).await;
    ask_again(&mut channel, 0, 0, &given_up(vec![8])).await;
    let first = ask_again(&mut channel, 9, 8, &look).await;
    assert!(matches!(answer(&first), Answer::Attributes(_)));
    let look = Request::Look(Target::Handle(second));
    let second = ask_again(&mut channel, 10, 8, &look).await;
    assert_eq!(answer(&second), error(Errno::BADF));
    drop(channel);

    // Another link daemon has nothing open, and the first request says who asks.
    let (_client, _server, mut channel) = connected_to(files.clone()).await;
    assert!(!begin(&mut channel, 2).await);
    let look = Request::Look(Target::Handle(handle));
    let gone = ask_again(&mut channel, 1, 1, &look).await;
    assert_eq!(answer(&gone), error(Errno::BADF));
    drop(channel);
    let (_client, _server, mut channel) = connected_to(files).await;
    channel.send_message(&make.encode(2, 2)).await.unwrap();
    assert!(channel.read_message().await.is_err());
}

#[tokio::test]
async fn f16_nothing_is_told_of_a_folder_that_has_left_the_lab() {
    let world = World::new();
    fs::create_dir(world.path("lab/src/deep")).unwrap();
    let files = Arc::new(FileServer::new(world.served.clone(), WAIT));
    let (near, far) = tokio::io::duplex(1 << 20);
    let client = Connection::start(near, Side::Client);
    let server = Connection::start(far, Side::Server);
    let taken = async { server.next().await.unwrap().accept() };
    let (channel, mut notes) = tokio::join!(client.open(Kind::Changes, b""), taken);
    tokio::spawn(watch::serve(channel.unwrap(), files.clone()));
    let mut next = async || {
        let message = tokio::time::timeout(Duration::from_secs(20), notes.read_message()).await;
        Note::decode(&message.unwrap().unwrap().unwrap()).unwrap()
    };
    assert!(matches!(next().await, Note::Era(_)));
    // The folder above it is not watched, so nobody says that it moves.
    let list = |path| files.answer(Request::List(world.path(path)), b"", &mut |_| true);
    list("lab/src/deep");
    list("lab/scripts");
    let device = fs::metadata(world.path("lab/src/deep")).unwrap();
    fs::rename(world.path("lab/src"), world.path("outside/src")).unwrap();
    fs::write(world.path("outside/src/deep/private"), "x").unwrap();
    let Note::Unwatched { inode, .. } = next().await else {
        panic!("the folder is let go of");
    };
    assert_eq!(inode, device.ino());
    fs::write(world.path("outside/src/deep/other"), "x").unwrap();
    // The next word is about the lab.
    fs::write(world.path("lab/scripts/new"), "x").unwrap();
    let Note::Changed { name, .. } = next().await else {
        panic!("the change is told");
    };
    assert_eq!(name, "new");
}

/// A file only grows while it is opened again and again. What an open or a new name
/// says of it has all writes that have an older order.
#[test]
fn d10_an_open_beside_a_write_is_not_newer_than_it() {
    let world = World::new();
    let handle = world.open("lab/src/a.txt", CHANGE);
    let is_over = AtomicBool::new(false);
    let (file, name) = (world.path("lab/src/a.txt"), world.path("lab/src/name"));
    let (writes, looks) = std::thread::scope(|scope| {
        let looks = scope.spawn(|| {
            let mut looks = Vec::new();
            while !is_over.load(Ordering::SeqCst) {
                let (path, to) = (file.clone(), name.clone());
                let (from, how) = (path.clone(), READ);
                let open = Request::Open { path, how, mode: 0 };
                for request in [open, Request::AddName { from, to }] {
                    let reply = world.all(request, b"").pop().unwrap();
                    match reply.answer {
                        Answer::Opened(handle, of) => {
                            looks.push((reply.order, of.size));
                            world.ask(Request::Close(handle));
                        }
                        Answer::Attributes(of) => looks.push((reply.order, of.size)),
                        other => panic!("{other:?}"),
                    }
                }
                world.ask(Request::Remove(name.clone()));
            }
            looks
        });
        let write = |_| {
            let write = Request::Write {
                handle,
                offset: 0,
                append: true,
                length: 1,
            };
            let reply = world.all(write, b"x").pop().unwrap();
            let Answer::Written { after, .. } = reply.answer else {
                panic!("{:?}", reply.answer);
            };
            (reply.order, after.size)
        };
        let writes: Vec<_> = (0..20_000).map(write).collect();
        is_over.store(true, Ordering::SeqCst);
        (writes, looks.join().unwrap())
    });
    assert!(!looks.is_empty());
    for (order, size) in looks {
        let before = writes.partition_point(|(write, _)| *write < order);
        let least = before.checked_sub(1).map_or(0, |last| writes[last].1);
        assert!(size >= least, "{order}: {size} and not {least}");
    }
}

/// The server moves a folder while the messages about the files in it are made. They
/// are not gone.
#[test]
fn f16_no_file_is_gone_because_its_folder_was_moved() {
    let world = World::new();
    let files = &world.files;
    let (_, inotify) = files.watcher.begin();
    let inotify = inotify.unwrap();
    let events = || {
        let mut all = Vec::new();
        while let Ok(more) = inotify.read_events() {
            all.extend(more);
        }
        all
    };
    let [one, two] = ["lab/src/one", "lab/src/two"].map(|path| world.path(path));
    fs::create_dir(&one).unwrap();
    for (from, to) in [(&one, &two), (&two, &one)].repeat(3) {
        watch::notes(files, events());
        world.ask(Request::List(from.clone()));
        for number in 0..500 {
            fs::write(from.join(number.to_string()), "x").unwrap();
        }
        let events = events();
        let start = files.clock.load(Ordering::SeqCst);
        let notes = std::thread::scope(|scope| {
            let notes = scope.spawn(|| watch::notes(files, events));
            // Each message takes one step of the clock, so this is among them.
            while files.clock.load(Ordering::SeqCst) < start + 10 && !notes.is_finished() {
                std::hint::spin_loop();
            }
            world.ask(Request::Rename {
                from: from.clone(),
                to: to.clone(),
                replace: Replace::No,
            });
            notes.join().unwrap().unwrap()
        });
        for note in notes {
            let is_gone =
                matches!(&note, Note::Changed { folder, now: Now::Gone, .. } if folder == from);
            assert!(!is_gone, "{note:?}");
        }
    }
}

/// Of the room for watches the program takes one half, however many servers there are.
#[test]
fn f16_all_servers_together_watch_only_so_many_folders() {
    let world = World::new();
    let taken = Arc::new(AtomicU64::new(0));
    let clock = AtomicU64::new(0);
    let folder = |path: &str| std::os::fd::OwnedFd::from(fs::File::open(world.path(path)).unwrap());
    let [one, two] = [(); 2].map(|()| {
        let watcher = watch::Watcher::new(taken.clone());
        watcher.set_most(2);
        watcher.begin();
        watcher
    });
    let is_watched = |watcher: &watch::Watcher, path: &str| {
        watcher.watch(&world.path(path), &folder(path), &clock).0 != 0
    };
    assert!(is_watched(&one, "lab/src"));
    assert!(is_watched(&two, "lab/ro"));
    assert!(!is_watched(&one, "lab/scripts"));
    assert!(!is_watched(&two, "lab/scripts"));
    // One that lets go of its folders makes room for the other.
    one.end();
    assert!(is_watched(&two, "lab/scripts"));
}

#[tokio::test]
async fn f16_after_a_gap_nothing_is_watched_and_the_server_hears_of_it() {
    let world = World::new();
    let files = Arc::new(FileServer::new(world.served.clone(), WAIT));
    let (near, far) = tokio::io::duplex(1 << 20);
    let client = Connection::start(near, Side::Client);
    let server = Connection::start(far, Side::Server);
    let taken = async { server.next().await.unwrap().accept() };
    let (channel, mut notes) = tokio::join!(client.open(Kind::Changes, b""), taken);
    tokio::spawn(watch::serve(channel.unwrap(), files.clone()));
    let mut next = async || {
        let message = tokio::time::timeout(Duration::from_secs(20), notes.read_message()).await;
        Note::decode(&message.unwrap().unwrap().unwrap()).unwrap()
    };
    let list = || {
        let mut era = None;
        files.answer(Request::List(world.path("lab/src")), b"", &mut |reply| {
            if let Answer::Listed(of, _) = reply.answer {
                era = Some(of);
            }
            true
        });
        era.unwrap()
    };
    let Note::Era(first) = next().await else {
        panic!("an era begins");
    };
    assert_ne!(first, 0);
    assert_eq!(list(), first);
    fs::write(world.path("lab/src/a.txt"), "x").unwrap();
    let Note::Changed {
        name,
        now: Now::There(now),
        ..
    } = next().await
    else {
        panic!("the change is told");
    };
    assert_eq!((name.to_str(), now.size), (Some("a.txt"), 1));

    // More events than the kernel keeps.
    let most = fs::read_to_string("/proc/sys/fs/inotify/max_queued_events").unwrap();
    let most: usize = most.trim().parse().unwrap();
    if most <= 1 << 17 {
        let (one, two) = (world.path("lab/src/a.txt"), world.path("lab/src/b.txt"));
        // Nothing else runs in this program until the end, so nobody takes them.
        for _ in 0..=most / 4 {
            fs::rename(&one, &two).unwrap();
            fs::rename(&two, &one).unwrap();
        }
        let second = loop {
            if let Note::Era(era) = next().await {
                break era;
            }
        };
        assert_eq!(second, first + 1);
        assert_eq!(list(), second);
    }
    // The lists of the labs decide what a path is.
    let before = list();
    let stamp = world.served.view().labs.labs[&world.list.lab].stamp;
    world.served.release(&world.list.lab, stamp).unwrap();
    let after = loop {
        if let Note::Era(era) = next().await {
            break era;
        }
    };
    assert_eq!(after, before + 1);
}

#[tokio::test]
async fn m2_a_server_that_takes_no_answers_gets_no_more_work_done() {
    let world = World::new();
    let large = fs::File::create(world.path("lab/src/large")).unwrap();
    large.set_len(CONTENT as u64).unwrap();
    let (_client, _server, mut channel) = connected(&world).await;
    begin(&mut channel, 1).await;
    let open = Request::Open {
        path: world.path("lab/src/large"),
        how: READ,
        mode: 0,
    };
    send(&mut channel, 1, open, b"").await;
    let (1, Answer::Opened(handle, _), _) = receive(&mut channel).await else {
        panic!("the file opens");
    };
    const READS: u64 = 200;
    for number in 0..READS {
        let read = Request::Read {
            handle,
            offset: 0,
            length: CONTENT as u32,
        };
        send(&mut channel, 2 + number, read, b"").await;
    }
    let made = world.path("lab/src/made");
    let make = Request::MakeFolder {
        path: made.clone(),
        mode: 0o755,
    };
    send(&mut channel, 2 + READS, make, b"").await;
    // Else all answers would wait in the memory of the client.
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!made.exists());
    // Nothing is lost for a server that takes them later.
    for _ in 0..=READS {
        let next = tokio::time::timeout(Duration::from_secs(20), receive(&mut channel));
        assert!(!matches!(next.await.unwrap().1, Answer::Error(_)));
    }
    assert!(made.exists());
}

#[tokio::test]
async fn a_broken_message_ends_the_channel_and_not_the_connection() {
    let world = World::new();
    let mut large = Request::Read {
        handle: 1,
        offset: 0,
        length: CONTENT as u32,
    }
    .encode(1, 0);
    let end = large.len();
    large[end - 4..].copy_from_slice(&(CONTENT as u32 + 1).to_le_bytes());
    for message in [&b""[..], b"1234567812345678\xff", &large] {
        let (client, _server, mut channel) = connected(&world).await;
        begin(&mut channel, 1).await;
        channel.send_message(message).await.unwrap();
        let end = tokio::time::timeout(Duration::from_secs(10), channel.read_message()).await;
        assert!(end.unwrap().is_err());
        // The connection goes on.
        let next = tokio::join!(client.open(Kind::Status, b""), async {
            _server.next().await.unwrap().accept()
        });
        assert!(next.0.is_ok());
    }
}

#[test]
fn a_message_that_is_cut_or_too_long_is_broken() {
    let world = World::new();
    let mut messages = world.changes_of("lab/ro");
    messages.extend([
        Request::Allowed,
        Request::Release {
            lab: "/lab".into(),
            stamp: 3,
        },
        Request::Look(Target::Handle(3)),
        Request::Begin {
            session: [7; 16],
            given_up: vec![1, 2],
        },
        Request::Seek {
            handle: 1,
            offset: 2,
            hole: true,
        },
    ]);
    for request in messages {
        let message = request.encode(9, 8);
        assert_eq!(Request::decode(&message), Some((9, 8, request)));
        for length in 0..message.len() {
            assert_eq!(Request::decode(&message[..length]), None);
        }
        assert_eq!(Request::decode(&[&message[..], b"x"].concat()), None);
    }
    for request in [
        Request::Allowed,
        Request::Space(world.path("lab")),
        Request::List(world.path("lab")),
        Request::Look(Target::Path(world.path("lab"))),
        Request::ReadLink(world.path("lab/in")),
        Request::Fetch {
            path: world.path("lab/src/a.txt"),
            most: 100,
        },
    ] {
        for reply in world.all(request, b"") {
            let message = reply.answer.encode(9, 8);
            assert_eq!(Answer::decode(&message), Some((9, 8, reply.answer)));
            for length in 0..message.len() {
                assert_eq!(Answer::decode(&message[..length]), None);
            }
        }
    }
}

/// Holds the served lists for the tests that need only them.
#[tokio::test]
async fn who_waits_for_a_lab_learns_of_it() {
    let world = World::new();
    world.served.wait(true).await;
    let served: Arc<Served> = world.served.clone();
    let waits = tokio::spawn(async move { served.wait(false).await });
    let stamp = world.served.view().labs.labs[&world.list.lab].stamp;
    world.served.release(&world.list.lab, stamp).unwrap();
    tokio::time::timeout(Duration::from_secs(10), waits)
        .await
        .unwrap()
        .unwrap();
}

/// The server waits for each answer, so a request that fails in the middle has one too.
#[test]
fn a_panic_gives_an_error_as_the_answer() {
    let world = World::new();
    let list = Request::List(world.path("lab/src"));
    let mut answers = Vec::new();
    world.files.answer(list, b"", &mut |reply| {
        if matches!(reply.answer, Answer::Names(_)) {
            panic!("the test wants this one");
        }
        answers.push(reply.answer);
        true
    });
    assert_eq!(answers, [error(Errno::IO)]);
}
