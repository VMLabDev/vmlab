//! Section 5 of the design with one account, whose marks for others are files
//! that the tests write. Two real accounts use them in the end-to-end
//! scenario `store_accounts`.

use std::collections::HashSet;
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

use super::super::tests::{blank_base, meta, variant_meta, variant_overlay};
use super::*;

const ARCH: &str = "x86_64";

struct Fixture {
    tmp: tempfile::TempDir,
    store: TemplateStore,
}

/// An account that exists and is not the one of the test.
fn other() -> (u32, String) {
    let uid = if Uid::effective().is_root() { 65534 } else { 0 };
    let user = User::from_uid(Uid::from_raw(uid)).unwrap().unwrap();
    (uid, user.name)
}

/// A number that no account has.
const NOBODY: u32 = 4_000_000_001;

fn fixture() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let shared = tmp.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o2770)).unwrap();
    let store = TemplateStore::shared(
        shared,
        nix::unistd::getegid(),
        tmp.path().join("home/templates"),
    )
    .keeping_uses(tmp.path().join("state/uses.json"));
    Fixture { tmp, store }
}

impl Fixture {
    /// `x86_64/t@<version>` with a real disk, and its disk.
    fn install(&self, version: &str) -> PathBuf {
        let dir = tempfile::tempdir_in(self.tmp.path()).unwrap();
        blank_base(dir.path(), 1 << 20);
        let mut meta = meta(ARCH, "t", version);
        meta.sha256 = Some(sha256_file(&dir.path().join(DISK_FILE)).unwrap());
        self.store.install(dir.path(), &meta, false).unwrap();
        self.store
            .installed(ARCH, "t", version)
            .unwrap()
            .unwrap()
            .disk_path
    }

    fn add_variant(&self, name: &str, replaced: bool) -> Result<TemplateMeta> {
        let base = self.store.installed(ARCH, "t", "1").unwrap().unwrap();
        let dir = tempfile::tempdir_in(self.tmp.path()).unwrap();
        fs::copy(&base.disk_path, dir.path().join(DISK_FILE)).unwrap();
        let disk = dir.path().join(variant_disk_rel(name));
        fs::create_dir_all(disk.parent().unwrap()).unwrap();
        variant_overlay(disk.parent().unwrap());
        let sha = base.meta.sha256.as_deref().unwrap();
        let block = super::super::super::meta::VariantMeta {
            sha256: sha256_file(&disk).unwrap(),
            ..variant_meta(name, name == "a", sha)
        };
        let asked = |_: &[PathBuf]| -> Option<String> {
            assert!(replaced, "a new variant replaces nothing");
            None
        };
        self.store
            .add_variants(ARCH, "t", "1", dir.path(), &[block], &asked)
    }

    /// A lab folder with its lab file and some working data.
    fn lab(&self, name: &str) -> TestLab {
        let root = self.tmp.path().join(name);
        let data = root.join(".vmlab");
        fs::create_dir_all(data.join("vms/one")).unwrap();
        fs::write(root.join(crate::paths::LAB_FILE), "").unwrap();
        fs::write(data.join("state.json"), "{}").unwrap();
        TestLab { root, data }
    }

    fn clone_for(&self, lab: &TestLab, backing: &Path) {
        let disk = lab.disk();
        let held = self
            .store
            .hold_for(lab.lab(), &[(disk.clone(), backing.to_path_buf())])
            .unwrap();
        assert!(held.is_some());
        crate::template::qimg::tool()
            .create_linked_clone(backing, &disk)
            .unwrap();
    }

    fn mark(&self, version: &str, uid: impl std::fmt::Display) -> PathBuf {
        let dir = self.store.root().join(".uses/x86_64/t").join(version);
        dir.join(uid.to_string())
    }

    fn mine(&self, version: &str) -> bool {
        self.mark(version, my_mark()).exists()
    }

    /// As the daemon of the account `uid` would do it.
    fn mark_for(&self, version: &str, uid: u32) {
        let mark = self.mark(version, uid);
        self.store.ensure_folder(mark.parent().unwrap()).unwrap();
        fs::write(mark, "").unwrap();
    }

    fn entries(&self) -> usize {
        self.store.listed_uses().unwrap().len()
    }

