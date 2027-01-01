//! The store that the members of a group share, with the private store of the
//! account beside it (S3, T6 and section 4 of
//! `docs/plans/machine-install/DESIGN.md`). Two real accounts use one in the
//! end-to-end scenario `store_accounts`.

use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _, symlink};

use super::tests::meta;
use super::*;
use crate::template::meta::VariantMeta;

const ARCH: &str = "x86_64";

struct Stores {
    tmp: tempfile::TempDir,
    store: TemplateStore,
}

/// A shared store of this account's own group beside an empty private one.
fn stores() -> Stores {
    let tmp = tempfile::tempdir().unwrap();
    let shared = tmp.path().join("shared");
    fs::create_dir(&shared).unwrap();
    fs::set_permissions(&shared, fs::Permissions::from_mode(0o2770)).unwrap();
    let store = TemplateStore::shared(
        shared,
        nix::unistd::getegid(),
        tmp.path().join("home/templates"),
    );
    Stores { tmp, store }
}

/// A version staged in the home, with modes that no other account can use.
fn staged(dir: &Path, disk: &[u8]) -> PathBuf {
    let staging = dir.join("staging");
    fs::create_dir(&staging).unwrap();
    fs::write(staging.join(DISK_FILE), disk).unwrap();
    for (path, mode) in [(staging.join(DISK_FILE), 0o600), (staging.clone(), 0o700)] {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }
    staging
}

impl Stores {
    fn private(&self) -> TemplateStore {
        TemplateStore::new(self.store.private_root().to_path_buf())
    }

    fn put(&self, store: &TemplateStore, meta: &TemplateMeta, disk: &[u8]) {
        let staging = staged(self.tmp.path(), disk);
        store.install(&staging, meta, false).unwrap();
    }

    fn versions(&self) -> Vec<String> {
        let list = self.store.list().unwrap();
        list.into_iter().map(|m| m.version).collect()
    }

    fn disk_of(&self, version: Option<&str>) -> Vec<u8> {
        let found = self.store.resolve_version(ARCH, "t", version).unwrap();
        fs::read(found.disk_path).unwrap()
    }
}

fn version(version: &str) -> TemplateMeta {
    meta(ARCH, "t", version)
}

/// M1: every folder is 2770, every file 0440, the lock 0660, all of the group.
fn assert_modes(dir: &Path) {
    let group = nix::unistd::getegid().as_raw();
    let check = |path: &Path, mode: u32| {
        let found = fs::symlink_metadata(path).unwrap();
        assert_eq!(found.gid(), group, "{}", path.display());
        let is = found.mode() & 0o7777;
        assert_eq!(is, mode, "{} is {is:04o}", path.display());
    };
    check(dir, 0o2770);
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            assert_modes(&path);
        } else if path.ends_with(LOCK_FILE) {
            check(&path, 0o660);
        } else {
            check(&path, 0o440);
        }
    }
}

fn staged_variant(staging: &Path, name: &str, base: &str) -> VariantMeta {
    let disk = staging.join(variant_disk_rel(name));
    fs::create_dir_all(disk.parent().unwrap()).unwrap();
    super::tests::variant_overlay(disk.parent().unwrap());
    VariantMeta {
        sha256: sha256_file(&disk).unwrap(),
        ..super::tests::variant_meta(name, name == "a", base)
    }
}

/// M1, M3 and M4: an install from the home, an overwrite, a variant, a
/// variant that is built again, metadata, and a removed variant.
#[test]
fn every_change_leaves_the_modes_of_a_shared_store() {
    let s = stores();
    let root = s.store.root().to_path_buf();
    s.put(&s.store, &version("1"), b"one");
    assert_modes(&root);

    let image = tempfile::tempdir().unwrap();
    super::tests::blank_base(image.path(), 1 << 20);
    let image = fs::read(image.path().join(DISK_FILE)).unwrap();
    let base = hex::encode(Sha256::digest(&image));
    let mut two = version("1");
    two.sha256 = Some(base.clone());
    let staging = staged(s.tmp.path(), &image);
    s.store.install(&staging, &two, true).unwrap();
    assert_eq!(s.disk_of(Some("1")), image);
    assert_modes(&root);

    for names in [&["a", "b"][..], &["b"]] {
        let dir = tempfile::tempdir_in(s.tmp.path()).unwrap();
        fs::write(dir.path().join(DISK_FILE), &image).unwrap();
        let blocks: Vec<_> = names
            .iter()
            .map(|name| staged_variant(dir.path(), name, &base))
            .collect();
        s.store
            .add_variants(ARCH, "t", "1", dir.path(), &blocks, &|_| None)
            .unwrap();
        assert_modes(&root);
    }
    s.store
        .remove(ARCH, "t", "1", Some("b"), false, &|_| None)
        .unwrap();
    assert_modes(&root);
    assert!(!root.join("x86_64/t/1/variants/b").exists());
}

