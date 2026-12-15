//! The **sync ledger**: what the two sides last agreed on (PRD §19.6).
//!
//! One record per relative path, carrying a content digest plus **each side's
//! own** `(size, mtime)` as a change-detector. Four properties, each of which
//! is load-bearing rather than a design preference:
//!
//! - **Host-side only.** A guest-held copy is exactly the surviving guest-side
//!   state ADR-0014 retired the workspace disk to eliminate, and it can
//!   disagree with the host's.
//! - **Never compare a host mtime to a guest mtime.** Each side's mtime is
//!   compared only against its own recorded value — which is why [`Side`]
//!   exists twice in an [`Agreed`] rather than once. A restored guest resumes
//!   with a clock *behind* the host, so every file it holds would look older,
//!   and that disqualifies `newest-wins` outright, before taste enters.
//! - **Digest is the truth; `(size, mtime)` is a pre-filter.** A same-size
//!   in-place write is exactly the case the share transports were caught
//!   missing, so [`Side::unchanged`] may only ever *skip* a digest, never
//!   decide a disagreement.
//! - **A missing ledger is not a decision.** Loading one that is absent gives
//!   an empty ledger, and [`plan`](super::plan) adopts matching digests as
//!   agreed and sends differing paths down the ordinary conflict path. "No
//!   ledger means blind host→guest seed" is the version that eats a
//!   developer's work the one time they deleted `.vmlab/` to fix something
//!   else.
//!
//! It lives in the lab's `.vmlab/`, per (machine, workspace), so `destroy`
//! wipes it: the guest tree is gone and there is nothing left to have agreed
//! with.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use vmlab_agent_proto::watch::EntryKind;

/// On-disk format version. A ledger written by a different one is discarded
/// rather than guessed at — an empty ledger is a case this design already
/// handles safely, where a misread one is not.
const VERSION: u32 = 1;

/// What the ledger can hold agreement about. Deliberately narrower than the
/// wire's [`EntryKind`]: **special files never enter the ledger** (§19.6), so
/// they cannot produce a phantom conflict, and the type says so rather than a
/// comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    File,
    Dir,
    /// Synced verbatim and never followed. Its digest is of the **target
    /// string**, which is content like any other and is never translated
    /// across the seam.
    Symlink,
}

impl Kind {
    /// The ledger's reading of a wire kind. `None` for a socket, FIFO, device
    /// node or non-symlink reparse point — skipped loudly, never recorded.
    pub fn of(kind: EntryKind) -> Option<Kind> {
        match kind {
            EntryKind::File => Some(Kind::File),
            EntryKind::Dir => Some(Kind::Dir),
            EntryKind::Symlink => Some(Kind::Symlink),
            EntryKind::Other => None,
        }
    }
}

/// One side's own change-detector for one path. Compared **only** against the
/// same side's current state; the two sides' clocks are not comparable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Side {
    pub size: u64,
    pub mtime_ns: i64,
}

impl Side {
    pub fn new(size: u64, mtime_ns: i64) -> Side {
        Side { size, mtime_ns }
    }

    /// This side looks untouched since the agreement.
    ///
    /// A **pre-filter, not a verdict**: `true` licenses skipping the digest,
    /// and `false` only means "go and hash it". Nothing may conclude a
    /// disagreement from this, because a same-size in-place write compares
    /// equal on both fields.
    pub fn unchanged(self, size: u64, mtime_ns: i64) -> bool {
        self.size == size && self.mtime_ns == mtime_ns
    }
}

/// Which side still holds a directory the other side deleted — see
/// [`Ledger::left_standing`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Keeper {
    Host,
    Guest,
}

/// One path's agreement.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Agreed {
    pub kind: Kind,
    /// SHA-256 of the content both sides held — of the target string for a
    /// symlink, and empty for a directory, which has no content to agree on.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub digest: String,
    pub host: Side,
    pub guest: Side,
}

