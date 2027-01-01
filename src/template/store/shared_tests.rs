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