/// M2: a staging folder and the folders in it are open to the group from the
/// start, and the sweep removes them when nobody holds them.
#[test]
fn folders_in_progress_are_open_to_the_group() {
    let s = stores();
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o7777;
    let pull = s.store.pull_work_dir().unwrap();
    let deep = pull.path().join("staging/variants/a");
    crate::staging::create_dir_all(&deep).unwrap();
    for dir in deep.ancestors().take(5) {
        assert_eq!(mode(dir), 0o2770, "{}", dir.display());
    }
    assert!(pull.path().starts_with(s.store.root().join(".oci-pull")));
    let staging = s.store.staging_dir().unwrap();
    assert_eq!(mode(staging.path()), 0o2770);
    // M6: nothing of it in a store of one account.
    let own = s.private().pull_work_dir().unwrap();
    assert_eq!(mode(own.path()), 0o700);
}

/// M6: an install into the private store leaves the modes as they are.
#[test]
fn a_private_store_keeps_its_modes() {
    let s = stores();
    s.put(&s.private(), &version("1"), b"mine");
    let disk = s.store.private_root().join("x86_64/t/1").join(DISK_FILE);
    assert_eq!(fs::metadata(disk).unwrap().mode() & 0o7777, 0o600);
}

/// S3: listing and lookup see both stores, and the highest version wins.
#[test]
fn both_stores_are_listed_and_the_highest_version_wins() {
    let s = stores();
    s.put(&s.store, &version("1"), b"shared 1");
    s.put(&s.private(), &version("2"), b"private 2");
    assert_eq!(s.versions(), ["1", "2"]);
    assert_eq!(s.disk_of(None), b"private 2");
    s.put(&s.store, &version("3"), b"shared 3");
    assert_eq!(s.versions(), ["1", "2", "3"]);
    assert_eq!(s.disk_of(None), b"shared 3");
    assert_eq!(s.disk_of(Some("1")), b"shared 1");
    assert!(s.store.is_private_version(ARCH, "t", "2"));
    assert!(!s.store.is_private_version(ARCH, "t", "3"));
    for v in ["1", "2", "3"] {
        assert!(s.store.exists(ARCH, "t", Some(v)), "{v}");
    }
    // Without a shared store nothing is marked.
    assert!(!s.private().is_private_version(ARCH, "t", "2"));
}

/// S3: of one version in both stores the private one is used, and listed
/// once. A change goes to it, and the shared one stays.
#[test]
fn the_private_one_of_two_equal_versions_is_used_and_changed() {
    let s = stores();
    s.put(&s.store, &version("1"), b"shared");
    s.put(&s.private(), &version("1"), b"private");
    assert_eq!(s.versions(), ["1"]);
    assert_eq!(s.disk_of(Some("1")), b"private");

    let staging = staged(s.tmp.path(), b"newer");
    s.store.install(&staging, &version("1"), true).unwrap();
    assert_eq!(s.disk_of(Some("1")), b"newer");
    let remove = || s.store.remove(ARCH, "t", "1", None, false, &|_| None);
    remove().unwrap();
    assert_eq!(s.disk_of(Some("1")), b"shared");
    remove().unwrap();
    assert!(s.versions().is_empty());
}