/// Guest work a stopped workspace still owes the host: what the last pass
/// before the stop could not carry, or the fact that no last pass ran.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOwed {
    /// Why work is owed or could be, in whole sentences.
    pub why: String,
    /// The paths the last report named as not carried.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub paths: Vec<String>,
}

/// What one stopped machine's ledger says the guest still holds, read with no
/// daemon and no declaration: the question `destroy` asks before `.vmlab/`
/// goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoppedWork {
    pub machine: String,
    pub halted: Vec<String>,
    pub left_owed: Option<LeftOwed>,
}

/// Every evidence of guest work in the ledgers under `lab_local`, by machine.
///
/// The roots a ledger is about are not checked, because the caller has no
/// declaration to check them against. A ledger about another workspace is
/// still about this machine's guest tree.
pub fn stopped_work(lab_local: &Path) -> Vec<StoppedWork> {
    let Ok(dir) = std::fs::read_dir(lab_local.join("workspace")) else {
        return Vec::new();
    };
    let mut found: Vec<StoppedWork> = dir
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let machine = path
                .file_name()?
                .to_str()?
                .strip_suffix(".json")?
                .to_string();
            let ledger: Ledger = serde_json::from_slice(&std::fs::read(&path).ok()?).ok()?;
            // A rewound tree is carried back from the host, so it holds
            // nothing the host lacks.
            (!ledger.reseed_owed && (!ledger.halted.is_empty() || ledger.left_owed.is_some()))
                .then_some(StoppedWork {
                    machine,
                    halted: ledger.halted,
                    left_owed: ledger.left_owed,
                })
        })
        .collect();
    found.sort_by(|a, b| a.machine.cmp(&b.machine));
    found
}

/// Every agreement for one (machine, workspace).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    version: u32,
    /// The two roots this ledger is *about*. A `@dev(workspace = …)` edit
    /// points the machine at a different tree, whose paths have never been
    /// agreed with anything. Pending work must finish under the old roots.
    host_root: String,
    guest_root: String,
    /// The ignore rules' own digest (§19.6). They live *in* the tree and are
    /// developer-owned, so they change under the syncer; carrying their
    /// digest is what lets a later halt say *these conflict because you just
    /// changed the rules*.
    #[serde(default)]
    pub ignore_digest: String,
    /// The **prune list** last computed from those rules (§19.6) — the
    /// directory prefixes the guest registers no watcher under.
    ///
    /// Remembered rather than recomputed on demand because of an ordering
    /// fact: it has to be known *before* the watch opens, and the walk that
    /// computes it happens inside a pass. Without it a restart would open the
    /// watch on nothing and register a dependency tree it already knows to
    /// skip — on Linux, one watch descriptor per directory of it.
    #[serde(default)]
    pub prune: Vec<String>,
    /// A snapshot restore has rewound the guest under this ledger, and the
    /// next syncer owes the **bracket's re-seed** before it reconciles
    /// anything (§19.6).
    ///
    /// **Durable, because a restore does not need a running machine.**
    /// `vmlab snapshot restore` on a stopped dev machine leaves nothing in
    /// memory to remember by, and the next `up` would start a syncer that
    /// stat-walks a rewound tree — reading five hundred rolled-back files as
    /// guest-side edits and carrying them onto the canonical copy, which is
    /// the one thing this whole bracket exists to prevent. It rides the ledger
    /// because the ledger is already the per-(machine, workspace) record in
    /// the lab's `.vmlab/`, so `destroy` forgets it with everything else there
    /// — correctly, since there is no guest tree left to re-converge.
    ///
    /// It is cleared by the re-seed completing, never by anything else: a
    /// failed one leaves it standing, and so does a crash between the two.
    #[serde(default)]
    pub reseed_owed: bool,
    /// What the last completed pass halted on, if it halted (§19.6).
    ///
    /// Durable for the same reason and the mirror case: a restore refuses
    /// while a halt stands, and a developer who stopped the machine before
    /// restoring it must not lose that refusal along with the syncer that was
    /// holding it.
    #[serde(default)]
    pub halted: Vec<String>,
    /// What the syncer's stop left owed, if it left anything (§19.6).
    ///
    /// Written by the stop itself, after the loop has ended: a `down` takes a
    /// last pass, and guest work that pass could not carry is known only to
    /// the syncer that goes away. Without this record an offline restore or a
    /// `destroy` would discard that work with no refusal. A running syncer
    /// does not keep it: its own report is the answer while it runs, so the
    /// loop drops the record once a pass completes, and a rewind drops it
    /// with the guest work it was about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left_owed: Option<LeftOwed>,
    /// Agreements no later look at the guest has borne out (§19.6, #190).
    ///
    /// An apply is verified before it is recorded, but what it verifies is
    /// what the guest *answered*, and a guest answers from its cache: a
    /// machine stopped hard a moment later can come back without the file.
    /// So every agreement starts here, and leaves when a walk that follows a
    /// **break in the watch** — a new syncer, a reopened channel — finds the
    /// guest still holding the path. A path still here that such a walk finds
    /// missing was most likely never durably there, so it is **copied again**
    /// rather than read as a guest-side delete.
    ///
    /// A ledger written before this field existed has none, which reads as
    /// "everything was borne out" — the side that asks rather than re-copies.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub unconfirmed: BTreeSet<String>,
    /// Paths whose guest copy went missing **with nothing watching**, and
    /// whose removal from the canonical copy is therefore withheld until a
    /// developer answers for it (§19.6, #190).
    ///
    /// Durable, and per path, because the break that made the absence
    /// unwitnessed is over by the next pass: without this the pass after the
    /// halt would see an agreed path the guest no longer holds and delete the
    /// host's copy after all.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub withheld: BTreeSet<String>,
    /// Directories one side deleted and the other could not: it still holds
    /// content the rules leave to it alone (§19.6). The value is the side that
    /// kept the directory.
    ///
    /// There is no agreement at such a path, and without this record the next
    /// pass would read the directory as *created* on the side that kept it and
    /// make it again on the side that deleted it. With it, the directory stays
    /// where it is and is made nowhere, until something synced has to land
    /// under it, the keeping side drops it too, or both sides hold it again.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub left_standing: BTreeMap<String, Keeper>,
    /// Keyed by `/`-separated path relative to the workspace root.
    pub entries: BTreeMap<String, Agreed>,
}

