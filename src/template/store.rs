//! The template store (PRD §4, §6.1, §6.2, §7.1).
//!
//! Layout: `<root>/<arch>/<name>/<version>/{disk.qcow2, template.wcl}`,
//! plus `variants/<variant>/disk.qcow2` per sealed variant — a qcow2 overlay
//! whose backing file is the base, `../../disk.qcow2`, by relative path
//! (§6.6).
//! Reads are lock-free; every mutation (install / remove / import) holds
//! an exclusive flock on `<root>/.lock` so concurrent vmlab processes
//! cannot corrupt the store (PRD §3). The only way content enters the
//! store is an atomic `rename(2)` of a fully staged directory, so a
//! failed build or import leaves nothing behind (PRD §6.1).
//!
//! A store that the members of a group share ([`super::place`]) is one value
//! with the private store of the account beside it. Reads see both. A change
//! goes to the one that holds the version, and a template made from the
//! user's Apple files goes to the private one only.

use std::cmp::Ordering;
use std::fs::{self, File};
use std::os::unix::fs::OpenOptionsExt as _;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail, ensure};
use nix::fcntl::{Flock, FlockArg};
use nix::unistd::Gid;
use sha2::{Digest, Sha256};
use vmlab_disk::shared;

use super::meta::{META_FILE, TemplateMeta, VARIANTS_DIR, variant_disk_rel};
use crate::config::model::{BASE_VARIANT, VariantRef};
use crate::staging::{Held, HeldFolder, STAGING_PREFIX, StagingDir};

pub mod moving;
pub mod uses;

/// Disk image file name inside a version directory.
pub const DISK_FILE: &str = "disk.qcow2";
/// The pre-enrolled UEFI VARS file a version built with `secure_boot_vars`
/// carries beside its disk (§5.2); its clones' variable stores start from
/// it. Present exactly when the metadata records `secure_boot_keys = "vars"`.
pub const VARS_FILE: &str = "OVMF_VARS.fd";

/// The VARS file a version directory carries, when the effective metadata
/// says its clones start from one.
pub fn template_vars(dir: &Path, meta: &TemplateMeta) -> Option<PathBuf> {
    (meta.secure_boot_keys == Some(crate::config::model::SecureBootKeys::Vars))
        .then(|| dir.join(VARS_FILE))
}
/// The m1n1 Mach-O a `board = "j274"` version carries beside its disk (card
/// #1676): the boot file its build VM booted, which its clones boot unless
/// they name their own. Present exactly when the metadata records that
/// board.
pub const M1N1_FILE: &str = "m1n1.macho";

/// The m1n1 Mach-O a version directory carries, when the effective metadata
/// says it is a `board = "j274"` machine.
pub fn template_m1n1(dir: &Path, meta: &TemplateMeta) -> Option<PathBuf> {
    (meta.board.is_some_and(|b| b.is_apple()) && !is_macos(meta)).then(|| dir.join(M1N1_FILE))
}

/// The boot logo a version carries beside its disk (card #2887): the build
/// VM's `boot_logo` converted to the splash SeaBIOS shows, or the one of the
/// template it layers on. Its clones show it unless they name their own.
/// Present only when the build had one.
pub const BOOT_LOGO_FILE: &str = "bootsplash.jpg";

/// The boot logo a version directory carries, when it carries one.
pub fn template_boot_logo(dir: &Path) -> Option<PathBuf> {
    Some(dir.join(BOOT_LOGO_FILE)).filter(|path| path.is_file())
}

/// The macOS boot set a version directory carries, when the effective
/// metadata says it is macOS on the Apple M1 machine (phase macos-m1, A2).
pub fn template_macos(dir: &Path, meta: &TemplateMeta) -> Option<super::macos::BootSet> {
    is_macos(meta).then(|| super::macos::BootSet::of_version(dir, &meta.version))
}

/// Whether a version's effective metadata is macOS on the Apple M1 machine
/// (phase macos-m1, A1): a `board = "j274"` template on the `macos-m1`
/// profile, which carries the macOS boot set beside its disk and no m1n1.
pub fn is_macos(meta: &TemplateMeta) -> bool {
    crate::config::model::is_macos_m1(meta.board, meta.profile.as_deref())
}

/// The mark of A3 of phase macos-m1, as a file beside `template.wcl`: a
/// template made from the user's Apple files. The store writes it when it
/// installs a version whose record carries the mark, and every read of the
/// record ([`TemplateMeta::read_from`]) sets the mark where the file is, so
/// no rewrite of the record clears it. `template push`, `export` and the
/// release refuse a template that carries it.
pub const APPLE_DERIVED_FILE: &str = "apple-derived";

/// The text of the mark file: why it is there, for whoever finds it.
const APPLE_DERIVED_TEXT: &str = "This template was made from the user's Apple files (phase macos-m1, \
     A3). vmlab never pushes, exports or releases it (rule C2).\n";

/// Whether the version directory `dir` holds the mark file of A3.
pub fn apple_derived_mark(dir: &Path) -> bool {
    dir.join(APPLE_DERIVED_FILE).exists()
}

/// Whether the template in `dir`, read as `meta`, carries the mark of A3.
pub fn is_apple_derived(dir: &Path, meta: &TemplateMeta) -> bool {
    meta.apple_derived || apple_derived_mark(dir)
}

/// The refusal of a move of a marked template out of the store (A3):
/// `verb` is what was asked, `push` or `export`.
pub fn apple_derived_refusal(dir: &Path, meta: &TemplateMeta, verb: &str) -> Result<()> {
    ensure!(
        !is_apple_derived(dir, meta),
        "{}/{}@{} was made from the user's Apple files (it carries the mark apple-derived), \
         and vmlab does not {verb} it: no Apple file leaves the machine it was put on \
         (phase macos-m1, A3; rule C2)",
        meta.arch,
        meta.name,
        meta.version
    );
    Ok(())
}
const LOCK_FILE: &str = ".lock";

/// The store's lock, held until dropped: exclusive for a removal that
/// decides under it, shared for a clone that makes its overlay under it
/// (review templates-registry N7).
pub struct StoreLock {
    /// One for each store in `roots`, always taken in this order: the shared
    /// one, then the private one.
    _flocks: Vec<Flock<File>>,
    exclusive: bool,
    roots: Vec<PathBuf>,
}

/// One installed template version, as stored: its directory, its base disk,
/// and its metadata as the file records it — base fields and the variant
/// blocks whose overlays are present (a variant counts only when both its
/// block and its disk exist, §6.6).
///
/// Nothing that boots a machine reads this directly: [`Self::select`] turns
/// it into the disk and effective metadata a reference names.
#[derive(Debug, Clone)]
pub struct TemplateVersion {
    pub dir: PathBuf,
    /// The base disk, `<version>/disk.qcow2`.
    pub disk_path: PathBuf,
    pub meta: TemplateMeta,
}

pub use super::meta::Purpose;

/// A reference resolved to one disk of one version (§6.6): the disk a clone
/// is backed on, and the effective metadata — the base's overridden by the
/// variant's ([`TemplateMeta::effective`]) — that everything downstream reads.
#[derive(Debug, Clone)]
pub struct ResolvedTemplate {
    /// The version directory.
    pub dir: PathBuf,
    /// The base disk, or the variant's overlay.
    pub disk_path: PathBuf,
    /// Effective metadata; lists no variants.
    pub meta: TemplateMeta,
    /// The variant resolved to; `None` for the base.
    pub variant: Option<String>,
}

impl ResolvedTemplate {
    /// `<arch>/<name>@<version>[#<variant>]` — exactly what was resolved.
    pub fn reference(&self) -> String {
        let m = &self.meta;
        match &self.variant {
            Some(v) => format!("{}/{}@{}#{v}", m.arch, m.name, m.version),
            None => format!("{}/{}@{}", m.arch, m.name, m.version),
        }
    }
}

impl TemplateVersion {
    /// `<arch>/<name>@<version>`.
    pub fn reference(&self) -> String {
        format!(
            "{}/{}@{}",
            self.meta.arch, self.meta.name, self.meta.version
        )
    }

    /// Absolute path of a variant's overlay.
    pub fn variant_disk(&self, name: &str) -> PathBuf {
        self.dir.join(variant_disk_rel(name))
    }

    /// Every disk this version holds — the base, then each variant overlay.
    /// What a removal of the whole version deletes.
    pub fn disks(&self) -> Vec<PathBuf> {
        let mut out = vec![self.disk_path.clone()];
        out.extend(
            self.meta
                .variants
                .iter()
                .map(|v| self.variant_disk(&v.name)),
        );
        out
    }

    /// The variant names, each marked when it is the default, for messages.
    pub fn variant_list(&self) -> String {
        self.meta.variant_list()
    }

    /// Resolve the `#<variant>` part of a reference against this version
    /// (§6.6) — [`TemplateMeta::select_variant`]'s answer, turned into the
    /// disk it names and its effective metadata.
    pub fn select(
        &self,
        variant: Option<&VariantRef>,
        purpose: Purpose,
    ) -> Result<ResolvedTemplate> {
        let chosen = self
            .meta
            .select_variant(variant, purpose)
            .map_err(anyhow::Error::msg)?;
        Ok(ResolvedTemplate {
            dir: self.dir.clone(),
            disk_path: match chosen {
                Some(v) => self.variant_disk(&v.name),
                None => self.disk_path.clone(),
            },
            meta: self.meta.effective(chosen),
            variant: chosen.map(|v| v.name.clone()),
        })
    }
}

/// The mode of each file in a shared store (M1).
const SHARED_FILE_MODE: u32 = 0o440;
/// The mode of the lock file of a shared store (M1).
const SHARED_LOCK_MODE: u32 = 0o660;

/// The template store in use ([`Self::open_default`]); tests open their own
/// folders with [`Self::new`].
#[derive(Debug, Clone)]
pub struct TemplateStore {
    root: PathBuf,
    /// The group of a shared store. `None`: a store of one account, where
    /// modes are what the umask makes them (M6).
    group: Option<Gid>,
    /// The private store of the account beside a shared one (S3).
    private: Option<Box<TemplateStore>>,
    /// Set on a private store: the real folder of the shared one. A version
    /// that leads into it is one of the shared store, not of this one.
    beside: Option<PathBuf>,
    /// Asked before an overwriting install replaces a version (see
    /// [`Self::refusing_replace`]). `None` replaces unasked.
    replace_guard: Option<ReplaceGuard>,
    /// The scripts from a shared store that the account agreed to (T4).
    agreed: super::trust::Agreed,
    /// The private list of the versions that disks of this account need
    /// ([`uses`]).
    uses: Option<PathBuf>,
    /// The accounts whose marks a forced removal passes over (U7).
    passing: Vec<u32>,
}

/// The in-use check of an overwriting install: handed the disks the
/// replacement would delete, it says why they cannot go.
#[derive(Clone)]
struct ReplaceGuard(std::sync::Arc<InUse>);

/// Why the disks it is handed cannot be deleted, `None` when they can.
type InUse = dyn Fn(&[PathBuf]) -> Option<String> + Send + Sync;

impl std::fmt::Debug for ReplaceGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ReplaceGuard")
    }
}

