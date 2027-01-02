//! The move with real files: on one file system, over two, and with a process
//! that ends at each step.

use std::os::unix::fs::PermissionsExt as _;
use std::process::Command;

use super::super::tests::{blank_base, meta, variant_meta, variant_overlay};
use super::*;
use crate::template::qimg;

const ARCH: &str = "x86_64";

/// Says where the folders are for the process that ends in the middle.
const HOME: &str = "VMLAB_TEST_MOVE_HOME";
const SHARED: &str = "VMLAB_TEST_MOVE_SHARED";
const STEP: &str = "VMLAB_TEST_MOVE_STEP";

struct Fixture {
    home: tempfile::TempDir,
    _shared: tempfile::TempDir,
    store: TemplateStore,
}

fn open(shared: &Path, home: &Path) -> TemplateStore {
    TemplateStore::shared(
        shared.into(),
        nix::unistd::getegid(),
        home.join("templates"),
    )
    .keeping_uses(home.join("uses.json"))
}

fn at(shared_in: &Path) -> Fixture {
    let home = tempfile::tempdir().unwrap();
    let shared = tempfile::tempdir_in(shared_in).unwrap();
    fs::set_permissions(shared.path(), fs::Permissions::from_mode(0o2770)).unwrap();
    // As the installer makes it.
    fs::write(shared.path().join(LOCK_FILE), "").unwrap();
    fs::set_permissions(
        shared.path().join(LOCK_FILE),
        fs::Permissions::from_mode(0o660),
    )
    .unwrap();
    Fixture {
        store: open(shared.path(), home.path()),
        home,
        _shared: shared,
    }
}

fn one_file_system() -> Fixture {
    at(&std::env::temp_dir())
}

/// `None` where the computer has no second one to write to.
fn two_file_systems() -> Option<Fixture> {
    let memory = Path::new("/dev/shm");
    let other = fs::metadata(memory).ok()?.dev() != fs::metadata(std::env::temp_dir()).ok()?.dev();
    if !other {
        eprintln!("skipping: /dev/shm is not another file system");
    }
    other.then(|| at(memory))
}

fn v(version: &str) -> StoredVersion {
    uses::stored(ARCH, "t", version)
}

impl Fixture {
    fn old(&self) -> PathBuf {
        self.home.path().join("templates/x86_64/t/1")
    }

    fn new_place(&self) -> PathBuf {
        self.store.root().join("x86_64/t/1")
    }

    /// `t@1` with a variant, and a disk of a lab on the variant.
    fn install(&self, store: &TemplateStore) {
        let dir = tempfile::tempdir().unwrap();
        blank_base(dir.path(), 1 << 20);
        let mut meta = meta(ARCH, "t", "1");
        let sha = sha256_file(&dir.path().join(DISK_FILE)).unwrap();
        meta.sha256 = Some(sha.clone());
        let variant = dir.path().join(variant_disk_rel("a"));
        fs::create_dir_all(variant.parent().unwrap()).unwrap();
        variant_overlay(variant.parent().unwrap());
        meta.variants = vec![super::super::super::meta::VariantMeta {
            sha256: sha256_file(&variant).unwrap(),
            ..variant_meta("a", true, &sha)
        }];
        store.install(dir.path(), &meta, false).unwrap();
    }

    fn installed() -> Self {
        Self::ready(one_file_system())
    }

    fn ready(f: Self) -> Self {
        f.install(f.store.private.as_ref().unwrap());
        let variant = f.old().join(variant_disk_rel("a"));
        assert!(variant.is_file());
        qimg::tool()
            .create_linked_clone(&variant, &f.clone())
            .unwrap();
        f
    }

    fn clone(&self) -> PathBuf {
        self.home.path().join("clone.qcow2")
    }

    /// The disk of the lab still opens, and its name for the template is as it
    /// was, which an older vmlab reads too.
    fn clone_works(&self) {
        let backing = qcow2_backing_file(&self.clone()).unwrap().unwrap();
        assert_eq!(
            Path::new(&backing),
            self.old().join(variant_disk_rel("a")),
            "the disk of a lab never changes"
        );
        qimg::tool().image_info(&self.clone()).unwrap();
        fs::read(&backing).unwrap();
    }