impl Ledger {
    /// An empty ledger for one workspace — what a first run, and a wiped
    /// `.vmlab/`, both start from.
    pub fn new(host_root: &Path, guest_root: &str) -> Ledger {
        Ledger {
            version: VERSION,
            host_root: host_root.display().to_string(),
            guest_root: guest_root.to_string(),
            ignore_digest: String::new(),
            prune: Vec::new(),
            reseed_owed: false,
            halted: Vec::new(),
            left_owed: None,
            unconfirmed: BTreeSet::new(),
            withheld: BTreeSet::new(),
            left_standing: BTreeMap::new(),
            entries: BTreeMap::new(),
        }
    }

    /// Record that both sides hold `agreed` at `path`, as an agreement nothing
    /// has borne out yet — see [`unconfirmed`](Ledger::unconfirmed).
    pub fn agree(&mut self, path: &str, agreed: Agreed) {
        self.entries.insert(path.to_string(), agreed);
        self.unconfirmed.insert(path.to_string());
        self.left_standing.remove(path);
    }

    /// Drop the agreement at `path`, and everything that was said about it.
    pub fn forget(&mut self, path: &str) {
        self.entries.remove(path);
        self.unconfirmed.remove(path);
        self.left_standing.remove(path);
    }

    /// Record that a removal of the directory at `path` could not land on
    /// `keeper`'s side, so there is no agreement there and none is owed.
    pub fn leave_standing(&mut self, path: &str, keeper: Keeper) {
        self.forget(path);
        self.left_standing.insert(path.to_string(), keeper);
    }