impl TemplateStore {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            group: None,
            private: None,
            beside: None,
            replace_guard: None,
            agreed: super::trust::Agreed::of_account(),
            uses: None,
            passing: Vec::new(),
        }
    }

    /// The store that the host configuration and this machine choose (S1).
    pub fn open_default() -> Result<Self> {
        Self::open(&crate::config::host::HostConfig::load_default()?)
    }

    /// [`Self::open_default`] with a host configuration in hand.
    pub fn open(host: &crate::config::host::HostConfig) -> Result<Self> {
        super::place::Place::find(host.template_store.as_deref()).open()
    }

    /// The store at `root` that the members of `group` share, with the store
    /// of this account alone at `private` beside it.
    pub(super) fn shared(root: PathBuf, group: Gid, private: PathBuf) -> Self {
        shared::protect(&root);
        let real = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let beside = real(&root);
        // One folder is not a second store, and its lock is the same lock.
        let private = (!real(&private).starts_with(&beside)).then(|| {
            Box::new(Self {
                beside: Some(beside),
                ..Self::new(private)
            })
        });
        Self {
            group: Some(group),
            private,
            ..Self::new(root)
        }
    }

    /// Whether the members of a group share this store.
    pub fn is_shared(&self) -> bool {
        self.group.is_some()
    }

    /// The folders of the store: the one in use, then the private one beside
    /// it.
    pub fn roots(&self) -> Vec<&Path> {
        self.halves().map(|half| half.root.as_path()).collect()
    }

    fn halves(&self) -> impl Iterator<Item = &TemplateStore> {
        std::iter::once(self).chain(self.private.as_deref())
    }

    /// The store that only this account can read: where a template made from
    /// its Apple files goes (T6).
    pub fn private_root(&self) -> &Path {
        self.private.as_ref().map_or(&self.root, |p| &p.root)
    }

    /// The store that holds this version, the private one when both do. This
    /// one when neither does: a new version goes there.
    fn half(&self, arch: &str, name: &str, version: &str) -> &TemplateStore {
        let Some(private) = self.private.as_deref() else {
            return self;
        };
        let dir = private.version_dir(arch, name, version);
        let whole = dir.join(META_FILE).is_file() || swap_paths(&dir).1.exists();
        // A broken version can still be removed by its name.
        let broken = || dir.is_dir() && !self.version_dir(arch, name, version).is_dir();
        if private.is_mine(&dir) && (whole || broken()) {
            private
        } else {
            self
        }
    }

    /// What this account installs in a shared store it agreed to, after the
    /// checks of the install (T4).
    fn agree<'a>(&self, scripts: impl IntoIterator<Item = &'a str>) -> Result<()> {
        if self.is_shared() {
            for script in scripts {
                self.agreed.add(script)?;
            }
        }
        Ok(())
    }

    /// The scripts of a version that run on the host, and whether the account
    /// agreed to each. First it agrees to those whose SHA-256 is in `agree`.
    pub(crate) fn trust_scripts(
        &self,
        arch: &str,
        name: &str,
        version: Option<&str>,
        agree: &[String],
    ) -> Result<super::store_view::TemplateScripts> {
        let found = self.resolve_version(arch, name, version)?;
        let shared = shared::locate(&found.dir)?.is_some();
        let mut scripts = Vec::new();
        for (variant, text) in super::trust::host_scripts(&found.meta) {
            let sha256 = super::trust::script_digest(text);
            if shared && agree.contains(&sha256) {
                self.agreed.add(text)?;
            }
            scripts.push(super::store_view::TemplateScript {
                variant: variant.map(str::to_owned),
                agreed: !shared || self.agreed.has(text),
                sha256,
                text: text.to_owned(),
            });
        }
        Ok(super::store_view::TemplateScripts {
            template: format!("{arch}/{name}@{}", found.meta.version),
            shared,
            scripts,
        })
    }

    /// The folder of a version in the store that holds it.
    pub fn version_path(&self, arch: &str, name: &str, version: &str) -> PathBuf {
        self.half(arch, name, version)
            .version_dir(arch, name, version)
    }

    /// Whether a version is in the private store beside a shared one.
    pub fn is_private_version(&self, arch: &str, name: &str, version: &str) -> bool {
        self.half(arch, name, version).beside.is_some()
    }

    /// Whether the version folder `dir` is of this store, and no link into
    /// the shared one (S3).
    fn is_mine(&self, dir: &Path) -> bool {
        self.beside.as_ref().is_none_or(|shared| {
            !dir.canonicalize()
                .is_ok_and(|real| real.starts_with(shared))
        })
    }

    /// Where the staged version `meta` goes.
    fn destination(&self, staging: &Path, meta: &TemplateMeta) -> Result<&TemplateStore> {
        super::trust::names(meta)?;
        if !is_apple_derived(staging, meta) {
            return Ok(self.half(&meta.arch, &meta.name, &meta.version));
        }
        let private = self.private.as_deref();
        private
            .or((!self.is_shared()).then_some(self))
            .ok_or_else(|| {
                anyhow!(
                    "{}/{}@{} was made from the user's Apple files, which never go into the \
                     shared store {}, and the template folder of this account leads there",
                    meta.arch,
                    meta.name,
                    meta.version,
                    self.root.display()
                )
            })
    }

    /// A staging folder in this store. In a shared one the group can remove
    /// what a break leaves of it (M2).
    fn staging_dir(&self) -> Result<StagingDir> {
        StagingDir::create(&self.root, STAGING_PREFIX, self.staging_mode(0o777))
    }

    /// A folder of its own for one pull, on the file system of the store.
    pub(crate) fn pull_work_dir(&self) -> Result<StagingDir> {
        let (top, root) = self.pull_root();
        StagingDir::create_below(
            &top,
            &root,
            super::oci_bridge::WORK_PREFIX,
            self.staging_mode(0o700),
        )
    }

    /// The folder for pulls of this store, and the one from which down no
    /// link is followed to it: in a shared store each member can put one
    /// there, in a store of one account only the account.
    fn pull_root(&self) -> (PathBuf, PathBuf) {
        let root = self.root.join(super::oci_bridge::PULL_WORK_SUBDIR);
        let top = if self.is_shared() { &self.root } else { &root };
        (top.clone(), root)
    }

    /// [`Self::pull_root`] of each store.
    pub(crate) fn pull_roots(&self) -> impl Iterator<Item = (PathBuf, PathBuf)> + '_ {
        self.halves().map(Self::pull_root)
    }

    /// The folder `dir` of this store for a change in it, `None` when it is
    /// not there. In a shared store it stays open, so that the change reaches
    /// this folder whatever gets its name meanwhile, and it fails when `dir`
    /// or a folder on the way to it is a link (M7).
    fn hold(&self, dir: &Path) -> Result<Option<HeldFolder>> {
        match Held::folder(dir) {
            Ok(folder) => Ok(Some(folder)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e).with_context(|| {
                format!(
                    "cannot use {} of the shared store, where no part may be a link",
                    dir.display()
                )
            }),
        }
    }

    /// [`Self::hold`] of a folder that must be there.
    fn hold_present(&self, dir: &Path) -> Result<HeldFolder> {
        self.hold(dir)?
            .with_context(|| format!("{} is gone", dir.display()))
    }

    /// [`recover_swap`] of the version folder `dest` of this store.
    fn recover(&self, dest: &Path) -> Result<()> {
        let parent = dest.parent().context("a version has a parent folder")?;
        let version = dest.file_name().context("a version has a name")?;
        match self.hold(parent)? {
            Some(folder) => {
                self.recover_move(dest)?;
                recover_swap(&folder.at(version))
            }
            None => Ok(()),
        }
    }

    fn staging_mode(&self, own: u32) -> u32 {
        if self.is_shared() {
            crate::staging::SHARED_MODE
        } else {
            own
        }
    }

    /// Give everything below and at `dir` the group and the modes of a shared
    /// store (M1), before the rename that makes it visible. Nothing in a
    /// store of one account (M6).
    fn share_tree(&self, dir: &Path) -> Result<()> {
        if self.group.is_none() {
            return Ok(());
        }
        crate::staging::open_folder(&self.root, dir)
            .map_err(Into::into)
            .and_then(|folder| self.share_open_tree(&folder))
            .with_context(|| cannot_share(dir))
    }

    fn share_open_tree(&self, folder: &File) -> Result<()> {
        match self.group {
            None => Ok(()),
            Some(group) => crate::staging::share_tree(folder, group.as_raw(), SHARED_FILE_MODE),
        }
    }

    /// Give the open `file`, which was made at `path`, the group and `mode`.
    fn share(&self, file: &File, path: &Path, mode: u32) -> Result<()> {
        match self.group {
            None => Ok(()),
            Some(group) => crate::staging::share(file, group.as_raw(), mode)
                .with_context(|| cannot_share(path)),
        }
    }

    /// Make the folder `dir` of the store and those above it. In a shared
    /// store each one appears with its group and mode already, so that a
    /// break never leaves one that the other members cannot write into.
    fn ensure_folder(&self, dir: &Path) -> Result<()> {
        if !self.is_shared() {
            return crate::durable_json::ensure_directory(dir);
        }
        if dir.is_dir() {
            return Ok(());
        }
        let parent = dir.parent().context("a folder of the store has a parent")?;
        self.ensure_folder(parent)?;
        let made = self.staging_dir()?;
        self.share(made.folder(), made.path(), crate::staging::SHARED_MODE)?;
        let name = dir.file_name().context("a folder has a name")?;
        for _ in 0..16 {
            let target = self.hold_present(parent)?.at(name);
            match fs::rename(Held::entry(made.path())?, &target) {
                Ok(()) => return sync_path(parent),
                // Another member made the same folder first, with something in it.
                Err(_) if target.symlink_metadata().is_ok_and(|f| f.is_dir()) => {
                    return sync_path(parent);
                }
                // Or the folder above it, which replaced the empty one that is
                // open here.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("creating {}", dir.display())),
            }
        }
        bail!(
            "creating {}: the folder above it changes all the time",
            dir.display()
        )
    }

    /// This store, with every overwriting install — an import or a pull with
    /// `overwrite` — first handing `in_use` the disks of the version it would
    /// replace: the base and every variant overlay on disk. A `Some(reason)`
    /// (clones backed by one of them, PRD §7.1) refuses the install and
    /// leaves the version as it is, the way [`Self::remove`] refuses.
    pub fn refusing_replace(
        mut self,
        in_use: impl Fn(&[PathBuf]) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        let guard = ReplaceGuard(std::sync::Arc::new(in_use));
        if let Some(private) = &mut self.private {
            private.replace_guard = Some(guard.clone());
        }
        self.replace_guard = Some(guard);
        self
    }

    /// Refuse when an overwriting install of `<arch>/<name>@<version>` would
    /// delete a disk the store's replace guard reports in use, or a version
    /// that another account needs. Passes when the store holds no such version. An install runs this
    /// itself; a pull calls it before it downloads anything.
    pub fn check_replace(&self, arch: &str, name: &str, version: &str) -> Result<()> {
        super::trust::store_key(arch, name, Some(version))?;
        let dir = self.version_path(arch, name, version);
        if dir.is_dir() {
            let reference = format!("template {arch}/{name}@{version}");
            self.refuse_needed("replace", &reference, arch, name, version)?;
        }
        let Some(guard) = &self.replace_guard else {
            return Ok(());
        };
        // Read from the directory rather than `template.wcl`: an overlay
        // whose block is gone is deleted with the version all the same.
        let doomed = uses::disks_in(&dir);
        if let Some(reason) = (guard.0)(&doomed) {
            bail!(
                "refusing to replace template {arch}/{name}@{version}: {reason} — replacing its \
                 disks would corrupt every clone backed by them (remove those machines' disks \
                 first, or install the template under another version)"
            );
        }
        Ok(())
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn version_dir(&self, arch: &str, name: &str, version: &str) -> PathBuf {
        self.root.join(arch).join(name).join(version)
    }

    // ---- reads (lock-free) -------------------------------------------------
    //
    // Each read first finishes any swap a crash interrupted in the
    // templates it reads ([`Self::recover_swaps`]), so a version an
    // overwrite had set aside is never missing from what a reader sees.
    // That takes the lock only when a leftover is there, so no mutation
    // holding the lock may call a read: one that needs a version uses
    // `installed_locked`, which recovers under the lock it already holds.

    /// All templates in the store, sorted by arch, name, then version
    /// (natural order), each with the variants whose disks are installed.
    /// Entries with unreadable metadata — invalid variant blocks included —
    /// are skipped with a warning rather than failing the whole listing.
    ///
    /// With a private store beside a shared one it lists both, and a version
    /// that is in both once: the private one, which is the one in use.
    pub fn list(&self) -> Result<Vec<TemplateMeta>> {
        let key = |m: &TemplateMeta| (m.arch.clone(), m.name.clone(), m.version.clone());
        let mut out = match &self.private {
            Some(private) => private.list_own()?,
            None => Vec::new(),
        };
        let private: std::collections::HashSet<_> = out.iter().map(key).collect();
        let own = self.list_own()?;
        out.extend(own.into_iter().filter(|m| !private.contains(&key(m))));
        out.sort_by(|a, b| {
            a.arch
                .cmp(&b.arch)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| compare_versions(&a.version, &b.version))
        });
        Ok(out)
    }

    fn list_own(&self) -> Result<Vec<TemplateMeta>> {
        let mut names = Vec::new();
        for arch in subdirs(&self.root)? {
            names.extend(subdirs(&arch)?);
        }
        self.recover_swaps(&names);
        let mut out = Vec::new();
        for arch in subdirs(&self.root)? {
            for name in subdirs(&arch)? {
                for version in subdirs(&name)? {
                    let meta_path = version.join(META_FILE);
                    if !meta_path.is_file() || !self.is_mine(&version) {
                        continue;
                    }
                    match read_meta(&version) {
                        Ok(meta) => out.push(meta),
                        Err(e) => tracing::warn!(
                            "skipping unreadable template metadata {}: {e:#}",
                            meta_path.display()
                        ),
                    }
                }
            }
        }
        Ok(out)
    }

    /// Whether `<arch>/<name>` exists, at `version` if given, at any
    /// version otherwise.
    pub fn exists(&self, arch: &str, name: &str, version: Option<&str>) -> bool {
        match version {
            Some(v) => {
                if super::trust::store_key(arch, name, version).is_err() {
                    return false;
                }
                self.recover_swaps_of(arch, name);
                self.version_path(arch, name, v).join(META_FILE).is_file()
            }
            None => !self.versions_of(arch, name).unwrap_or_default().is_empty(),
        }
    }

    /// Resolve `<arch>/<name>[@version][#variant]` to the disk a clone or a
    /// build is backed on, with its effective metadata (§6.6). Unversioned
    /// lab references and bare build references prefer a cloneable version.
    /// Explicit build variants can still select the newest incomplete base.
    pub fn resolve(
        &self,
        arch: &str,
        name: &str,
        version: Option<&str>,
        variant: Option<&VariantRef>,
        purpose: Purpose,
    ) -> Result<ResolvedTemplate> {
        let installed = if purpose == Purpose::Lab || variant.is_none() {
            self.resolve_clone_version(arch, name, version)?
        } else {
            self.resolve_version(arch, name, version)?
        };
        installed.select(variant, purpose)
    }

    /// Prefer the newest cloneable version for an unpinned reference. If
    /// none is cloneable, preserve the newest version's selection diagnostic.
    pub(crate) fn resolve_clone_version(
        &self,
        arch: &str,
        name: &str,
        version: Option<&str>,
    ) -> Result<TemplateVersion> {
        if version.is_some() {
            return self.resolve_version(arch, name, version);
        }
        let mut versions = self.versions_of(arch, name)?;
        versions.sort_unstable_by(|a, b| compare_versions(a, b));
        let mut newest = None;
        for version in versions.iter().rev() {
            if let Some(installed) = self.installed_as_is(arch, name, version)? {
                if installed.meta.has_usable_default() {
                    return Ok(installed);
                }
                if newest.is_none() {
                    newest = Some(installed);
                }
            }
        }
        newest.ok_or_else(|| anyhow!("template {arch}/{name} not found in the store"))
    }

    /// Why this account cannot use a version that the shared store has. Each
    /// other member can change a version there, so "not found" would hide the
    /// reason.
    pub(crate) fn refusal(&self, arch: &str, name: &str, version: Option<&str>) -> Option<String> {
        if !self.is_shared() {
            return None;
        }
        let versions = self.versions_of(arch, name).ok()?;
        let there = match version {
            Some(pin) => resolve_version_pin(&versions, pin).is_some(),
            None => !versions.is_empty(),
        };
        let found = self.resolve_clone_version(arch, name, version);
        found.err().filter(|_| there).map(|e| format!("{e:#}"))
    }

    /// Resolve `<arch>/<name>[@version]` to a store version. `version`
    /// of `None` selects the highest version by natural-sort order
    /// (PRD §6.2). A `version` that is a build-counter prefix (e.g. the
    /// 2-component `26100.1742`) resolves to the highest `<version>.<N>`
    /// sub-build present, falling back to an exact match (see
    /// [`resolve_version_pin`]).
    pub fn resolve_version(
        &self,
        arch: &str,
        name: &str,
        version: Option<&str>,
    ) -> Result<TemplateVersion> {
        super::trust::store_key(arch, name, version)?;
        let versions = self.versions_of(arch, name)?;
        let version = match version {
            Some(v) => resolve_version_pin(&versions, v)
                .ok_or_else(|| anyhow!("template {arch}/{name}@{v} not found in the store"))?,
            None => versions
                .into_iter()
                .max_by(|a, b| compare_versions(a, b))
                .ok_or_else(|| anyhow!("template {arch}/{name} not found in the store"))?,
        };
        self.installed(arch, name, &version)?
            .ok_or_else(|| anyhow!("template {arch}/{name}@{version} not found in the store"))
    }

    /// `<arch>/<name>@<version>` exactly as named — no pin resolution —
    /// when the store holds it.
    pub fn installed(
        &self,
        arch: &str,
        name: &str,
        version: &str,
    ) -> Result<Option<TemplateVersion>> {
        super::trust::store_key(arch, name, Some(version))?;
        self.recover_swaps_of(arch, name);
        self.installed_as_is(arch, name, version)
    }

    /// [`Self::installed`] for a caller that holds the store lock: it
    /// recovers this version's interrupted swap itself, under the lock it
    /// already has, since [`Self::recover_swaps`] would take it again and a
    /// second flock from the same process waits forever.
    fn installed_locked(
        &self,
        arch: &str,
        name: &str,
        version: &str,
    ) -> Result<Option<TemplateVersion>> {
        super::trust::store_key(arch, name, Some(version))?;
        self.recover(&self.version_dir(arch, name, version))?;
        self.installed_as_is(arch, name, version)
    }

    /// The version as the disk has it now, recovering nothing.
    fn installed_as_is(
        &self,
        arch: &str,
        name: &str,
        version: &str,
    ) -> Result<Option<TemplateVersion>> {
        let dir = self.version_path(arch, name, version);
        if !dir.join(META_FILE).is_file() {
            return Ok(None);
        }
        let meta = read_meta(&dir)?;
        let disk_path = dir.join(DISK_FILE);
        ensure!(
            disk_path.is_file(),
            "template {arch}/{name}@{version} is corrupt: missing {DISK_FILE}"
        );
        check_files(&dir, &meta)?;
        Ok(Some(TemplateVersion {
            disk_path,
            dir,
            meta,
        }))
    }

    /// Version directory names present for `<arch>/<name>` (those with
    /// metadata), unsorted.
    pub(crate) fn versions_of(&self, arch: &str, name: &str) -> Result<Vec<String>> {
        super::trust::store_key(arch, name, None)?;
        self.recover_swaps_of(arch, name);
        let mut versions = Vec::new();
        for half in self.halves() {
            for dir in subdirs(&half.root.join(arch).join(name))? {
                if dir.join(META_FILE).is_file()
                    && half.is_mine(&dir)
                    && let Some(v) = dir.file_name().and_then(|n| n.to_str())
                    && !versions.iter().any(|known| known == v)
                {
                    versions.push(v.to_string());
                }
            }
        }
        Ok(versions)
    }

    /// [`Self::recover_swaps`] of one template, in each store.
    fn recover_swaps_of(&self, arch: &str, name: &str) {
        for half in self.halves() {
            half.recover_swaps(&[half.root.join(arch).join(name)]);
        }
    }

    /// Finish every swap a crash interrupted in the `<arch>/<name>`
    /// directories `name_dirs` (see [`recover_swap`]): the old version set
    /// aside with nothing in its place goes back, and leftover `.next-` and
    /// `.old-` directories go. Looks without the lock and takes it only when
    /// something is left, then [`recover_swap`] looks again under it, so a
    /// swap another process is still running is waited for, not undone.
    ///
    /// A read must not fail because of it: what cannot be recovered is
    /// logged, and the read sees the store as it is.
    fn recover_swaps(&self, name_dirs: &[PathBuf]) {
        let leftovers: Vec<PathBuf> = name_dirs
            .iter()
            .filter(|dir| matches!(self.hold(dir), Ok(Some(_))))
            .flat_map(|dir| swap_leftovers(dir, self.beside.is_some()))
            .collect();
        if leftovers.is_empty() {
            return;
        }
        let recovered = self
            .lock()
            .and_then(|_lock| leftovers.iter().try_for_each(|dest| self.recover(dest)));
        if let Err(e) = recovered {
            tracing::warn!("cannot recover an interrupted template swap: {e:#}");
        }
    }

    // ---- mutations (exclusive flock) ----------------------------------------

    /// Atomically install a staged directory containing `disk.qcow2`.
    /// Writes `template.wcl` from `meta` into the staging dir, then
    /// syncs it before renaming it to `<arch>/<name>/<version>/`. A parent
    /// sync failure can leave the new version visible. A staging dir on
    /// another filesystem is first copied into one inside the store, so the
    /// final step is still a rename. Refuses to replace an existing version
    /// unless `overwrite` is set; a replaced version stays in place until
    /// its replacement is complete (see `swap_in`).
    pub fn install(&self, staging_dir: &Path, meta: &TemplateMeta, overwrite: bool) -> Result<()> {
        let to = self.destination(staging_dir, meta)?;
        let _lock = to.lock()?;
        to.install_with(staging_dir, meta, overwrite, &InstallOps::REAL)
    }

    /// Publish a new build only if it is still running at the final rename.
    pub(crate) fn install_build(
        &self,
        staging: &Path,
        meta: &TemplateMeta,
        cancel: &tokio_util::sync::CancellationToken,
    ) -> Result<()> {
        let to = self.destination(staging, meta)?;
        let _lock = to.lock()?;
        let rename = |from: &Path, to: &Path| {
            if cancel.is_cancelled() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "build cancelled",
                ));
            }
            fs::rename(from, to)
        };
        to.install_with(
            staging,
            meta,
            false,
            &InstallOps {
                rename: &rename,
                ..InstallOps::REAL
            },
        )
    }

    /// Install into this store and no other, under its lock, with the
    /// filesystem steps in `ops`, so tests can fail each one.
    fn install_with(
        &self,
        staging: &Path,
        meta: &TemplateMeta,
        overwrite: bool,
        ops: &InstallOps<'_>,
    ) -> Result<()> {
        super::trust::names(meta)?;
        ensure!(
            staging.join(DISK_FILE).is_file(),
            "staging directory {} contains no {DISK_FILE}",
            staging.display()
        );
        ensure!(
            template_vars(staging, meta).is_none_or(|vars| vars.is_file()),
            "template {}/{}@{} records secure_boot_keys = \"vars\" but its staging directory {} \
             carries no {VARS_FILE}",
            meta.arch,
            meta.name,
            meta.version,
            staging.display()
        );
        ensure!(
            template_m1n1(staging, meta).is_none_or(|m1n1| m1n1.is_file()),
            "template {}/{}@{} records board = \"j274\" but its staging directory {} carries no \
             {M1N1_FILE}",
            meta.arch,
            meta.name,
            meta.version,
            staging.display()
        );
        if let Some(set) = template_macos(staging, meta) {
            let missing = set.missing();
            ensure!(
                missing.is_empty(),
                "template {}/{}@{} is macOS on the Apple M1 machine but its staging directory {} \
                 lacks the boot set's {}",
                meta.arch,
                meta.name,
                meta.version,
                staging.display(),
                missing
                    .iter()
                    .filter_map(|p| p.file_name())
                    .map(|n| n.to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let dest = self.version_dir(&meta.arch, &meta.name, &meta.version);
        // An install interrupted mid-swap left the old version beside `dest`.
        self.recover(&dest)?;
        if dest.exists() && !overwrite {
            return Err(anyhow::Error::new(AlreadyInstalled {
                arch: meta.arch.clone(),
                name: meta.name.clone(),
                version: meta.version.clone(),
            }));
        }
        if dest.exists() {
            Self::check_variant_builds(&dest)?;
            self.check_replace(&meta.arch, &meta.name, &meta.version)?;
        }
        // What the version needs, and held at the first check: the staging
        // directory is the caller's, and whoever removes it during the
        // install (a cancelled pull did, review templates-registry F13) must
        // not leave a version with metadata and no disk.
        let needed: Vec<PathBuf> = [PathBuf::from(DISK_FILE)]
            .into_iter()
            .chain(template_vars(Path::new(""), meta))
            .chain(
                template_macos(Path::new(""), meta)
                    .iter()
                    .flat_map(|set| set.files())
                    .map(Path::to_path_buf),
            )
            .chain(
                meta.variants
                    .iter()
                    .map(|v| variant_disk_rel(&v.name))
                    .filter(|rel| staging.join(rel).is_file()),
            )
            .collect();
        // From here on the folders that were checked, whatever gets their
        // names.
        let inside =
            Held::folder(staging).with_context(|| format!("cannot open {}", staging.display()))?;
        let path = inside.at(META_FILE);
        (ops.write_meta)(meta, &path)?;
        verify_metadata(meta, &shared::read_to_string(&path)?)?;
        let mut needed = needed;
        if meta.apple_derived {
            let mark = inside.at(APPLE_DERIVED_FILE);
            crate::staging::create_file(&mark)
                .and_then(|mut file| {
                    std::io::Write::write_all(&mut file, APPLE_DERIVED_TEXT.as_ref())
                })
                .with_context(|| format!("cannot write {}", shown(&mark)))?;
            needed.push(PathBuf::from(APPLE_DERIVED_FILE));
        }
        still_staged(&inside, &needed)?;
        self.agree(super::trust::host_scripts(meta).into_iter().map(|s| s.1))?;
        let parent = dest.parent().expect("version dir always has a parent");
        self.ensure_folder(parent)?;
        let parent = self.hold_present(parent)?;
        let dest = parent.at(&meta.version);
        if dest.exists() {
            self.swap_in(staging, &dest, &needed, ops)
        } else {
            self.move_in(staging, &dest, ops)?;
            // Once more where the remover's path no longer reaches.
            still_staged(&dest, &needed).inspect_err(|_| {
                let _ = fs::remove_dir_all(&dest);
            })?;
            (ops.sync)(&parent)
        }
    }

    /// Replace the version at `dest` with `staging`, keeping the old version
    /// until the new one is in place:
    ///
    /// 1. `staging` moves to `.next-<version>` beside `dest` (copied first
    ///    when on another filesystem) and must still hold every file in
    ///    `needed`; the old version is not touched yet,
    /// 2. the old version is renamed to `.old-<version>`,
    /// 3. `.next-<version>` is renamed to `dest`; on failure the old
    ///    version is renamed back,
    /// 4. `.old-<version>` is removed.
    ///
    /// The dot names keep both out of version listings. An interruption
    /// between 2 and 3 leaves `dest` missing and the old version at
    /// `.old-<version>`; [`recover_swap`] puts it back on the next install.
    fn swap_in(
        &self,
        staging: &Path,
        dest: &Path,
        needed: &[PathBuf],
        ops: &InstallOps<'_>,
    ) -> Result<()> {
        let (next, old) = swap_paths(dest);
        remove_if_present(&next)?;
        let moved = self
            .move_in(staging, &next, ops)
            .and_then(|()| still_staged(&next, needed));
        if let Err(e) = moved {
            let _ = fs::remove_dir_all(&next);
            return Err(e);
        }
        if let Err(e) = (ops.rename)(dest, &old) {
            let _ = fs::remove_dir_all(&next);
            return Err(e).with_context(|| format!("cannot set aside {}", shown(dest)));
        }
        if let Err(e) = (ops.rename)(&next, dest) {
            let restored = (ops.rename)(&old, dest);
            let _ = fs::remove_dir_all(&next);
            return match restored {
                Ok(()) => {
                    Err(e).with_context(|| format!("cannot move new version into {}", shown(dest)))
                }
                Err(back) => Err(e).with_context(|| {
                    format!(
                        "cannot move new version into {}, and cannot restore the old version \
                         from {}: {back}; the next install of this version restores it",
                        shown(dest),
                        shown(&old)
                    )
                }),
            };
        }
        // Keep the fallback until the replacement's name is durable.
        (ops.sync)(dest.parent().expect("version directory has a parent"))?;
        let _ = fs::remove_dir_all(&old);
        Ok(())
    }

    /// Rename `staging` to `dest`. When `staging` is on another filesystem
    /// — a data dir whose cache and store are separate mounts — it is copied
    /// into a staging dir inside the store and renamed from there, so the
    /// version still appears in one step; the original is removed after.
    fn move_in(&self, staging: &Path, dest: &Path, ops: &InstallOps<'_>) -> Result<()> {
        let moving = || format!("cannot move staged template into {}", shown(dest));
        let held = || -> std::io::Result<_> {
            Ok((
                Held::folder(staging)?,
                Held::entry(staging)?,
                Held::entry(dest)?,
            ))
        };
        let (inside, staging, dest) = held().with_context(moving)?;
        self.share_tree(&inside)?;
        sync_tree(&inside, ops.sync)?;
        match (ops.rename)(&staging, &dest) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
                let local = self.staging_dir()?;
                crate::staging::copy_tree(&inside, local.folder()).with_context(|| {
                    format!(
                        "cannot copy staged template {} into the store",
                        shown(&staging)
                    )
                })?;
                self.share_open_tree(local.folder())
                    .with_context(|| cannot_share(local.path()))?;
                let (local_inside, local) =
                    (Held::folder(local.path())?, Held::entry(local.path())?);
                sync_tree(&local_inside, ops.sync)?;
                (ops.rename)(&local, &dest).with_context(moving)?;
                let _ = fs::remove_dir_all(&staging);
                Ok(())
            }
            Err(e) => Err(e).with_context(moving),
        }
    }

    /// Remove `<arch>/<name>@<version>` — the base and every variant — or,
    /// with `variant`, that one variant alone (§6.6). `in_use` is handed the
    /// disks the removal would delete and reports why they cannot go (clones
    /// backed by one of them, PRD §7.1); a `Some(reason)` refuses the removal
    /// unless `force` is set.
    ///
    /// A variant removal deletes `variants/<name>/` and rewrites
    /// `template.wcl` without its block. It refuses the default variant while
    /// others remain, and the last variant — either would leave the
    /// unsealed base as the disk a bare reference selects.
    pub fn remove(
        &self,
        arch: &str,
        name: &str,
        version: &str,
        variant: Option<&str>,
        force: bool,
        in_use: &dyn Fn(&[PathBuf]) -> Option<String>,
    ) -> Result<()> {
        super::trust::store_key(arch, name, Some(version))?;
        if let Some(variant) = variant {
            super::trust::component(variant)?;
        }
        let held = self.lock_exclusive()?;
        self.remove_held(&held, arch, name, version, variant, force, in_use)
    }

    /// [`Self::remove`] under a store lock the caller already holds
    /// exclusively, so it can look at what is backed by the store, and
    /// decide, under the same lock it removes under: a clone takes the
    /// shared lock ([`Self::lock_for_clone`]) while it makes its overlay, so
    /// none can appear between the decision and the deletion (review
    /// templates-registry N7).
    #[allow(clippy::too_many_arguments)]
    pub fn remove_held(
        &self,
        held: &StoreLock,
        arch: &str,
        name: &str,
        version: &str,
        variant: Option<&str>,
        force: bool,
        in_use: &dyn Fn(&[PathBuf]) -> Option<String>,
    ) -> Result<()> {
        ensure!(
            held.exclusive && held.covers(self),
            "removing from the template store needs its exclusive lock"
        );
        super::trust::store_key(arch, name, Some(version))?;
        self.half(arch, name, version)
            .remove_own(arch, name, version, variant, force, in_use)
    }

    /// Remove from this store and no other.
    fn remove_own(
        &self,
        arch: &str,
        name: &str,
        version: &str,
        variant: Option<&str>,
        force: bool,
        in_use: &dyn Fn(&[PathBuf]) -> Option<String>,
    ) -> Result<()> {
        if let Some(variant) = variant {
            super::trust::component(variant)?;
            return self.remove_variant_locked(arch, name, version, variant, force, in_use);
        }
        let dir = self.version_dir(arch, name, version);
        let missing = || anyhow!("template {arch}/{name}@{version} not found in the store");
        let parent = self
            .hold(&self.root.join(arch).join(name))?
            .ok_or_else(missing)?;
        let doomed = parent.at(version);
        // A link in the place of a version goes by force alone, and what it
        // leads to stays.
        let only_link = force && self.is_shared() && doomed.is_symlink();
        if !only_link && !doomed.is_dir() {
            return Err(missing());
        }
        if !only_link {
            Self::check_variant_builds(&dir)?;
        }
        match read_meta(&dir) {
            Ok(meta) => {
                let found = TemplateVersion {
                    disk_path: dir.join(DISK_FILE),
                    dir: dir.clone(),
                    meta,
                };
                if let Some(reason) = in_use(&found.disks())
                    && !force
                {
                    bail!(
                        "refusing to remove template {arch}/{name}@{version}: {reason} \
                         (use --force to remove anyway)"
                    );
                }
            }
            Err(e) if !force => {
                return Err(e.context(format!(
                    "cannot read metadata for {arch}/{name}@{version} \
                     (use --force to remove anyway)"
                )));
            }
            Err(_) => {} // forced: remove the corrupt entry regardless
        }
        let stored = uses::stored(arch, name, version);
        self.refuse_removal(&stored.to_string(), &stored, force)?;
        fs::remove_dir_all(&doomed).with_context(|| format!("cannot remove {}", dir.display()))?;
        self.drop_marks(arch, name, version);
        // Tidy now-empty parents; ignore failures (non-empty is fine).
        if let Ok(Some(arch)) = self.hold(&self.root.join(arch)) {
            let _ = fs::remove_dir(arch.at(name));
        }
        let _ = fs::remove_dir(self.root.join(arch));
        Ok(())
    }

    fn remove_variant_locked(
        &self,
        arch: &str,
        name: &str,
        version: &str,
        variant: &str,
        force: bool,
        in_use: &dyn Fn(&[PathBuf]) -> Option<String>,
    ) -> Result<()> {
        let found = self
            .installed_locked(arch, name, version)?
            .ok_or_else(|| anyhow!("template {arch}/{name}@{version} not found in the store"))?;
        let variants = self.hold(&found.dir.join(VARIANTS_DIR))?;
        let reference = format!("{arch}/{name}@{version}#{variant}");
        if variant == BASE_VARIANT {
            bail!(
                "`#{BASE_VARIANT}` is the version itself — remove {arch}/{name}@{version} to \
                 remove the base with its variants"
            );
        }
        let Some(v) = found.meta.variant(variant) else {
            if found.meta.variants.is_empty() {
                bail!("template {arch}/{name}@{version} has no variants");
            }
            bail!(
                "template {arch}/{name}@{version} has no variant `{variant}` (its variants: {})",
                found.variant_list()
            );
        };
        if found.meta.variants.len() == 1 {
            bail!(
                "refusing to remove {reference}: it is the version's only variant, and without it \
                 a bare reference would select the unsealed base — remove {arch}/{name}@{version} \
                 instead"
            );
        }
        if found.meta.default_variant().map(|d| d.name.as_str()) == Some(variant) {
            bail!(
                "refusing to remove {reference}: it is the default variant, and the version's \
                 other variants ({}) would be left with none — remove {arch}/{name}@{version} \
                 instead, or rebuild it with another default",
                found
                    .meta
                    .variants
                    .iter()
                    .filter(|o| o.name != variant)
                    .map(|o| o.name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
        }
        let disk = found.variant_disk(&v.name);
        if let Some(reason) = in_use(std::slice::from_ref(&disk))
            && !force
        {
            bail!("refusing to remove {reference}: {reason} (use --force to remove anyway)");
        }
        self.refuse_removal(&reference, &uses::stored(arch, name, version), force)?;
        // The block goes first: a crash between the two steps leaves an
        // overlay with no block, which counts as not installed, rather than a
        // block naming a disk that is gone.
        let mut on_disk = read_record(&found.dir)?;
        on_disk.variants.retain(|o| o.name != variant);
        on_disk.variants_expected = true;
        self.write_meta_atomic(&found.dir, &on_disk)?;
        let vdir = variants
            .with_context(|| format!("{reference} has no folder"))?
            .at(variant);
        fs::remove_dir_all(&vdir).with_context(|| format!("cannot remove {}", shown(&vdir)))?;
        if let Ok(Some(version)) = self.hold(&found.dir) {
            let _ = fs::remove_dir(version.at(VARIANTS_DIR));
        }
        Ok(())
    }

    /// Export a template version as a single portable `tar.zst` archive
    /// holding `template.wcl`, `disk.qcow2` and every installed variant's
    /// `variants/<name>/disk.qcow2` (PRD §6.2, §6.6). The `template.wcl` it
    /// carries is the one the store serves — variant blocks whose overlay is
    /// missing are left out. Read-only, so no lock.
    pub fn export(&self, arch: &str, name: &str, version: Option<&str>, out: &Path) -> Result<()> {
        let resolved = self.resolve_version(arch, name, version)?;
        Self::export_version(&resolved, out)
    }

    /// A frozen backing is an exact version, never a version pin. The
    /// caller holds the clone lock, so avoid the recovery lock here.
    pub(crate) fn export_held(
        &self,
        arch: &str,
        name: &str,
        version: &str,
        out: &Path,
    ) -> Result<()> {
        super::trust::store_key(arch, name, Some(version))?;
        let resolved = self
            .installed_as_is(arch, name, version)?
            .context("missing backing template")?;
        Self::export_version(&resolved, out)
    }

    fn export_version(resolved: &TemplateVersion, out: &Path) -> Result<()> {
        apple_derived_refusal(&resolved.dir, &resolved.meta, "export")?;
        let file = File::create(out).with_context(|| format!("cannot create {}", out.display()))?;
        let encoder = zstd::Encoder::new(file, 0).context("cannot start zstd stream")?;
        let mut tar = tar::Builder::new(encoder);
        let mut exported = resolved.meta.clone();
        if exported.sha256.is_none() {
            exported.sha256 = Some(sha256_file(&resolved.disk_path)?);
        }
        exported.origin = exported.origin.as_deref().map(super::meta::public_origin);
        let wcl = exported.to_wcl();
        let mut header = tar::Header::new_gnu();
        header.set_size(wcl.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(resolved.meta.created.timestamp().max(0) as u64);
        header.set_cksum();
        tar.append_data(&mut header, META_FILE, wcl.as_bytes())
            .context("cannot archive template.wcl")?;
        append_file(&mut tar, &resolved.disk_path, DISK_FILE)
            .context("cannot archive disk.qcow2")?;
        let vars = resolved.dir.join(VARS_FILE);
        if vars.is_file() {
            append_file(&mut tar, &vars, VARS_FILE)
                .context("cannot archive the template's UEFI VARS")?;
        }
        let m1n1 = resolved.dir.join(M1N1_FILE);
        if m1n1.is_file() {
            append_file(&mut tar, &m1n1, M1N1_FILE)
                .context("cannot archive the template's m1n1 Mach-O")?;
        }
        if let Some(logo) = template_boot_logo(&resolved.dir) {
            append_file(&mut tar, &logo, BOOT_LOGO_FILE)
                .context("cannot archive the template's boot logo")?;
        }
        for v in &resolved.meta.variants {
            let rel = variant_disk_rel(&v.name);
            append_file(&mut tar, &resolved.dir.join(&rel), &rel)
                .with_context(|| format!("cannot archive {}", rel.display()))?;
        }
        let encoder = tar.into_inner().context("cannot finish archive")?;
        encoder.finish().context("cannot finish zstd stream")?;
        Ok(())
    }

    /// Import an archive produced by [`Self::export`]. Unpacks to a
    /// staging dir inside the store root (same filesystem, so the final
    /// move is an atomic rename), verifies the base disk against its
    /// recorded digest and every variant against its own and its base's
    /// (§6.6), then installs.
    pub fn import(&self, archive: &Path, overwrite: bool) -> Result<TemplateMeta> {
        self.import_trusting_scripts(archive, overwrite, false)
    }

    pub fn import_trusting_scripts(
        &self,
        archive: &Path,
        overwrite: bool,
        trust_scripts: bool,
    ) -> Result<TemplateMeta> {
        let (staging, meta) = self.stage_import(archive, trust_scripts)?;
        self.install(staging.path(), &meta, overwrite)?;
        Ok(meta)
    }

    fn stage_import(
        &self,
        archive: &Path,
        trust_scripts: bool,
    ) -> Result<(StagingDir, TemplateMeta)> {
        let file =
            File::open(archive).with_context(|| format!("cannot open {}", archive.display()))?;
        self.stage_archive(file, archive, trust_scripts)
    }

    /// [`Self::stage_import`] of what `reader` gives. `archive` is its name
    /// for messages.
    fn stage_archive(
        &self,
        reader: impl std::io::Read,
        archive: &Path,
        trust_scripts: bool,
    ) -> Result<(StagingDir, TemplateMeta)> {
        // StagingDir protects itself against the sweeper. Other writers can
        // proceed while we read the archive and hash the staged disks.
        crate::durable_json::ensure_directory(&self.root)?;
        let staging = self.staging_dir()?;

        let decoder = zstd::Decoder::new(reader).context("cannot read zstd stream")?;
        let meta = unpack_template(decoder, staging.path())?
            .with_context(|| format!("it has no {META_FILE}"))
            .and_then(|source| TemplateMeta::from_wcl(&source, META_FILE))
            .with_context(|| format!("{} is not a vmlab template archive", archive.display()))?;
        super::trust::names(&meta)?;
        super::trust::scripts(&meta, trust_scripts)?;
        ensure!(
            meta.sha256.is_some(),
            "template archive is missing the disk digest"
        );
        let disk = staging.path().join(DISK_FILE);
        verify_base(&disk)?;
        ensure!(
            disk.is_file(),
            "{} is not a vmlab template archive: missing {DISK_FILE}",
            archive.display()
        );
        let mut base_digest = None;
        if let Some(expected) = &meta.sha256 {
            let actual = sha256_file(&disk)?;
            ensure!(
                actual.eq_ignore_ascii_case(expected),
                "disk image digest mismatch for {}/{}@{}: expected {expected}, got {actual} \
                 — archive is corrupt",
                meta.arch,
                meta.name,
                meta.version
            );
            base_digest = Some(actual);
        }
        verify_variants(staging.path(), &meta, base_digest.as_deref())?;
        Ok((staging, meta))
    }

    /// Verify even a redundant bundle. Never overwrite a local version.
    /// Return the new version only when the caller must undo an install.
    pub(crate) fn import_held(
        &self,
        held: &StoreLock,
        archive: &Path,
        check: impl FnOnce(&TemplateMeta) -> Result<()>,
    ) -> Result<Option<TemplateMeta>> {
        ensure!(held.exclusive && held.covers(self), "need store lock");
        let (staging, meta) = self
            .stage_import(archive, false)
            .map_err(|_| anyhow!("bundled template failed store verification or script policy"))?;
        check(&meta)?;
        if self
            .installed_locked(&meta.arch, &meta.name, &meta.version)?
            .is_some()
        {
            return Ok(None);
        }
        self.destination(staging.path(), &meta)?.install_with(
            staging.path(),
            &meta,
            false,
            &InstallOps::REAL,
        )?;
        Ok(Some(meta))
    }

    pub(crate) fn installed_held(
        &self,
        held: &StoreLock,
        arch: &str,
        name: &str,
        version: &str,
    ) -> Result<Option<TemplateVersion>> {
        ensure!(held.covers(self), "wrong store lock");
        if held.exclusive {
            super::trust::store_key(arch, name, Some(version))?;
            if let Some(private) = &self.private {
                private.recover(&private.version_dir(arch, name, version))?;
            }
            return self.installed_locked(arch, name, version);
        }
        super::trust::store_key(arch, name, Some(version))?;
        self.installed_as_is(arch, name, version)
    }

    /// Install a staged directory holding a whole version — `disk.qcow2` and
    /// the `variants/<name>/disk.qcow2` of every variant `meta` lists — after
    /// checking each variant belongs to this base and its disk is the one
    /// its block names (§6.6). What a pull of a version the store does not
    /// hold yet installs.
    pub fn install_with_variants(
        &self,
        staging_dir: &Path,
        meta: &TemplateMeta,
        overwrite: bool,
    ) -> Result<()> {
        super::trust::names(meta)?;
        verify_base(&staging_dir.join(DISK_FILE))?;
        verify_variants(staging_dir, meta, meta.sha256.as_deref())?;
        if meta.variants.is_empty() || meta.variants_expected {
            return self.install(staging_dir, meta, overwrite);
        }
        // A base that carries variants is unsealed whoever pushed it, so it
        // keeps the marker after its overlays are gone (§6.6).
        let mut marked = meta.clone();
        marked.variants_expected = true;
        self.install(staging_dir, &marked, overwrite)
    }

    /// Add variants to a version the store already holds (§6.6): each
    /// `variants/<name>/disk.qcow2` staged under `staging_dir` moves in, and
    /// its block is merged into `template.wcl`, replacing a block of the same
    /// name and keeping every other. An incoming default takes the default
    /// from any variant already installed.
    ///
    /// Each variant must have been built on the installed base. The overlay
    /// moves first and the block is written after, so a failure between the
    /// two leaves an overlay with no block — which does not count — never a
    /// block naming a disk that is not there.
    ///
    /// An incoming variant whose name the version already holds replaces that
    /// overlay. `in_use` is handed the overlays that would go and says why
    /// they cannot — the clones backed by them, each a delta against the
    /// overlay it was made from — or `None`. It is asked under the store
    /// lock, before anything moves, and a reason refuses the whole call.
    pub fn add_variants(
        &self,
        arch: &str,
        name: &str,
        version: &str,
        staging_dir: &Path,
        variants: &[super::meta::VariantMeta],
        in_use: &dyn Fn(&[PathBuf]) -> Option<String>,
    ) -> Result<TemplateMeta> {
        self.add_variants_checked(arch, name, version, staging_dir, variants, in_use, &|_| {
            Ok(())
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn add_variants_checked(
        &self,
        arch: &str,
        name: &str,
        version: &str,
        staging_dir: &Path,
        variants: &[super::meta::VariantMeta],
        in_use: &dyn Fn(&[PathBuf]) -> Option<String>,
        before_publish: &dyn Fn(&TemplateMeta) -> Result<()>,
    ) -> Result<TemplateMeta> {
        super::trust::store_key(arch, name, Some(version))?;
        let holder = self.half(arch, name, version);
        if !std::ptr::eq(holder, self) {
            return holder.add_variants_checked(
                arch,
                name,
                version,
                staging_dir,
                variants,
                in_use,
                before_publish,
            );
        }
        let _lock = self.lock()?;
        let found = self
            .installed_locked(arch, name, version)?
            .ok_or_else(|| anyhow!("template {arch}/{name}@{version} not found in the store"))?;
        self.hold(&found.dir.join(VARIANTS_DIR))?;
        let mut incoming = found.meta.clone();
        incoming.variants = variants.to_vec();
        verify_variants(staging_dir, &incoming, found.meta.sha256.as_deref())?;

        let replaced: Vec<&str> = variants
            .iter()
            .map(|v| v.name.as_str())
            .filter(|n| found.variant_disk(n).exists())
            .collect();
        let doomed: Vec<PathBuf> = replaced.iter().map(|n| found.variant_disk(n)).collect();
        if !doomed.is_empty() {
            let reference = format!("{arch}/{name}@{version}#{}", replaced.join(", #"));
            self.refuse_needed("replace", &reference, arch, name, version)?;
        }
        if !doomed.is_empty()
            && let Some(reason) = in_use(&doomed)
        {
            bail!(
                "refusing to replace {arch}/{name}@{version}#{}: {reason} — replacing the \
                 overlay a clone is a delta against would corrupt it; destroy those machines \
                 first",
                replaced.join(", #")
            );
        }

        let mut on_disk = read_record(&found.dir)?;
        for v in variants {
            if v.default {
                for other in &mut on_disk.variants {
                    other.default = false;
                }
            }
            match on_disk.variants.iter_mut().find(|o| o.name == v.name) {
                Some(slot) => *slot = v.clone(),
                None => on_disk.variants.push(v.clone()),
            }
        }
        // A base that carries variants is unsealed (§6.6): mark it, so losing
        // the overlays later never lets a lab clone it.
        on_disk.variants_expected = true;
        verify_metadata(&on_disk, &on_disk.to_wcl())?;
        before_publish(&found.meta)?;
        // Into the store first, which copies when they come from another file
        // system, so that the moves below are renames.
        let local = self.staging_dir()?;
        for v in variants {
            let to = local.path().join(&v.name);
            self.move_in(
                &staging_dir.join(VARIANTS_DIR).join(&v.name),
                &to,
                &InstallOps::REAL,
            )?;
        }
        // Only to what comes in: the base and the other variants can be from
        // another member.
        self.agree(
            variants
                .iter()
                .filter_map(|v| v.first_boot_script.as_deref()),
        )?;
        if !variants.is_empty() {
            let dir = found.dir.join(VARIANTS_DIR);
            self.ensure_folder(&dir)?;
            let (from, into) = (Held::folder(local.path())?, self.hold_present(&dir)?);
            for v in variants {
                let vdir = into.at(&v.name);
                remove_if_present(&vdir)?;
                fs::rename(from.at(&v.name), &vdir)
                    .with_context(|| format!("cannot move variant `{}` into the store", v.name))?;
            }
            sync_path(&into)?;
        }
        self.write_meta_atomic(&found.dir, &on_disk)?;
        read_meta(&found.dir)
    }

    /// Pin this version across all variant boots and installs. Take the
    /// directory lock under the store lock so removal cannot race the open.
    pub(super) fn reserve_variant_base(
        &self,
        arch: &str,
        name: &str,
        version: &str,
    ) -> Result<Flock<File>> {
        super::trust::store_key(arch, name, Some(version))?;
        let holder = self.half(arch, name, version);
        let _lock = holder.lock()?;
        let dir = holder.version_dir(arch, name, version);
        holder.recover(&dir)?;
        let file =
            shared::open_folder(&dir).with_context(|| format!("opening {}", dir.display()))?;
        Flock::lock(file, FlockArg::LockSharedNonblock)
            .map_err(|(_, errno)| anyhow!("cannot reserve {}: {errno}", dir.display()))
    }

    /// The caller holds the store lock through deletion or replacement,
    /// so no new reservation can start after this probe.
    fn check_variant_builds(dir: &Path) -> Result<()> {
        match Flock::lock(shared::open_folder(dir)?, FlockArg::LockExclusiveNonblock) {
            Ok(_) => Ok(()),
            Err((_, nix::errno::Errno::EWOULDBLOCK)) => {
                bail!("{} is in use by a variant build", dir.display())
            }
            Err((_, errno)) => bail!("cannot lock {}: {errno}", dir.display()),
        }
    }

    /// The store's exclusive lock, for a caller that decides and then
    /// removes under it ([`Self::remove_held`]). Blocks while a mutation
    /// or a clone ([`Self::lock_for_clone`]) holds the lock.
    pub fn lock_exclusive(&self) -> Result<StoreLock> {
        self.lock_halves(FlockArg::LockExclusive)
    }

    fn lock_halves(&self, kind: FlockArg) -> Result<StoreLock> {
        Ok(StoreLock {
            exclusive: matches!(kind, FlockArg::LockExclusive),
            _flocks: self
                .halves()
                .map(|half| half.lock_as(kind))
                .collect::<Result<_>>()?,
            roots: self.halves().map(|half| half.root.clone()).collect(),
        })
    }

    /// The store's shared lock, held while a lab makes a linked clone of a
    /// store disk: from before it reads the backing until the overlay is on
    /// disk where the clone scan finds it. Clones run side by side, and a
    /// removal waits for them, then sees them (review templates-registry N7).
    pub fn lock_for_clone(&self) -> Result<StoreLock> {
        self.lock_halves(FlockArg::LockShared)
    }

    /// [`Self::lock_for_clone`] of the one store that `backing` is in, `None`
    /// when it is in neither.
    pub fn lock_for_clone_of(&self, backing: &Path) -> Result<Option<StoreLock>> {
        let Some(holder) = self.halves().find(|half| backing.starts_with(&half.root)) else {
            return Ok(None);
        };
        Ok(Some(StoreLock {
            _flocks: vec![holder.lock_as(FlockArg::LockShared)?],
            exclusive: false,
            roots: vec![holder.root.clone()],
        }))
    }

    /// Exclusive advisory lock on the store. Held for the lifetime of
    /// the returned guard; concurrent mutators block here.
    fn lock(&self) -> Result<Flock<File>> {
        self.lock_as(FlockArg::LockExclusive)
    }

    fn lock_as(&self, kind: FlockArg) -> Result<Flock<File>> {
        crate::durable_json::ensure_directory(&self.root)
            .with_context(|| format!("cannot create store root {}", self.root.display()))?;
        let file = self.lock_file().with_context(|| {
            format!(
                "cannot open lock file {}",
                self.root.join(LOCK_FILE).display()
            )
        })?;
        Flock::lock(file, kind).map_err(|(_, errno)| anyhow!("cannot lock template store: {errno}"))
    }

    fn lock_file(&self) -> Result<File> {
        let path = self.root.join(LOCK_FILE);
        let open = |create| {
            File::options()
                .create(create)
                .truncate(false)
                .write(true)
                .custom_flags(if self.is_shared() {
                    nix::libc::O_NOFOLLOW
                } else {
                    0
                })
                .open(&path)
        };
        if !self.is_shared() {
            return Ok(open(true)?);
        }
        match open(false) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            opened => return Ok(opened?),
        }
        // The installer makes it. Where it is gone, it appears with its group
        // and mode, for the next member to open.
        let new = tempfile::Builder::new()
            .prefix(".lock-")
            .tempfile_in(&self.root)?;
        self.share(new.as_file(), new.path(), SHARED_LOCK_MODE)?;
        match new.persist_noclobber(&path) {
            Err(e) if e.error.kind() != std::io::ErrorKind::AlreadyExists => Err(e.error.into()),
            _ => Ok(open(false)?),
        }
    }

    pub(crate) fn sweep_abandoned_metadata(&self) -> Result<usize> {
        self.halves().map(Self::sweep_own_metadata).sum()
    }

    fn sweep_own_metadata(&self) -> Result<usize> {
        if !self.root.try_exists()? {
            return Ok(0);
        }
        // A writer holds the same store lock through the rename.
        let _lock = self.lock()?;
        let prefix = format!(".{META_FILE}.");
        let mut removed = 0;
        for arch in subdirs(&self.root)?
            .into_iter()
            .filter(|path| !path.is_symlink())
        {
            for name in subdirs(&arch)?
                .into_iter()
                .filter(|path| !path.is_symlink())
            {
                for version in subdirs(&name)?
                    .into_iter()
                    .filter(|path| !path.is_symlink())
                {
                    removed += crate::staging::sweep_files(&version, |name| {
                        name.strip_prefix(&prefix).is_some_and(|suffix| {
                            suffix.len() == 8 && suffix.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                    })?;
                }
            }
        }
        Ok(removed)
    }

    /// Replace `template.wcl` in `dir` by writing a sibling and renaming it
    /// over, so a reader never sees half a file.
    fn write_meta_atomic(&self, dir: &Path, meta: &TemplateMeta) -> Result<()> {
        let folder = self.hold_present(dir)?;
        let tmp = folder.at(format!(".{META_FILE}.{:08x}", rand::random::<u32>()));
        let write = || -> Result<()> {
            let mut file = File::options()
                .write(true)
                .create_new(true)
                .open(&tmp)
                .with_context(|| format!("cannot write {}", shown(&tmp)))?;
            std::io::Write::write_all(&mut file, meta.to_wcl().as_bytes())?;
            self.share(&file, &tmp, SHARED_FILE_MODE)?;
            Ok(file.sync_all()?)
        };
        write().inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })?;
        fs::rename(&tmp, folder.at(META_FILE)).with_context(|| {
            let _ = fs::remove_file(&tmp);
            format!("cannot replace {}", dir.join(META_FILE).display())
        })?;
        sync_path(&folder)
    }
}

impl StoreLock {
    /// Whether this is the lock of every folder of `store`.
    fn covers(&self, store: &TemplateStore) -> bool {
        store
            .roots()
            .iter()
            .all(|root| self.roots.iter().any(|held| held == root))
    }
}

/// An install without `overwrite` found the version in the store. A typed
/// error, so a pull that lost the race against another pull of the same
/// version can tell this refusal from every other and use what the winner
/// installed.
#[derive(Debug)]
pub struct AlreadyInstalled {
    pub arch: String,
    pub name: String,
    pub version: String,
}

impl std::fmt::Display for AlreadyInstalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "template {}/{}@{} already exists in the store (pass overwrite to replace)",
            self.arch, self.name, self.version
        )
    }
}

impl std::error::Error for AlreadyInstalled {}

/// A version directory's metadata with the variants it can actually serve:
/// a variant block whose overlay is missing does not count (§6.6).
pub(crate) fn read_meta(dir: &Path) -> Result<TemplateMeta> {
    let mut meta = read_record(dir)?;
    meta.variants
        .retain(|v| dir.join(variant_disk_rel(&v.name)).is_file());
    Ok(meta)
}

/// The metadata of the version folder `dir` as the file records it. In a
/// shared store it must name the folder that it is in (T3).
fn read_record(dir: &Path) -> Result<TemplateMeta> {
    let meta = TemplateMeta::read_from(&dir.join(META_FILE))?;
    let Some(place) = shared::locate(dir)? else {
        return Ok(meta);
    };
    let parts: Vec<_> = place
        .below()
        .iter()
        .map(|part| part.to_string_lossy())
        .collect();
    if let [arch, name, version] = parts.as_slice()
        && !arch.starts_with('.')
    {
        super::trust::names(&meta)?;
        ensure!(
            [&meta.arch, &meta.name, &meta.version] == [arch, name, version],
            "{} says that it is {}/{}@{}, which is not the template of its folder",
            dir.join(META_FILE).display(),
            meta.arch,
            meta.name,
            meta.version
        );
    }
    Ok(meta)
}

/// Fail when a file of the version folder `dir` in a shared store is a link
/// or behind one (T1). Each later open checks again.
fn check_files(dir: &Path, meta: &TemplateMeta) -> Result<()> {
    if shared::locate(dir)?.is_none() {
        return Ok(());
    }
    let mut files = vec![DISK_FILE.into(), VARS_FILE.into(), M1N1_FILE.into()];
    files.push(BOOT_LOGO_FILE.into());
    files.extend(super::macos::FILES.map(PathBuf::from));
    files.extend(meta.variants.iter().map(|v| variant_disk_rel(&v.name)));
    for file in files.iter().map(|file: &PathBuf| dir.join(file)) {
        if file.symlink_metadata().is_ok() {
            shared::open(&file).with_context(|| format!("cannot use {}", file.display()))?;
        }
    }
    Ok(())
}

/// The path of an entry that may be held open, for a message.
fn shown(path: &Path) -> String {
    shared::shown(path).display().to_string()
}

fn verify_metadata(expected: &TemplateMeta, source: &str) -> Result<()> {
    // Never include the values in a mismatch diagnostic. They can contain logins.
    let actual = TemplateMeta::from_wcl(source, META_FILE)?;
    // Where a login stood in its file is no part of the record: a build has
    // it from the template file.
    let values = |meta: &TemplateMeta| {
        let mut meta = meta.clone();
        for login in &mut meta.logins {
            login.span = Default::default();
        }
        meta
    };
    ensure!(
        values(&actual) == values(expected),
        "{META_FILE} changed on read-back"
    );
    Ok(())
}

/// Streaming hex SHA-256 of a file.
pub fn sha256_file(path: &Path) -> Result<String> {
    sha256_file_checked(path, || Ok(()))
}

pub(super) fn sha256_file_checked(
    path: &Path,
    check: impl FnMut() -> std::io::Result<()>,
) -> Result<String> {
    let mut file = shared::open(path).with_context(|| format!("cannot open {}", path.display()))?;
    let mut hasher = Sha256::new();
    crate::hashing::feed_checked(&mut file, &mut hasher, check)
        .with_context(|| format!("cannot hash {}", path.display()))?;
    Ok(hex::encode(hasher.finalize()))
}

/// The backing file a variant overlay names: its base, two directories up
/// (§6.6). Relative, so a moved store or an imported export keeps working.
pub const VARIANT_BACKING: &str = "../../disk.qcow2";

/// The backing file name a qcow2 image's header records, `None` when it has
/// none. Read straight from the header — no `qemu-img`, and no lock to
/// contend with.
pub fn qcow2_backing_file(path: &Path) -> Result<Option<String>> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = regular_file(path)?;
    let mut header = [0u8; 20];
    f.read_exact(&mut header)
        .with_context(|| format!("{} is too short to be a qcow2 image", path.display()))?;
    ensure!(
        header[..4] == *b"QFI\xfb",
        "{} is not a qcow2 image",
        path.display()
    );
    let offset = u64::from_be_bytes(header[8..16].try_into().expect("8 bytes"));
    let size = u32::from_be_bytes(header[16..20].try_into().expect("4 bytes"));
    let version = u32::from_be_bytes(header[4..8].try_into().expect("4 bytes"));
    ensure!(
        (2..=3).contains(&version),
        "unsupported qcow2 version {version}"
    );
    let header_size = if version == 2 { 72 } else { 104 };
    let file_size = f.metadata()?.len();
    ensure!(file_size >= header_size, "truncated qcow2 header");
    ensure!(
        (offset == 0) == (size == 0),
        "inconsistent qcow2 backing fields"
    );
    if offset == 0 {
        return Ok(None);
    }
    ensure!(
        offset >= header_size
            && offset
                .checked_add(u64::from(size))
                .is_some_and(|end| end <= file_size),
        "qcow2 backing file name is outside the image"
    );
    ensure!(
        size <= 1023,
        "{} records a {size}-byte backing file name",
        path.display()
    );
    let mut name = vec![0u8; size as usize];
    f.seek(SeekFrom::Start(offset))?;
    f.read_exact(&mut name)
        .with_context(|| format!("cannot read {}'s backing file name", path.display()))?;
    Ok(Some(String::from_utf8_lossy(&name).into_owned()))
}

/// The incompatible-feature bit that says a qcow2 image keeps the guest's
/// clusters in a second host file.
const QCOW2_INCOMPAT_DATA_FILE: u64 = 1 << 2;
/// The header extension that names that second file.
const QCOW2_EXT_DATA_FILE: u32 = 0x4441_5441;
/// The largest qcow2 cluster, which bounds where header extensions can lie.
const QCOW2_MAX_CLUSTER: u64 = 2 << 20;

/// Refuse a qcow2 image that keeps its data in an external file. QEMU and
/// `qemu-img` open the host file such an image names when they open the
/// image, so a pulled or imported disk could hand the guest any file its
/// user can read. Refused on the feature bit and on the extension alone,
/// whichever image tool is selected. A file that is not qcow2 passes.
pub fn refuse_qcow2_data_file(path: &Path) -> Result<()> {
    use std::io::Read;
    let f = regular_file(path)?;
    let mut head = Vec::new();
    f.take(QCOW2_MAX_CLUSTER)
        .read_to_end(&mut head)
        .with_context(|| format!("cannot read {}", path.display()))?;
    let be32 = |at: usize| -> Option<u32> {
        Some(u32::from_be_bytes(head.get(at..at + 4)?.try_into().ok()?))
    };
    let be64 = |at: usize| -> Option<u64> {
        Some(u64::from_be_bytes(head.get(at..at + 8)?.try_into().ok()?))
    };
    if head.get(..4) != Some(b"QFI\xfb".as_slice()) {
        return Ok(());
    }
    let refused = || {
        anyhow!(
            "{} is a qcow2 image with an external data file, which a template disk must not have",
            path.display()
        )
    };
    // Version 2 has neither feature bits nor a header length. Its
    // extensions start right after its 72-byte header.
    let mut at = 72;
    if be32(4).is_some_and(|version| version >= 3) {
        if be64(72).is_some_and(|bits| bits & QCOW2_INCOMPAT_DATA_FILE != 0) {
            return Err(refused());
        }
        at = be32(100).map_or(104, |len| (len as usize).max(104));
    }
    // Extensions end at the backing file name when there is one.
    let end = match be64(8) {
        Some(backing) if backing != 0 => head.len().min(backing as usize),
        _ => head.len(),
    };
    while let (Some(kind), Some(len)) = (be32(at), be32(at + 4)) {
        if kind == 0 || at + 8 > end {
            break;
        }
        if kind == QCOW2_EXT_DATA_FILE {
            return Err(refused());
        }
        // Each extension's data is padded to eight bytes.
        let Some(next) = (len as usize)
            .checked_next_multiple_of(8)
            .and_then(|padded| at.checked_add(8)?.checked_add(padded))
        else {
            break;
        };
        at = next;
    }
    Ok(())
}

/// Open the file at `path`, which must not be a link.
fn regular_file(path: &Path) -> Result<File> {
    ensure!(
        fs::symlink_metadata(path)?.file_type().is_file(),
        "{} must be a regular file, not a symlink",
        path.display()
    );
    shared::open(path).with_context(|| format!("cannot open {}", path.display()))
}

pub(crate) fn verify_base(path: &Path) -> Result<()> {
    let mut file = regular_file(path)?;
    // Raw disks are supported too. Only qcow2 images carry backing fields.
    use std::io::Read;
    let mut magic = [0; 4];
    let n = file.read(&mut magic)?;
    if n == 4 && magic == *b"QFI\xfb" {
        ensure!(
            qcow2_backing_file(path)?.is_none(),
            "template base disk must not have a backing file"
        );
        refuse_qcow2_data_file(path)?;
    }
    Ok(())
}

const MAX_ARCHIVE_BYTES: u64 = 256 << 30;
const MAX_ENTRY_BYTES: u64 = 128 << 30;
const MAX_META_BYTES: u64 = 8 << 20;
const MAX_TAR_OVERHEAD: u64 = 16 << 20;
const MAX_ENTRIES: usize = 4096;

// tar consumes extension records (including long names and sparse maps)
// before yielding an entry. Bound those reads independently of disk sizes.
pub(crate) struct TarReader<'a, R> {
    pub(crate) reader: R,
    pub(crate) remaining: &'a std::cell::Cell<u64>,
}