/// S3: a link in the private store that leads into the shared one is the
/// shared version and not a second one.
#[test]
fn a_link_into_the_shared_store_is_not_listed_again() {
    let s = stores();
    s.put(&s.store, &version("1"), b"shared");
    s.put(&s.private(), &version("2"), b"private");
    let link = s.store.private_root().join("x86_64/t/1");
    symlink(s.store.root().join("x86_64/t/1"), &link).unwrap();
    assert_eq!(s.versions(), ["1", "2"]);
    assert!(!s.store.is_private_version(ARCH, "t", "1"));
    let found = s.store.installed(ARCH, "t", "1").unwrap().unwrap();
    assert!(found.dir.starts_with(s.store.root()));
}

/// T6: a template from the user's Apple files never enters the shared store,
/// by a build or by any other way in, and there is no way in at all when the
/// private folder leads into the shared one.
#[test]
fn a_template_from_apple_files_goes_to_the_private_store() {
    let s = stores();
    let mut m = meta("aarch64", "macos", "27");
    m.apple_derived = true;
    let staging = staged(s.tmp.path(), b"disk");
    let cancel = tokio_util::sync::CancellationToken::new();
    s.store.install_build(&staging, &m, &cancel).unwrap();
    assert!(!s.store.root().join("aarch64").exists());
    assert!(s.store.is_private_version("aarch64", "macos", "27"));

    // The mark file is enough, when the record does not say it.
    m.version = "28".into();
    m.apple_derived = false;
    let staging = staged(s.tmp.path(), b"disk");
    fs::write(staging.join(APPLE_DERIVED_FILE), "").unwrap();
    s.store.install(&staging, &m, false).unwrap();
    assert!(!s.store.root().join("aarch64").exists());

    let inside = TemplateStore::shared(
        s.store.root().to_path_buf(),
        nix::unistd::getegid(),
        s.store.root().join("home"),
    );
    m.apple_derived = true;
    let staging = staged(s.tmp.path(), b"disk");
    let err = inside.install(&staging, &m, false).unwrap_err().to_string();
    assert!(err.contains("never go into the shared store"), "{err}");
    assert_eq!(inside.roots(), [s.store.root()]);
}

/// The locks of both stores are taken together, and a clone takes the one of
/// its backing alone.
#[test]
fn a_lock_covers_both_stores() {
    let s = stores();
    s.put(&s.store, &version("1"), b"shared");
    s.put(&s.private(), &version("2"), b"private");
    let held = s.store.lock_exclusive().unwrap();
    for v in ["1", "2"] {
        s.store
            .remove_held(&held, ARCH, "t", v, None, false, &|_| None)
            .unwrap();
    }
    drop(held);
    assert!(s.versions().is_empty());

    let one = s
        .store
        .lock_for_clone_of(&s.store.root().join("x"))
        .unwrap();
    assert!(one.is_some_and(|held| !held.covers(&s.store)));
    let none = s
        .store
        .lock_for_clone_of(Path::new("/elsewhere/x"))
        .unwrap();
    assert!(none.is_none());
}

/// An interrupted replacement in either store comes back with the next read.
#[test]
fn an_interrupted_swap_is_recovered_in_both_stores() {
    let s = stores();
    for (store, v) in [(s.store.clone(), "1"), (s.private(), "2")] {
        s.put(&store, &version(v), v.as_bytes());
        let dir = store.root().join("x86_64/t");
        fs::rename(dir.join(v), dir.join(format!(".old-{v}"))).unwrap();
    }
    assert_eq!(s.disk_of(Some("2")), b"2");
    assert_eq!(s.disk_of(Some("1")), b"1");
    assert_eq!(s.versions(), ["1", "2"]);
}

/// S7: the cache of container images is in the data folder of the account,
/// whatever store is in use.
#[test]
fn the_image_cache_is_not_in_the_shared_store() {
    assert_eq!(
        crate::paths::oci_cache_dir(),
        crate::paths::data_dir().join("oci")
    );
}