    /// A ledger about no workspace at all — what a machine that declares none
    /// has to say about one.
    ///
    /// It exists so a caller asking a ledger a question can ask the same
    /// question of every machine and get an empty answer for the ones with
    /// nothing to answer with, rather than branching first.
    pub fn about_nothing() -> Ledger {
        Ledger::new(Path::new(""), "")
    }

    /// Note on the ledger **as it stands on disk** that the guest has been
    /// rewound, so the next syncer owes a re-seed (§19.6).
    ///
    /// The one write a snapshot restore makes with no syncer to ask. An absent
    /// or unreadable ledger is not a problem to solve here: it loads empty,
    /// gains the flag, and the re-seed it forces seeds the whole tree from the
    /// canonical copy — which is the right answer for a workspace nothing has
    /// ever agreed about.
    pub fn mark_rewound(path: &Path, host_root: &Path, guest_root: &str) -> Result<()> {
        let mut ledger = Ledger::for_workspace(path, host_root, guest_root)?;
        ledger.reseed_owed = true;
        // The rewind discards the guest work a stop left owed.
        ledger.left_owed = None;
        ledger.save(path)
    }

    /// Write on the ledger **as it stands on disk** what a stop left owed,
    /// or that it left nothing (§19.6).
    ///
    /// Only with the syncer's loop ended: a running loop saves the ledger
    /// whole from memory and would erase the record.
    pub fn note_stop(
        path: &Path,
        host_root: &Path,
        guest_root: &str,
        left: Option<LeftOwed>,
    ) -> Result<()> {
        let mut ledger = Ledger::for_workspace(path, host_root, guest_root)?;
        if ledger.left_owed == left {
            return Ok(());
        }
        ledger.left_owed = left;
        ledger.save(path)
    }

    /// Where one machine's ledger lives under the lab's `.vmlab/`. `destroy`
    /// removes that directory wholesale, which is the whole of the ledger's
    /// lifecycle.
    pub fn path(lab_local: &Path, machine: &str) -> PathBuf {
        lab_local.join("workspace").join(format!("{machine}.json"))
    }

    /// Offline checks need the machine's outstanding work even if the
    /// declaration now names a different workspace.
    pub fn recorded(path: &Path) -> Option<Ledger> {
        let bytes = std::fs::read(path).ok()?;
        match serde_json::from_slice::<Ledger>(&bytes) {
            Ok(ledger) => (ledger.version == VERSION).then_some(ledger),
            Err(e) => {
                tracing::warn!("workspace ledger {} is unreadable: {e}", path.display());
                None
            }
        }
    }

    /// Start fresh on ledger loss or a clean root change. Never replay a
    /// rewind or resolve a halt against paths in a different tree.
    pub fn for_workspace(path: &Path, host_root: &Path, guest_root: &str) -> Result<Ledger> {
        let fresh = Ledger::new(host_root, guest_root);
        let Some(ledger) = Self::recorded(path) else {
            return Ok(fresh);
        };
        if ledger.host_root == fresh.host_root && ledger.guest_root == fresh.guest_root {
            return Ok(ledger);
        }
        if ledger.reseed_owed || !ledger.halted.is_empty() || ledger.left_owed.is_some() {
            anyhow::bail!(
                "workspace roots changed with sync work pending in {}. Restore workspace {:?} \
                 and workspace_guest {:?} and finish syncing before changing roots",
                path.display(),
                ledger.host_root,
                ledger.guest_root,
            );
        }
        Ok(fresh)
    }

    #[cfg(test)]
    pub fn load(path: &Path, host_root: &Path, guest_root: &str) -> Ledger {
        Self::for_workspace(path, host_root, guest_root).unwrap()
    }

    /// The host root the ledger at `path` records, where this version can
    /// read it and it is about `guest_root`.
    ///
    /// For the one caller that cannot name the host root itself: a snapshot
    /// restore while the host workspace directory is away, where the canonical
    /// path [`Self::for_workspace`] compares against cannot be resolved.
    pub fn recorded_host_root(path: &Path, guest_root: &str) -> Option<PathBuf> {
        let ledger = Self::recorded(path)?;
        (ledger.guest_root == guest_root).then(|| PathBuf::from(ledger.host_root))
    }