impl<R: std::io::Read> std::io::Read for TarReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let left = self.remaining.get();
        if left == 0 && !buf.is_empty() {
            return Err(std::io::Error::other(
                "template archive exceeds tar overhead limit",
            ));
        }
        let len = left.min(buf.len() as u64) as usize;
        let n = self.reader.read(&mut buf[..len])?;
        self.remaining.set(left - n as u64);
        Ok(n)
    }
}

/// Unpack a template archive into `dest`, within the limits of an import.
///
/// Returns the text of its `template.wcl`, which is not written to `dest`:
/// other members write into a folder of a shared store, and the account
/// agrees to the scripts of this text (T4).
pub(crate) fn unpack_template(reader: impl std::io::Read, dest: &Path) -> Result<Option<String>> {
    unpack_bounded(reader, dest, MAX_ARCHIVE_BYTES, MAX_TAR_OVERHEAD)
}

fn unpack_bounded(
    reader: impl std::io::Read,
    dest: &Path,
    mut budget: u64,
    overhead: u64,
) -> Result<Option<String>> {
    let remaining = std::cell::Cell::new(overhead);
    let mut archive = tar::Archive::new(TarReader {
        reader,
        remaining: &remaining,
    });
    let mut seen = std::collections::HashSet::new();
    let mut meta = None;
    for (index, entry) in archive.entries()?.enumerate() {
        ensure!(index < MAX_ENTRIES, "too many template archive entries");
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        let parts: Vec<_> = path.components().collect();
        ensure!(
            parts
                .iter()
                .all(|p| matches!(p, std::path::Component::Normal(_))),
            "unsafe template archive path"
        );
        let text = path
            .to_str()
            .ok_or_else(|| anyhow!("non-UTF8 archive path"))?;
        let variant_disk = match parts.as_slice() {
            [a, b, c] if a.as_os_str() == VARIANTS_DIR && c.as_os_str() == DISK_FILE => {
                super::trust::component(
                    b.as_os_str()
                        .to_str()
                        .ok_or_else(|| anyhow!("invalid variant name"))?,
                )?;
                true
            }
            _ => false,
        };
        let allowed = matches!(
            text,
            META_FILE | DISK_FILE | VARS_FILE | M1N1_FILE | BOOT_LOGO_FILE
        ) || variant_disk;
        // Exports may include the two directory levels for variants.
        if entry.header().entry_type().is_dir() {
            ensure!(entry.size() == 0, "nonempty archive directory entry");
            ensure!(
                text == VARIANTS_DIR
                    || (parts.len() == 2
                        && parts[0].as_os_str() == VARIANTS_DIR
                        && super::trust::component(parts[1].as_os_str().to_str().unwrap_or(""))
                            .is_ok()),
                "unexpected archive directory"
            );
            continue;
        }
        // tar::Builder preserves holes as GNU sparse entries. Accept those
        // only for disk/VARS payloads, never links or other special files.
        let kind = entry.header().entry_type();
        let sparse_payload =
            kind.is_gnu_sparse() && (matches!(text, DISK_FILE | VARS_FILE) || variant_disk);
        ensure!(
            allowed && (kind.is_file() || sparse_payload),
            "unexpected template archive entry: {}",
            path.display()
        );
        ensure!(
            seen.insert(path.clone()),
            "duplicate template archive entry"
        );
        // Charge the logical size, including holes that hashing will read.
        let size = entry.size();
        let limit = if text == META_FILE {
            MAX_META_BYTES
        } else {
            MAX_ENTRY_BYTES
        };
        ensure!(size <= limit, "{text} exceeds the {limit} byte entry limit");
        ensure!(size <= budget, "template archive exceeds total size limit");
        budget -= size;

        // Allow the payload only while unpacking it. Unread bytes (sparse
        // holes) must never become credit for later extension records.
        let left = remaining.get();
        remaining.set(size);
        if text == META_FILE {
            let source = std::io::read_to_string(&mut entry)
                .with_context(|| format!("cannot read {META_FILE} of the archive"))?;
            meta = Some(source);
            remaining.set(left);
            continue;
        }
        // tar makes missing folders with the umask alone, and finds a folder
        // again by its path.
        let folder = dest.join(path.parent().unwrap_or(Path::new("")));
        crate::staging::create_dir_all(&folder)?;
        let name = path.file_name().context("archive entry without a name")?;
        entry.unpack(Held::folder(&folder)?.at(name))?;
        remaining.set(left);
    }
    Ok(meta)
}