/// M7: a link in place of the folder for pulls, of `<arch>` or of `<name>`
/// leads no read, sweep or change to the folder behind it.
#[test]
fn a_link_in_the_shared_store_leads_to_no_change_behind_it() {
    let s = stores();
    let root = s.store.root();
    let home = s.tmp.path().join("ben");
    for kept in [
        "op-notes", ".next-1", ".old-1", "1", ".old-2", "t/.old-1", "t/1",
    ] {
        fs::create_dir_all(home.join(kept)).unwrap();
        fs::write(home.join(kept).join("note"), "x").unwrap();
    }
    let untouched = || {
        for kept in [
            "op-notes", ".next-1", ".old-1", "1", ".old-2", "t/.old-1", "t/1",
        ] {
            assert!(home.join(kept).join("note").is_file(), "{kept}");
        }
        assert_eq!(fs::read_dir(&home).unwrap().count(), 6);
        assert_eq!(fs::read_dir(home.join("t")).unwrap().count(), 2);
    };
    symlink(&home, root.join(".oci-pull")).unwrap();
    assert!(s.store.pull_work_dir().is_err());
    for (top, pulls) in s.store.pull_roots() {
        let _ = crate::staging::sweep_below(&top, &pulls, "op-");
    }
    untouched();

    fs::create_dir(root.join("other")).unwrap();
    symlink(&home, root.join("other/t")).unwrap();
    symlink(&home, root.join(ARCH)).unwrap();
    for arch in ["other", ARCH] {
        s.store.list().unwrap();
        s.store.versions_of(arch, "t").unwrap();
        s.store.installed(arch, "t", "1").unwrap();
        let staging = staged(s.tmp.path(), b"disk");
        let err = s.store.install(&staging, &meta(arch, "t", "1"), true);
        assert!(format!("{:#}", err.unwrap_err()).contains("may be a link"));
        fs::remove_dir_all(staging).unwrap();
        for variant in [None, Some("a")] {
            s.store
                .remove(arch, "t", "1", variant, true, &|_| None)
                .unwrap_err();
        }
        untouched();
    }
}

/// A store of one account may have links, as before (M6).
#[test]
fn a_private_store_may_have_links() {
    let s = stores();
    let (own, disk) = (s.private(), s.tmp.path().join("large"));
    for (link, to) in [(".oci-pull", "pulls"), (ARCH, "arch")] {
        fs::create_dir_all(disk.join(to)).unwrap();
        fs::create_dir_all(own.root()).unwrap();
        symlink(disk.join(to), own.root().join(link)).unwrap();
    }
    own.pull_work_dir().unwrap();
    s.put(&own, &version("1"), b"mine");
    own.remove(ARCH, "t", "1", None, false, &|_| None).unwrap();
}

/// The folders on the way to the files of a version.
const WAY: [&str; 3] = [ARCH, "x86_64/t", "x86_64/t/1"];

/// A home that nothing may reach, laid out like the store so that a change
/// behind a link would find something to change.
struct Home {
    dir: PathBuf,
    files: Vec<PathBuf>,
}

impl Home {
    fn new(s: &Stores) -> Self {
        let dir = s.tmp.path().join("victim");
        let mut files = Vec::new();
        for at in [
            "",
            "t",
            "t/1",
            "1",
            "1/variants/a",
            "variants/a",
            "t/1/variants/a",
        ] {
            fs::create_dir_all(dir.join(at)).unwrap();
            for name in [DISK_FILE, META_FILE, "note"] {
                fs::write(dir.join(at).join(name), "mine").unwrap();
                files.push(dir.join(at).join(name));
            }
        }
        Self { dir, files }
    }

    /// Put a link to this home in place of `part`, as another member can.
    /// Returns where the folder went.
    fn swap(&self, s: &Stores, part: &str) -> PathBuf {
        let (part, away) = (s.store.root().join(part), s.store.root().join("away"));
        fs::rename(&part, &away).unwrap();
        symlink(&self.dir, &part).unwrap();
        away
    }

    fn assert_untouched(&self, what: &str) {
        let count = |dir: &Path| walk(dir).len();
        for file in &self.files {
            assert_eq!(
                fs::read(file).unwrap(),
                b"mine",
                "{what}: {}",
                file.display()
            );
        }
        assert_eq!(count(&self.dir), self.files.len(), "{what}");
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        match path.is_dir() {
            true => files.extend(walk(&path)),
            false => files.push(path),
        }
    }
    files
}

/// A base `1` with the variants `a` (the default) and `b`.
fn with_variants(s: &Stores) -> (Vec<u8>, String) {
    let image = tempfile::tempdir().unwrap();
    super::tests::blank_base(image.path(), 1 << 20);
    let image = fs::read(image.path().join(DISK_FILE)).unwrap();
    let base = hex::encode(Sha256::digest(&image));
    let mut meta = version("1");
    meta.sha256 = Some(base.clone());
    s.put(&s.store, &meta, &image);
    add(s, &image, &base, &["a", "b"], None, &|_| Ok(())).unwrap();
    (image, base)
}