    /// Another account installed the same.
    fn copy_to_shared(&self) {
        let parent = self.new_place().parent().unwrap().to_path_buf();
        self.store.ensure_folder(&parent).unwrap();
        let done = Command::new("cp")
            .arg("-r")
            .args([self.old(), self.new_place()])
            .status();
        assert!(done.unwrap().success());
    }

    fn is_found_once(&self) {
        let found = self.store.list().unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        let found = self.store.installed(ARCH, "t", "1").unwrap().unwrap();
        assert!(found.disk_path.is_file());
    }

    fn is_moved(&self) {
        assert_eq!(fs::read_link(self.old()).unwrap(), self.new_place());
        assert!(self.new_place().is_dir());
        let left: Vec<_> = fs::read_dir(self.old().parent().unwrap())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(left, ["1"], "only the link is left");
        let disk = fs::metadata(self.new_place().join(DISK_FILE)).unwrap();
        assert_eq!(disk.mode() & 0o777, 0o440);
        let moved = self.store.moved_versions().unwrap();
        assert_eq!(moved.len(), 1);
        assert_eq!(moved[0].version, v("1"));
        self.is_found_once();
        self.clone_works();
    }
}

#[test]
fn a_version_moves_and_labs_find_it_at_the_old_place() {
    for f in [Some(one_file_system()), two_file_systems()] {
        let Some(f) = f.map(Fixture::ready) else {
            continue;
        };
        let plan = f.store.move_plan().unwrap().unwrap();
        assert_eq!(plan.staying, []);
        assert_eq!(plan.versions.len(), 1);
        assert_eq!(plan.from, uses::real(&f.home.path().join("templates")));
        assert_eq!(f.store.move_version(&v("1")).unwrap(), Moved::Moved);
        f.is_moved();
        assert!(f.store.move_plan().unwrap().unwrap().versions.is_empty());

        // V8: held for labs that nobody knows of, until the account says that
        // the list has all of them. Then the link has no use either.
        f.store.correct_uses().unwrap();
        assert!(f.store.is_marked(&v("1")));
        assert_eq!(f.store.forget_moved().unwrap().len(), 1);
        assert!(!f.store.is_marked(&v("1")));
        assert!(!f.old().is_symlink());
        assert!(f.new_place().is_dir());
    }
}

#[test]
fn an_unread_backing_file_keeps_the_moved_versions_held() {
    use crate::template::store_view::ScannedUses;

    let f = Fixture::installed();
    f.store.move_version(&v("1")).unwrap();
    let root = f.home.path();
    let lab = uses::Lab { root, data: root };
    let disk = root.join("disk.qcow2");
    qimg::tool().create_linked_clone(&f.clone(), &disk).unwrap();
    let disks = [(disk.clone(), disk.clone())];
    let saved = root.join("saved");
    fs::rename(f.clone(), &saved).unwrap();
    let mut found = ScannedUses {
        unread_disks: f.store.scan_disks(lab, &disks).unwrap(),
        moved: vec![v("1")],
        ..Default::default()
    };
    assert_eq!(found.unread_disks, [disk]);
    assert!(!found.can_forget_moved());
    assert!(f.store.is_marked(&v("1")));

    fs::rename(saved, f.clone()).unwrap();
    found.unread_disks = f.store.scan_disks(lab, &disks).unwrap();
    // A folder the scan could not enter still allows confirmation.
    found.unread.push(root.join("private"));
    assert!(found.can_forget_moved());
    f.store.forget_moved().unwrap();
    assert!(f.store.is_marked(&v("1")));
}

/// A link that a disk needs stays when the list has it.
#[test]
fn a_known_lab_keeps_the_version_and_its_link() {
    let f = Fixture::installed();
    f.store.move_version(&v("1")).unwrap();
    let lab = f.home.path().to_path_buf();
    let lab = uses::Lab {
        root: &lab,
        data: &lab,
    };
    f.store.note_disks(lab, &[(f.clone(), f.clone())]).unwrap();
    f.store.forget_moved().unwrap();
    assert!(f.store.is_marked(&v("1")));
    f.clone_works();
}