/// Make a variant overlay name its base by [`VARIANT_BACKING`], the store's
/// layout (§6.6). `true` when it had to be rewritten — which changes its
/// bytes, so the caller re-hashes it.
pub fn ensure_variant_backing(overlay: &Path) -> Result<bool> {
    if qcow2_backing_file(overlay)?.as_deref() == Some(VARIANT_BACKING) {
        return Ok(false);
    }
    super::qimg::tool()
        .rebase_unsafe(overlay, VARIANT_BACKING)
        .with_context(|| format!("cannot point {} at {VARIANT_BACKING}", overlay.display()))?;
    Ok(true)
}

/// Check every variant a staged version directory's `meta` lists, before it
/// enters the store (§6.6): its overlay is there, hashes to its `sha256`,
/// names the base by [`VARIANT_BACKING`], and was built on this base —
/// `base_sha256` equal to the digest of the staged `disk.qcow2`, which
/// `base_digest` is when known.
fn verify_variants(dir: &Path, meta: &TemplateMeta, base_digest: Option<&str>) -> Result<()> {
    super::trust::names(meta)?;
    if meta.variants.is_empty() {
        return Ok(());
    }
    let reference = format!("{}/{}@{}", meta.arch, meta.name, meta.version);
    let base = match base_digest {
        Some(d) => d.to_string(),
        None => sha256_file(&dir.join(DISK_FILE))?,
    };
    for v in &meta.variants {
        let overlay = dir.join(variant_disk_rel(&v.name));
        ensure!(
            overlay.is_file(),
            "variant `{}` of {reference} has no {}",
            v.name,
            variant_disk_rel(&v.name).display()
        );
        regular_file(&overlay)?;
        let actual = sha256_file(&overlay)?;
        ensure!(
            digest_matches(&actual, &v.sha256),
            "variant `{}` of {reference}: disk digest mismatch, expected {}, got {actual} \
             — the archive is corrupt",
            v.name,
            v.sha256
        );
        ensure!(
            digest_matches(&base, &v.base_sha256),
            "variant `{}` of {reference} was built on base {} but the base here is {base} \
             — refusing a variant that does not belong to this base",
            v.name,
            v.base_sha256
        );
        let backing = qcow2_backing_file(&overlay)?;
        ensure!(
            backing.as_deref() == Some(VARIANT_BACKING),
            "variant `{}` of {reference} is backed by {} rather than {VARIANT_BACKING}",
            v.name,
            backing.as_deref().unwrap_or("nothing")
        );
        refuse_qcow2_data_file(&overlay)
            .with_context(|| format!("variant `{}` of {reference}", v.name))?;
    }
    Ok(())
}

/// Two hex digests, either maybe `sha256:`-prefixed, compared without case.
fn digest_matches(a: &str, b: &str) -> bool {
    let strip = |d: &str| d.strip_prefix("sha256:").unwrap_or(d).to_ascii_lowercase();
    strip(a) == strip(b)
}

/// Natural-sort version comparison: the strings are split into numeric
/// and non-numeric runs; numeric runs compare as numbers, text runs
/// lexically. So `10.2 > 9.9`, `26100.1 > 26100`, `1.2-rc2 > 1.2-rc1`.
pub fn compare_versions(a: &str, b: &str) -> Ordering {
    let (a_runs, b_runs) = (runs(a), runs(b));
    for (x, y) in a_runs.iter().zip(&b_runs) {
        let ord = match (x, y) {
            (Run::Num(x), Run::Num(y)) => compare_digits(x, y),
            (Run::Text(x), Run::Text(y)) => x.cmp(y),
            // A number sorts before text at the same position ("1.2" vs "1.b").
            (Run::Num(_), Run::Text(_)) => Ordering::Less,
            (Run::Text(_), Run::Num(_)) => Ordering::Greater,
        };
        if ord != Ordering::Equal {
            return ord;
        }
    }
    // Shared prefix: more runs wins ("1.2.1" > "1.2"); identical run
    // values fall back to the raw strings ("01" vs "1") for determinism.
    a_runs.len().cmp(&b_runs.len()).then_with(|| a.cmp(b))
}

/// Next build version for a fixed `prefix` (the template's declared `version`):
/// append a trailing build-counter component. `N` = the highest existing
/// `<prefix>.<N>` plus one, or `0` if none exist yet — so `26100.1742` →
/// `26100.1742.0`, `.1`, `.2`, … Only exact `<prefix>.<digits>` forms count
/// (one extra all-numeric component); the bare prefix and unrelated versions are
/// ignored, so changing the declared prefix restarts the counter at `.0`.
pub fn next_subbuild(prefix: &str, existing: &[String]) -> Result<String> {
    let dotted = format!("{prefix}.");
    let mut next = 0;
    for rest in existing.iter().filter_map(|v| v.strip_prefix(&dotted)) {
        if rest.is_empty() || !rest.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let candidate = rest
            .parse::<u64>()
            .ok()
            .and_then(|n| n.checked_add(1))
            .with_context(|| format!("build counter exhausted for {prefix}"))?;
        next = next.max(candidate);
    }
    Ok(format!("{dotted}{next}"))
}

/// Resolve a version `pin` against the available `versions`. Prefers the highest
/// `<pin>.<N>` sub-build — so a build-counter prefix like `26100.1742` resolves
/// to the latest `26100.1742.<N>` — and falls back to an exact `<pin>` match
/// (so a full version, a moving alias, or a template with no sub-builds still
/// resolves). Returns `None` when neither is present. Mirrors
/// [`next_subbuild`]'s notion of a sub-build: exactly one extra all-numeric
/// component, so `26100.1742` matches `26100.1742.3` but not `26100.17425` or
/// `26100.1742.3.1`.
pub fn resolve_version_pin(versions: &[String], pin: &str) -> Option<String> {
    let dotted = format!("{pin}.");
    let sub = versions
        .iter()
        .filter(|v| {
            v.strip_prefix(&dotted)
                .is_some_and(|r| !r.is_empty() && r.bytes().all(|b| b.is_ascii_digit()))
        })
        .max_by(|a, b| compare_versions(a, b));
    if let Some(s) = sub {
        return Some(s.clone());
    }
    versions.iter().find(|v| v.as_str() == pin).cloned()
}

/// Resolve a version `pin` against a registry repository's published `tags`,
/// taking `latest` — the version the repository's moving `latest` tag names,
/// when known — as the authority on which version is newest and which
/// versioning scheme is current (PRD §6.4). Tag order alone is not: a
/// repository can keep tags from a retired scheme that sort above the current
/// one (`24.04.20260520` above `24.04.4.2`).
///
/// 1. A pin `latest`'s version falls under (equal to it, or a dot-component
///    prefix of it) resolves to that version, so `24.04` and `24.04.4` both
///    name what `latest` names.
/// 2. Otherwise the highest tag under the pin with as many components as
///    `latest`'s version, so a pin on an older line still skips the tags of a
///    scheme `latest` no longer uses.
/// 3. Otherwise [`resolve_version_pin`]'s rule, which is also the whole rule
///    when `latest` is unknown.
pub fn resolve_registry_pin(tags: &[String], pin: &str, latest: Option<&str>) -> Option<String> {
    let dotted = format!("{pin}.");
    let under = |v: &str| {
        v.strip_prefix(&dotted).is_some_and(|rest| {
            rest.split('.')
                .all(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()))
        })
    };
    if let Some(latest) = latest.filter(|l| tags.iter().any(|t| t == l)) {
        if latest == pin || under(latest) {
            return Some(latest.to_string());
        }
        let shape = latest.split('.').count();
        let same_scheme = tags
            .iter()
            .filter(|t| under(t) && t.split('.').count() == shape)
            .max_by(|a, b| compare_versions(a, b));
        if let Some(t) = same_scheme {
            return Some(t.clone());
        }
    }
    resolve_version_pin(tags, pin)
}

enum Run<'a> {
    Num(&'a str),
    Text(&'a str),
}

fn runs(s: &str) -> Vec<Run<'_>> {
    let mut out = Vec::new();
    let bytes = s.as_bytes();
    let mut start = 0;
    while start < bytes.len() {
        let numeric = bytes[start].is_ascii_digit();
        let mut end = start + 1;
        while end < bytes.len() && bytes[end].is_ascii_digit() == numeric {
            end += 1;
        }
        let run = &s[start..end];
        out.push(if numeric {
            Run::Num(run)
        } else {
            Run::Text(run)
        });
        start = end;
    }
    out
}

/// Compare two ASCII digit strings numerically without overflow:
/// strip leading zeros, then longer wins, then lexicographic.
fn compare_digits(a: &str, b: &str) -> Ordering {
    let a = a.trim_start_matches('0');
    let b = b.trim_start_matches('0');
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

/// Immediate subdirectories, skipping dot-entries (`.lock`, staging
/// dirs). A missing parent is an empty result, not an error.
fn subdirs(dir: &Path) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e).with_context(|| format!("cannot read {}", dir.display())),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.with_context(|| format!("cannot read {}", dir.display()))?;
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let path = entry.path();
        if path.is_dir() {
            out.push(path);
        }
    }
    out.sort();
    Ok(out)
}