fn add(
    s: &Stores,
    image: &[u8],
    base: &str,
    names: &[&str],
    script: Option<&str>,
    before_publish: &dyn Fn(&TemplateMeta) -> Result<()>,
) -> Result<TemplateMeta> {
    let dir = tempfile::tempdir_in(s.tmp.path()).unwrap();
    fs::write(dir.path().join(DISK_FILE), image).unwrap();
    let mut blocks: Vec<_> = names
        .iter()
        .map(|name| staged_variant(dir.path(), name, base))
        .collect();
    for block in &mut blocks {
        block.first_boot_script = script.map(str::to_owned);
    }
    let none = |_: &[PathBuf]| None;
    s.store
        .add_variants_checked(ARCH, "t", "1", dir.path(), &blocks, &none, before_publish)
}

/// M7, the writes of an import, a pull and the metadata: a file goes into
/// the folder that was opened, and not behind a link that came later.
#[test]
fn a_write_stays_in_the_folder_that_was_opened() {
    for part in WAY {
        let s = stores();
        s.put(&s.store, &version("1"), b"disk");
        let home = Home::new(&s);
        let dir = s.store.root().join("x86_64/t/1");
        let open = Held::folder(&dir).unwrap();
        let away = home.swap(&s, part);
        crate::staging::create_file(&open.at("new")).unwrap();
        fs::rename(open.at("new"), open.at("moved")).unwrap();
        let real = away.join(Path::new("x86_64/t/1").strip_prefix(part).unwrap());
        assert!(real.join("moved").is_file(), "{part}");
        // And by the path there is no way in.
        crate::staging::create_file(&dir.join("new")).unwrap_err();
        crate::staging::create_dir_all(&dir.join("x/y")).unwrap_err();
        s.store.write_meta_atomic(&dir, &version("1")).unwrap_err();
        home.assert_untouched(part);
    }
}

/// M7: the staging folder of an import becomes a link while the archive is
/// unpacked.
#[test]
fn an_import_does_not_unpack_through_a_link() {
    struct Swapping<'a, R>(R, &'a dyn Fn());
    impl<R: std::io::Read> std::io::Read for Swapping<'_, R> {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            (self.1)();
            self.0.read(buf)
        }
    }
    let s = stores();
    let home = Home::new(&s);
    let mut tar = tar::Builder::new(Vec::new());
    for name in [DISK_FILE, VARS_FILE] {
        let mut header = tar::Header::new_gnu();
        header.set_size(4);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, name, &b"evil"[..]).unwrap();
    }
    let staging = s.store.staging_dir().unwrap();
    let name = staging.path().file_name().unwrap().to_str().unwrap();
    let swap = std::cell::Cell::new(false);
    let when_written = || {
        if staging.path().join(DISK_FILE).exists() && !swap.replace(true) {
            home.swap(&s, name);
        }
    };
    let archive = tar.into_inner().unwrap();
    unpack_template(Swapping(&archive[..], &when_written), staging.path()).unwrap_err();
    assert!(swap.get());
    home.assert_untouched("unpack");
}

/// M7, the renames of an install and of an overwrite: a link that comes
/// after the folder was opened changes nothing behind it.
#[test]
fn a_rename_stays_in_the_folder_that_was_opened() {
    for (part, overwrite) in WAY
        .into_iter()
        .flat_map(|part| [(part, false), (part, true)])
    {
        let s = stores();
        let what = format!("{part}, overwrite {overwrite}");
        s.put(&s.store, &version("0"), b"zero");
        if overwrite {
            s.put(&s.store, &version("1"), b"old");
        } else if part == WAY[2] {
            continue; // Nothing is there yet.
        }
        let home = Home::new(&s);
        let away = std::cell::RefCell::new(None);
        let rename = |from: &Path, to: &Path| {
            if away.borrow().is_none() {
                away.replace(Some(home.swap(&s, part)));
            }
            fs::rename(from, to)
        };
        let ops = InstallOps {
            rename: &rename,
            ..InstallOps::REAL
        };
        let staging = staged(s.tmp.path(), b"new");
        let done = s
            .store
            .install_with(&staging, &version("1"), overwrite, &ops);
        home.assert_untouched(&what);
        let away = away.take().unwrap();
        if part == WAY[2] {
            // The link itself is what is set aside and removed.
            assert!(fs::read_link(s.store.root().join(part)).is_err(), "{what}");
            continue;
        }
        done.unwrap();
        let real = away.join(Path::new("x86_64/t/1").strip_prefix(part).unwrap());
        assert_eq!(fs::read(real.join(DISK_FILE)).unwrap(), b"new", "{what}");
    }
}