/// V5: the same content is there once, other content is there twice.
#[test]
fn the_same_version_in_both_stores() {
    for f in [Some(one_file_system()), two_file_systems()] {
        let Some(f) = f.map(Fixture::ready) else {
            continue;
        };
        f.copy_to_shared();
        f.store.share_tree(&f.new_place()).unwrap();
        assert_eq!(f.store.move_version(&v("1")).unwrap(), Moved::Linked);
        f.is_moved();
    }

    let f = Fixture::installed();
    f.copy_to_shared();
    let disk = f.new_place().join(variant_disk_rel("a"));
    let mut bytes = fs::read(&disk).unwrap();
    *bytes.last_mut().unwrap() ^= 1;
    fs::write(&disk, &bytes).unwrap();
    f.store.share_tree(&f.new_place()).unwrap();
    let Moved::Stays(why) = f.store.move_version(&v("1")).unwrap() else {
        panic!("the two are not the same");
    };
    assert!(why.contains("the same version with other content"), "{why}");
    assert!(f.old().is_dir() && !f.old().is_symlink());
    assert_eq!(fs::read(&disk).unwrap(), bytes, "both are as they were");
    f.clone_works();
}

/// V7: the own store is a link. The plan names the real folder, the links go
/// there, and a version that is not one of this account stays as it is.
/// `machine_install` of the e2e suite has the same with two real accounts.
#[test]
fn a_store_that_is_a_link() {
    for f in [Some(one_file_system()), two_file_systems()] {
        let Some(f) = f else {
            continue;
        };
        let (link, real) = (f.home.path().join("templates"), f.home.path().join("big"));
        fs::create_dir(&real).unwrap();
        symlink(&real, &link).unwrap();
        let f = Fixture::ready(f);
        // What a real lab has: the disk names the real folder.
        let variant = uses::real(&f.old()).join(variant_disk_rel("a"));
        let disk = f.home.path().join("disk.qcow2");
        qimg::tool().create_linked_clone(&variant, &disk).unwrap();

        let plan = f.store.move_plan().unwrap().unwrap();
        assert_eq!(plan.from, uses::real(&real));
        assert_eq!(plan.versions.len(), 1);
        assert_eq!(f.store.move_version(&v("1")).unwrap(), Moved::Moved);

        assert_eq!(
            fs::read_link(&link).unwrap(),
            real,
            "the link of the user stays"
        );
        assert_eq!(
            fs::read_link(real.join("x86_64/t/1")).unwrap(),
            f.new_place()
        );
        let backing = qcow2_backing_file(&disk).unwrap().unwrap();
        assert_eq!(Path::new(&backing), variant);
        qimg::tool().image_info(&disk).unwrap();
        fs::read(&backing).unwrap();
        f.is_found_once();
    }
}

/// What the shared store would refuse, or what is not for other accounts.
#[test]
fn what_cannot_be_shared_stays() {
    let stays = |change: &dyn Fn(&Fixture), said: &str| {
        let f = Fixture::installed();
        change(&f);
        let plan = f.store.move_plan().unwrap().unwrap();
        let [Staying { why, .. }] = &plan.staying[..] else {
            panic!("{said}: {plan:?}");
        };
        assert!(why.contains(said), "{why}");
        assert_eq!(
            f.store.move_version(&v("1")).unwrap(),
            Moved::Stays(why.clone())
        );
        assert!(!f.new_place().exists());
    };
    // A link in place of a folder: nothing behind it is moved or changed.
    stays(
        &|f| {
            let variants = f.old().join("variants");
            let away = f.home.path().join("away");
            fs::rename(&variants, &away).unwrap();
            symlink(&away, &variants).unwrap();
        },
        "variants is a link",
    );
    stays(
        &|f| {
            let disk = f.old().join(DISK_FILE);
            fs::hard_link(disk, f.home.path().join("second")).unwrap();
        },
        "disk.qcow2 is a link",
    );
    stays(
        &|f| fs::write(f.old().join(APPLE_DERIVED_FILE), "").unwrap(),
        "your Apple files",
    );
    stays(
        &|f| {
            let file = f.old().join(META_FILE);
            let text = fs::read_to_string(&file).unwrap();
            fs::write(&file, text.replace("\"t\"", "\"u\"")).unwrap();
        },
        "says that it is x86_64/u@1",
    );
    stays(
        &|f| {
            let disk = f.old().join(variant_disk_rel("a"));
            qimg::tool()
                .create_linked_clone(&f.old().join(DISK_FILE), &disk)
                .unwrap();
        },
        "a variant is not built on the disk beside it",
    );
}