fn cannot_share(path: &Path) -> String {
    format!("cannot give {} to the group of the store", path.display())
}

/// Fail unless `dir` holds every file in `needed`, paths relative to it.
fn still_staged(dir: &Path, needed: &[PathBuf]) -> Result<()> {
    match needed.iter().find(|rel| !dir.join(rel).is_file()) {
        None => Ok(()),
        Some(gone) => bail!(
            "{} was removed from {} during the install; nothing was installed",
            gone.display(),
            shown(dir)
        ),
    }
}

fn sync_path(path: &Path) -> Result<()> {
    match shared::open_folder(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotADirectory => shared::open(path),
        folder => folder,
    }
    .and_then(|file| file.sync_all())
    .with_context(|| format!("cannot sync {}", shown(path)))
}

/// Flush each file before its directory, including nested overlays and boot files.
fn sync_tree(dir: &Path, sync: &dyn Fn(&Path) -> Result<()>) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let path = entry.path();
        if kind.is_dir() {
            sync_tree(&path, sync)?;
        } else {
            ensure!(kind.is_file(), "unexpected staged file {}", shown(&path));
            sync(&path)?;
        }
    }
    sync(dir)
}

/// Put the file at `path` into `tar` as `name`.
fn append_file<W: std::io::Write>(
    tar: &mut tar::Builder<W>,
    path: &Path,
    name: impl AsRef<Path>,
) -> Result<()> {
    Ok(tar.append_file(name, &mut shared::open(path)?)?)
}

/// The filesystem steps of an install. [`InstallOps::REAL`] outside tests.
struct InstallOps<'a> {
    sync: &'a dyn Fn(&Path) -> Result<()>,
    write_meta: fn(&TemplateMeta, &Path) -> Result<()>,
    rename: &'a dyn Fn(&Path, &Path) -> std::io::Result<()>,
}

impl InstallOps<'_> {
    const REAL: Self = Self {
        sync: &sync_path,
        write_meta,
        rename: &rename,
    };
}

fn write_meta(meta: &TemplateMeta, path: &Path) -> Result<()> {
    meta.write_to(path)
}

fn rename(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::rename(from, to)
}

/// `.next-<version>` and `.old-<version>` beside the version dir `dest`:
/// where [`TemplateStore::swap_in`] stages the new version and sets the old
/// one aside.
fn swap_paths(dest: &Path) -> (PathBuf, PathBuf) {
    let version = dest
        .file_name()
        .expect("version dir always has a name")
        .to_string_lossy();
    (
        dest.with_file_name(format!(".next-{version}")),
        dest.with_file_name(format!(".old-{version}")),
    )
}

/// Finish what an interrupted [`TemplateStore::swap_in`] left: an old
/// version set aside with nothing in its place goes back to `dest`; one
/// whose replacement is in place is removed. A half-staged new version is
/// discarded either way.
fn recover_swap(dest: &Path) -> Result<()> {
    let (next, old) = swap_paths(dest);
    if old.exists() {
        if dest.exists() {
            remove_if_present(&old)?;
        } else if dest.is_symlink() {
            // The link of a moved version, and the shared store cannot be read
            // now. So nobody knows whether it has the version.
        } else {
            fs::rename(&old, dest).with_context(|| {
                format!(
                    "cannot restore template {} from {}",
                    shown(dest),
                    shown(&old)
                )
            })?;
        }
    }
    remove_if_present(&next)
}

/// The version dirs under `name_dir` that an interrupted swap left a
/// `.next-<version>` or `.old-<version>` beside, once each. With `moves` also
/// those with the link of an interrupted [`TemplateStore::move_version`].
fn swap_leftovers(name_dir: &Path, moves: bool) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(name_dir) else {
        return Vec::new();
    };
    let mut dests: Vec<PathBuf> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_str()?;
            let version = name
                .strip_prefix(".next-")
                .or_else(|| name.strip_prefix(".old-"))
                .or_else(|| moving::moved_version(name).filter(|_| moves))?;
            (!version.is_empty()).then(|| name_dir.join(version))
        })
        .collect();
    dests.sort();
    dests.dedup();
    dests
}

fn remove_if_present(dir: &Path) -> Result<()> {
    match fs::remove_dir_all(dir) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e).with_context(|| format!("cannot remove {}", shown(dir))),
    }
}