    /// Carry a ledger to a lab that moved to another root (`vmlab lab move`):
    /// a `host_root` under `from` becomes the same relative path under `to`.
    ///
    /// The guest tree it agreed with moved too — it is on the clone — so the
    /// agreements still describe it. Left as it was, the next load would find
    /// a ledger about another workspace and discard it, and every path the
    /// new checkout holds differently would go down the conflict path instead
    /// of being read as the host-side change it is. A `host_root` outside
    /// `from`, or a ledger this version cannot read, is left alone: the load
    /// already handles that safely. Returns whether it rewrote anything.
    pub fn rebase(path: &Path, from: &Path, to: &Path) -> Result<bool> {
        let bytes = std::fs::read(path).with_context(|| format!("reading {}", path.display()))?;
        let Ok(mut ledger) = serde_json::from_slice::<Ledger>(&bytes) else {
            return Ok(false);
        };
        let Ok(rel) = Path::new(&ledger.host_root).strip_prefix(from) else {
            return Ok(false);
        };
        if ledger.version != VERSION {
            return Ok(false);
        }
        let moved = to.join(rel);
        // The daemon compares against the canonical workspace path.
        let moved = moved.canonicalize().unwrap_or(moved);
        ledger.host_root = moved.display().to_string();
        ledger.save(path)?;
        Ok(true)
    }

    /// Flush the contents before replacement and the new name afterwards.
    pub fn save(&self, path: &Path) -> Result<()> {
        self.save_with_sync(path, File::sync_all)
    }

    fn save_with_sync(
        &self,
        path: &Path,
        sync: impl Fn(&File) -> std::io::Result<()>,
    ) -> Result<()> {
        let dir = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("{} has no parent directory", path.display()))?;
        let dir = if dir.as_os_str().is_empty() {
            Path::new(".")
        } else {
            dir
        };
        ensure_directory(dir)?;
        let mut temp = tempfile::NamedTempFile::new_in(dir)
            .with_context(|| format!("creating temporary ledger in {}", dir.display()))?;
        temp.write_all(&serde_json::to_vec_pretty(self)?)
            .with_context(|| format!("writing {}", path.display()))?;
        sync(temp.as_file()).with_context(|| format!("flushing {}", path.display()))?;
        temp.persist(path)
            .with_context(|| format!("replacing {}", path.display()))?;
        File::open(dir)
            .and_then(|file| sync(&file))
            .with_context(|| format!("flushing {}", dir.display()))
    }
}