/// M7, the removals of a version and of a variant.
#[test]
fn a_removal_stays_in_the_folder_that_was_opened() {
    for (part, variant) in WAY
        .into_iter()
        .flat_map(|part| [(part, None), (part, Some("b"))])
    {
        let s = stores();
        with_variants(&s);
        let home = Home::new(&s);
        let swapped = |_: &[PathBuf]| {
            home.swap(&s, part);
            None
        };
        let _ = s.store.remove(ARCH, "t", "1", variant, false, &swapped);
        assert!(s.store.root().join("away").is_dir(), "the link was made");
        home.assert_untouched(&format!("{part} {variant:?}"));
    }
}

/// M7: a variant that is added, when the link comes after the checks.
#[test]
fn a_variant_is_not_added_behind_a_link() {
    for part in WAY.into_iter().chain(["x86_64/t/1/variants"]) {
        let s = stores();
        let (image, base) = with_variants(&s);
        let home = Home::new(&s);
        let swap = |_: &TemplateMeta| {
            home.swap(&s, part);
            Ok(())
        };
        add(&s, &image, &base, &["a"], None, &swap).unwrap_err();
        home.assert_untouched(part);
    }
}

/// A link in the place of a version goes by force, and its target stays.
#[test]
fn a_link_in_the_place_of_a_version_can_be_removed() {
    let s = stores();
    s.put(&s.store, &version("1"), b"disk");
    let home = Home::new(&s);
    home.swap(&s, WAY[2]);
    let remove = |force| s.store.remove(ARCH, "t", "1", None, force, &|_| None);
    remove(false).unwrap_err();
    remove(true).unwrap();
    assert!(!s.store.root().join(WAY[2]).is_symlink());
    home.assert_untouched("remove");
}

/// T1: a link in place of each file of a version, and of each folder above.
#[test]
fn a_version_with_a_link_in_it_is_not_used() {
    let s = stores();
    let (_, _) = with_variants(&s);
    let dir = s.store.root().join("x86_64/t/1");
    let macos = crate::template::macos::FILES;
    for name in [VARS_FILE, M1N1_FILE, BOOT_LOGO_FILE]
        .into_iter()
        .chain(macos)
    {
        fs::write(dir.join(name), "x").unwrap();
    }
    s.store.installed(ARCH, "t", "1").unwrap().unwrap();
    let away = s.tmp.path().join("away");
    let files = [
        DISK_FILE,
        META_FILE,
        VARS_FILE,
        M1N1_FILE,
        BOOT_LOGO_FILE,
        "variants/a/disk.qcow2",
        "variants/a",
        "variants",
    ];
    for part in files
        .into_iter()
        .chain(macos)
        .map(|file| dir.join(file))
        .chain(WAY.map(|dir| s.store.root().join(dir)))
    {
        fs::rename(&part, &away).unwrap();
        symlink(&away, &part).unwrap();
        let err = s.store.installed(ARCH, "t", "1").unwrap_err();
        let why = s.store.refusal(ARCH, "t", None).unwrap();
        assert!(why.contains("is a link or behind one"), "{why}");
        assert!(
            format!("{err:#}").contains("is a link or behind one"),
            "{}: {err:#}",
            part.display()
        );
        fs::remove_file(&part).unwrap();
        fs::rename(&away, &part).unwrap();
    }
    s.store.installed(ARCH, "t", "1").unwrap().unwrap();
    assert_eq!(s.store.refusal(ARCH, "t", None), None);
    assert_eq!(s.store.refusal(ARCH, "t", Some("7")), None);

    // Also by a link of the private store that leads there (V3).
    let own = s.store.private_root().join("x86_64/t");
    fs::create_dir_all(&own).unwrap();
    symlink(&dir, own.join("1")).unwrap();
    s.store.installed(ARCH, "t", "1").unwrap().unwrap();
    fs::rename(dir.join(DISK_FILE), &away).unwrap();
    symlink(&away, dir.join(DISK_FILE)).unwrap();
    s.private().installed(ARCH, "t", "1").unwrap_err();
}