    fn remove(&self, version: &str, variant: Option<&str>, force: bool) -> Result<()> {
        self.store
            .remove(ARCH, "t", version, variant, force, &|_| None)
    }
}

struct TestLab {
    root: PathBuf,
    data: PathBuf,
}

impl TestLab {
    fn lab(&self) -> Lab<'_> {
        Lab {
            root: &self.root,
            data: &self.data,
        }
    }

    fn disk(&self) -> PathBuf {
        self.data.join("vms/one/disk0.qcow2")
    }
}

/// U1, U2 and M1: a clone leaves an entry and a mark, and the mark says no
/// more than the number of the account.
#[test]
fn a_clone_is_recorded_before_it_is_made() {
    let f = fixture();
    let base = f.install("1");
    let lab = f.lab("secret-lab");
    f.clone_for(&lab, &base);

    let mark = f.mark("1", my_mark());
    let found = fs::metadata(&mark).unwrap();
    assert_eq!((found.len(), found.mode() & 0o7777), (0, 0o440));
    for dir in mark.ancestors().skip(1).take(4) {
        assert_eq!(fs::metadata(dir).unwrap().mode() & 0o7777, 0o2770);
    }
    let [(entry, true)] = &f.store.listed_uses().unwrap()[..] else {
        panic!("one entry, with its disk");
    };
    assert_eq!(entry.version.to_string(), "x86_64/t@1");
    assert_eq!((&entry.lab, &entry.disk), (&lab.root, &lab.disk()));
    assert_eq!(f.store.correct_uses().unwrap(), 0);
    // It is no template, and a version of its own is not in the way.
    assert_eq!(f.store.list().unwrap().len(), 1);

    // A disk without a template needs nothing.
    let blank = lab.data.join("vms/one/disk-data.qcow2");
    crate::template::qimg::tool()
        .create_blank(&blank, 1 << 20)
        .unwrap();
    f.store
        .note_disks(lab.lab(), &[(blank.clone(), blank)])
        .unwrap();
    assert_eq!(f.entries(), 1);
}

/// The break between the mark and the clone: nothing lost before it, and
/// nothing left after the next correction.
#[test]
fn a_mark_without_a_clone_goes_with_the_next_correction() {
    let f = fixture();
    let base = f.install("1");
    let lab = f.lab("lab");
    drop(f.store.hold_for(lab.lab(), &[(lab.disk(), base)]).unwrap());
    assert!(f.mine("1"));
    assert_ne!(f.store.correct_uses().unwrap(), 0);
    assert!(!f.mine("1") && f.entries() == 0);
    assert!(f.store.root().join(MARKS).is_dir());
    assert!(!f.store.root().join(".uses/x86_64").exists());

    // The break before the mark, and a mark that no entry explains: an old
    // account had the number, or the list is gone.
    let lab = f.lab("other");
    let base = f.install("2");
    f.clone_for(&lab, &base);
    fs::remove_file(f.mark("2", my_mark())).unwrap();
    f.mark_for("1", Uid::effective().as_raw());
    f.store.correct_uses().unwrap();
    assert!(f.mine("2") && !f.mine("1"));
}