#[test]
fn a_store_without_room_is_named_with_both_numbers() {
    assert_eq!(room_for(100 << 30), 105 << 30);
    let said = no_room(100 << 30, 50 << 30);
    assert!(said.contains("105") && said.contains("50"), "{said}");
}

/// Not a test of its own: the process of [`a_break_at_each_step`].
#[test]
#[ignore = "started by a_break_at_each_step"]
fn the_process_that_ends() {
    let Some(home) = std::env::var_os(HOME) else {
        return;
    };
    rustix::process::setrlimit(
        rustix::process::Resource::Core,
        rustix::process::Rlimit {
            current: Some(0),
            maximum: Some(0),
        },
    )
    .unwrap();
    let shared = PathBuf::from(std::env::var_os(SHARED).unwrap());
    let last = std::env::var(STEP).unwrap();
    open(&shared, Path::new(&home))
        .move_with(&v("1"), &|step| {
            if step == last {
                // As a loss of power: nothing is cleaned up.
                std::process::abort();
            }
        })
        .unwrap();
    panic!("the move has no step {last}");
}

/// V4: after a break at each step every lab works, and the same command ends the
/// move.
#[test]
fn a_break_at_each_step() {
    let same = |f: &Fixture| {
        f.copy_to_shared();
        f.store.share_tree(&f.new_place()).unwrap();
    };
    type Make = fn() -> Option<Fixture>;
    let one: Make = || Some(one_file_system());
    let cases: [(Make, bool, &[&str]); 3] = [
        (
            one,
            false,
            &["recorded", "shared", "link", "published", "linked"],
        ),
        (
            two_file_systems,
            false,
            &["copied", "published", "aside", "linked", "deleted"],
        ),
        (one, true, &["aside", "linked", "deleted"]),
    ];
    for (make, is_there, steps) in cases {
        for step in steps {
            let Some(f) = make().map(Fixture::ready) else {
                break;
            };
            if is_there {
                same(&f);
            }
            let out = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "--ignored", "--nocapture"])
                .arg("template::store::moving::tests::the_process_that_ends")
                .env(HOME, f.home.path())
                .env(SHARED, f.store.root())
                .env(STEP, step)
                .output()
                .unwrap();
            use std::os::unix::process::ExitStatusExt as _;
            assert!(!out.status.core_dumped());
            assert_eq!(
                out.status.signal(),
                Some(nix::libc::SIGABRT),
                "{step}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            // A new process, as after a restart. Its first look puts all right.
            let store = open(f.store.root(), f.home.path());
            assert_eq!(store.list().unwrap().len(), 1, "{step}");
            f.clone_works();
            store.move_plan().unwrap();
            let partial = fs::read_dir(store.root()).unwrap().flatten();
            let partial: Vec<_> = partial.map(|entry| entry.file_name()).collect();
            let prefix = crate::staging::STAGING_PREFIX;
            assert!(
                !partial
                    .iter()
                    .any(|name| name.to_string_lossy().starts_with(prefix)),
                "{step}: {partial:?}"
            );
            if !f.old().is_symlink() {
                let done = store.move_version(&v("1")).unwrap();
                assert!(!matches!(done, Moved::Stays(_)), "{step}: {done:?}");
            }
            f.is_moved();
        }
    }
}

/// The disk of the shared store can be one that is not mounted after the break.
#[test]
fn a_store_that_is_away_ends_no_move() {
    let f = Fixture::installed();
    let link = moved_path(&f.old());
    let (real, away) = (f.store.root().to_path_buf(), f.home.path().join("away"));
    symlink(f.new_place(), &link).unwrap();
    fs::rename(f.old(), f.home.path().join("version")).unwrap();
    fs::rename(&real, &away).unwrap();
    fs::create_dir(&real).unwrap();
    let private = f.store.private.as_ref().unwrap();
    private.recover_move(&f.old()).unwrap();
    assert!(link.is_symlink(), "nobody knows what the store has");
    fs::remove_dir(&real).unwrap();
    fs::rename(&away, &real).unwrap();
    fs::create_dir_all(f.new_place().parent().unwrap()).unwrap();
    fs::rename(f.home.path().join("version"), f.new_place()).unwrap();
    private.recover_move(&f.old()).unwrap();
    assert!(!link.is_symlink());
    f.clone_works();
}