/// T1: the files that a clone of a macOS version gets. A link, and a pipe
/// that would make the open wait, in place of one that is checked already.
#[test]
fn a_clone_gets_no_file_behind_a_link_of_a_macos_version() {
    use crate::freeze::plan::{SEP_SESSION, SEP_STATE};
    use crate::template::macos::{BootSet, FILES};
    let s = stores();
    let dir = s.store.root().join("aarch64/macos/13.5");
    fs::create_dir_all(&dir).unwrap();
    for name in FILES {
        fs::write(dir.join(name), name).unwrap();
    }
    let secret = s.tmp.path().join("secret");
    fs::write(&secret, "secret").unwrap();
    let lab = s.tmp.path().join("lab");
    fs::create_dir(&lab).unwrap();
    let set = BootSet::in_dir(&dir);
    set.copy_sep_files(&lab.join(SEP_STATE)).unwrap();
    for name in [SEP_STATE, SEP_SESSION] {
        let file = dir.join(name);
        assert_eq!(fs::read_to_string(lab.join(name)).unwrap(), name);
        fs::remove_file(&file).unwrap();
        symlink(&secret, &file).unwrap();
        let err = set.copy_sep_files(&lab.join(SEP_STATE)).unwrap_err();
        assert!(format!("{err:#}").contains("is a link"), "{err:#}");
        fs::remove_file(&file).unwrap();
        nix::unistd::mkfifo(&file, nix::sys::stat::Mode::S_IRWXU).unwrap();
        let err = set.copy_sep_files(&lab.join(SEP_STATE)).unwrap_err();
        assert!(format!("{err:#}").contains("is not a file"), "{err:#}");
        assert_eq!(fs::read_to_string(lab.join(name)).unwrap(), name);
        fs::remove_file(&file).unwrap();
        fs::write(&file, name).unwrap();
    }
    let kernel = dir.join(FILES[0]);
    fs::remove_file(&kernel).unwrap();
    symlink(&secret, &kernel).unwrap();
    let err = set.seal_into(&lab).unwrap_err();
    assert!(format!("{err:#}").contains("is a link"), "{err:#}");
    assert!(!lab.join(FILES[0]).exists());
}

/// T3: the metadata names the folder that it is in.
#[test]
fn metadata_of_another_template_is_refused() {
    let s = stores();
    s.put(&s.store, &version("1"), b"disk");
    s.put(&s.private(), &version("2"), b"disk");
    let wrong = [
        meta("aarch64", "t", "1"),
        meta(ARCH, "other", "1"),
        meta(ARCH, "t", "9"),
    ];
    for (store, v, refused) in [(s.store.clone(), "1", true), (s.private(), "2", false)] {
        let file = store.root().join("x86_64/t").join(v).join(META_FILE);
        for meta in &wrong {
            fs::remove_file(&file).unwrap();
            meta.write_to(&file).unwrap();
            let found = store.installed(ARCH, "t", v);
            assert_eq!(found.is_err(), refused, "{v} {meta:?}");
            if let Err(err) = found {
                assert!(
                    err.to_string().contains("not the template of its folder"),
                    "{err:#}"
                );
            }
        }
    }
    // The listing goes on without it.
    assert_eq!(s.versions().len(), 1);
}