/// U3, one case after the other: only a folder that can be read, without the
/// disk or with one that needs the version no longer, drops an entry.
#[test]
fn only_a_disk_that_is_known_to_be_gone_drops_its_entry() {
    let f = fixture();
    let base = f.install("1");
    let lab = f.lab("lab");
    let again = || {
        let _ = fs::remove_file(lab.disk());
        fs::create_dir_all(lab.data.join("vms/one")).unwrap();
        fs::write(lab.data.join("state.json"), "{}").unwrap();
        f.clone_for(&lab, &base);
    };
    let stays = |what: &str| {
        f.store.correct_uses().unwrap();
        assert!(f.mine("1") && f.entries() == 1, "{what}");
    };
    let goes = |what: &str| {
        f.store.correct_uses().unwrap();
        assert!(!f.mine("1") && f.entries() == 0, "{what}");
    };
    again();
    stays("the disk is there");

    let away = f.tmp.path().join("away");
    fs::rename(&lab.root, &away).unwrap();
    stays("the folder is missing");
    fs::create_dir(&lab.root).unwrap();
    stays("an empty mount point");
    fs::remove_dir(&lab.root).unwrap();
    fs::rename(&away, &lab.root).unwrap();

    fs::rename(&lab.data, &away).unwrap();
    symlink(f.tmp.path().join("not-mounted"), &lab.data).unwrap();
    stays("a link to data that is not mounted");
    fs::remove_file(&lab.data).unwrap();
    fs::create_dir(&lab.data).unwrap();
    stays("empty working data");
    fs::remove_dir(&lab.data).unwrap();
    fs::rename(&away, &lab.data).unwrap();
    stays("all is back");

    if !Uid::effective().is_root() {
        let machine = lab.data.join("vms/one");
        fs::set_permissions(&machine, fs::Permissions::from_mode(0o000)).unwrap();
        stays("a closed folder");
        fs::set_permissions(&machine, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fs::remove_file(lab.disk()).unwrap();
    goes("the disk was deleted");
    again();
    fs::remove_dir_all(lab.data.join("vms/one")).unwrap();
    goes("the machine was deleted");
    again();
    fs::remove_dir_all(&lab.data).unwrap();
    goes("the working data was deleted");
    again();
    fs::remove_file(lab.disk()).unwrap();
    crate::template::qimg::tool()
        .create_blank(&lab.disk(), 1 << 20)
        .unwrap();
    goes("another disk has the name");
}

/// Working data in another place: that the lab file is there says nothing
/// about it, so a destroy says itself that the disks are gone.
#[test]
fn data_beside_the_lab_counts_until_a_destroy_drops_it() {
    let f = fixture();
    let base = f.install("1");
    let mut lab = f.lab("lab");
    let data = f.tmp.path().join("work/lab-1234");
    fs::create_dir_all(data.parent().unwrap()).unwrap();
    fs::rename(&lab.data, &data).unwrap();
    lab.data = data;
    f.clone_for(&lab, &base);
    fs::remove_dir_all(&lab.data).unwrap();
    f.store.correct_uses().unwrap();
    assert!(f.mine("1"));
    let done = f
        .store
        .forget_uses(|entry| entry.disk.starts_with(&lab.data))
        .unwrap();
    assert_eq!((done.dropped.len(), done.kept.len()), (1, 0));
    assert!(!f.mine("1"));
}

/// U4: a lab that was deleted by hand goes on counting, and can be cleared. One
/// that is there cannot.
#[test]
fn a_deleted_lab_is_forgotten_on_request() {
    let f = fixture();
    let base = f.install("1");
    let (one, two) = (f.lab("one"), f.lab("two"));
    f.clone_for(&one, &base);
    f.clone_for(&two, &base);
    fs::remove_dir_all(&one.root).unwrap();
    f.store.correct_uses().unwrap();
    assert_eq!(f.entries(), 2);

    let done = f.store.forget_uses(|e| e.lab == two.root).unwrap();
    assert_eq!((done.dropped.len(), done.kept.len()), (0, 1));
    let done = f.store.forget_uses(|e| e.lab == one.root).unwrap();
    assert_eq!((done.dropped.len(), done.kept.len()), (1, 0));
    assert!(f.mine("1"), "the other lab needs it");
}

/// A disk that cannot be looked at can be there, so its entry stays.
#[test]
fn a_disk_that_cannot_be_looked_at_is_not_forgotten() {
    let f = fixture();
    let base = f.install("1");
    let lab = f.lab("lab");
    f.clone_for(&lab, &base);
    fs::remove_dir_all(&lab.root).unwrap();
    symlink(&lab.root, &lab.root).unwrap();
    let said = f.store.forget_uses(|e| e.lab == lab.root).unwrap_err();
    let said = format!("{said:#}");
    assert!(
        said.contains("nobody knows whether it is gone") && said.contains("symbolic links"),
        "{said}"
    );
    assert_eq!(f.entries(), 1);
    assert!(f.mine("1"));
}

/// A lab folder that came back from a copy, and one that moves.
#[test]
fn a_lab_in_a_new_place_keeps_its_template() {
    let f = fixture();
    let base = f.install("1");
    let lab = f.lab("lab");
    f.clone_for(&lab, &base);
    let copy = f.lab("copy");
    fs::copy(lab.disk(), copy.disk()).unwrap();
    fs::remove_dir_all(&lab.data).unwrap();
    f.store.correct_uses().unwrap();
    assert!(!f.mine("1"));
    f.store
        .note_disks(copy.lab(), &[(copy.disk(), copy.disk())])
        .unwrap();
    assert!(f.mine("1"));

    let moved = f.lab("moved");
    f.store.copy_uses(&copy.data, moved.lab()).unwrap();
    fs::rename(copy.disk(), moved.disk()).unwrap();
    f.store.forget_uses(|e| e.lab == copy.root).unwrap();
    let [(entry, true)] = &f.store.listed_uses().unwrap()[..] else {
        panic!("one entry, at the new place");
    };
    assert_eq!(entry.disk, moved.disk());
    assert!(f.mine("1"));
}

/// A frozen disk, and a machine on it, need the template through the chain.
#[test]
fn a_chain_is_followed_to_the_template() {
    let f = fixture();
    let base = f.install("1");
    let lab = f.lab("lab");
    let frozen = crate::freeze::machine_dir(&lab.data, 1, "one").join("disk0.qcow2");
    fs::create_dir_all(frozen.parent().unwrap()).unwrap();
    let tool = crate::template::qimg::tool();
    tool.create_linked_clone(&base, &frozen).unwrap();
    tool.create_linked_clone(&frozen, &lab.disk()).unwrap();
    let disks = [frozen.clone(), lab.disk()].map(|disk| (disk.clone(), disk));
    f.store.note_disks(lab.lab(), &disks).unwrap();
    assert_eq!(f.entries(), 2);
    fs::remove_dir_all(lab.data.join("vms/one")).unwrap();
    f.store.correct_uses().unwrap();
    assert!(f.mine("1"), "the frozen disk needs it");

    // U6: what the own account is told, and not for a disk that the scan of
    // the registered labs has seen.
    let clones = f.store.listed_clones(&HashSet::new()).unwrap();
    let who = |image: &Path| {
        let found = clones
            .iter()
            .find(|(i, _)| *i == image.canonicalize().unwrap());
        found.map(|(_, who)| who.clone()).unwrap()
    };
    let text = format!(
        "one (freeze generation 1) in the lab at {}",
        lab.root.display()
    );
    assert_eq!(who(&base), text);
    let scanned = HashSet::from([frozen.canonicalize().unwrap()]);
    assert!(f.store.listed_clones(&scanned).unwrap().is_empty());

    // A folder that cannot be read: the whole version counts, and the text
    // has the way out.
    fs::remove_dir_all(&lab.root).unwrap();
    let clones = f.store.listed_clones(&HashSet::new()).unwrap();
    assert_eq!(clones[0].0, base.canonicalize().unwrap());
    assert!(clones[0].1.contains("vmlab template uses --forget"));
}

/// The sealed disk of a variant build does not stop the change of the variant
/// that it replaces, and the base stays needed.
#[test]
fn a_sealed_build_needs_the_base_only() {
    let f = fixture();
    let base = f.install("1");
    f.add_variant("a", false).unwrap();
    let (builds, build) = (f.tmp.path().join("builds"), f.lab("builds/one"));
    f.clone_for(&build, &base);
    crate::template::qimg::tool()
        .rebase_unsafe(&build.disk(), super::super::VARIANT_BACKING)
        .unwrap();
    let clones = f.store.listed_clones_in(&HashSet::new(), &builds).unwrap();
    let images: Vec<_> = clones.into_iter().map(|(image, _)| image).collect();
    assert_eq!(images, [base.canonicalize().unwrap()]);
}

/// U5 and U7: each change that deletes a disk stops at the mark of another
/// account, and the text names the account and no more.
#[test]
fn a_mark_of_another_account_stops_each_change() {
    let f = fixture();
    f.install("1");
    f.add_variant("a", false).unwrap();
    f.add_variant("b", false).unwrap();
    let (uid, name) = other();
    f.mark_for("1", uid);

    let refused = |done: Result<()>, verb: &str| {
        let text = format!("{:#}", done.unwrap_err());
        assert!(text.contains(&format!("refusing to {verb}")), "{text}");
        assert!(
            text.contains(&format!("the account {name} needs it")),
            "{text}"
        );
        text
    };
    let by_name = format!("vmlab template rm x86_64/t@1 --force --used-by {name}");
    for force in [false, true] {
        assert!(refused(f.remove("1", None, force), "remove").contains(&by_name));
        refused(f.remove("1", Some("b"), force), "remove");
    }
    refused(f.store.check_replace(ARCH, "t", "1"), "replace");
    refused(f.add_variant("b", true).map(drop), "replace");
    f.add_variant("c", false).unwrap();
    let needed = f.store.needed_by_others(&stored(ARCH, "t", "1")).unwrap();
    assert_eq!(needed, format!("the account {name} needs it"));

    let dir = tempfile::tempdir_in(f.tmp.path()).unwrap();
    blank_base(dir.path(), 1 << 20);
    let again = f.store.install(dir.path(), &meta(ARCH, "t", "1"), true);
    refused(again, "replace");

    // Another version, and the version after its account is named.
    f.install("2");
    f.remove("2", None, false).unwrap();
    assert_eq!(account_number(&name).unwrap(), uid);
    assert_eq!(account_number("12345678").unwrap(), 12_345_678);
    assert!(account_number("no such account").is_err());
    let named = f.store.clone().passing_marks_of(vec![uid]);
    assert!(
        named
            .remove(ARCH, "t", "1", None, false, &|_| None)
            .is_err()
    );
    named.remove(ARCH, "t", "1", None, true, &|_| None).unwrap();
    // U9
    assert!(!f.mark("1", uid).exists() && !f.store.root().join(".uses/x86_64").exists());
}

/// U8: the mark of a deleted account counts until `--force`.
#[test]
fn a_deleted_account_needs_only_force() {
    let f = fixture();
    f.install("1");
    f.mark_for("1", NOBODY);
    let text = format!("{:#}", f.remove("1", None, false).unwrap_err());
    let who = format!("an account that no longer exists (uid {NOBODY}) needs it");
    assert!(text.contains(&who), "{text}");
    assert!(text.ends_with("x86_64/t@1 --force"), "{text}");
    assert!(f.store.check_replace(ARCH, "t", "1").is_err());
    f.remove("1", None, true).unwrap();
}

/// Marks that cannot be read count, also against `--force`, and a link of
/// another member is not followed.
#[test]
fn marks_behind_a_link_count_and_are_not_followed() {
    let f = fixture();
    let base = f.install("1");
    let home = f.tmp.path().join("their-home");
    fs::create_dir(&home).unwrap();
    symlink(&home, f.store.root().join(MARKS)).unwrap();
    for force in [false, true] {
        let text = format!("{:#}", f.remove("1", None, force).unwrap_err());
        assert!(text.contains("so it counts as used"), "{text}");
    }
    let lab = f.lab("lab");
    assert!(f.store.hold_for(lab.lab(), &[(lab.disk(), base)]).is_err());
    assert_eq!(fs::read_dir(&home).unwrap().count(), 0);
}

/// T1 and T2: another member puts a link, or an image that names a private
/// file, in place of a template disk. The chain does not leave the store, and
/// the clone goes on counting.
#[test]
fn a_changed_template_disk_does_not_end_its_use() {
    let f = fixture();
    f.install("1");
    f.add_variant("a", false).unwrap();
    let variant = f.store.root().join("x86_64/t/1/variants/a/disk.qcow2");
    let lab = f.lab("lab");
    f.clone_for(&lab, &variant);

    let tool = crate::template::qimg::tool();
    let private = f.tmp.path().join("private.qcow2");
    tool.create_blank(&private, 1 << 20).unwrap();
    let naming = f.tmp.path().join("naming.qcow2");
    tool.create_linked_clone(&private, &naming).unwrap();
    let link = f.tmp.path().join("link");
    symlink(&private, &link).unwrap();
    for (what, evil) in [("a link", link), ("a private backing file", naming)] {
        fs::rename(evil, &variant).unwrap();
        let chain = Chain::of(&lab.disk());
        assert_eq!(chain.images, [real(&lab.disk()), real(&variant)], "{what}");
        assert!(!chain.whole, "{what}");
        f.store.correct_uses().unwrap();
        assert!(f.mine("1") && f.entries() == 1, "{what}");
        let clones = f.store.listed_clones(&HashSet::new()).unwrap();
        assert!(clones.iter().any(|(i, _)| *i == real(&variant)), "{what}");
    }
}

/// T1: a link in place of a folder of the marks or of a version is not
/// followed, also where vmlab only looks.
#[test]
fn a_link_in_place_of_a_folder_has_no_marks_and_no_disks() {
    let f = fixture();
    let base = f.install("1");
    f.add_variant("a", false).unwrap();
    let lab = f.lab("lab");
    f.clone_for(&lab, &base);
    let home = f.tmp.path().join("their-home");
    let note = home.join("t/1").join(my_mark());
    fs::create_dir_all(note.parent().unwrap()).unwrap();
    fs::write(&note, "mine").unwrap();
    fs::create_dir_all(home.join("a")).unwrap();
    fs::write(home.join("a").join(DISK_FILE), "mine").unwrap();

    // A folder of marks that says that this account needs a version.
    symlink(&home, f.store.root().join(".uses/aarch64")).unwrap();
    assert_eq!(f.store.my_marks().unwrap(), [stored(ARCH, "t", "1")]);
    assert_eq!(f.store.correct_uses().unwrap(), 0);
    let marks = f.store.root().join(".uses/x86_64");
    fs::rename(&marks, f.tmp.path().join("marks")).unwrap();
    symlink(&home, &marks).unwrap();
    let (entry, _) = f.store.listed_uses().unwrap().remove(0);
    assert!(!f.store.is_marked(&entry.version));
    assert!(f.store.correct_uses().is_err());
    assert_eq!(fs::read(&note).unwrap(), b"mine");

    // The folder of the variants, and the version itself.
    let version = f.store.root().join("x86_64/t/1");
    assert_eq!(disks_in(&version).len(), 2);
    fs::rename(version.join("variants"), f.tmp.path().join("variants")).unwrap();
    symlink(&home, version.join("variants")).unwrap();
    assert_eq!(disks_in(&version), [version.join(DISK_FILE)]);
    assert!(f.store.holds(&entry.version));
    fs::rename(&version, f.tmp.path().join("version")).unwrap();
    symlink(f.tmp.path().join("version"), &version).unwrap();
    assert!(!f.store.holds(&entry.version) && disks_in(&version).is_empty());
}

/// A list that cannot be read is never taken for an empty one.
#[test]
fn a_broken_list_changes_no_mark() {
    let f = fixture();
    let base = f.install("1");
    let lab = f.lab("lab");
    f.clone_for(&lab, &base);
    fs::write(f.tmp.path().join("state/uses.json"), "{").unwrap();
    assert!(f.store.correct_uses().is_err());
    assert!(f.store.listed_clones(&HashSet::new()).is_err());
    assert!(f.mine("1"));
}

/// M6: a store of one account has the list and no marks.
#[test]
fn a_store_of_one_account_has_no_marks() {
    let tmp = tempfile::tempdir().unwrap();
    let mut f = fixture();
    f.store = TemplateStore::new(tmp.path().join("templates"))
        .keeping_uses(tmp.path().join("state/uses.json"));
    let base = f.install("1");
    let lab = f.lab("lab");
    f.clone_for(&lab, &base);
    assert_eq!(f.entries(), 1);
    assert!(!f.store.root().join(MARKS).exists());
    fs::remove_dir_all(&lab.data).unwrap();
    assert_eq!(f.store.correct_uses().unwrap(), 1);
    assert_eq!(f.entries(), 0);
}

/// Two members that mark one version at once: no error, and both marks.
#[test]
fn marks_set_at_once_are_all_there() {
    let f = fixture();
    let versions = ["1", "2", "3"].map(|v| {
        f.install(v);
        stored(ARCH, "t", v)
    });
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| versions.iter().for_each(|v| f.store.set_mark(v).unwrap()));
        }
    });
    assert!(["1", "2", "3"].iter().all(|v| f.mine(v)));
}