/// A first save must also persist the workspace directory's own name.
fn ensure_directory(dir: &Path) -> Result<()> {
    if dir.is_dir() {
        return Ok(());
    }
    let parent = dir
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    ensure_directory(parent)?;
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    File::open(parent)
        .and_then(|file| file.sync_all())
        .with_context(|| format!("flushing {}", parent.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ledger_sync_failures_bracket_the_rename() {
        let dir = tempfile::tempdir().unwrap();
        let path = Ledger::path(dir.path(), "dev01");
        let host = Path::new("/host/src");
        let mut ledger = Ledger::new(host, "/src");
        ledger.halted = vec!["a.rs".into()];
        ledger.save(&path).unwrap();
        ledger.halted.clear();
        ledger.reseed_owed = true;

        let fail = || Err(std::io::Error::other("sync failed"));
        let result = ledger.save_with_sync(&path, |file| {
            assert!(file.metadata()?.is_file());
            fail()
        });
        assert!(result.is_err());
        assert_eq!(Ledger::load(&path, host, "/src").halted, ["a.rs"]);

        let result = ledger.save_with_sync(&path, |file| {
            if file.metadata()?.is_dir() {
                assert!(Ledger::load(&path, host, "/src").reseed_owed);
                return fail();
            }
            file.sync_all()
        });
        assert!(result.is_err());
        assert!(Ledger::load(&path, host, "/src").reseed_owed);
    }

    /// Review dev-machines F5 (card 695): a destroy with no daemon reads the
    /// ledgers alone. A halt and a stop record are guest work; a clean ledger
    /// and one that owes a re-seed are not.
    #[test]
    fn stopped_work_names_the_machines_whose_ledgers_record_guest_work() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = |machine: &str, edit: fn(&mut Ledger)| {
            let mut ledger = Ledger::new(Path::new("/host/src"), "/src");
            edit(&mut ledger);
            ledger.save(&Ledger::path(dir.path(), machine)).unwrap();
        };
        ledger("clean", |_| {});
        ledger("halted", |l| l.halted = vec!["a.rs".into()]);
        ledger("owed", |l| {
            l.left_owed = Some(LeftOwed {
                why: "It is not running now".into(),
                paths: vec!["b.rs".into()],
            })
        });
        ledger("rewound", |l| {
            l.halted = vec!["c.rs".into()];
            l.reseed_owed = true;
        });

        let found = stopped_work(dir.path());
        let machines: Vec<&str> = found.iter().map(|w| w.machine.as_str()).collect();
        assert_eq!(machines, ["halted", "owed"]);
        assert_eq!(found[0].halted, ["a.rs"]);
        assert_eq!(found[1].left_owed.as_ref().unwrap().paths, ["b.rs"]);
        assert!(stopped_work(&dir.path().join("absent")).is_empty());
    }

    /// The stop record survives a save and a load, is dropped by a rewind,
    /// and a ledger written before the field existed reads as none.
    #[test]
    fn the_stop_record_rides_the_ledger_until_a_rewind() {
        let dir = tempfile::tempdir().unwrap();
        let path = Ledger::path(dir.path(), "dev01");
        let host = Path::new("/host/src");
        Ledger::new(host, "/src").save(&path).unwrap();
        assert_eq!(Ledger::load(&path, host, "/src").left_owed, None);

        let left = LeftOwed {
            why: "It is not running now".into(),
            paths: vec!["new.rs".into()],
        };
        Ledger::note_stop(&path, host, "/src", Some(left.clone())).unwrap();
        assert_eq!(Ledger::load(&path, host, "/src").left_owed, Some(left));

        Ledger::mark_rewound(&path, host, "/src").unwrap();
        let rewound = Ledger::load(&path, host, "/src");
        assert!(rewound.reseed_owed);
        assert_eq!(rewound.left_owed, None);
    }

    fn agreed() -> Agreed {
        Agreed {
            kind: Kind::File,
            digest: "ab".repeat(32),
            host: Side::new(12, 1_700_000_000_000_000_000),
            guest: Side::new(12, 1_600_000_000_000_000_000),
        }
    }

    fn saved(dir: &Path) -> (PathBuf, Ledger) {
        let path = Ledger::path(dir, "dev01");
        let mut ledger = Ledger::new(Path::new("/lab/src"), "/src");
        ledger.entries.insert("src/main.rs".into(), agreed());
        ledger.save(&path).unwrap();
        (path, ledger)
    }

    #[test]
    fn a_ledger_round_trips_through_the_lab_local_dir() {
        let dir = tempfile::tempdir().unwrap();
        let (path, want) = saved(dir.path());
        assert_eq!(Ledger::load(&path, Path::new("/lab/src"), "/src"), want);
    }

    /// A missing ledger is not a decision — it is an empty one, which the
    /// reconciliation resolves by inspecting the guest.
    #[test]
    fn a_missing_ledger_loads_empty() {
        let dir = tempfile::tempdir().unwrap();
        let ledger = Ledger::load(
            &Ledger::path(dir.path(), "never-synced"),
            Path::new("/lab/src"),
            "/src",
        );
        assert!(ledger.entries.is_empty());
    }

    /// The two sides' own records survive separately. Folding them into one
    /// would be the newest-wins bug in storage form.
    #[test]
    fn each_side_keeps_its_own_size_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = saved(dir.path());
        let got = Ledger::load(&path, Path::new("/lab/src"), "/src");
        let entry = &got.entries["src/main.rs"];
        assert_eq!(entry.host.mtime_ns, 1_700_000_000_000_000_000);
        assert_eq!(entry.guest.mtime_ns, 1_600_000_000_000_000_000);
    }

    /// Pointing `@dev(workspace)` at another tree means nothing here was ever
    /// agreed about it.
    #[test]
    fn a_ledger_about_another_workspace_is_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let (path, _) = saved(dir.path());
        assert!(
            Ledger::load(&path, Path::new("/lab/other"), "/src")
                .entries
                .is_empty()
        );
        assert!(
            Ledger::load(&path, Path::new("/lab/src"), "C:\\src")
                .entries
                .is_empty()
        );
    }

    #[test]
    fn changed_roots_cannot_overwrite_pending_work() {
        let dir = tempfile::tempdir().unwrap();
        let (path, clean) = saved(dir.path());
        let mut halted = clean.clone();
        halted.halted.push("src/main.rs".into());
        let mut rewound = clean.clone();
        rewound.reseed_owed = true;
        let mut stopped = clean;
        stopped.left_owed = Some(LeftOwed {
            why: "forced stop".into(),
            paths: vec![],
        });
        for pending in [halted, rewound, stopped] {
            pending.save(&path).unwrap();
            let host = Path::new("/lab/src");
            assert!(Ledger::mark_rewound(&path, Path::new("/other"), "/src").is_err());
            assert!(Ledger::note_stop(&path, host, "/other", None).is_err());
            assert_eq!(Ledger::load(&path, host, "/src"), pending);
        }
    }

    /// A moved lab keeps what its guest agreed to: the ledger follows the
    /// workspace to the new root, flags and halts included.
    #[test]
    fn a_rebased_ledger_loads_under_the_new_root() {
        let dir = tempfile::tempdir().unwrap();
        let (path, mut want) = saved(dir.path());
        want.halted = vec!["src/main.rs".into()];
        want.save(&path).unwrap();

        assert!(Ledger::rebase(&path, Path::new("/lab"), Path::new("/moved")).unwrap());
        let got = Ledger::load(&path, Path::new("/moved/src"), "/src");
        assert_eq!(got.entries, want.entries);
        assert_eq!(got.halted, want.halted);
    }

    /// A workspace outside the old root is not the move's to reinterpret.
    #[test]
    fn a_ledger_outside_the_old_root_is_not_rebased() {
        let dir = tempfile::tempdir().unwrap();
        let (path, want) = saved(dir.path());
        assert!(!Ledger::rebase(&path, Path::new("/elsewhere"), Path::new("/moved")).unwrap());
        assert_eq!(Ledger::load(&path, Path::new("/lab/src"), "/src"), want);
    }

    #[test]
    fn a_corrupt_ledger_starts_over_rather_than_guessing() {
        let dir = tempfile::tempdir().unwrap();
        let path = Ledger::path(dir.path(), "dev01");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"{not json").unwrap();
        assert!(
            Ledger::load(&path, Path::new("/lab/src"), "/src")
                .entries
                .is_empty()
        );
    }

    /// The pre-filter may skip a digest and nothing more. A same-size
    /// in-place write is what the share transports were caught missing, so a
    /// changed mtime is the only thing it can notice.
    #[test]
    fn the_pre_filter_only_ever_licenses_skipping_a_digest() {
        let side = Side::new(12, 100);
        assert!(side.unchanged(12, 100));
        assert!(!side.unchanged(12, 101));
        assert!(!side.unchanged(13, 100));
    }

    /// A socket, FIFO or device node has no agreement to record, so it cannot
    /// reach the ledger to produce a phantom conflict later.
    #[test]
    fn a_special_file_has_no_ledger_kind() {
        assert_eq!(Kind::of(EntryKind::File), Some(Kind::File));
        assert_eq!(Kind::of(EntryKind::Dir), Some(Kind::Dir));
        assert_eq!(Kind::of(EntryKind::Symlink), Some(Kind::Symlink));
        assert_eq!(Kind::of(EntryKind::Other), None);
    }
}