/// T4: what the account installs itself it agreed to, and nothing else.
#[test]
fn a_script_of_another_member_needs_an_agreement() {
    let mut s = stores();
    let (anna, ben) = (s.tmp.path().join("anna"), s.tmp.path().join("ben"));
    s.store.agreed = crate::template::trust::Agreed::at(anna);
    let (image, base) = with_variants(&s);
    let mut with_script = version("1");
    with_script.sha256 = Some(base.clone());
    with_script.first_boot_script = Some("base".into());
    let staging = staged(s.tmp.path(), &image);
    s.store.install(&staging, &with_script, true).unwrap();
    let agreed = |s: &Stores, agree: &[String]| {
        let found = s.store.trust_scripts(ARCH, "t", None, agree).unwrap();
        assert_eq!(
            (found.template.as_str(), found.shared),
            ("x86_64/t@1", true)
        );
        let scripts = found.scripts.into_iter();
        scripts.map(|s| (s.text, s.agreed)).collect::<Vec<_>>()
    };
    let is = |list: &[(&str, bool)]| {
        list.iter()
            .map(|(text, agreed)| (text.to_string(), *agreed))
            .collect::<Vec<_>>()
    };
    assert_eq!(agreed(&s, &[]), is(&[("base", true)]));

    // Ben adds a variant: he agreed to that script and not to the other.
    s.store.agreed = crate::template::trust::Agreed::at(ben);
    add(&s, &image, &base, &["a"], Some("variant"), &|_| Ok(())).unwrap();
    assert_eq!(agreed(&s, &[]), is(&[("base", false), ("variant", true)]));
    // An agreement to a text that is not there is none.
    let digest = crate::template::trust::script_digest;
    assert_eq!(
        agreed(&s, &[digest("other")]),
        is(&[("base", false), ("variant", true)])
    );
    assert!(!s.store.agreed.has("other"));
    assert_eq!(
        agreed(&s, &[digest("base")]),
        is(&[("base", true), ("variant", true)])
    );

    // A store of the account alone asks for none and keeps none.
    s.put(
        &s.private(),
        &TemplateMeta {
            first_boot_script: Some("own".into()),
            ..version("2")
        },
        b"x",
    );
    let found = s
        .store
        .trust_scripts(ARCH, "t", Some("2"), &[digest("own")])
        .unwrap();
    assert!(!found.shared && found.scripts[0].agreed && !s.store.agreed.has("own"));
}

/// T4: another member puts a `template.wcl` of their own into the staging
/// folder of an import that trusts the scripts of its archive, after the one
/// of the archive was read.
#[test]
fn an_import_agrees_only_to_the_scripts_of_its_archive() {
    struct Then<F>(F);
    impl<F: FnMut()> std::io::Read for Then<F> {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            (self.0)();
            Ok(0)
        }
    }
    let mut s = stores();
    s.store.agreed = crate::template::trust::Agreed::at(s.tmp.path().join("anna"));
    let with_script = |script: &str| TemplateMeta {
        first_boot_script: Some(script.into()),
        sha256: Some(hex::encode(Sha256::digest("disk"))),
        ..version("1")
    };
    let entry = |name: &str, data: &[u8]| {
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, name, data).unwrap();
        tar.into_inner().unwrap()
    };
    // Each part is compressed alone, so the disk is not read before the swap.
    let mut first = entry(META_FILE, with_script("archive").to_wcl().as_bytes());
    first.truncate(first.len() - 1024); // Without the end of the archive.
    let first = zstd::encode_all(&first[..], 0).unwrap();
    let rest = zstd::encode_all(&entry(DISK_FILE, b"disk")[..], 0).unwrap();

    let swapped = std::cell::Cell::new(false);
    let swap = Then(|| {
        if swapped.replace(true) {
            return;
        }
        let staging = fs::read_dir(s.store.root())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .find(|path| path.to_string_lossy().contains("/.staging-"))
            .unwrap();
        let theirs = s.tmp.path().join("theirs");
        fs::write(&theirs, with_script("theirs").to_wcl()).unwrap();
        fs::rename(theirs, staging.join(META_FILE)).unwrap();
    });
    let reader = std::io::Read::chain(std::io::Read::chain(&first[..], swap), &rest[..]);
    let (staging, meta) = s
        .store
        .stage_archive(reader, Path::new("archive"), true)
        .unwrap();
    assert!(swapped.get());
    s.store.install(staging.path(), &meta, false).unwrap();
    assert!(s.store.agreed.has("archive"));
    assert!(!s.store.agreed.has("theirs"));
    let installed = s.store.installed(ARCH, "t", "1").unwrap().unwrap();
    assert_eq!(installed.meta.first_boot_script.as_deref(), Some("archive"));
}