#[cfg(test)]
mod shared_tests;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn meta(arch: &str, name: &str, version: &str) -> TemplateMeta {
        TemplateMeta {
            name: name.into(),
            arch: arch.into(),
            version: version.into(),
            profile: Some("linux".into()),
            cpus: Some(2),
            memory: Some(4 << 30),
            disk: Some(20 << 30),
            firmware: None,
            tpm: None,
            secure_boot: None,
            secure_boot_keys: None,
            display: None,
            cpu_model: None,
            hyperv: None,
            apple_smc: None,
            input: None,
            tsc: None,
            accel: None,
            board: None,
            created: "2026-06-12T00:00:00Z".parse().unwrap(),
            origin: None,
            registry: None,
            pulled_from: None,
            sha256: None,
            first_boot_script: None,
            agent_version: None,
            wscript_surface: None,
            variants_expected: false,
            apple_derived: false,
            logins: Vec::new(),
            variants: Vec::new(),
        }
    }

    /// Stage a fake disk (store code never parses qcow2 content) and
    /// install it.
    fn install(store: &TemplateStore, meta: &TemplateMeta, contents: &[u8]) -> Result<()> {
        fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap();
        fs::write(staging.path().join(DISK_FILE), contents).unwrap();
        // tempdir would double-delete after a successful rename; keep it.
        let path = staging.keep();
        store.install(&path, meta, false)
    }

    fn new_store() -> (tempfile::TempDir, TemplateStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = TemplateStore::new(dir.path().join("templates"));
        (dir, store)
    }

    /// Phase macos-m1, A3: a version installed with the mark `apple-derived`
    /// keeps it in a file beside its record. A rebuild of the record that
    /// leaves the mark out (a variant install rewrites it, and so may any
    /// later writer) does not clear it, and `export` refuses the version by
    /// it. A version without the mark has no file and exports.
    #[test]
    fn the_apple_derived_mark_survives_a_rebuild_of_the_record() {
        let (_tmp, store) = new_store();
        let mut m = meta("aarch64", "macos", "13.5");
        m.apple_derived = true;
        install(&store, &m, b"disk").unwrap();
        let dir = store.version_dir("aarch64", "macos", "13.5");
        assert!(dir.join(APPLE_DERIVED_FILE).is_file());

        let mut rebuilt = TemplateMeta::read_from(&dir.join(META_FILE)).unwrap();
        assert!(rebuilt.apple_derived);
        rebuilt.apple_derived = false;
        store.write_meta_atomic(&dir, &rebuilt).unwrap();
        assert!(
            !fs::read_to_string(dir.join(META_FILE))
                .unwrap()
                .contains("apple_derived")
        );
        let read = read_meta(&dir).unwrap();
        assert!(read.apple_derived, "the record lost the mark");
        let resolved = store.resolve_version("aarch64", "macos", None).unwrap();
        assert!(resolved.meta.apple_derived);

        let out = _tmp.path().join("macos.tar.zst");
        let err = store
            .export("aarch64", "macos", None, &out)
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("apple-derived") && err.contains("export"),
            "{err}"
        );
        assert!(!out.exists(), "nothing was written");

        install(&store, &meta("aarch64", "plain", "1"), b"disk").unwrap();
        let plain = store.version_dir("aarch64", "plain", "1");
        assert!(!plain.join(APPLE_DERIVED_FILE).exists());
        assert!(!read_meta(&plain).unwrap().apple_derived);
        store
            .export("aarch64", "plain", None, &_tmp.path().join("plain.tar.zst"))
            .unwrap();
    }

    /// Phase macos-m1, A1, A2: a j274 version on the `macos-m1` profile
    /// carries the macOS boot set and no m1n1; one on any other profile
    /// carries its m1n1 as before.
    #[test]
    fn a_macos_version_carries_the_boot_set_and_no_m1n1() {
        let dir = Path::new("/store/aarch64/macos/13.5");
        let mut m = meta("aarch64", "macos", "13.5");
        m.board = Some(crate::config::model::Board::J274);
        m.profile = Some("macos-m1".into());
        assert_eq!(template_m1n1(dir, &m), None);
        let set = template_macos(dir, &m).unwrap();
        assert_eq!(set, super::super::macos::BootSet::in_dir(dir));
        m.profile = Some("asahi".into());
        assert_eq!(template_m1n1(dir, &m), Some(dir.join(M1N1_FILE)));
        assert_eq!(template_macos(dir, &m), None);
    }

    /// F4 of the review of MC14: a macOS version keeps the four files of
    /// its boot set beside its disk through the install, and a staging
    /// directory that lacks one is refused by its name.
    #[test]
    fn a_macos_install_keeps_the_boot_set_and_refuses_without_it() {
        use super::super::macos::{BOOT_SET, MONITORS};
        let four = BOOT_SET.map(|f| f.file);
        let six = [&four[..], &MONITORS.map(|m| m.1)].concat();
        // A release whose kernel runs under the monitors needs them too.
        for (version, files, without) in [
            ("13.5", &four[..], "macos-devicetree.im4p"),
            ("27.3.1.0", &six, "macos-txm.im4p"),
        ] {
            let (_tmp, store) = new_store();
            let mut m = meta("aarch64", "macos", version);
            m.board = Some(crate::config::model::Board::J274);
            m.profile = Some("macos-m1".into());
            let staged = |leave_out: Option<&str>| {
                fs::create_dir_all(store.root()).unwrap();
                let staging = tempfile::tempdir_in(store.root()).unwrap().keep();
                fs::write(staging.join(DISK_FILE), b"disk").unwrap();
                for file in files.iter().filter(|f| Some(**f) != leave_out) {
                    fs::write(staging.join(file), file).unwrap();
                }
                staging
            };

            let err = store
                .install(&staged(Some(without)), &m, false)
                .unwrap_err()
                .to_string();
            assert!(err.contains(without), "{err}");
            assert!(!store.version_dir("aarch64", "macos", version).exists());

            store.install(&staged(None), &m, false).unwrap();
            let dir = store.version_dir("aarch64", "macos", version);
            let set = template_macos(&dir, &m).unwrap();
            assert!(set.missing().is_empty(), "{:?}", set.missing());
            assert_eq!(set.files().len(), files.len());
            for file in files {
                assert_eq!(&fs::read_to_string(dir.join(file)).unwrap(), file);
            }
            assert_eq!(template_m1n1(&dir, &m), None);
        }
    }

    // ---- compare_versions ---------------------------------------------------

    #[test]
    fn version_natural_order() {
        use Ordering::*;
        assert_eq!(compare_versions("10.2", "9.9"), Greater);
        assert_eq!(compare_versions("26100.1", "26100"), Greater);
        assert_eq!(compare_versions("1.2-rc2", "1.2-rc1"), Greater);
        assert_eq!(compare_versions("1.2", "1.2"), Equal);
        assert_eq!(compare_versions("2", "10"), Less);
        assert_eq!(compare_versions("1.10", "1.9"), Greater);
        assert_eq!(compare_versions("3.20", "3.20.1"), Less);
        assert_eq!(compare_versions("a", "b"), Less);
        // huge numerics must not overflow
        assert_eq!(
            compare_versions("99999999999999999999999999999999999999990", "9"),
            Greater
        );
    }

    // ---- next_subbuild ------------------------------------------------------

    #[test]
    fn next_subbuild_refuses_exhausted_or_oversized_counters() {
        for n in ["18446744073709551615", "18446744073709551616"] {
            assert!(next_subbuild("1.0", &[format!("1.0.{n}")]).is_err());
        }
    }

    #[test]
    fn next_subbuild_appends_and_increments_counter() {
        let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();

        // No existing builds for the prefix -> start at .0.
        assert_eq!(next_subbuild("26100.1742", &[]).unwrap(), "26100.1742.0");
        // Highest existing trailing component + 1.
        assert_eq!(
            next_subbuild("26100.1742", &s(&["26100.1742.0"])).unwrap(),
            "26100.1742.1"
        );
        assert_eq!(
            next_subbuild("26100.1742", &s(&["26100.1742.0", "26100.1742.3"])).unwrap(),
            "26100.1742.4"
        );
        // The bare prefix, a different prefix, and a non-dot continuation are all
        // ignored when counting -> still .0.
        assert_eq!(
            next_subbuild(
                "26100.1742",
                &s(&["26100.1742", "26100.1743", "26100.17425"])
            )
            .unwrap(),
            "26100.1742.0"
        );
        // Works for a declared 3-component prefix (counter becomes the 4th).
        assert_eq!(
            next_subbuild("3.23.4", &s(&["3.23.4.2"])).unwrap(),
            "3.23.4.3"
        );
        assert_eq!(next_subbuild("3.23.4", &[]).unwrap(), "3.23.4.0");
    }

    // ---- resolve_version_pin ------------------------------------------------

    #[test]
    fn resolve_version_pin_prefers_latest_subbuild() {
        let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();

        // 2-component pin -> highest matching sub-build.
        assert_eq!(
            resolve_version_pin(
                &s(&["26100.1742.0", "26100.1742.3", "26100.1742.10"]),
                "26100.1742"
            )
            .as_deref(),
            Some("26100.1742.10")
        );
        // Sub-build wins even when an exact bare-prefix version also exists.
        assert_eq!(
            resolve_version_pin(&s(&["26100.1742", "26100.1742.0"]), "26100.1742").as_deref(),
            Some("26100.1742.0")
        );
        // No sub-build -> exact match fallback (full pins / aliases still work).
        assert_eq!(
            resolve_version_pin(&s(&["26100.1742.0", "latest"]), "26100.1742.0").as_deref(),
            Some("26100.1742.0")
        );
        assert_eq!(
            resolve_version_pin(&s(&["26100.1742.0", "latest"]), "latest").as_deref(),
            Some("latest")
        );
        // Unrelated / near-miss versions are ignored.
        assert_eq!(
            resolve_version_pin(
                &s(&["26100.1743.0", "26100.17425", "26100.1742.3.1"]),
                "26100.1742"
            )
            .as_deref(),
            None
        );
    }

    // ---- resolve_registry_pin -----------------------------------------------

    /// The tags `ghcr.io/vmlabdev/vmlab-templates/ubuntu-24.04` carried when
    /// the stale date-scheme tags were found sorting above `latest`.
    fn ubuntu_tags() -> Vec<String> {
        [
            "24.04.20260518",
            "latest",
            "24.04.20260519",
            "24.04.20260520",
            "24.04.4.0",
            "24.04.4.2",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn registry_pin_under_latest_resolves_to_latest() {
        let tags = ubuntu_tags();
        let latest = Some("24.04.4.2");
        // The bare release and the declared prefix both name latest, not the
        // date-scheme tags that sort above it.
        assert_eq!(
            resolve_registry_pin(&tags, "24.04", latest).as_deref(),
            Some("24.04.4.2")
        );
        assert_eq!(
            resolve_registry_pin(&tags, "24.04.4", latest).as_deref(),
            Some("24.04.4.2")
        );
        assert_eq!(
            resolve_registry_pin(&tags, "24.04.4.2", latest).as_deref(),
            Some("24.04.4.2")
        );
        // Full tags of either scheme still resolve to themselves.
        assert_eq!(
            resolve_registry_pin(&tags, "24.04.4.0", latest).as_deref(),
            Some("24.04.4.0")
        );
        assert_eq!(
            resolve_registry_pin(&tags, "24.04.20260519", latest).as_deref(),
            Some("24.04.20260519")
        );
        // The alias itself is an exact tag.
        assert_eq!(
            resolve_registry_pin(&tags, "latest", latest).as_deref(),
            Some("latest")
        );
    }

    #[test]
    fn registry_pin_under_latest_skips_a_newer_prerelease() {
        let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // 26100.1742.11 was pushed with --prerelease; latest stays on .10.
        let tags = s(&[
            "26100.1742.10",
            "26100.1742.11",
            "latest",
            "latest-prerelease",
        ]);
        assert_eq!(
            resolve_registry_pin(&tags, "26100.1742", Some("26100.1742.10")).as_deref(),
            Some("26100.1742.10")
        );
        // Named exactly, the prerelease is still reachable.
        assert_eq!(
            resolve_registry_pin(&tags, "26100.1742.11", Some("26100.1742.10")).as_deref(),
            Some("26100.1742.11")
        );
    }

    #[test]
    fn registry_pin_off_latest_prefers_latests_scheme() {
        let mut tags = ubuntu_tags();
        tags.push("26.04.1.0".into());
        // latest moved to another release: a 24.04 pin takes the highest
        // tag shaped like latest's version, not the date-scheme one.
        assert_eq!(
            resolve_registry_pin(&tags, "24.04", Some("26.04.1.0")).as_deref(),
            Some("24.04.4.2")
        );
        // Counter pins on an older line keep working.
        let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let tags = s(&["26100.1742.3", "26100.1742.10", "26100.1743.0", "latest"]);
        assert_eq!(
            resolve_registry_pin(&tags, "26100.1742", Some("26100.1743.0")).as_deref(),
            Some("26100.1742.10")
        );
    }

    #[test]
    fn registry_pin_without_latest_is_the_store_rule() {
        let tags = ubuntu_tags();
        // No latest (or one that names no published tag): the counter rule
        // alone, which is what tag order gives.
        for latest in [None, Some("24.04.9.9")] {
            assert_eq!(
                resolve_registry_pin(&tags, "24.04", latest).as_deref(),
                Some("24.04.20260520")
            );
        }
        let s = |xs: &[&str]| xs.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        assert_eq!(
            resolve_registry_pin(
                &s(&["26100.1742.0", "26100.1742.3", "26100.1742.10"]),
                "26100.1742",
                None
            )
            .as_deref(),
            Some("26100.1742.10")
        );
    }

    // ---- install / list / resolve --------------------------------------------

    #[test]
    fn install_list_resolve() {
        let (_tmp, store) = new_store();
        assert!(store.list().unwrap().is_empty());
        assert!(!store.exists("x86_64", "alpine", None));

        install(&store, &meta("x86_64", "alpine", "3.19"), b"old").unwrap();
        install(&store, &meta("x86_64", "alpine", "3.20"), b"new").unwrap();
        install(&store, &meta("aarch64", "alpine", "3.20"), b"arm").unwrap();

        let listed = store.list().unwrap();
        let keys: Vec<_> = listed
            .iter()
            .map(|m| format!("{}/{}@{}", m.arch, m.name, m.version))
            .collect();
        assert_eq!(
            keys,
            [
                "aarch64/alpine@3.20",
                "x86_64/alpine@3.19",
                "x86_64/alpine@3.20"
            ]
        );

        assert!(store.exists("x86_64", "alpine", None));
        assert!(store.exists("x86_64", "alpine", Some("3.19")));
        assert!(!store.exists("x86_64", "alpine", Some("3.21")));
        assert!(!store.exists("riscv64", "alpine", None));

        // explicit version
        let r = store
            .resolve_version("x86_64", "alpine", Some("3.19"))
            .unwrap();
        assert_eq!(fs::read(&r.disk_path).unwrap(), b"old");
        assert_eq!(r.meta.version, "3.19");
        assert_eq!(r.dir, r.disk_path.parent().unwrap());

        // None means highest by natural sort
        let r = store.resolve_version("x86_64", "alpine", None).unwrap();
        assert_eq!(r.meta.version, "3.20");
        assert_eq!(fs::read(&r.disk_path).unwrap(), b"new");

        assert!(
            store
                .resolve_version("x86_64", "alpine", Some("9.9"))
                .is_err()
        );
        assert!(store.resolve_version("x86_64", "ghost", None).is_err());
    }

    #[test]
    fn resolve_highest_natural_not_lexical() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "win", "9.9"), b"a").unwrap();
        install(&store, &meta("x86_64", "win", "10.2"), b"b").unwrap();
        let r = store.resolve_version("x86_64", "win", None).unwrap();
        assert_eq!(r.meta.version, "10.2");
    }

    #[test]
    fn resolve_2digit_pin_picks_latest_subbuild() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "windows-11", "26100.1742.0"), b"a").unwrap();
        install(&store, &meta("x86_64", "windows-11", "26100.1742.2"), b"b").unwrap();
        // A 2-component pin resolves to the highest matching sub-build.
        let r = store
            .resolve_version("x86_64", "windows-11", Some("26100.1742"))
            .unwrap();
        assert_eq!(r.meta.version, "26100.1742.2");
        assert_eq!(fs::read(&r.disk_path).unwrap(), b"b");
        // An exact sub-build pin still resolves exactly.
        let r = store
            .resolve_version("x86_64", "windows-11", Some("26100.1742.0"))
            .unwrap();
        assert_eq!(r.meta.version, "26100.1742.0");
        // A prefix with no sub-builds present is not found.
        assert!(
            store
                .resolve_version("x86_64", "windows-11", Some("26100.9999"))
                .is_err()
        );
    }

    /// A staging dir on another filesystem than the store (EXDEV on rename)
    /// is copied into the store and renamed from there, and the original
    /// is removed.
    #[test]
    fn install_from_another_filesystem_copies_into_the_store() {
        let (_tmp, store) = new_store();
        let elsewhere = tempfile::tempdir().unwrap();
        let staging = elsewhere.path().join("staging");
        fs::create_dir_all(staging.join("extra")).unwrap();
        fs::write(staging.join(DISK_FILE), b"disk").unwrap();
        fs::write(staging.join("extra").join("note"), b"n").unwrap();
        let m = meta("x86_64", "t", "1");
        m.write_to(&staging.join(META_FILE)).unwrap();
        let dest = store.version_dir("x86_64", "t", "1");
        fs::create_dir_all(dest.parent().unwrap()).unwrap();

        let root = store.root().to_path_buf();
        let synced = std::cell::RefCell::new(Vec::new());
        let cross_device = |from: &Path, to: &Path| {
            if from.starts_with(&root) {
                let paths = synced.borrow();
                assert_eq!(paths.last().unwrap(), from);
                assert!(paths.contains(&from.join(DISK_FILE)));
                assert!(paths.contains(&from.join(META_FILE)));
                assert!(paths.contains(&from.join("extra/note")));
                assert!(paths.contains(&from.join("extra")));
                fs::rename(from, to)
            } else {
                Err(std::io::Error::from(std::io::ErrorKind::CrossesDevices))
            }
        };
        let ops = InstallOps {
            rename: &cross_device,
            sync: &|path| {
                synced.borrow_mut().push(path.to_path_buf());
                sync_path(path)
            },
            ..InstallOps::REAL
        };
        store.move_in(&staging, &dest, &ops).unwrap();

        let r = store.resolve_version("x86_64", "t", Some("1")).unwrap();
        assert_eq!(fs::read(&r.disk_path).unwrap(), b"disk");
        assert_eq!(fs::read(r.dir.join("extra").join("note")).unwrap(), b"n");
        assert!(!staging.exists(), "the original staging dir is removed");
        let leftovers: Vec<_> = fs::read_dir(store.root())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with(STAGING_PREFIX))
            .collect();
        assert!(leftovers.is_empty(), "no staging dir left in the store");
    }

    #[test]
    fn install_refuses_overwrite_without_flag() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "t", "1"), b"one").unwrap();
        let err = install(&store, &meta("x86_64", "t", "1"), b"two").unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        // original untouched
        let r = store.resolve_version("x86_64", "t", Some("1")).unwrap();
        assert_eq!(fs::read(&r.disk_path).unwrap(), b"one");

        // with overwrite it replaces
        let staging = tempfile::tempdir_in(store.root()).unwrap();
        fs::write(staging.path().join(DISK_FILE), b"two").unwrap();
        store
            .install(&staging.keep(), &meta("x86_64", "t", "1"), true)
            .unwrap();
        let r = store.resolve_version("x86_64", "t", Some("1")).unwrap();
        assert_eq!(fs::read(&r.disk_path).unwrap(), b"two");
    }

    #[test]
    fn install_without_disk_leaves_store_empty() {
        let (_tmp, store) = new_store();
        fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap();
        let err = store
            .install(staging.path(), &meta("x86_64", "t", "1"), false)
            .unwrap_err();
        assert!(err.to_string().contains(DISK_FILE), "{err}");
        assert!(store.list().unwrap().is_empty());
        assert!(!store.root().join("x86_64").exists(), "no partial dirs");
    }

    // ---- overwrite keeps the old version until the new one is in place (F6) --

    /// A store holding `x86_64/t@1` with disk `one`, and a staging dir with
    /// disk `two` to replace it.
    fn store_with_old_version() -> (tempfile::TempDir, TemplateStore, PathBuf) {
        let (tmp, store) = new_store();
        install(&store, &meta("x86_64", "t", "1"), b"one").unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap().keep();
        fs::write(staging.join(DISK_FILE), b"two").unwrap();
        (tmp, store, staging)
    }

    /// The replacement's metadata, which differs from the old version's.
    fn new_meta() -> TemplateMeta {
        TemplateMeta {
            cpus: Some(4),
            ..meta("x86_64", "t", "1")
        }
    }

    /// The version's disk and metadata bytes.
    fn version_files(store: &TemplateStore) -> (Vec<u8>, Vec<u8>) {
        let dir = store.version_dir("x86_64", "t", "1");
        (
            fs::read(dir.join(DISK_FILE)).unwrap(),
            fs::read(dir.join(META_FILE)).unwrap(),
        )
    }

    /// The entries of `x86_64/t/`: only version dirs, no `.next-`/`.old-`.
    fn version_entries(store: &TemplateStore) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(store.root().join("x86_64").join("t"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn name_starts(path: &Path, prefix: &str) -> bool {
        path.file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with(prefix))
    }

    /// Install the replacement with `ops`, expecting it to fail, and show the
    /// old version's disk and metadata are as they were.
    fn overwrite_fails_and_keeps_old(ops: &InstallOps<'_>) -> anyhow::Error {
        let (_tmp, store, staging) = store_with_old_version();
        let before = version_files(&store);
        let err = store
            .install_with(&staging, &new_meta(), true, ops)
            .unwrap_err();
        assert_eq!(
            version_files(&store),
            before,
            "old version changed: {err:#}"
        );
        assert_eq!(version_entries(&store), ["1"], "{err:#}");
        let r = store.resolve_version("x86_64", "t", Some("1")).unwrap();
        assert_eq!(r.meta.cpus, Some(2));
        err
    }

    /// A build takes its logins from the template file, where they stand at
    /// another place than in the record.
    #[test]
    fn a_login_of_a_template_file_passes_the_read_back() {
        let login = |lines: &str| {
            let source = format!(
                "import <vmlab.wcl>\n{lines}template \"t\" {{ arch = \"x86_64\" version = \"1\" \
                 source \"scratch\" {{}} disk = 1GiB login \"dev\" {{ user = \"dev\" }} }}"
            );
            let file = crate::config::load_template_source(&source, "<test>", Path::new("/tmp"));
            file.unwrap().templates[0].logins.clone()
        };
        let mut meta = new_meta();
        meta.wscript_surface = Some(crate::scripting::WSCRIPT_SURFACE_VERSION);
        meta.logins = login("\n\n\n");
        verify_metadata(&meta, &meta.to_wcl()).unwrap();

        let mut other = meta.clone();
        other.logins[0].user = "other".into();
        assert!(verify_metadata(&meta, &other.to_wcl()).is_err());
    }

    #[test]
    fn changed_staged_metadata_keeps_the_old_version() {
        let err = overwrite_fails_and_keeps_old(&InstallOps {
            write_meta: |meta, path| {
                let mut changed = meta.clone();
                changed.origin = Some("different".into());
                changed.write_to(path)
            },
            ..InstallOps::REAL
        });
        assert!(err.to_string().contains("changed on read-back"));
    }

    #[test]
    fn failed_staging_sync_keeps_the_old_version() {
        for file in [DISK_FILE, META_FILE] {
            let err = overwrite_fails_and_keeps_old(&InstallOps {
                sync: &|path| {
                    ensure!(!path.ends_with(file), "injected sync failure");
                    Ok(())
                },
                ..InstallOps::REAL
            });
            assert!(format!("{err:#}").contains("injected sync failure"));
        }
    }

    #[test]
    fn failed_parent_sync_reports_visible_swap_and_keeps_backup() {
        let (_tmp, store, staging) = store_with_old_version();
        let dest = store.version_dir("x86_64", "t", "1");
        let (_, old) = swap_paths(&dest);
        let ops = InstallOps {
            sync: &|path| {
                if path == dest.parent().unwrap() {
                    assert_eq!(fs::read(dest.join(DISK_FILE))?, b"two");
                    bail!("injected parent sync failure");
                }
                sync_path(path)
            },
            ..InstallOps::REAL
        };
        let err = store
            .install_with(&staging, &new_meta(), true, &ops)
            .unwrap_err();
        assert!(format!("{err:#}").contains("injected parent sync failure"));
        assert_eq!(fs::read(old.join(DISK_FILE)).unwrap(), b"one");
    }

    #[test]
    fn a_failed_metadata_write_keeps_the_old_version() {
        let err = overwrite_fails_and_keeps_old(&InstallOps {
            write_meta: |_, _| bail!("injected metadata write failure"),
            ..InstallOps::REAL
        });
        assert!(format!("{err:#}").contains("injected"), "{err:#}");
    }

    #[test]
    fn a_failed_staging_move_keeps_the_old_version() {
        overwrite_fails_and_keeps_old(&InstallOps {
            rename: &|from, to| {
                if name_starts(to, ".next-") {
                    Err(std::io::Error::other("injected"))
                } else {
                    fs::rename(from, to)
                }
            },
            ..InstallOps::REAL
        });
    }

    #[test]
    fn a_failed_set_aside_keeps_the_old_version() {
        overwrite_fails_and_keeps_old(&InstallOps {
            rename: &|from, to| {
                if name_starts(to, ".old-") {
                    Err(std::io::Error::other("injected"))
                } else {
                    fs::rename(from, to)
                }
            },
            ..InstallOps::REAL
        });
    }

    /// The last rename fails: the old version is renamed back.
    #[test]
    fn a_failed_final_rename_restores_the_old_version() {
        let err = overwrite_fails_and_keeps_old(&InstallOps {
            rename: &|from, to| {
                if name_starts(from, ".next-") {
                    Err(std::io::Error::other("injected"))
                } else {
                    fs::rename(from, to)
                }
            },
            ..InstallOps::REAL
        });
        assert!(
            format!("{err:#}").contains("cannot move new version"),
            "{err:#}"
        );
    }

    /// The last rename and the rename back both fail, as after a crash
    /// between them: the old version waits at `.old-1` and the next install
    /// of that version puts it back.
    #[test]
    fn an_interrupted_swap_is_recovered_by_the_next_install() {
        let (_tmp, store, staging) = store_with_old_version();
        let before = version_files(&store);
        let err = store
            .install_with(
                &staging,
                &new_meta(),
                true,
                &InstallOps {
                    rename: &|from, to| {
                        if to.file_name().is_some_and(|n| n == "1") {
                            Err(std::io::Error::other("injected"))
                        } else {
                            fs::rename(from, to)
                        }
                    },
                    ..InstallOps::REAL
                },
            )
            .unwrap_err();
        assert!(format!("{err:#}").contains("cannot restore"), "{err:#}");
        assert_eq!(version_entries(&store), [".old-1"]);

        // The next install restores the old version before it decides.
        let again = tempfile::tempdir_in(store.root()).unwrap().keep();
        fs::write(again.join(DISK_FILE), b"three").unwrap();
        let err = store.install(&again, &new_meta(), false).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        assert_eq!(version_files(&store), before);
        assert_eq!(version_entries(&store), ["1"]);
    }

    // ---- staged files that go away during the install (F13) ----------------

    /// Review templates-registry F13: the staged disk is removed after
    /// `install_with` checked it and before the rename. Nothing is installed.
    #[test]
    fn a_staged_disk_removed_before_the_rename_installs_nothing() {
        let (_tmp, store) = new_store();
        fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap().keep();
        fs::write(staging.join(DISK_FILE), b"one").unwrap();
        let err = store
            .install_with(
                &staging,
                &meta("x86_64", "t", "1"),
                false,
                &InstallOps {
                    write_meta: |meta, path| {
                        fs::remove_file(path.with_file_name(DISK_FILE)).unwrap();
                        meta.write_to(path)
                    },
                    ..InstallOps::REAL
                },
            )
            .expect_err("a version with no disk was installed");
        assert!(format!("{err:#}").contains(DISK_FILE), "{err:#}");
        assert!(store.installed("x86_64", "t", "1").unwrap().is_none());
        assert!(!store.version_dir("x86_64", "t", "1").exists());
    }

    /// The same during an overwrite: the old version stays.
    #[test]
    fn a_staged_disk_removed_before_the_swap_keeps_the_old_version() {
        let err = overwrite_fails_and_keeps_old(&InstallOps {
            write_meta: |meta, path| {
                fs::remove_file(path.with_file_name(DISK_FILE)).unwrap();
                meta.write_to(path)
            },
            ..InstallOps::REAL
        });
        assert!(format!("{err:#}").contains(DISK_FILE), "{err:#}");
    }

    /// The disk goes in the last moment, with the rename itself: the version
    /// that arrived without it is taken out again.
    #[test]
    fn a_staged_disk_removed_at_the_rename_installs_nothing() {
        let (_tmp, store) = new_store();
        fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap().keep();
        fs::write(staging.join(DISK_FILE), b"one").unwrap();
        let err = store
            .install_with(
                &staging,
                &meta("x86_64", "t", "1"),
                false,
                &InstallOps {
                    rename: &|from, to| {
                        fs::remove_file(from.join(DISK_FILE))?;
                        fs::rename(from, to)
                    },
                    ..InstallOps::REAL
                },
            )
            .expect_err("a version with no disk was installed");
        assert!(format!("{err:#}").contains(DISK_FILE), "{err:#}");
        assert!(store.installed("x86_64", "t", "1").unwrap().is_none());
        assert!(!store.version_dir("x86_64", "t", "1").exists());
    }

    /// The state a crash between setting `x86_64/t@1` aside and the final
    /// rename leaves: no version dir, the old one at `.old-1`, and a
    /// half-staged replacement at `.next-1`.
    fn crash_mid_swap(store: &TemplateStore) {
        let dir = store.version_dir("x86_64", "t", "1");
        let (next, old) = swap_paths(&dir);
        fs::rename(&dir, &old).unwrap();
        fs::create_dir_all(&next).unwrap();
        fs::write(next.join(DISK_FILE), b"half").unwrap();
        assert_eq!(version_entries(store), [".next-1", ".old-1"]);
    }

    /// VML-33: the next listing shows the version an interrupted swap set
    /// aside, not only the next install of that version.
    #[test]
    fn a_listing_restores_a_version_an_interrupted_swap_set_aside() {
        let (_tmp, store, _staging) = store_with_old_version();
        let before = version_files(&store);
        crash_mid_swap(&store);
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1, "{listed:?}");
        assert_eq!((listed[0].version.as_str(), listed[0].cpus), ("1", Some(2)));
        assert_eq!(version_entries(&store), ["1"]);
        assert_eq!(version_files(&store), before);
    }

    /// The same for a resolve, pinned or not, and for `exists`.
    #[test]
    fn a_resolve_or_exists_restores_it_too() {
        for ask in ["pinned", "latest", "exists"] {
            let (_tmp, store, _staging) = store_with_old_version();
            let before = version_files(&store);
            crash_mid_swap(&store);
            match ask {
                "pinned" => {
                    let r = store.resolve_version("x86_64", "t", Some("1")).unwrap();
                    assert_eq!(fs::read(&r.disk_path).unwrap(), b"one");
                }
                "latest" => {
                    let r = store.resolve_version("x86_64", "t", None).unwrap();
                    assert_eq!(r.meta.version, "1");
                }
                _ => assert!(store.exists("x86_64", "t", Some("1"))),
            }
            assert_eq!(version_entries(&store), ["1"], "{ask}");
            assert_eq!(version_files(&store), before, "{ask}");
        }
    }

    /// A listing also clears a `.next-1` or `.old-1` left beside an intact
    /// version.
    #[test]
    fn a_listing_clears_leftovers_beside_an_intact_version() {
        let (_tmp, store, _staging) = store_with_old_version();
        let dir = store.version_dir("x86_64", "t", "1");
        let (next, old) = swap_paths(&dir);
        fs::create_dir_all(&next).unwrap();
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join(DISK_FILE), b"older").unwrap();
        assert_eq!(store.list().unwrap().len(), 1);
        assert_eq!(version_entries(&store), ["1"]);
        assert_eq!(version_files(&store).0, b"one");
    }

    /// Run `f` on another thread and wait at most 10 s for it: a mutation
    /// that took the store lock a second time would never return.
    fn returns_within_10s<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(f());
        });
        rx.recv_timeout(std::time::Duration::from_secs(10))
            .expect("blocked on the store lock it already holds")
    }

    /// The mutations that look a version up while they hold the lock do
    /// not take it again to recover a leftover (lead review F1): they
    /// return, and recover the version themselves.
    #[test]
    fn locked_lookups_recover_without_taking_the_lock_again() {
        let (_tmp, store, _staging) = store_with_old_version();
        let before = version_files(&store);
        crash_mid_swap(&store);
        let removing = store.clone();
        let err = returns_within_10s(move || {
            removing
                .remove("x86_64", "t", "1", Some("ghost"), false, &|_| None)
                .unwrap_err()
                .to_string()
        });
        // It found the version it recovered, and refused only the variant.
        assert!(err.contains("has no variants"), "{err}");
        assert_eq!(version_entries(&store), ["1"]);
        assert_eq!(version_files(&store), before);

        crash_mid_swap(&store);
        let adding = store.clone();
        let staging = tempfile::tempdir_in(store.root()).unwrap();
        let staging_path = staging.path().to_path_buf();
        let added = returns_within_10s(move || {
            adding.add_variants("x86_64", "t", "1", &staging_path, &[], &|_| None)
        });
        assert!(added.is_ok(), "{added:?}");
        assert_eq!(version_entries(&store), ["1"]);
        assert_eq!(version_files(&store).0, before.0);
    }

    /// A store with nothing to recover is read without taking the lock,
    /// so reading creates no lock file.
    #[test]
    fn a_clean_store_is_read_without_the_lock() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "t", "1"), b"one").unwrap();
        fs::remove_file(store.root().join(LOCK_FILE)).unwrap();
        store.list().unwrap();
        store.resolve_version("x86_64", "t", None).unwrap();
        assert!(!store.root().join(LOCK_FILE).exists());
    }

    /// A crash after the final rename leaves `.old-1` beside the new
    /// version, and one during staging a `.next-1`; both are cleared.
    #[test]
    fn leftovers_of_a_finished_swap_are_removed() {
        let (_tmp, store, staging) = store_with_old_version();
        let dir = store.version_dir("x86_64", "t", "1");
        let (next, old) = swap_paths(&dir);
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join(DISK_FILE), b"older").unwrap();
        fs::create_dir_all(&next).unwrap();
        store.install(&staging, &new_meta(), true).unwrap();
        assert_eq!(version_entries(&store), ["1"]);
        assert_eq!(version_files(&store).0, b"two");
    }

    #[test]
    fn an_overwrite_replaces_disk_and_metadata() {
        let (_tmp, store, staging) = store_with_old_version();
        store.install(&staging, &new_meta(), true).unwrap();
        let r = store.resolve_version("x86_64", "t", Some("1")).unwrap();
        assert_eq!(fs::read(&r.disk_path).unwrap(), b"two");
        assert_eq!(r.meta.cpus, Some(4));
        assert_eq!(version_entries(&store), ["1"]);
        assert!(!staging.exists());
    }

    // ---- remove ---------------------------------------------------------------

    /// An overwriting install asks the store's replace guard about every
    /// disk of the version it would delete, and a refusal leaves the version
    /// untouched (review templates-registry F2).
    #[test]
    fn an_overwrite_asks_the_replace_guard_and_a_refusal_keeps_the_version() {
        let (_tmp, store, _) = store_with_old_version();
        let before = version_files(&store);
        let dir = store.version_dir("x86_64", "t", "1");
        fs::create_dir_all(dir.join("variants/extra")).unwrap();
        fs::write(dir.join("variants/extra/disk.qcow2"), b"overlay").unwrap();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let guarded = store.clone().refusing_replace({
            let asked = asked.clone();
            move |doomed| {
                asked.lock().unwrap().extend(doomed.to_vec());
                Some("the clone of machine lab/vm is backed by it".into())
            }
        });

        let staging = tempfile::tempdir_in(store.root()).unwrap();
        fs::write(staging.path().join(DISK_FILE), b"new disk").unwrap();
        let err = guarded
            .install(staging.path(), &new_meta(), true)
            .unwrap_err();
        let text = format!("{err:#}");
        assert!(text.contains("refusing to replace"), "{text}");
        assert!(text.contains("lab/vm"), "{text}");
        assert_eq!(
            *asked.lock().unwrap(),
            [
                dir.join(DISK_FILE),
                dir.join("variants/extra").join(DISK_FILE)
            ]
        );
        assert_eq!(version_files(&store), before);
        assert_eq!(version_entries(&store), ["1"]);

        // A guard that finds no clone lets the replacement through.
        let free = store.clone().refusing_replace(|_| None);
        free.install(&staging.keep(), &new_meta(), true).unwrap();
        assert_ne!(version_files(&store), before);
    }

    #[test]
    fn invalid_store_keys_cannot_alias_an_installed_version() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "t", "1"), b"x").unwrap();
        for (arch, name, version) in [
            ("./x86_64", "t", "1"),
            ("x86_64", "./t", "1"),
            ("x86_64", "t", "./1"),
        ] {
            assert!(!store.exists(arch, name, Some(version)));
            assert!(store.installed(arch, name, version).is_err());
            assert!(store.resolve_version(arch, name, Some(version)).is_err());
        }
        assert!(store.versions_of("x86_64", "./t").is_err());
    }

    #[test]
    fn force_cannot_bypass_removal_component_checks() {
        let (_tmp, store) = new_store();
        let dir = store.version_dir("x86_64", "t", "1");
        fs::create_dir_all(&dir).unwrap();
        for (arch, name, version, variant) in [
            ("./x86_64", "t", "1", None),
            ("x86_64", "./t", "1", None),
            ("x86_64", "t", "../t/1", None),
            ("x86_64", "t", "1", Some("..")),
        ] {
            let err = store
                .remove(arch, name, version, variant, true, &|_| None)
                .unwrap_err();
            assert!(err.to_string().contains("invalid template path component"));
            assert!(dir.is_dir());
        }
        store
            .remove("x86_64", "t", "1", None, true, &|_| None)
            .unwrap();
        assert!(!dir.exists());
    }

    #[test]
    fn remove_respects_in_use_and_force() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "t", "1"), b"x").unwrap();

        let busy = |_: &[PathBuf]| Some("2 clones in lab \"dev\" are backed by it".to_string());
        let err = store
            .remove("x86_64", "t", "1", None, false, &busy)
            .unwrap_err();
        assert!(err.to_string().contains("2 clones"), "{err}");
        assert!(err.to_string().contains("--force"), "{err}");
        assert!(store.exists("x86_64", "t", Some("1")));

        store.remove("x86_64", "t", "1", None, true, &busy).unwrap();
        assert!(!store.exists("x86_64", "t", None));
        // empty parents pruned
        assert!(!store.root().join("x86_64").exists());
    }

    #[test]
    fn variant_builds_pin_only_their_base_until_the_last_guard_drops() {
        let (_tmp, store) = new_store();
        let base = meta("x86_64", "t", "1");
        install(&store, &base, b"x").unwrap();
        install(&store, &meta("x86_64", "t", "2"), b"y").unwrap();
        let other = TemplateStore::new(store.root().to_path_buf());
        let first = store.reserve_variant_base("x86_64", "t", "1").unwrap();
        let second = other.reserve_variant_base("x86_64", "t", "1").unwrap();
        let remove = |version, force| other.remove("x86_64", "t", version, None, force, &|_| None);
        remove("2", false).unwrap();
        let err = remove("1", false).unwrap_err();
        assert!(err.to_string().contains("variant build"), "{err}");
        drop(first);
        assert!(remove("1", true).is_err());
        let staging = tempfile::tempdir().unwrap();
        std::fs::write(staging.path().join(DISK_FILE), b"replacement").unwrap();
        assert!(other.install(staging.path(), &base, true).is_err());
        drop(second);
        remove("1", false).unwrap();
    }

    #[test]
    fn remove_free_template_without_force() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "t", "1"), b"x").unwrap();
        install(&store, &meta("x86_64", "t", "2"), b"y").unwrap();
        store
            .remove("x86_64", "t", "1", None, false, &|_| None)
            .unwrap();
        assert!(!store.exists("x86_64", "t", Some("1")));
        assert!(store.exists("x86_64", "t", Some("2")), "siblings survive");
    }

    #[test]
    fn remove_missing_errors() {
        let (_tmp, store) = new_store();
        let err = store
            .remove("x86_64", "ghost", "1", None, false, &|_| None)
            .unwrap_err();
        assert!(err.to_string().contains("not found"), "{err}");
    }

    // ---- export / import --------------------------------------------------------

    #[test]
    fn a_vars_template_carries_its_vars_file_through_install_and_export() {
        let (_tmp, store) = new_store();
        let mut m = meta("x86_64", "mkosi", "1");
        m.secure_boot_keys = Some(crate::config::model::SecureBootKeys::Vars);
        // Recording `vars` with no file staged is refused.
        let err = install(&store, &m, b"disk").unwrap_err().to_string();
        assert!(err.contains(VARS_FILE), "{err}");

        fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap().keep();
        fs::write(staging.join(DISK_FILE), b"disk").unwrap();
        fs::write(staging.join(VARS_FILE), b"enrolled").unwrap();
        store.install(&staging, &m, false).unwrap();
        let r = store.resolve_version("x86_64", "mkosi", None).unwrap();
        let vars = template_vars(&r.dir, &r.meta).unwrap();
        assert_eq!(fs::read(&vars).unwrap(), b"enrolled");

        let out = tempfile::tempdir().unwrap();
        let archive = out.path().join("mkosi.tar.zst");
        store.export("x86_64", "mkosi", None, &archive).unwrap();
        let (_tmp2, other) = new_store();
        let imported = other.import(&archive, false).unwrap();
        assert_eq!(imported.secure_boot_keys, m.secure_boot_keys);
        let r = other.resolve_version("x86_64", "mkosi", None).unwrap();
        assert_eq!(fs::read(r.dir.join(VARS_FILE)).unwrap(), b"enrolled");

        // A template recording no file names none.
        assert_eq!(template_vars(&r.dir, &meta("x86_64", "x", "1")), None);
    }

    /// Card #2887: a template's sealed boot logo moves with export and
    /// import; a template without one has none.
    #[test]
    fn a_boot_logo_moves_with_export_and_import() {
        let (_tmp, store) = new_store();
        let m = meta("x86_64", "logo", "1");
        fs::create_dir_all(store.root()).unwrap();
        let staging = tempfile::tempdir_in(store.root()).unwrap().keep();
        fs::write(staging.join(DISK_FILE), b"disk").unwrap();
        fs::write(staging.join(BOOT_LOGO_FILE), b"splash").unwrap();
        store.install(&staging, &m, false).unwrap();
        let r = store.resolve_version("x86_64", "logo", None).unwrap();
        let logo = template_boot_logo(&r.dir).unwrap();
        assert_eq!(fs::read(&logo).unwrap(), b"splash");

        let out = tempfile::tempdir().unwrap();
        let archive = out.path().join("logo.tar.zst");
        store.export("x86_64", "logo", None, &archive).unwrap();
        let (_tmp2, other) = new_store();
        other.import(&archive, false).unwrap();
        let r = other.resolve_version("x86_64", "logo", None).unwrap();
        assert_eq!(
            fs::read(template_boot_logo(&r.dir).unwrap()).unwrap(),
            b"splash"
        );

        install(&store, &meta("x86_64", "plain", "1"), b"disk").unwrap();
        let r = store.resolve_version("x86_64", "plain", None).unwrap();
        assert_eq!(template_boot_logo(&r.dir), None);
    }

    #[test]
    fn export_import_round_trip_with_sparse_disk() {
        use std::io::{Seek, SeekFrom, Write};

        let (_tmp, store) = new_store();
        let m = meta("x86_64", "sparse", "1");
        install(&store, &m, b"disk").unwrap();
        let original = store.resolve_version("x86_64", "sparse", None).unwrap();
        let mut disk = File::options()
            .write(true)
            .open(&original.disk_path)
            .unwrap();
        disk.seek(SeekFrom::Start(8 << 20)).unwrap();
        disk.write_all(b"tail").unwrap();
        drop(disk);

        let out = tempfile::tempdir().unwrap();
        let archive = out.path().join("sparse.tar.zst");
        store.export("x86_64", "sparse", None, &archive).unwrap();
        let decoder = zstd::Decoder::new(File::open(&archive).unwrap()).unwrap();
        let mut tar = tar::Archive::new(decoder);
        let mut found_sparse = false;
        for entry in tar.entries().unwrap() {
            let entry = entry.unwrap();
            if entry.path().unwrap() == Path::new(DISK_FILE) {
                assert!(entry.header().entry_type().is_gnu_sparse());
                found_sparse = true;
            }
        }
        assert!(found_sparse);

        let decoder = zstd::Decoder::new(File::open(&archive).unwrap()).unwrap();
        let dest = tempfile::tempdir().unwrap();
        let err = unpack_bounded(decoder, dest.path(), 8 << 20, MAX_TAR_OVERHEAD).unwrap_err();
        assert!(err.to_string().contains("total size limit"), "{err:#}");
        assert!(!dest.path().join(DISK_FILE).exists());

        let (_tmp2, other) = new_store();
        other.import(&archive, false).unwrap();
        let imported = other.resolve_version("x86_64", "sparse", None).unwrap();
        assert_eq!(
            fs::read(imported.disk_path).unwrap(),
            fs::read(original.disk_path).unwrap()
        );
    }

    #[test]
    fn export_import_round_trip() {
        let (_tmp, store) = new_store();
        let disk_bytes = b"pretend qcow2 bytes".as_slice();
        let mut m = meta("x86_64", "alpine", "3.20");
        m.sha256 = Some(hex::encode(Sha256::digest(disk_bytes)));
        install(&store, &m, disk_bytes).unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let archive = out_dir.path().join("alpine.tar.zst");
        store.export("x86_64", "alpine", None, &archive).unwrap();
        assert!(archive.is_file());

        let (_tmp2, other) = new_store();
        let imported = other.import(&archive, false).unwrap();
        assert_eq!(imported, m);
        let r = other.resolve_version("x86_64", "alpine", None).unwrap();
        assert_eq!(r.meta, m);
        assert_eq!(fs::read(&r.disk_path).unwrap(), disk_bytes);

        // re-import refuses without overwrite, succeeds with it
        let err = other.import(&archive, false).unwrap_err();
        assert!(err.to_string().contains("already exists"), "{err}");
        other.import(&archive, true).unwrap();
    }

    /// template-build N2: an export is shared like a push, so its
    /// `template.wcl` holds no credential of the source URL either.
    #[test]
    fn export_drops_url_credentials_from_the_origin() {
        let (_tmp, store) = new_store();
        let disk_bytes = b"pretend qcow2 bytes".as_slice();
        let mut m = meta("x86_64", "alpine", "3.20");
        m.sha256 = Some(hex::encode(Sha256::digest(disk_bytes)));
        m.origin = Some("https://example.com/a.img?X-Amz-Signature=t0ken".into());
        install(&store, &m, disk_bytes).unwrap();

        let out_dir = tempfile::tempdir().unwrap();
        let archive = out_dir.path().join("alpine.tar.zst");
        store.export("x86_64", "alpine", None, &archive).unwrap();
        let (_tmp2, other) = new_store();
        let imported = other.import(&archive, false).unwrap();
        assert_eq!(
            imported.origin.as_deref(),
            Some("https://example.com/a.img")
        );
    }

    #[test]
    fn import_verifies_disk_digest() {
        let (_tmp, store) = new_store();
        let mut m = meta("x86_64", "t", "1");
        m.sha256 = Some(hex::encode(Sha256::digest(b"genuine")));
        install(&store, &m, b"genuine").unwrap();
        let out = tempfile::tempdir().unwrap();
        let archive = out.path().join("t.tar.zst");
        store.export("x86_64", "t", Some("1"), &archive).unwrap();

        // corrupt the disk inside the archive by tampering post-install
        let (_tmp2, victim) = new_store();
        // build a tampered archive: same meta, different disk bytes
        let staging = tempfile::tempdir().unwrap();
        m.write_to(&staging.path().join(META_FILE)).unwrap();
        fs::write(staging.path().join(DISK_FILE), b"tampered").unwrap();
        let bad = out.path().join("bad.tar.zst");
        let enc = zstd::Encoder::new(File::create(&bad).unwrap(), 0).unwrap();
        let mut tar = tar::Builder::new(enc);
        tar.append_path_with_name(staging.path().join(META_FILE), META_FILE)
            .unwrap();
        tar.append_path_with_name(staging.path().join(DISK_FILE), DISK_FILE)
            .unwrap();
        tar.into_inner().unwrap().finish().unwrap();

        let err = victim.import(&bad, false).unwrap_err();
        assert!(err.to_string().contains("digest mismatch"), "{err}");
        // nothing landed in the store and staging was cleaned up
        assert!(victim.list().unwrap().is_empty());
        let leftovers: Vec<_> = fs::read_dir(victim.root())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| n.starts_with(STAGING_PREFIX))
            .collect();
        assert!(leftovers.is_empty(), "staging left behind: {leftovers:?}");

        // the genuine archive still imports
        victim.import(&archive, false).unwrap();
    }

    #[test]
    fn import_rejects_garbage() {
        let (_tmp, store) = new_store();
        let out = tempfile::tempdir().unwrap();
        let junk = out.path().join("junk.tar.zst");
        fs::write(&junk, b"not an archive").unwrap();
        assert!(store.import(&junk, false).is_err());
        assert!(store.list().unwrap().is_empty());
    }

    // ---- variants (§6.6) --------------------------------------------------------

    // These tests run once under each image tool (`on_both_tools!`), which
    // makes and reads every disk below.
    use crate::template::qimg::{self, testing::on_both_tools};

    /// A blank base `disk.qcow2` of `size` bytes in `dir`.
    pub(super) fn blank_base(dir: &Path, size: u64) {
        qimg::tool()
            .create_blank(&dir.join(DISK_FILE), size)
            .unwrap();
    }

    /// An overlay `disk.qcow2` in `vdir` on the base two directories up,
    /// named by [`VARIANT_BACKING`] as the store lays variants out (§6.6).
    pub(super) fn variant_overlay(vdir: &Path) {
        let overlay = vdir.join(DISK_FILE);
        let base = vdir.join(VARIANT_BACKING);
        qimg::tool().create_linked_clone(&base, &overlay).unwrap();
        qimg::tool()
            .rebase_unsafe(&overlay, VARIANT_BACKING)
            .unwrap();
    }

    fn image_info(path: &Path) -> qimg::ImageInfo {
        qimg::tool().image_info(path).unwrap()
    }

    pub(super) fn variant_meta(name: &str, default: bool, base_sha256: &str) -> VariantMeta {
        VariantMeta {
            name: name.into(),
            default,
            created: "2026-07-01T00:00:00Z".parse().unwrap(),
            sha256: "cd".repeat(32),
            base_sha256: base_sha256.into(),
            description: None,
            replace_fields: false,
            first_boot_script: None,
            agent_version: None,
            wscript_surface: None,
            profile: None,
            cpus: None,
            memory: None,
            firmware: None,
            tpm: None,
            secure_boot: None,
            secure_boot_keys: None,
            display: None,
            cpu_model: None,
            hyperv: None,
            apple_smc: None,
            input: None,
            tsc: None,
            accel: None,
        }
    }

    use super::super::meta::VariantMeta;

    /// A store holding real qcow2 files, laid out as §6.6 says:
    /// `x86_64/win@1` with a base and the overlays `standard` (default) and
    /// `extra` (`memory` overridden), each backed on `../../disk.qcow2`; and
    /// `x86_64/plain@1`, base-only.
    fn variant_store() -> (tempfile::TempDir, TemplateStore) {
        let (tmp, store) = new_store();
        let dir = store.version_dir("x86_64", "win", "1");
        fs::create_dir_all(&dir).unwrap();
        blank_base(&dir, 16 << 20);
        let base_sha = sha256_file(&dir.join(DISK_FILE)).unwrap();
        for v in ["standard", "extra"] {
            let vdir = dir.join(VARIANTS_DIR).join(v);
            fs::create_dir_all(&vdir).unwrap();
            variant_overlay(&vdir);
        }
        let mut m = meta("x86_64", "win", "1");
        m.sha256 = Some(base_sha.clone());
        m.first_boot_script = Some("base script".into());
        let mut extra = variant_meta("extra", false, &base_sha);
        extra.memory = Some(8 << 30);
        m.variants = vec![variant_meta("standard", true, &base_sha), extra];
        m.write_to(&dir.join(META_FILE)).unwrap();

        let plain = store.version_dir("x86_64", "plain", "1");
        fs::create_dir_all(&plain).unwrap();
        blank_base(&plain, 16 << 20);
        meta("x86_64", "plain", "1")
            .write_to(&plain.join(META_FILE))
            .unwrap();
        (tmp, store)
    }

    fn named(n: &str) -> VariantRef {
        VariantRef::Named(n.into())
    }

    on_both_tools!(an_unversioned_reference_skips_a_version_without_its_default);
    fn an_unversioned_reference_skips_a_version_without_its_default() {
        let (_tmp, store) = variant_store();
        let mut pending = meta("x86_64", "win", "2");
        pending.variants_expected = true;
        install(&store, &pending, b"pending base").unwrap();

        let resolved = store
            .resolve("x86_64", "win", None, None, Purpose::Lab)
            .unwrap();
        assert_eq!(resolved.reference(), "x86_64/win@1#standard");

        let err = store
            .resolve("x86_64", "win", Some("2"), None, Purpose::Lab)
            .unwrap_err();
        assert!(err.to_string().contains("variants are not built yet"));
        let base = store
            .resolve(
                "x86_64",
                "win",
                None,
                Some(&VariantRef::Base),
                Purpose::Build,
            )
            .unwrap();
        assert_eq!(base.meta.version, "2");
    }

    on_both_tools!(adding_a_variant_that_replaces_one_asks_whether_it_is_in_use);
    /// Review templates-registry F1: `add_variants` with a variant the
    /// version already holds replaces that overlay, so it asks first. It
    /// hands the check the overlay that would go, a reason refuses the call
    /// with nothing moved, and a variant of a new name is not asked about.
    fn adding_a_variant_that_replaces_one_asks_whether_it_is_in_use() {
        use std::os::unix::fs::MetadataExt;
        let (_tmp, store) = variant_store();
        let found = store.resolve_version("x86_64", "win", Some("1")).unwrap();
        let base_sha = found.meta.sha256.clone().unwrap();
        let held = found.variant_disk("standard");
        let inode = fs::metadata(&held).unwrap().ino();

        // A staged `standard` and a staged `fresh`, each on a copy of the base.
        let stage = |name: &str| {
            let staging = tempfile::tempdir_in(store.root()).unwrap();
            fs::copy(&found.disk_path, staging.path().join(DISK_FILE)).unwrap();
            let vdir = staging.path().join(VARIANTS_DIR).join(name);
            fs::create_dir_all(&vdir).unwrap();
            variant_overlay(&vdir);
            let mut v = variant_meta(name, name == "standard", &base_sha);
            v.sha256 = sha256_file(&vdir.join(DISK_FILE)).unwrap();
            (staging, v)
        };

        let (staging, v) = stage("standard");
        let asked = std::cell::RefCell::new(Vec::new());
        let busy = |doomed: &[PathBuf]| {
            asked.borrow_mut().extend_from_slice(doomed);
            Some("the clone of machine a/web is backed by it".to_string())
        };
        let err = store
            .add_variants(
                "x86_64",
                "win",
                "1",
                staging.path(),
                std::slice::from_ref(&v),
                &busy,
            )
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("x86_64/win@1#standard") && err.contains("a/web"),
            "{err}"
        );
        assert_eq!(*asked.borrow(), std::slice::from_ref(&held));
        assert_eq!(fs::metadata(&held).unwrap().ino(), inode, "left in place");
        assert!(staging.path().join(variant_disk_rel("standard")).is_file());

        // Unreadable merged metadata must leave both overlays in place.
        let mut invalid = v.clone();
        invalid.cpu_model = Some(" ".into());
        let err = store
            .add_variants("x86_64", "win", "1", staging.path(), &[invalid], &|_| None)
            .unwrap_err();
        assert!(format!("{err:#}").contains("cpu_model"));
        assert_eq!(fs::metadata(&held).unwrap().ino(), inode);
        assert!(staging.path().join(variant_disk_rel("standard")).is_file());

        // Nothing leans on it: replaced.
        store
            .add_variants(
                "x86_64",
                "win",
                "1",
                staging.path(),
                std::slice::from_ref(&v),
                &|_| None,
            )
            .unwrap();
        assert_ne!(fs::metadata(&held).unwrap().ino(), inode);

        // A new name replaces nothing, so the check is not asked.
        let (staging, v) = stage("fresh");
        store
            .add_variants(
                "x86_64",
                "win",
                "1",
                staging.path(),
                std::slice::from_ref(&v),
                &|_| panic!("asked about a variant that replaces none"),
            )
            .unwrap();
    }

    on_both_tools!(a_marked_base_without_its_variants_is_refused);
    /// A variant-bearing base whose overlays were deleted by hand reads with
    /// no variants, and is still never cloned by a lab: the marker refuses a
    /// bare ref, `#<name>` and `#base`, while a build's `#base` resolves.
    fn a_marked_base_without_its_variants_is_refused() {
        let (_tmp, store) = variant_store();
        let dir = store.version_dir("x86_64", "win", "1");
        let mut m = TemplateMeta::read_from(&dir.join(META_FILE)).unwrap();
        m.variants_expected = true;
        m.write_to(&dir.join(META_FILE)).unwrap();
        fs::remove_dir_all(dir.join(VARIANTS_DIR)).unwrap();

        let v = store.resolve_version("x86_64", "win", None).unwrap();
        assert!(v.meta.variants.is_empty());
        for variant in [None, Some(named("standard")), Some(VariantRef::Base)] {
            let err = format!(
                "{:#}",
                store
                    .resolve("x86_64", "win", None, variant.as_ref(), Purpose::Lab)
                    .unwrap_err()
            );
            assert!(err.contains("x86_64/win@1"), "{err}");
            assert!(err.contains("variants are not built yet"), "{err}");
            assert!(
                err.contains("vmlab template build win@1 --variant <variant>"),
                "{err}"
            );
        }
        let r = store
            .resolve(
                "x86_64",
                "win",
                None,
                Some(&VariantRef::Base),
                Purpose::Build,
            )
            .unwrap();
        assert_eq!(r.disk_path, dir.join(DISK_FILE));
        assert_eq!(r.variant, None);
    }

    on_both_tools!(resolve_without_a_variant);
    /// Row 1: no `#` — the default variant with variants, the base without.
    fn resolve_without_a_variant() {
        let (_tmp, store) = variant_store();
        let r = store
            .resolve("x86_64", "win", None, None, Purpose::Lab)
            .unwrap();
        assert_eq!(r.variant.as_deref(), Some("standard"));
        assert_eq!(r.disk_path, r.dir.join("variants/standard/disk.qcow2"));
        assert_eq!(r.reference(), "x86_64/win@1#standard");
        assert!(r.meta.variants.is_empty(), "effective metadata is flat");

        let r = store
            .resolve("x86_64", "plain", None, None, Purpose::Lab)
            .unwrap();
        assert_eq!(r.variant, None);
        assert_eq!(r.disk_path, r.dir.join(DISK_FILE));
    }

    on_both_tools!(resolve_a_named_variant);
    /// Row 2: `#<name>` — that variant (with its effective metadata), an
    /// unknown name listing the variants, and an error on a base-only one.
    fn resolve_a_named_variant() {
        let (_tmp, store) = variant_store();
        let r = store
            .resolve(
                "x86_64",
                "win",
                Some("1"),
                Some(&named("extra")),
                Purpose::Lab,
            )
            .unwrap();
        assert_eq!(r.variant.as_deref(), Some("extra"));
        assert_eq!(r.disk_path, r.dir.join("variants/extra/disk.qcow2"));
        assert_eq!(r.meta.memory, Some(8 << 30), "the variant's override");
        assert_eq!(r.meta.cpus, Some(2), "the base's own value");
        assert_eq!(r.meta.first_boot_script.as_deref(), Some("base script"));
        // The overlay is a real qcow2 on the base, by relative path.
        let info = image_info(&r.disk_path);
        assert_eq!(
            info.backing_file.as_deref(),
            Some(Path::new("../../disk.qcow2"))
        );
        assert_eq!(info.virtual_size, 16 << 20);

        let err = store
            .resolve("x86_64", "win", None, Some(&named("ghost")), Purpose::Lab)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no variant `ghost`"), "{err}");
        assert!(err.contains("standard (default), extra"), "{err}");

        let err = store
            .resolve(
                "x86_64",
                "plain",
                None,
                Some(&named("extra")),
                Purpose::Build,
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("has no variants"), "{err}");
    }

    on_both_tools!(resolve_the_base);
    /// Row 3: `#base` — refused for a lab on a template with variants, the
    /// base in a build context, and the base everywhere without variants.
    fn resolve_the_base() {
        let (_tmp, store) = variant_store();
        let base = VariantRef::Base;
        let err = store
            .resolve("x86_64", "win", None, Some(&base), Purpose::Lab)
            .unwrap_err()
            .to_string();
        assert!(err.contains("x86_64/win@1#base is refused"), "{err}");
        assert!(err.contains("unsealed base"), "{err}");
        assert!(err.contains("standard (default), extra"), "{err}");

        let r = store
            .resolve("x86_64", "win", None, Some(&base), Purpose::Build)
            .unwrap();
        assert_eq!(r.variant, None);
        assert_eq!(r.disk_path, r.dir.join(DISK_FILE));
        assert_eq!(r.meta.memory, Some(4 << 30), "the base's own metadata");

        for purpose in [Purpose::Lab, Purpose::Build] {
            let r = store
                .resolve("x86_64", "plain", None, Some(&base), purpose)
                .unwrap();
            assert_eq!(r.disk_path, r.dir.join(DISK_FILE));
        }
    }

    on_both_tools!(missing_overlays_and_stale_variants);
    /// A variant counts only with both its block and its overlay; a stale one
    /// is refused by name.
    fn missing_overlays_and_stale_variants() {
        let (_tmp, store) = variant_store();
        let dir = store.version_dir("x86_64", "win", "1");
        fs::remove_dir_all(dir.join("variants/extra")).unwrap();
        let v = store.resolve_version("x86_64", "win", None).unwrap();
        let names: Vec<_> = v.meta.variants.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["standard"]);
        assert!(
            store
                .resolve("x86_64", "win", None, Some(&named("extra")), Purpose::Lab)
                .is_err()
        );
        let listed = store.list().unwrap();
        let win = listed.iter().find(|m| m.name == "win").unwrap();
        assert_eq!(
            win.variants.len(),
            1,
            "list exposes installed variants only"
        );

        // Rebuild the base under the variant: it goes stale.
        blank_base(&dir, 32 << 20);
        let mut m = TemplateMeta::read_from(&dir.join(META_FILE)).unwrap();
        m.sha256 = Some(sha256_file(&dir.join(DISK_FILE)).unwrap());
        m.write_to(&dir.join(META_FILE)).unwrap();
        let err = store
            .resolve("x86_64", "win", None, None, Purpose::Lab)
            .unwrap_err()
            .to_string();
        assert!(err.contains("variant `standard`"), "{err}");
        assert!(err.contains("rebuild the variant"), "{err}");
    }

    on_both_tools!(an_ambiguous_default_is_reported_by_the_reader);
    /// Invalid default rules make the store entry unreadable to resolution
    /// and leave it out of the listing.
    fn an_ambiguous_default_is_reported_by_the_reader() {
        let (_tmp, store) = variant_store();
        let dir = store.version_dir("x86_64", "win", "1");
        let text = fs::read_to_string(dir.join(META_FILE)).unwrap();
        fs::write(
            dir.join(META_FILE),
            text.replace("    default = true\n", ""),
        )
        .unwrap();
        let err = format!(
            "{:#}",
            store
                .resolve("x86_64", "win", None, None, Purpose::Lab)
                .unwrap_err()
        );
        assert!(
            err.contains("exactly one variant must be the default"),
            "{err}"
        );
        assert!(store.list().unwrap().iter().all(|m| m.name != "win"));
    }

    on_both_tools!(a_clone_of_a_variant_chains_to_the_base);
    /// A linked clone of the resolved disk chains clone → variant → base.
    fn a_clone_of_a_variant_chains_to_the_base() {
        let (tmp, store) = variant_store();
        let r = store
            .resolve("x86_64", "win", None, Some(&named("extra")), Purpose::Lab)
            .unwrap();
        let backing = r.disk_path.canonicalize().unwrap();
        let clone = tmp.path().join("clone.qcow2");
        qimg::tool().create_linked_clone(&backing, &clone).unwrap();
        // Walk the chain header by header: clone, variant, base.
        let mut chain = vec![clone.clone()];
        while let Some(next) = image_info(chain.last().unwrap()).full_backing_file {
            chain.push(next);
        }
        assert_eq!(chain.len(), 3, "clone, variant, base: {chain:?}");
        assert_eq!(image_info(&clone).backing_file, Some(backing));
        assert_eq!(
            chain[2].canonicalize().unwrap(),
            r.dir.join(DISK_FILE).canonicalize().unwrap()
        );
    }

    on_both_tools!(remove_one_variant);
    /// Removing a variant drops its overlay and its block alone, and is
    /// refused while a clone is backed by that overlay; removing the version
    /// hands every disk — base and overlays — to the in-use check.
    fn remove_one_variant() {
        let (_tmp, store) = variant_store();
        let dir = store.version_dir("x86_64", "win", "1");
        let extra = dir.join("variants/extra/disk.qcow2");
        let standard = dir.join("variants/standard/disk.qcow2");

        // In use: a clone is backed by `extra`.
        let backed_on_extra = |doomed: &[PathBuf]| {
            doomed
                .iter()
                .any(|d| d == &extra)
                .then(|| "the clone of machine lab/vm is backed by it".to_string())
        };
        let err = store
            .remove("x86_64", "win", "1", Some("extra"), false, &backed_on_extra)
            .unwrap_err()
            .to_string();
        assert!(err.contains("x86_64/win@1#extra"), "{err}");
        assert!(err.contains("lab/vm"), "{err}");
        assert!(extra.is_file());
        // The same clone does not hold `standard`'s check, nor the base's
        // when only a variant goes.
        let seen = std::cell::RefCell::new(Vec::new());
        let record = |doomed: &[PathBuf]| {
            seen.borrow_mut().extend_from_slice(doomed);
            None
        };
        store
            .remove("x86_64", "win", "1", Some("extra"), false, &record)
            .unwrap();
        assert_eq!(*seen.borrow(), std::slice::from_ref(&extra));
        assert!(!extra.exists());
        assert!(!dir.join("variants/extra").exists());
        assert!(standard.is_file(), "the other variant stays");
        assert!(dir.join(DISK_FILE).is_file(), "the base stays");
        let v = store.resolve_version("x86_64", "win", None).unwrap();
        assert!(v.meta.variant("extra").is_none(), "its block is gone");
        assert!(v.meta.variant("standard").is_some());
        // Re-read from disk, not just filtered.
        let on_disk = TemplateMeta::read_from(&dir.join(META_FILE)).unwrap();
        assert_eq!(on_disk.variants.len(), 1);
        assert!(
            on_disk.variants_expected,
            "a base that carried variants is marked, whoever built it"
        );

        // The last variant cannot go on its own.
        let err = store
            .remove("x86_64", "win", "1", Some("standard"), false, &|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("only variant"), "{err}");
        // Nor can `#base`, nor a name it does not have.
        assert!(
            store
                .remove("x86_64", "win", "1", Some("base"), false, &|_| None)
                .is_err()
        );
        let err = store
            .remove("x86_64", "win", "1", Some("ghost"), false, &|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("no variant `ghost`"), "{err}");
    }

    on_both_tools!(remove_the_default_variant_is_refused);
    fn remove_the_default_variant_is_refused() {
        let (_tmp, store) = variant_store();
        let err = store
            .remove("x86_64", "win", "1", Some("standard"), false, &|_| None)
            .unwrap_err()
            .to_string();
        assert!(err.contains("default variant"), "{err}");
        assert!(err.contains("extra"), "{err}");
    }

    on_both_tools!(remove_a_version_removes_its_variants);
    fn remove_a_version_removes_its_variants() {
        let (_tmp, store) = variant_store();
        let dir = store.version_dir("x86_64", "win", "1");
        let seen = std::cell::RefCell::new(Vec::new());
        let busy = |doomed: &[PathBuf]| {
            seen.borrow_mut().extend_from_slice(doomed);
            doomed
                .iter()
                .any(|d| d.ends_with("variants/standard/disk.qcow2"))
                .then(|| "a clone is backed by it".to_string())
        };
        let err = store
            .remove("x86_64", "win", "1", None, false, &busy)
            .unwrap_err()
            .to_string();
        assert!(err.contains("a clone is backed by it"), "{err}");
        assert_eq!(
            *seen.borrow(),
            [
                dir.join(DISK_FILE),
                dir.join("variants/standard/disk.qcow2"),
                dir.join("variants/extra/disk.qcow2"),
            ]
        );
        store
            .remove("x86_64", "win", "1", None, false, &|_| None)
            .unwrap();
        assert!(!dir.exists(), "base and variants go together");
    }

    // ---- misc -------------------------------------------------------------------

    #[test]
    fn sha256_known_vector() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("abc");
        fs::write(&path, b"abc").unwrap();
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// A version-3 qcow2 header, with the external-data-file feature bit
    /// when `bit`, the data-file extension naming `/etc/hostname` when
    /// `extension`, and `backing` as its backing file name.
    fn qcow2_header(bit: bool, extension: bool, backing: Option<&str>) -> Vec<u8> {
        let mut bytes = vec![0; 104];
        bytes[..4].copy_from_slice(b"QFI\xfb");
        bytes[4..8].copy_from_slice(&3u32.to_be_bytes());
        bytes[20..24].copy_from_slice(&16u32.to_be_bytes());
        if bit {
            bytes[72..80].copy_from_slice(&(1u64 << 2).to_be_bytes());
        }
        bytes[100..104].copy_from_slice(&104u32.to_be_bytes());
        if extension {
            let name = b"/etc/hostname";
            bytes.extend_from_slice(&0x4441_5441u32.to_be_bytes());
            bytes.extend_from_slice(&(name.len() as u32).to_be_bytes());
            bytes.extend_from_slice(name);
            bytes.resize(bytes.len().next_multiple_of(8), 0);
        }
        // The end-of-extensions marker.
        bytes.extend_from_slice(&[0; 8]);
        if let Some(backing) = backing {
            let offset = bytes.len() as u64;
            bytes[8..16].copy_from_slice(&offset.to_be_bytes());
            bytes[16..20].copy_from_slice(&(backing.len() as u32).to_be_bytes());
            bytes.extend_from_slice(backing.as_bytes());
        }
        bytes.resize(512, 0);
        bytes
    }

    // Review templates-registry F7.
    #[test]
    fn a_base_with_an_external_data_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let disk = dir.path().join(DISK_FILE);
        fs::write(&disk, qcow2_header(false, false, None)).unwrap();
        verify_base(&disk).unwrap();
        for (bit, extension) in [(true, true), (true, false), (false, true)] {
            fs::write(&disk, qcow2_header(bit, extension, None)).unwrap();
            let err = verify_base(&disk).expect_err(&format!("bit {bit}, extension {extension}"));
            assert!(format!("{err:#}").contains("external data file"), "{err:#}");
        }
    }

    // Review templates-registry F7: the same for a variant overlay whose
    // backing name is the correct one.
    #[test]
    fn a_variant_with_an_external_data_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join(DISK_FILE), qcow2_header(false, false, None)).unwrap();
        let base_sha = sha256_file(&dir.path().join(DISK_FILE)).unwrap();
        let overlay = dir.path().join(variant_disk_rel("standard"));
        fs::create_dir_all(overlay.parent().unwrap()).unwrap();
        let staged = |bit: bool, extension: bool| {
            fs::write(
                &overlay,
                qcow2_header(bit, extension, Some(VARIANT_BACKING)),
            )
            .unwrap();
            let mut variant = variant_meta("standard", true, &base_sha);
            variant.sha256 = sha256_file(&overlay).unwrap();
            let mut m = meta("x86_64", "win", "1");
            m.variants = vec![variant];
            verify_variants(dir.path(), &m, Some(&base_sha))
        };
        staged(false, false).unwrap();
        for (bit, extension) in [(true, true), (true, false), (false, true)] {
            let err =
                staged(bit, extension).expect_err(&format!("bit {bit}, extension {extension}"));
            assert!(format!("{err:#}").contains("external data file"), "{err:#}");
        }
    }

    #[test]
    fn untrusted_base_refuses_backing_and_malformed_fields() {
        let dir = tempfile::tempdir().unwrap();
        let disk = dir.path().join(DISK_FILE);
        let header = |offset: u64, size: u32| {
            let mut bytes = vec![0; 120];
            bytes[..4].copy_from_slice(b"QFI\xfb");
            bytes[4..8].copy_from_slice(&3u32.to_be_bytes());
            bytes[8..16].copy_from_slice(&offset.to_be_bytes());
            bytes[16..20].copy_from_slice(&size.to_be_bytes());
            bytes
        };
        fs::write(&disk, header(0, 0)).unwrap();
        verify_base(&disk).unwrap();
        for (offset, size) in [
            (104, 4),
            (0, 4),
            (104, 0),
            (1, 2),
            (119, 2),
            (u64::MAX, 2),
            (104, 1024),
        ] {
            fs::write(&disk, header(offset, size)).unwrap();
            assert!(verify_base(&disk).is_err(), "{offset}/{size}");
        }
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&disk, &link).unwrap();
        assert!(verify_base(&link).is_err());
        assert!(verify_base(dir.path()).is_err());
    }

    #[test]
    fn trust_checks_cover_variant_names_and_scripts() {
        let mut m = meta("x86_64", "base", "1");
        let mut v = variant_meta("desktop", true, "00");
        v.first_boot_script = Some("fn main(lab) {}".into());
        m.variants.push(v);
        assert!(super::super::trust::scripts(&m, false).is_err());
        super::super::trust::scripts(&m, true).unwrap();
        assert_eq!(
            super::super::trust::script_paths(&m),
            ["template.wcl:variant/desktop/first_boot_script"]
        );
        m.variants[0].name = "../../escape".into();
        assert!(super::super::trust::names(&m).is_err());
        let (_tmp, store) = new_store();
        assert!(install(&store, &m, b"disk").is_err());
    }

    #[test]
    fn archive_script_trust_requires_explicit_consent() {
        let tmp = tempfile::tempdir().unwrap();
        let staged = tmp.path().join("staged");
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join(DISK_FILE), b"raw").unwrap();
        let mut m = meta("x86_64", "test", "1");
        m.first_boot_script = Some("fn main(lab) {}".into());
        m.sha256 = Some(sha256_file(&staged.join(DISK_FILE)).unwrap());
        m.write_to(&staged.join(META_FILE)).unwrap();
        let archive = tmp.path().join("scripts.tar.zst");
        repack(&archive, &staged, &[META_FILE, DISK_FILE]);
        let (_tmp, store) = new_store();
        assert!(store.import(&archive, false).is_err());
        assert!(store.list().unwrap().is_empty());
        let imported = store
            .import_trusting_scripts(&archive, false, true)
            .unwrap();
        assert_eq!(imported.first_boot_script, m.first_boot_script);
        assert_eq!(
            super::super::trust::script_paths(&imported),
            ["template.wcl:first_boot_script"]
        );
    }

    #[test]
    fn import_requires_digest_and_refuses_scripts_and_path_names() {
        let tmp = tempfile::tempdir().unwrap();
        let staged = tmp.path().join("staged");
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join(DISK_FILE), b"raw").unwrap();
        for case in 0..6 {
            let mut m = meta("x86_64", "test", "1");
            m.sha256 = Some(sha256_file(&staged.join(DISK_FILE)).unwrap());
            match case {
                0 => m.sha256 = None,
                1 => m.first_boot_script = Some("fn main(lab) {}".into()),
                2 => m.name = "../escape".into(),
                3 => m.arch = "/tmp".into(),
                4 => m.version = "a..b".into(),
                _ => m.name = "a".repeat(129),
            }
            m.write_to(&staged.join(META_FILE)).unwrap();
            let archive = tmp.path().join("bad.tar.zst");
            repack(&archive, &staged, &[META_FILE, DISK_FILE]);
            let (_tmp, victim) = new_store();
            assert!(victim.import(&archive, false).is_err(), "case {case}");
            assert!(victim.list().unwrap().is_empty());
        }
    }

    #[test]
    fn archive_limits_apply_before_creating_files() {
        for (name, limit) in [(META_FILE, MAX_META_BYTES), (DISK_FILE, MAX_ENTRY_BYTES)] {
            let mut header = tar::Header::new_gnu();
            header.set_path(name).unwrap();
            header.set_size(limit + 1);
            header.set_cksum();
            let dest = tempfile::tempdir().unwrap();
            let err = unpack_template(&header.as_bytes()[..], dest.path()).unwrap_err();
            assert!(err.to_string().contains("entry limit"), "{err:#}");
            assert!(!dest.path().join(name).exists());
        }
    }

    #[test]
    fn archive_budgets_cover_multiple_files_and_tar_framing() {
        let mut tar = tar::Builder::new(Vec::new());
        for name in [META_FILE, DISK_FILE] {
            let mut header = tar::Header::new_gnu();
            header.set_size(4);
            header.set_mode(0o644);
            header.set_cksum();
            tar.append_data(&mut header, name, &b"data"[..]).unwrap();
        }
        let bytes = tar.into_inner().unwrap();
        let dest = tempfile::tempdir().unwrap();
        let err = unpack_bounded(&bytes[..], dest.path(), 7, MAX_TAR_OVERHEAD).unwrap_err();
        assert!(err.to_string().contains("total size limit"), "{err:#}");
        assert!(!dest.path().join(DISK_FILE).exists());

        let dest = tempfile::tempdir().unwrap();
        let err = unpack_bounded(&bytes[..], dest.path(), 8, 512).unwrap_err();
        assert!(format!("{err:#}").contains("overhead limit"), "{err:#}");
        let dest = tempfile::tempdir().unwrap();
        unpack_bounded(&bytes[..], dest.path(), 8, MAX_TAR_OVERHEAD).unwrap();
    }

    #[test]
    fn invalid_import_can_finish_while_the_store_is_locked() {
        let (tmp, store) = new_store();
        let archive = tmp.path().join("invalid.tar.zst");
        fs::write(&archive, b"invalid").unwrap();
        let lock = store.lock().unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            tx.send(store.import(&archive, false).is_err()).unwrap();
        });
        let result = rx.recv_timeout(std::time::Duration::from_secs(5));
        drop(lock);
        worker.join().unwrap();
        assert_eq!(result, Ok(true));
    }

    #[test]
    fn archive_filter_refuses_links_extra_files_and_duplicates() {
        for kind in [
            tar::EntryType::Symlink,
            tar::EntryType::Link,
            tar::EntryType::Fifo,
            tar::EntryType::Char,
            tar::EntryType::Block,
            tar::EntryType::Continuous,
            tar::EntryType::new(b'Z'),
            tar::EntryType::Regular,
        ] {
            let mut bytes = Vec::new();
            {
                let mut tar = tar::Builder::new(&mut bytes);
                let mut header = tar::Header::new_gnu();
                header.set_size(0);
                header.set_mode(0o644);
                header.set_entry_type(kind);
                header.set_link_name("/etc/passwd").unwrap();
                header.set_cksum();
                tar.append_data(
                    &mut header,
                    if kind.is_file() {
                        "unexpected"
                    } else {
                        DISK_FILE
                    },
                    &[][..],
                )
                .unwrap();
            }
            let dest = tempfile::tempdir().unwrap();
            assert!(unpack_template(&bytes[..], dest.path()).is_err());
        }
        let mut bytes = Vec::new();
        {
            let mut tar = tar::Builder::new(&mut bytes);
            for _ in 0..2 {
                let mut h = tar::Header::new_gnu();
                h.set_size(0);
                h.set_mode(0o644);
                h.set_cksum();
                tar.append_data(&mut h, DISK_FILE, &[][..]).unwrap();
            }
        }
        let dest = tempfile::tempdir().unwrap();
        assert!(unpack_template(&bytes[..], dest.path()).is_err());
    }

    #[test]
    fn list_skips_lock_and_staging_entries() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "t", "1"), b"x").unwrap();
        // lock file already exists from install; add a stray staging dir
        fs::create_dir_all(store.root().join(".staging-deadbeef")).unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "t");
    }

    #[test]
    fn list_skips_corrupt_metadata() {
        let (_tmp, store) = new_store();
        install(&store, &meta("x86_64", "good", "1"), b"x").unwrap();
        let bad = store.root().join("x86_64/bad/1");
        fs::create_dir_all(&bad).unwrap();
        fs::write(bad.join(META_FILE), "garbage {{{").unwrap();
        fs::write(bad.join(DISK_FILE), b"y").unwrap();
        let listed = store.list().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "good");
    }

    #[test]
    fn concurrent_mutations_serialise() {
        // Two threads install different versions through the same lock;
        // both must land intact.
        let (_tmp, store) = new_store();
        fs::create_dir_all(store.root()).unwrap();
        let s1 = store.clone();
        let s2 = store.clone();
        let m1 = meta("x86_64", "t", "1");
        let m2 = meta("x86_64", "t", "2");
        let t1 = std::thread::spawn(move || install(&s1, &m1, b"one").unwrap());
        let t2 = std::thread::spawn(move || install(&s2, &m2, b"two").unwrap());
        t1.join().unwrap();
        t2.join().unwrap();
        assert_eq!(store.list().unwrap().len(), 2);
    }

    /// Write `entries` (name, bytes) into a `tar.zst` the way an export does.
    fn repack(out: &Path, from: &Path, entries: &[&str]) {
        let file = File::create(out).unwrap();
        let mut tar = tar::Builder::new(zstd::Encoder::new(file, 0).unwrap());
        for e in entries {
            tar.append_path_with_name(from.join(e), e).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    fn unpack(archive: &Path, to: &Path) {
        let decoder = zstd::Decoder::new(File::open(archive).unwrap()).unwrap();
        tar::Archive::new(decoder).unpack(to).unwrap();
    }

    /// Give `variant_store`'s overlays real digests, so an import can check
    /// them.
    fn record_variant_digests(store: &TemplateStore) {
        let dir = store.version_dir("x86_64", "win", "1");
        let mut m = TemplateMeta::read_from(&dir.join(META_FILE)).unwrap();
        // Archive transport cannot authenticate a script publisher.
        m.first_boot_script = None;
        for v in &mut m.variants {
            v.first_boot_script = None;
            v.sha256 = sha256_file(&dir.join(variant_disk_rel(&v.name))).unwrap();
        }
        m.write_to(&dir.join(META_FILE)).unwrap();
    }

    on_both_tools!(export_import_round_trip_with_variants);
    /// An export carries `variants/` and the full `template.wcl`; an import
    /// restores both, every overlay still backed on `../../disk.qcow2`.
    fn export_import_round_trip_with_variants() {
        let (tmp, store) = variant_store();
        record_variant_digests(&store);
        let archive = tmp.path().join("win.tar.zst");
        store.export("x86_64", "win", Some("1"), &archive).unwrap();

        let listing = tmp.path().join("listing");
        unpack(&archive, &listing);
        for f in [
            "template.wcl",
            "disk.qcow2",
            "variants/standard/disk.qcow2",
            "variants/extra/disk.qcow2",
        ] {
            assert!(listing.join(f).is_file(), "{f} missing from the export");
        }

        let (_tmp2, other) = new_store();
        let imported = other.import(&archive, false).unwrap();
        let original = store.resolve_version("x86_64", "win", Some("1")).unwrap();
        assert_eq!(imported, original.meta);
        let back = other.resolve_version("x86_64", "win", Some("1")).unwrap();
        assert_eq!(back.meta, original.meta);
        for v in ["standard", "extra"] {
            let disk = back.variant_disk(v);
            assert_eq!(
                fs::read(&disk).unwrap(),
                fs::read(original.variant_disk(v)).unwrap()
            );
            assert_eq!(
                qcow2_backing_file(&disk).unwrap().as_deref(),
                Some(VARIANT_BACKING)
            );
            let info = image_info(&disk);
            assert_eq!(
                info.backing_file.as_deref(),
                Some(Path::new(VARIANT_BACKING))
            );
        }
        let r = other
            .resolve(
                "x86_64",
                "win",
                Some("1"),
                Some(&named("extra")),
                Purpose::Lab,
            )
            .unwrap();
        assert_eq!(r.meta.memory, Some(8 << 30));
    }

    on_both_tools!(import_refuses_a_tampered_variant);
    /// An import refuses a variant whose overlay is not the one its block
    /// names, one built on another base, and one whose overlay is missing —
    /// and installs nothing.
    fn import_refuses_a_tampered_variant() {
        let (tmp, store) = variant_store();
        record_variant_digests(&store);
        let archive = tmp.path().join("win.tar.zst");
        store.export("x86_64", "win", Some("1"), &archive).unwrap();
        let entries = [
            "template.wcl",
            "disk.qcow2",
            "variants/standard/disk.qcow2",
            "variants/extra/disk.qcow2",
        ];

        let refused = |name: &str, tamper: &dyn Fn(&Path), want: &str| {
            let dir = tmp.path().join(name);
            unpack(&archive, &dir);
            tamper(&dir);
            let bad = tmp.path().join(format!("{name}.tar.zst"));
            let present: Vec<&str> = entries
                .iter()
                .copied()
                .filter(|e| dir.join(e).is_file())
                .collect();
            repack(&bad, &dir, &present);
            let (_t, other) = new_store();
            let err = format!("{:#}", other.import(&bad, false).unwrap_err());
            assert!(err.contains(want), "{name}: {err}");
            assert!(other.list().unwrap().is_empty(), "{name}: installed anyway");
        };

        refused(
            "overlay",
            &|dir| {
                let disk = dir.join("variants/extra/disk.qcow2");
                let mut bytes = fs::read(&disk).unwrap();
                bytes.push(0);
                fs::write(&disk, bytes).unwrap();
            },
            "variant `extra`",
        );
        refused(
            "base",
            &|dir| {
                let mut m = TemplateMeta::read_from(&dir.join(META_FILE)).unwrap();
                m.variants[0].base_sha256 = "00".repeat(32);
                m.write_to(&dir.join(META_FILE)).unwrap();
            },
            "built on base",
        );
        refused(
            "missing",
            &|dir| fs::remove_file(dir.join("variants/standard/disk.qcow2")).unwrap(),
            "has no variants/standard/disk.qcow2",
        );
    }
}
