//! The syncer itself: the lab-daemon-owned loop that keeps one machine's
//! workspace in step (PRD §19.6, ADR-0014).
//!
//! **Lab-daemon-owned, not client-owned.** It is started by `up` and lives
//! until the machine stops; the `vmlab` process that asked for the `up` can
//! exit and the workspace keeps syncing, because a developer's source tree
//! must not depend on a terminal staying open.
//!
//! **It starts after provisioning, not at machine-ready** — the syncer writes
//! as the machine's **default login** (§19.2), the one named exception to
//! vmlab's machinery running as the agent identity, and that account does not
//! exist until provisioning creates it. Without the exception the developer
//! would own none of their own source tree.
//!
//! One pass is: walk the host, learn what the guest holds, reconcile, apply,
//! save the ledger. **The seed is simply the first pass** — an empty guest
//! tree needs no separate mechanism.
//!
//! ### How each side's changes arrive
//!
//! The host's come from vmlab's own watcher, per-path debounced. The guest's
//! come from the agent's **dirty set**, which the host drains into a pending
//! set of its own — debounced by the same rule, because an editor guest-side
//! writes a temp and renames it just as one host-side does, and reading a file
//! mid-write here writes a torn version over the *canonical* copy.
//!
//! Which question the guest is asked is the difference between the steady
//! state and the exception path, and there are exactly two:
//!
//! - the steady state **probes named paths** — the host's tree, the ledger's,
//!   and what the drain reported;
//! - a **watch discontinuity** takes the stat-walk. A discontinuity is any
//!   watch (re)open, an overflow, or a channel that died — which is the whole
//!   list, and is why there is no resync token: it would be surface with no
//!   consumer.
//!
//! **The rescan is a barrier in both directions.** Between an overflow and the
//! completed walk the host does not know the guest moved, so propagating
//! host→guest in the meantime would see *host changed, guest unchanged* and
//! overwrite guest work silently, through the ledger, with no conflict ever
//! raised. It is a **deferral** rather than a halt: no developer action, no
//! resolution, and it clears itself.
//!
//! A **fresh file session per pass** is deliberate. It costs one round trip
//! per debounce window and it makes §19.6's resume rule structural rather than
//! remembered: there is no transfer state to resume *from*, so a dropped
//! channel can only be answered by re-transferring, and an agent restart is
//! answered by the next pass's walk. The **watch** is the opposite: it outlives
//! every pass, because closing it between them would guarantee a stat-walk on
//! the next one, which is the cost the dirty set exists to avoid.
//!
//! Everything this loop declines to do, it says out loud. A path skipped, a
//! file the size guard refused, a conflict, a rescan it is waiting on: each
//! reaches the event feed by name. From inside the guest a syncer that has
//! quietly stopped looks exactly like one with nothing to do, and that is the
//! failure ADR-0014 exists to rule out.
//!
//! ### Halting, and the three things that are not a halt
//!
//! A conflict stops **this machine's** workspace, both directions, until a
//! developer resolves it ([`halt`](super::halt)). Three other ways a pass can
//! decline to move a file deliberately are *not* halts, and keeping them apart
//! is most of what this loop does:
//!
//! - a **rescan** is a deferral in both directions that clears itself when the
//!   walk completes — no developer action, no resolution;
//! - a **held git lock** is timing ([`locks`](super::locks)), and clears when
//!   git lets go;
//! - **volume, a named skip and a refused symlink** warn and carry on, because
//!   a build burst, a root-owned artefact and a `.sock` in the tree are all
//!   normal and none of them may stop a dev machine.
//!
//! While halted the loop keeps its watch open and keeps draining the guest's
//! dirty set into its own pending set, so the guest's set stays small and a
//! long halt costs no rescan. A path with work to reconcile stays owed across
//! the halt. The only work a halted pass still does is work
//! that moves nothing the developer did not ask for: adopting two sides that
//! already match, and carrying out a resolution.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use async_trait::async_trait;
use nix::fcntl::{Flock, FlockArg};
use serde_json::json;
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, Notify, oneshot, watch};

use super::apply::{Failure, Target, apply};
use super::guest::{GuestFs, GuestWatch};
use super::halt::{self, Halt};
use super::ignore::{GIT_IGNORE, TEMP_PREFIX, VMLAB_IGNORE, is_syncer_own, validate_entry_name};
use super::ledger::{Kind, Ledger};
use super::locks;
use super::plan::{
    Action, Deleting, Direction, Inputs, Oversize, State, Volume, Winner, has_moved, reconcile,
};
use super::scan::{Skip, guest_locks, guest_walk, host_scan_resolving, join_guest, probe_guest};
use super::watcher::{Debounce, HostEvent, HostWatch, QUIET};
use super::windows::{GuestRun, Learned, Preconditions, prepare_root, set_line_endings};
use crate::labd::events::EventLog;
use crate::labd::vm_agent::WatchReport;

/// How long to wait before retrying a pass that could not reach the guest.
/// The guest is booted and provisioned by the time the syncer starts, so a
/// failure here is a blip rather than a state to poll through.
const RETRY: Duration = Duration::from_secs(5);

fn reconciliation_lock_dir() -> PathBuf {
    #[cfg(not(test))]
    let root = crate::paths::runtime_dir();
    #[cfg(test)]
    let root = {
        static ROOT: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
        ROOT.get_or_init(|| tempfile::tempdir().expect("workspace lock directory"))
            .path()
            .to_path_buf()
    };
    root.join("workspace-reconciliation")
}

fn reconciliation_lock_path(dir: &Path, root: &Path) -> PathBuf {
    dir.join(hex::encode(Sha256::digest(
        root.as_os_str().as_encoded_bytes(),
    )))
}

// Share ancestor locks and take the root lock exclusively. Acquiring from
// the top down lets sibling roots run together and excludes nested roots
// across every daemon that uses this runtime directory.
async fn lock_reconciliation(host_root: &Path) -> Result<Vec<Flock<std::fs::File>>> {
    let root = host_root
        .canonicalize()
        .with_context(|| format!("resolving workspace root {}", host_root.display()))?;
    let dir = reconciliation_lock_dir();
    crate::paths::ensure_private_dir(&dir)?;
    let ancestors = root.ancestors().collect::<Vec<_>>();
    let mut held = Vec::with_capacity(ancestors.len());
    for ancestor in ancestors.into_iter().rev() {
        let path = reconciliation_lock_path(&dir, ancestor);
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .with_context(|| format!("opening the workspace lock for {}", ancestor.display()))?;
        let mode = if ancestor == root.as_path() {
            FlockArg::LockExclusiveNonblock
        } else {
            FlockArg::LockSharedNonblock
        };
        loop {
            match Flock::lock(file, mode) {
                Ok(guard) => {
                    held.push(guard);
                    break;
                }
                Err((retry, nix::errno::Errno::EWOULDBLOCK)) => {
                    file = retry;
                    // Wait without occupying a blocking worker while a guest
                    // owns this lock.
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
                Err((_, error)) => {
                    return Err(error)
                        .with_context(|| format!("locking workspace path {}", ancestor.display()));
                }
            }
        }
    }
    Ok(held)
}

/// How long a verb waits for the pass it asked for. Bounded so a machine whose
/// agent has stopped answering says so at a terminal rather than holding one.
const VERB_TIMEOUT: Duration = Duration::from_secs(120);

/// How long the stop of a machine waits for its syncer's loop to end, after
/// the last pass. A loop that is idle ends at once. One whose pass is held by
/// a guest that stopped answering is cut off here, because the machine is
/// about to stop and the release of the lab waits on a bound (§19.6).
const STOP_UNWIND: Duration = Duration::from_secs(30);

/// The longest [`WorkspaceSyncers::stop_before_machine`] takes for one
/// machine: the last pass and the end of the loop. The lab daemon adds it to
/// the stop wait it reports for each syncer that runs.
pub(crate) const LAST_PASS_BOUND: Duration = VERB_TIMEOUT.saturating_add(STOP_UNWIND);

/// A guest lock can disappear without a watch event. Retry promptly at
/// first, then back off because each check runs a full reconciliation.
const FIRST_RETRY: Duration = Duration::from_secs(1);
const MAX_LOCK_RETRY: Duration = Duration::from_secs(30);

fn lock_retry(delay: &mut Duration, deferred: bool) -> Option<Duration> {
    if !deferred {
        *delay = FIRST_RETRY;
        return None;
    }
    let current = *delay;
    *delay = (current * 2).min(MAX_LOCK_RETRY);
    Some(current)
}

/// How long a verb waits for the guest to answer the drain its pass settles
/// on — see [`settle_guest`].
const SETTLE: Duration = Duration::from_secs(5);

/// How long a mass of guest-side deletions waits for more of them before it
/// is carried onto the host (§19.6, [`Deletions`]).
///
/// Several quiet periods, because what it has to outlast is the gap *inside*
/// one deletion: an `rm -rf` that stalls on a large directory, or a watch
/// that reports a tree in batches. Short enough that deleting a directory in
/// the guest still reaches the host while the developer is looking at it.
const DELETE_HOLD: Duration = Duration::from_secs(2);

/// How many halted paths and named skips the projection carries.
///
/// A cap rather than the whole list because the 30 000-file case is real —
/// un-ignoring a populated `node_modules` is one `.vmlabignore` edit away — and
/// a status projection is polled. What is dropped is always *said* to have been
/// dropped. The digest covers the entire batch regardless of this cap.
pub const REPORTED: usize = 500;

/// One machine's workspace, resolved.
#[derive(Debug, Clone)]
pub struct Workspace {
    pub machine: String,
    /// The canonical host directory, absolute.
    pub host_root: PathBuf,
    /// Where the working copy lands in the guest.
    pub guest_root: String,
    /// Where the ledger lives, under the lab's `.vmlab/`.
    pub ledger_path: PathBuf,
    /// The size guard's per-file cap.
    pub max_file_bytes: u64,
    /// What this guest costs the syncer (§19.6), resolved from the
    /// declaration before the loop starts so no pass has to ask "am I on
    /// Windows?" — and so the two degradations a non-elevated login brings are
    /// said **up front** rather than discovered at a random path hours in.
    pub preconditions: Preconditions,
}

/// How the syncer reaches a guest. A trait rather than a machine handle
/// because what the syncer needs of one is exactly three things and nothing
/// else about a machine: a file session as the default login and a watch on
/// the tree, which are the whole sync loop, and — through [`GuestRun`] — the
/// one command §19.6's Windows preconditions run before it.
#[async_trait]
pub trait GuestSessions: GuestRun {
    /// Open a file session as the machine's **default login**.
    async fn open(&self) -> Result<Box<dyn GuestFs>>;

    /// Open a watch on `root`, registering no watcher under any prefix in
    /// `prune`.
    ///
    /// It carries no login: a watcher *observes* — it produces none of the
    /// developer's files — so §19.2 puts it on the agent identity, which also
    /// makes its coverage a superset of what the login can read rather than
    /// bounded by it. The reciprocal is that a drained path the login cannot
    /// open is a named skip when the pass goes to read it.
    async fn watch(&self, root: &str, prune: Vec<String>) -> Result<Box<dyn GuestWatch>>;

    /// Make the workspace root exist and belong to the default login.
    ///
    /// A root the login cannot create itself (`/src`, directly under a
    /// root-owned `/`) is made by the agent identity and handed to the login;
    /// everything under it is still written as the login. Where the login can
    /// create the root itself this does nothing, and the pass's own root
    /// preparation makes it.
    async fn claim_root(&self, root: &str) -> Result<()>;
}

/// What one machine's syncer last decided, and what a surface reads off it.
///
/// One value rather than a verb per question (ADR-0004's habit): a halted
/// workspace, a burst worth a word, a walk being waited on and a path skipped
/// by name are all *the same report*, produced once at the end of a pass. The
/// console reads it and shows the halt; the CLI reads it and offers the
/// resolution the console deliberately does not.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// The workspace is stopped, both directions, on this machine.
    pub halt: Option<Halt>,
    /// The last pass carried an unusual amount of work under one subtree.
    /// A warning: everything it counted was still carried.
    pub volume: Option<Volume>,
    /// Both directions are waiting for a stat-walk, and why — the overflow
    /// symptom, said as a state rather than left as a pause.
    pub rescan: Option<String>,
    /// Both directions are waiting for the **bracket's re-seed** (§19.6): a
    /// snapshot restore rewound the guest, and nothing propagates until the
    /// tree has been carried back to host truth.
    ///
    /// Its own field rather than [`rescan`](Report::rescan)'s because the two
    /// are opposite answers to the same pause. A rescan means *we do not know
    /// what the guest did*; a re-seed means *we know exactly, because vmlab
    /// did it* — and a surface that conflated them would tell a developer to
    /// wait for a walk that is never going to run.
    pub reseed: Option<String>,
    /// How many watch discontinuities this syncer has answered with a walk
    /// since it started. Repeated overflows are the symptom that says the
    /// guest is writing faster than the watch can report, which one event lost
    /// in a log does not.
    pub rescans: u64,
    /// Paths neither direction touched, by name — special files, and anything
    /// the syncer's login could not open.
    pub skipped: Vec<Skip>,
    /// Files the size guard refused before transfer, by name.
    ///
    /// A refused **guest** file stays here for as long as the guest holds it:
    /// the host has never taken it, so a restore and a `destroy` refuse on it
    /// ([`Outstanding::unsaved`](super::bracket::Outstanding::unsaved)).
    pub oversize: Vec<Oversize>,
    /// Host symlinks the guest would not create (§19.4), by name. A warning
    /// that stays for as long as the host holds the link: the guest holds
    /// nothing at the path, so there is no guest work behind it, and a
    /// snapshot capture goes ahead beside it (docs/reviews/labd-sync-2.md
    /// F19). Not [`trouble`](Report::trouble), which a capture refuses on.
    pub symlinks_refused: Vec<Failure>,
    /// `.git`'s mutable set, waiting on a lock held on one side or the other.
    pub deferred: Vec<String>,
    /// Changes the last pass did not carry across, by name — still inside a
    /// debounce window, owed behind a halt, or waiting on a lock.
    ///
    /// The question a **snapshot capture** asks before it goes ahead
    /// ([`bracket`](super::bracket)): a snapshot of a tree the canonical copy
    /// has never seen restores to somewhere meaningless. Carried in the
    /// projection too, because "how far behind is my workspace" is a question
    /// `dev sync status` should not have to be halted to answer.
    pub unsynced: Vec<String>,
    /// The guest's watch did not answer the drain a verb's pass asked for
    /// within [`SETTLE`], so guest writes it has not reported yet are not in
    /// [`unsynced`](Report::unsynced) and the host cannot know about them.
    ///
    /// Set only by a pass a verb asked for, and cleared by the next pass. A
    /// **snapshot capture** refuses on it (VML-110): a very slow guest would
    /// otherwise pass the bracket with its latest writes left out.
    pub unanswered: Option<String>,
    /// The last pass or an individual apply failed. Failed paths remain
    /// pending and retry even if neither watcher reports another change.
    pub trouble: Option<String>,
    /// Passes completed since the syncer started, so a surface can tell "in
    /// step" from "has never managed one".
    pub passes: u64,
}

/// Frame each path and reason by length so no path can change the boundaries.
fn halt_digest(reasons: &[(String, String)]) -> String {
    let mut hash = Sha256::new();
    hash.update((reasons.len() as u64).to_be_bytes());
    for (path, reason) in reasons {
        for value in [path, reason] {
            hash.update((value.len() as u64).to_be_bytes());
            hash.update(value.as_bytes());
        }
    }
    hex::encode(hash.finalize())
}

impl Report {
    /// The report as every surface reads it (ADR-0004).
    ///
    /// Everything needed to **show** a halt and nothing that acts on one: the
    /// console reads this and displays it, and the resolution it does not offer
    /// is spelled out in `resolve` as words rather than as a button. The
    /// path lists are capped at [`REPORTED`], with `conflicts_total` saying
    /// what the cap dropped — a truncation nobody is told about is exactly the
    /// silent-incompleteness class §19.6 keeps refusing.
    pub fn project(&self) -> crate::status::WorkspaceSyncStatus {
        let reasons = self.halt.as_ref().map(Halt::reasons).unwrap_or_default();
        crate::status::WorkspaceSyncStatus {
            halt: self.halt.as_ref().map(Halt::headline),
            conflicts_total: reasons.len(),
            halt_digest: self.halt.as_ref().map(|_| halt_digest(&reasons)),
            conflicts: reasons
                .into_iter()
                .take(REPORTED)
                .map(|(path, reason)| crate::status::WorkspaceConflictStatus { path, reason })
                .collect(),
            resolve: self.halt.as_ref().map(Halt::routes),
            volume: self.volume.as_ref().map(Volume::to_string),
            rescan: self.rescan.clone(),
            reseed: self.reseed.clone(),
            unanswered: self.unanswered.clone(),
            rescans: self.rescans,
            skipped: self
                .skipped
                .iter()
                .map(|skip| crate::status::WorkspaceSkipStatus {
                    path: skip.path.clone(),
                    reason: skip.why.clone(),
                })
                .chain(
                    self.oversize
                        .iter()
                        .map(|refused| crate::status::WorkspaceSkipStatus {
                            path: refused.path.clone(),
                            reason: refused.to_string(),
                        }),
                )
                .chain(self.symlinks_refused.iter().map(|refused| {
                    crate::status::WorkspaceSkipStatus {
                        path: refused.path.clone(),
                        reason: refused.why.clone(),
                    }
                }))
                .take(REPORTED)
                .collect(),
            deferred: self.deferred.clone(),
            unsynced: self.unsynced.iter().take(REPORTED).cloned().collect(),
            trouble: self.trouble.clone(),
            passes: self.passes,
        }
    }
}

/// One machine's syncer, as everything outside the loop sees it.
///
/// The loop owns the sync; this is the seam the four `dev sync` verbs reach it
/// through, and it is deliberately narrow: read the last report, hand in a
/// resolution, ask for a pass. Nothing here can make the loop do anything it
/// would not do on its own — a resolution is an input to the next
/// reconciliation, not an act.
pub struct Syncer {
    pub workspace: Workspace,
    report: std::sync::Mutex<Report>,
    /// Keep a pass from replacing the halt between validation and taking
    /// the resolutions for the next pass.
    pass_lock: Mutex<()>,
    /// Resolutions handed in and not yet carried out. Taken by the pass and
    /// put back for any path whose apply failed, so `resolve` never has to be
    /// typed twice because a channel blinked.
    resolved: std::sync::Mutex<BTreeMap<String, Winner>>,
    /// A verb asking for a pass now.
    wake: Notify,
    /// Only the holder of the machine reservation can request suspension.
    suspend: std::sync::Mutex<Option<oneshot::Sender<Result<()>>>>,
    /// The last pass a verb asked for, and the last one the loop finished —
    /// which is how `flush` waits for *its own* pass rather than for whichever
    /// one happened to be running.
    requested: AtomicU64,
    served: watch::Sender<u64>,
    /// How long a verb's pass waits for the guest's watch to answer: [`SETTLE`],
    /// shorter only in tests.
    settle: Duration,
    /// How long a mass of guest-side deletions is held: [`DELETE_HOLD`],
    /// different only in tests.
    hold: Duration,
}

impl Syncer {
    fn new(workspace: Workspace, settle: Duration) -> Syncer {
        Syncer {
            workspace,
            settle,
            hold: DELETE_HOLD,
            report: std::sync::Mutex::new(Report::default()),
            pass_lock: Mutex::new(()),
            resolved: std::sync::Mutex::new(BTreeMap::new()),
            wake: Notify::new(),
            suspend: std::sync::Mutex::new(None),
            requested: AtomicU64::new(0),
            served: watch::channel(0).0,
        }
    }

    /// What the last completed pass decided.
    pub fn report(&self) -> Report {
        self.report.lock().expect("workspace report").clone()
    }

    fn publish(&self, report: Report) {
        *self.report.lock().expect("workspace report") = report;
    }

    /// Every path this machine's workspace is currently halted on.
    pub fn halted_paths(&self) -> Vec<String> {
        self.report()
            .halt
            .map(|halt| halt.paths())
            .unwrap_or_default()
    }

    fn take_resolutions(&self) -> BTreeMap<String, Winner> {
        std::mem::take(&mut *self.resolved.lock().expect("workspace resolutions"))
    }

    fn restore_resolutions(&self, entries: impl IntoIterator<Item = (String, Winner)>) {
        let mut held = self.resolved.lock().expect("workspace resolutions");
        for (path, winner) in entries {
            held.entry(path).or_insert(winner);
        }
    }

    /// Record who wins at these paths and wait for the pass that carries it
    /// out. Waiting is the point: a resolution the developer cannot see the
    /// effect of is indistinguishable from one that was dropped.
    pub async fn resolve(
        &self,
        paths: Vec<String>,
        preview: Option<&str>,
        winner: Winner,
    ) -> Result<Report> {
        {
            let _pass = tokio::time::timeout(VERB_TIMEOUT, self.pass_lock.lock())
                .await
                .context("timed out waiting to check the workspace halt")?;
            let Some(halt) = self.report().halt else {
                anyhow::bail!(
                    "there is nothing to resolve on {:?}",
                    self.workspace.machine
                );
            };
            let paths = if let Some(digest) = preview {
                if digest != halt_digest(&halt.reasons()) {
                    anyhow::bail!("halt differs from preview. Check `dev sync status` again");
                }
                halt.paths()
            } else {
                if paths.is_empty() {
                    anyhow::bail!("name at least one halted path");
                }
                let halted: BTreeSet<_> = halt.paths().into_iter().collect();
                for path in &paths {
                    if !halted.contains(path) {
                        anyhow::bail!("{path:?} is not a halted path. Check `dev sync status`");
                    }
                }
                paths
            };
            let mut held = self.resolved.lock().expect("workspace resolutions");
            for path in paths {
                held.insert(path, winner);
            }
        }
        self.pass_now().await
    }

    /// Ask for a pass now and wait for it to finish.
    pub async fn pass_now(&self) -> Result<Report> {
        let want = self.requested.fetch_add(1, Ordering::SeqCst) + 1;
        let mut served = self.served.subscribe();
        self.wake.notify_one();
        let wait = async {
            while *served.borrow() < want {
                if served.changed().await.is_err() {
                    // The loop is gone: the machine stopped under us.
                    break;
                }
            }
        };
        tokio::time::timeout(VERB_TIMEOUT, wait)
            .await
            .map_err(|_| {
                anyhow::anyhow!(
                    "the workspace syncer for \"{}\" did not complete a pass within {}s — `vmlab \
                 status` says whether the machine is still answering",
                    self.workspace.machine,
                    VERB_TIMEOUT.as_secs(),
                )
            })?;
        Ok(self.report())
    }
}

/// Every workspace syncer running in one lab, one per machine.
///
/// A machine's syncer is independent: two dev machines may share one host
/// workspace, because the host is a hub rather than a peer — each has its own
/// ledger against the host and there is never a guest↔guest comparison. **One
/// halt per machine** falls out of that: A halting on its own divergence
/// leaves B's loop untouched, because there is nothing shared between them but
/// a directory.
#[derive(Default)]
pub struct WorkspaceSyncers {
    running: Mutex<HashMap<String, Running>>,
    /// The settle bound of every syncer started here, `None` for [`SETTLE`].
    /// Set only by tests, so a guest watch that never answers costs a test a
    /// fraction of a second rather than the real bound twice.
    settle: Option<Duration>,
    /// The deletion hold of every syncer started here, `None` for
    /// [`DELETE_HOLD`]. Set only by tests, so one that asks what a held
    /// deletion does is not racing the hold's end.
    hold: Option<Duration>,
}

struct Running {
    syncer: Arc<Syncer>,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
    /// Everything needed to start this machine's loop again — held so a
    /// [`Bracket`] can put back exactly the syncer it took away.
    sessions: Arc<dyn GuestSessions>,
    events: Arc<EventLog>,
}

/// One machine's syncer, taken off the workspace across a snapshot restore
/// (§19.6).
///
/// **Suspending is the bracket's first half, and it has to be a real stop.**
/// Arming a flag would leave a pass that is already scanning free to finish
/// against a guest that gets rewound underneath it, and *that* pass is the one
/// that carries five hundred rolled-back files onto the canonical copy. So the
/// loop is stopped and waited for — which also closes the watch, whose channel
/// the restore was about to drop anyway.
pub struct Bracket {
    workspace: Workspace,
    sessions: Arc<dyn GuestSessions>,
    events: Arc<EventLog>,
}

impl WorkspaceSyncers {
    /// Start (or restart) the syncer for one machine. Replacing a running one
    /// is the restart path: the old loop is stopped first, so two loops never
    /// write the same ledger.
    pub async fn start(
        &self,
        workspace: Workspace,
        sessions: Arc<dyn GuestSessions>,
        events: Arc<EventLog>,
    ) {
        self.stop(&workspace.machine).await;
        let (stop, halted) = watch::channel(false);
        let machine = workspace.machine.clone();
        let mut syncer = Syncer::new(workspace, self.settle.unwrap_or(SETTLE));
        syncer.hold = self.hold.unwrap_or(DELETE_HOLD);
        let syncer = Arc::new(syncer);
        let task = tokio::spawn(run(
            syncer.clone(),
            sessions.clone(),
            events.clone(),
            halted,
            HostWatch::start,
        ));
        self.running.lock().await.insert(
            machine,
            Running {
                syncer,
                stop,
                task,
                sessions,
                events,
            },
        );
    }

    /// The pre-flight flush that brackets a **capture** (§19.6).
    ///
    /// Flushing before a capture is what makes the snapshot coherent with the
    /// host tree, so restoring it later lands somewhere meaningful rather than
    /// mid-transfer — and if the guest has work the canonical copy has never
    /// seen, this **refuses, with no escape flag**. A machine with no
    /// workspace has nothing to bracket and passes straight through.
    ///
    /// `declared` is the workspace of a machine that is **down**, where there
    /// is no syncer to flush. A stopped machine cannot be brought into step at
    /// all, so this refuses only on the halt its ledger still records: making
    /// every down dev machine unsnapshottable would be a bigger obstruction
    /// than the incoherence it guards against, and the halt is the part a
    /// developer can actually answer.
    ///
    /// `running` is whether the machine is anything but stopped. A machine
    /// that runs with a declared workspace and no syncer is **not** down: its
    /// guest may hold work and no flush can look, so this refuses
    /// (docs/reviews/dev-machines.md F3).
    pub async fn before_capture(
        &self,
        machine: &str,
        declared: Option<&Workspace>,
        running: bool,
    ) -> Result<()> {
        let Some(syncer) = self.get(machine).await else {
            if running && declared.is_some() {
                return refuse(Some(super::bracket::NoSyncer {
                    machine: machine.to_string(),
                    restore: false,
                }));
            }
            let ledger = recorded(declared).unwrap_or_else(Ledger::about_nothing);
            return refuse(super::bracket::Outstanding::when_stopped(
                machine,
                &ledger.halted,
                ledger.reseed_owed,
            ));
        };
        let report = snapshot_preflight(&syncer).await;
        refuse(super::bracket::Outstanding::of(machine, &report))
    }

    /// Flush a running workspace before **restore** (§19.6). Refuse if the
    /// flush leaves work outstanding or cannot establish what the guest holds.
    /// An explicit discard skips the flush so pending guest changes can be
    /// thrown away.
    ///
    /// It reaches a machine that is **down** through the same `declared`
    /// workspace, because a restore does not need a running machine and the
    /// halt is exactly the state a developer must not lose by having stopped
    /// one.
    ///
    /// A machine that is `running` with a declared workspace and no syncer is
    /// refused as [`before_capture`](Self::before_capture) refuses it, with
    /// the discard flag as the way through.
    pub async fn before_restore(
        &self,
        machine: &str,
        discard: bool,
        declared: Option<&Workspace>,
        running: bool,
    ) -> Result<()> {
        if discard {
            return Ok(());
        }
        match self.get(machine).await {
            Some(syncer) => {
                let report = snapshot_preflight(&syncer).await;
                if let Some(halt) = super::bracket::halted(machine, &report) {
                    return refuse(Some(halt));
                }
                refuse(
                    super::bracket::Outstanding::unsaved(machine, &report)
                        .map(super::bracket::RestoreOutstanding),
                )
            }
            None if running && declared.is_some() => refuse(Some(super::bracket::NoSyncer {
                machine: machine.to_string(),
                restore: true,
            })),
            // A restore is not refused for owing a re-seed: it is about to
            // ask for another one, and the second answers the first.
            None => {
                let ledger = recorded(declared).unwrap_or_else(Ledger::about_nothing);
                if let Some(halt) = super::bracket::halted_when_stopped(machine, &ledger.halted) {
                    return refuse(Some(halt));
                }
                // What the stop left owed went with the syncer that knew it,
                // so it is read off the ledger the stop wrote it on.
                refuse(ledger.left_owed.as_ref().map(|left| {
                    super::bracket::RestoreOutstanding(super::bracket::Outstanding::left_owed(
                        machine, left,
                    ))
                }))
            }
        }
    }

    /// What a `destroy` asks first (§19.6): it deletes the guest working copy
    /// with the clone, so it refuses while that copy holds work the host has
    /// not taken, or could. `discard` is the explicit flag that lets it go.
    ///
    /// A running workspace gets a last pass, which carries what it can. A
    /// machine that is **down** answers from its ledger through `declared`:
    /// the halt of its last pass, and what its stop left owed.
    pub async fn before_destroy(
        &self,
        machine: &str,
        discard: bool,
        declared: Option<&Workspace>,
    ) -> Result<()> {
        if discard {
            return Ok(());
        }
        let found = match self.last_pass(machine).await {
            Some(report) => super::bracket::Outstanding::guest_work(machine, &report),
            None => recorded(declared)
                .filter(|ledger| !ledger.reseed_owed)
                .and_then(|ledger| {
                    super::bracket::Outstanding::of_stopped(&super::ledger::StoppedWork {
                        machine: machine.to_string(),
                        halted: ledger.halted,
                        left_owed: ledger.left_owed,
                    })
                }),
        };
        refuse(found.map(super::bracket::DestroyOutstanding))
    }

    /// Ask one machine's syncer for a pass and answer with its report, or
    /// `None` for a machine with no syncer.
    ///
    /// A loop that ended by itself cannot run a pass, and asking it would
    /// wait out the whole verb timeout. Its last report is answered with the
    /// trouble said, because nothing has watched the guest since.
    async fn last_pass(&self, machine: &str) -> Option<Report> {
        let (syncer, ended) = {
            let running = self.running.lock().await;
            let running = running.get(machine)?;
            (running.syncer.clone(), running.task.is_finished())
        };
        Some(if ended {
            Report {
                trouble: Some(ENDED.to_string()),
                ..syncer.report()
            }
        } else {
            snapshot_preflight(&syncer).await
        })
    }

    /// The flush can take long enough for another guest save. Ask the loop
    /// itself to drain the watch and exit in the same turn if still clean.
    /// A refusal keeps the watch and its pending paths alive.
    pub async fn suspend_for_restore(
        &self,
        machine: &str,
        discard: bool,
        declared: Option<&Workspace>,
        running: bool,
    ) -> Result<Option<Bracket>> {
        if discard {
            return Ok(self.suspend(machine).await);
        }
        let expected = self.get(machine).await;
        self.before_restore(machine, false, declared, running)
            .await?;
        if let Some(syncer) = &expected {
            let (reply, mut answer) = oneshot::channel();
            *syncer.suspend.lock().expect("workspace suspension") = Some(reply);
            syncer.wake.notify_one();
            match tokio::time::timeout(VERB_TIMEOUT, &mut answer).await {
                Ok(result) => result.context(ENDED)??,
                Err(_) => {
                    // Accept a racing answer or prevent the loop from exiting.
                    answer.close();
                    answer
                        .try_recv()
                        .context("workspace suspension timed out")??;
                }
            }
        }
        let mut active = self.running.lock().await;
        match (expected, active.get(machine)) {
            (None, None) => return Ok(None),
            (Some(syncer), Some(entry)) if Arc::ptr_eq(&syncer, &entry.syncer) => {}
            _ => anyhow::bail!("{machine}: workspace changed during restore, retry the restore"),
        }
        let entry = active.remove(machine).expect("checked above");
        drop(active);
        Ok(Some(Self::join_suspended(entry).await))
    }

    /// Take one machine's syncer off the workspace for the duration of a
    /// restore, or `None` for a machine that has none.
    ///
    /// Every caller must hand the [`Bracket`] back to [`resume`](Self::resume),
    /// including on the path where the restore itself failed: a workspace whose
    /// syncer quietly never came back is the silent-divergence failure ADR-0014
    /// exists to rule out, and it would look exactly like a machine with
    /// nothing to sync.
    pub async fn suspend(&self, machine: &str) -> Option<Bracket> {
        let running = self.running.lock().await.remove(machine)?;
        Some(Self::join_suspended(running).await)
    }

    async fn join_suspended(running: Running) -> Bracket {
        let _ = running.stop.send(true);
        // Waited for, not just signalled: the point of suspending is that no
        // pass is in flight when the guest is rewound.
        let _ = running.task.await;
        Bracket {
            workspace: running.syncer.workspace.clone(),
            sessions: running.sessions,
            events: running.events,
        }
    }

    /// Note on one machine's ledger that its guest is about to be rewound
    /// (§19.6) — the other half of [`suspend`](Self::suspend), and the half
    /// that survives the machine being down.
    ///
    /// **Only with the syncer already off**, and that is checked rather than
    /// left to a comment. A running loop holds the ledger in memory and saves
    /// it *whole*, so a note written under one is erased by the next pass to
    /// complete — after which the resumed syncer stat-walks a rolled-back tree,
    /// reads every file in it as a guest-side edit, and carries them onto the
    /// canonical copy. That failure is silent, and it is precisely the one this
    /// bracket exists to prevent, so the ordering is enforced where it can be
    /// rather than described where it cannot.
    pub async fn mark_rewound(&self, workspace: &Workspace) -> Result<()> {
        if self.running.lock().await.contains_key(&workspace.machine) {
            anyhow::bail!(
                "\"{}\"'s workspace was marked as rewound while its syncer was still running: the \
                 note would be erased by the next pass to complete, and the restore would then \
                 propagate the rolled-back tree onto the canonical copy (§19.6). Suspend first.",
                workspace.machine,
            );
        }
        Ledger::mark_rewound(
            &workspace.ledger_path,
            &workspace.host_root,
            &workspace.guest_root,
        )
        .with_context(|| {
            format!(
                "noting on \"{}\"'s sync ledger that its workspace is about to be rewound",
                workspace.machine,
            )
        })
    }

    /// Put the syncer back.
    ///
    /// Whether it owes the bracket's re-seed is **not** decided here: it is
    /// written on the ledger before the rewind ([`Ledger::mark_rewound`]) and
    /// read by the loop at start-up, so a restore of a machine that is *down*
    /// — where there is no syncer to suspend and none to resume — owes exactly
    /// the same re-seed as this path does. One fact, in one place.
    pub async fn resume(&self, bracket: Bracket) {
        self.start(bracket.workspace, bracket.sessions, bracket.events)
            .await;
    }

    /// One machine's syncer, or `None` — which is every machine that is not a
    /// dev machine with a workspace, plus every one that is not up.
    pub async fn get(&self, machine: &str) -> Option<Arc<Syncer>> {
        self.running
            .lock()
            .await
            .get(machine)
            .map(|running| running.syncer.clone())
    }

    /// The same, as the error every `dev sync` verb gives for a machine that
    /// has no syncer to talk to.
    pub async fn expect(&self, machine: &str) -> Result<Arc<Syncer>> {
        self.get(machine).await.ok_or_else(|| {
            anyhow::anyhow!(
                "\"{machine}\" has no workspace syncer running: it is not up, its syncer has not \
                 started (`vmlab up {machine}` starts it), or it is not a dev machine declaring \
                 `@dev(workspace = …)`"
            )
        })
    }

    /// What every running syncer last decided, keyed by machine — what the
    /// status projection folds in.
    pub async fn reports(&self) -> HashMap<String, Report> {
        self.running
            .lock()
            .await
            .iter()
            .map(|(machine, running)| (machine.clone(), running.syncer.report()))
            .collect()
    }

    /// Stop one machine's syncer ahead of its machine's stop (§19.6): take a
    /// **last pass**, end the loop, and write on the ledger what that pass
    /// left owed.
    ///
    /// The last pass carries guest work that is inside its quiet period or
    /// still in the guest's dirty set. What it cannot carry is known only to
    /// this syncer, so it goes on the ledger, where a restore or a `destroy`
    /// of the stopped machine reads it. With `last_pass` false (a forced
    /// stop, which does not wait on the guest) the record says that no last
    /// pass ran.
    pub async fn stop_before_machine(&self, machine: &str, last_pass: bool) {
        let Some(syncer) = self.get(machine).await else {
            return;
        };
        let left = if last_pass {
            let report = self.last_pass(machine).await.unwrap_or_default();
            super::bracket::left_at_stop(machine, &report)
        } else {
            // A workspace waiting on a re-seed holds nothing the host lacks,
            // and its ledger already says what it owes.
            let report = syncer.report();
            report.reseed.is_none().then(|| {
                super::bracket::left_unasked(
                    "it was stopped by force with no last sync pass",
                    &report,
                )
            })
        };
        self.stop_within(machine, STOP_UNWIND).await;
        let workspace = &syncer.workspace;
        if let Some(left) = &left {
            tracing::warn!(
                "{machine}: the workspace stopped with guest work owed: {}",
                left.why
            );
        }
        if let Err(e) = Ledger::note_stop(
            &workspace.ledger_path,
            &workspace.host_root,
            &workspace.guest_root,
            left,
        ) {
            tracing::warn!("{machine}: noting on the sync ledger what the stop left owed: {e:#}");
        }
    }

    /// Stop one machine's syncer and wait for its current work to unwind.
    ///
    /// No last pass and no record: a restart of the syncer, a declaration
    /// that dropped the workspace, a `destroy` that has already asked.
    pub async fn stop(&self, machine: &str) {
        let running = self.running.lock().await.remove(machine);
        if let Some(running) = running {
            let _ = running.stop.send(true);
            let _ = running.task.await;
        }
    }

    /// Stop one machine's syncer ahead of its machine's stop, and cut its
    /// loop off when it has not ended within `bound`.
    ///
    /// A loop ends between passes. One whose pass is held by a guest that
    /// stopped answering would hold the stop of the machine, and with it the
    /// release of the lab, for as long as the guest stays silent. The loop is
    /// waited for after the cut, so no pass writes the ledger behind the
    /// record the stop writes next. A pass cut off this way saved nothing, so
    /// the next syncer reconciles the same paths again.
    async fn stop_within(&self, machine: &str, bound: Duration) {
        let running = self.running.lock().await.remove(machine);
        let Some(mut running) = running else {
            return;
        };
        let _ = running.stop.send(true);
        if tokio::time::timeout(bound, &mut running.task)
            .await
            .is_err()
        {
            tracing::warn!(
                "{machine}: the workspace syncer did not end its pass within {}s of the stop; \
                 the pass is cut off",
                bound.as_secs()
            );
            running.task.abort();
            let _ = running.task.await;
        }
    }

    /// The longest the syncers that run now can hold a `down` before its
    /// first machine is asked to stop: [`LAST_PASS_BOUND`] for each, since a
    /// `down` takes their last passes one after the other.
    pub async fn stop_wait(&self) -> Duration {
        let running = self.running.lock().await.len();
        LAST_PASS_BOUND.saturating_mul(u32::try_from(running).unwrap_or(u32::MAX))
    }

    /// Stop every syncer in the lab — `down` and `destroy`.
    pub async fn stop_all(&self) {
        let all: Vec<String> = self.running.lock().await.keys().cloned().collect();
        for machine in all {
            self.stop(&machine).await;
        }
    }

    #[cfg(test)]
    pub async fn is_running(&self, machine: &str) -> bool {
        self.running.lock().await.contains_key(machine)
    }
}

/// What woke the loop.
enum Woke {
    Stopped,
    Host(Option<HostEvent>),
    Guest(Option<WatchReport>),
    /// A `dev sync` verb asked for a pass.
    Asked,
    Quiet,
}

/// A refusal as its words, or nothing to refuse.
///
/// One shape for both brackets, so a refusal is always the `Display` of the
/// value that decided it — never a sentence assembled at the call site, which
/// is how two surfaces end up saying different things about one state.
fn refuse(said: Option<impl std::fmt::Display>) -> Result<()> {
    match said {
        Some(said) => Err(anyhow::anyhow!("{said}")),
        None => Ok(()),
    }
}

/// Treat a flush that fails to return as uncertainty about the guest tree.
async fn snapshot_preflight(syncer: &Syncer) -> Report {
    match syncer.pass_now().await {
        Ok(report) => report,
        Err(e) => Report {
            trouble: Some(format!("{e:#}")),
            ..syncer.report()
        },
    }
}

/// What a stopped machine's ledger still records about its workspace.
///
/// Read off disk rather than remembered, because the syncer that knew it went
/// with the machine — and read here rather than by the caller so the two
/// brackets cannot disagree about where the answer lives.
fn recorded(declared: Option<&Workspace>) -> Option<Ledger> {
    Ledger::recorded(&declared?.ledger_path)
}

/// What a syncer whose loop ended by itself has to say for its workspace.
const ENDED: &str =
    "the workspace syncer had stopped by itself, so nothing has watched the guest tree since";

/// Why both directions are stopped while the bracket's re-seed runs.
///
/// Said as a **state** rather than left as a pause, like the rescan barrier
/// beside it: a surface asked "why is nothing moving" during a re-convergence
/// has to be able to answer without reading a log.
const RESEEDING: &str = "a snapshot restore rewound this machine, so the workspace is being carried back to the \
     canonical copy before anything else runs — nothing flows guest→host during it, and the \
     watch stays closed until it completes";

/// The loop. Runs until `stop` flips, whatever the machine or the channel
/// does in the meantime.
async fn run(
    syncer: Arc<Syncer>,
    sessions: Arc<dyn GuestSessions>,
    events: Arc<EventLog>,
    mut stop: watch::Receiver<bool>,
    mut start_host_watch: impl FnMut(&Path) -> Result<HostWatch>,
) {
    let workspace = syncer.workspace.clone();
    let mut ledger = match Ledger::for_workspace(
        &workspace.ledger_path,
        &workspace.host_root,
        &workspace.guest_root,
    ) {
        Ok(ledger) => ledger,
        Err(error) => {
            let reason = error.to_string();
            events.emit(
                "workspace.stopped",
                json!({"machine": workspace.machine, "reason": reason}),
            );
            syncer.publish(Report {
                trouble: Some(reason),
                ..Report::default()
            });
            // Every flush until restart gets this same terminal report.
            syncer.served.send_replace(u64::MAX);
            return;
        }
    };
    // Before anything else, and before any of it can fail at a random path:
    // the two ways a non-elevated Windows login degrades the workspace.
    for degradation in workspace.preconditions.degradations() {
        events.emit(
            "workspace.degraded",
            json!({"machine": workspace.machine, "reason": degradation}),
        );
    }
    // What the declaration says, corrected by what the guest actually does —
    // which every pass gets the chance to correct, because a machine still
    // provisioning is the normal state to find rather than one to give up on.
    let mut learned = Learned::from(workspace.preconditions);
    // The watcher outlives individual passes: stopping it would guarantee a
    // full rescan on the next one, and the pending set is what keeps the
    // window small.
    let host_watch = match start_host_watch(&workspace.host_root) {
        Ok(watch) => watch,
        Err(e) => {
            events.emit(
                "workspace.stopped",
                json!({"machine": workspace.machine, "reason": format!("{e:#}")}),
            );
            return;
        }
    };
    let mut host_watch = host_watch;
    let mut host_debounce = Debounce::new(QUIET);
    // The guest's, by the same rule and for the same reason: an editor
    // guest-side writes a temp and renames it too.
    let mut guest_debounce = Debounce::new(QUIET);
    // Guest paths that have gone quiet and are owed a reconciliation. Held
    // across a failed pass rather than dropped: a burst de-prioritises, it
    // never loses a save.
    let mut owed: BTreeSet<String> = BTreeSet::new();
    let mut host_dirty: BTreeSet<String> = BTreeSet::new();
    // What the passes have done with the guest's deletions, so the mass guard
    // counts a deletion that spans several of them as one.
    let mut deletions = Deletions::default();

    // The prune list the watch is open with. Remembered in the ledger because
    // it has to be known *before* the watch opens, and the walk that computes
    // it happens inside a pass — so a restart re-opens on the list it last
    // computed rather than registering a dependency tree it already knows to
    // skip.
    let mut prune = ledger.prune.clone();
    let mut guest_watch: Option<Box<dyn GuestWatch>> = None;
    // Drains asked of the open watch and not yet answered, so a verb's settle
    // knows which answer is its own.
    let mut draining = 0u32;
    // A fresh run is a watch discontinuity by definition: nothing has been
    // drained yet, and the guest may have moved under a ledger that predates
    // this process.
    let mut rescan = Rescan::both();
    // Whether the walk that is owed follows a **break**: nothing was watching
    // the guest, and it may not even be the same boot. An overflow or an
    // immediate prune-list reopen still gets a walk, but the guest stayed up
    // and the walk can carry its deletions.
    // Cleared by a completed pass, like the barrier.
    let mut unwitnessed = true;
    // The watch is being reopened by the syncer itself, on a guest it was
    // talking to a moment ago.
    let mut prune_reopen = false;
    let mut due = true;
    // Guest-side lock files seen and not yet observed gone. The watcher names
    // a path once, at the moment it appears, so a lock held across several
    // passes has to be re-asked about rather than re-reported.
    let mut lock_candidates: BTreeSet<String> = BTreeSet::new();
    // Guest files the size guard refused, asked about by name every pass for
    // as long as the guest holds them (docs/reviews/labd-sync-2.md F16).
    let mut refused: Vec<Oversize> = Vec::new();
    // Host symlinks the guest would not create, said once each and kept in
    // the report while the host holds the link (labd-sync-2 F19).
    let mut links_refused: Vec<Failure> = Vec::new();
    // What the passes have seen at each moved path, so a change no event has
    // named yet waits out a quiet period exactly once.
    let mut sighted = Sighted::default();
    // What the marker file at the guest's workspace root currently says, so it
    // is written when the halt changes and not once a pass.
    let mut marker: Option<String> = None;
    // Carried so the report can say how often coverage has been lost, which is
    // the overflow *symptom* — one lost event in a log is not.
    let mut rescans = 0u64;
    let mut passes = 0u64;
    // When to run a pass nothing else will ask for.
    let mut look_again: Option<Instant> = None;
    let mut lock_delay = FIRST_RETRY;
    // The re-seed has just completed, so the watch about to open is the one
    // (re)open that is **not** a discontinuity — see below.
    let mut seeded = false;
    // The watch has opened behind a re-seed, and the guest tree has not been
    // listed under it yet. The re-seed read the guest with no watch open, and
    // the guest kept running: a file it made after the re-seed listed its
    // directory is in no dirty set, on no ledger and not on the host, so no
    // steady pass would ever ask about it. The first pass under the new watch
    // lists the tree once ([`Pending::listing`]), and until that pass
    // completes no verb is answered.
    let mut listing = false;
    // The bracket's second half, read off the ledger rather than passed in:
    // a snapshot restore notes the rewind there precisely so that a machine
    // restored while it was *down* owes the same re-seed as one restored while
    // it was up (§19.6).
    let mut reseed = ledger.reseed_owed;
    // What an earlier stop left owed is this syncer's to answer from here on:
    // its first completed pass walks the guest tree and reports what it finds.
    // The record on disk stays until that pass, so a syncer that never
    // reaches the guest leaves it standing.
    let mut left_owed = ledger.left_owed.take().is_some();

    if reseed {
        syncer.publish(Report {
            reseed: Some(RESEEDING.to_string()),
            ..Report::default()
        });
    }

    loop {
        if *stop.borrow() {
            return;
        }
        // Like a guest watch disconnect, a dead host pump leaves a gap in
        // coverage. Replace the watch and discard the scan cache on the next
        // pass so edits missed during the gap can be found.
        if host_watch.events.is_closed() {
            match start_host_watch(&workspace.host_root) {
                Ok(watch) => {
                    host_watch = watch;
                    rescan.host = true;
                    due = true;
                    events.emit(
                        "workspace.rescan",
                        json!({"machine": workspace.machine, "reason": "the host watch was reopened after its pump failed"}),
                    );
                }
                Err(error) => {
                    let reason = format!(
                        "reopening the host watch for {}: {error:#}",
                        workspace.host_root.display()
                    );
                    syncer.publish(Report {
                        trouble: Some(reason.clone()),
                        ..syncer.report()
                    });
                    events.emit(
                        "workspace.deferred",
                        json!({"machine": workspace.machine, "reason": reason, "retry_in_s": RETRY.as_secs()}),
                    );
                    tokio::select! {
                        _ = tokio::time::sleep(RETRY) => {}
                        _ = stop.changed() => return,
                    }
                    continue;
                }
            }
        }
        // **The re-seed completes before the watch reopens**, or the syncer's
        // own writes fill a fresh dirty set with tens of thousands of
        // self-inflicted paths. Nothing else runs first: no watch, no probe,
        // and above all no ordinary reconciliation, which would read the
        // rewound tree as five hundred guest-side edits.
        if reseed {
            let serving = syncer.requested.load(Ordering::SeqCst);
            match reconverge(
                &workspace,
                sessions.as_ref(),
                &events,
                &mut ledger,
                &mut learned,
            )
            .await
            {
                Ok(report) => {
                    passes += 1;
                    reseed = ledger.reseed_owed;
                    if reseed {
                        syncer.publish(Report {
                            rescans,
                            passes,
                            ..report
                        });
                        let _ = syncer.served.send(serving);
                        tokio::select! {
                            _ = tokio::time::sleep(RETRY) => {}
                            _ = stop.changed() => return,
                        }
                        continue;
                    }
                    // A restore takes the bracket's re-seed **rather than a
                    // stat-walk**: the walk asks what the guest did while
                    // nobody was watching, and vmlab already knows.
                    seeded = true;
                    rescan = Rescan::default();
                    // The rules may have changed on the host while the machine
                    // was rolled back, and the re-seed has just recomputed
                    // them — so the watch opens on the current list.
                    prune = ledger.prune.clone();
                    // No walk follows, so what the re-seed left in the guest
                    // over the cap is known only from its report.
                    refused = guest_refusals(&report.oversize);
                    links_refused = report.symlinks_refused.clone();
                    syncer.publish(Report {
                        rescans,
                        passes,
                        ..report
                    });
                    // **No verb is answered here.** The guest ran while the
                    // re-seed did, with no watch open, so what it made in that
                    // time is not known yet: a `flush` answered now would say
                    // "in step" over it, and a capture or a `destroy` would
                    // go ahead. The pass under the watch that opens next lists
                    // the guest tree, and that pass is the answer.
                }
                Err(e) => {
                    // The barrier **stays**. A re-seed that failed leaves a
                    // guest holding rolled-back content and a ledger that
                    // still describes it, and an ordinary pass over that pair
                    // is exactly the propagation this bracket exists to
                    // prevent — so the loop retries rather than falling back
                    // to one.
                    syncer.publish(Report {
                        reseed: Some(RESEEDING.to_string()),
                        trouble: Some(format!("{e:#}")),
                        rescans,
                        passes,
                        ..syncer.report()
                    });
                    let _ = syncer.served.send(serving);
                    events.emit(
                        "workspace.deferred",
                        json!({
                            "machine": workspace.machine,
                            "reason": format!(
                                "the workspace could not re-converge after the snapshot restore, \
                                 so both directions stay stopped rather than propagating over a \
                                 rolled-back tree: {e:#}"
                            ),
                            "retry_in_s": RETRY.as_secs(),
                        }),
                    );
                    tokio::select! {
                        _ = tokio::time::sleep(RETRY) => {}
                        _ = stop.changed() => return,
                    }
                    continue;
                }
            }
        }
        if guest_watch.is_none() {
            let opened = match ready_root(
                &workspace,
                sessions.as_ref(),
                &events,
                &ledger,
                &mut learned,
            )
            .await
            {
                Ok(()) => sessions.watch(&workspace.guest_root, prune.clone()).await,
                Err(e) => Err(e),
            };
            match opened {
                Ok(watch) => {
                    guest_watch = Some(watch);
                    draining = 0;
                    // Every (re)open is a discontinuity: what happened while
                    // there was no watch is exactly what the walk is for. The
                    // one exception is the open that follows a re-seed, where
                    // the answer is already in hand.
                    //
                    // That open still leaves one question the re-seed could
                    // not answer — what the guest made while it ran — so the
                    // first pass under it lists the guest tree.
                    let after_reseed = std::mem::take(&mut seeded);
                    rescan.guest = !after_reseed;
                    listing |= after_reseed;
                    let changed_prune = std::mem::take(&mut prune_reopen);
                    unwitnessed = rescan.guest && !changed_prune;
                    due = true;
                }
                Err(e) => {
                    // A failed reopen breaks continuity with the old watch.
                    prune_reopen = false;
                    events.emit(
                        "workspace.deferred",
                        json!({
                            "machine": workspace.machine,
                            "reason": format!("watching the guest tree: {e:#}"),
                            "retry_in_s": RETRY.as_secs(),
                        }),
                    );
                    tokio::select! {
                        _ = tokio::time::sleep(RETRY) => continue,
                        _ = stop.changed() => return,
                    }
                }
            }
        }

        if due {
            due = false;
            let _pass = syncer.pass_lock.lock().await;
            // Read before the pass, so a verb that asks while one is running
            // waits for the *next* one — the pass under way was computed
            // without its resolution in hand.
            let serving = syncer.requested.load(Ordering::SeqCst);
            // A verb is waiting on this pass, and `flush` promises every write
            // made before it was issued. A save still between the kernel and
            // the watcher, or still inside its quiet period, would otherwise
            // be left out of the pass and the verb would answer "in step" over
            // it. So everything already noticed is collected on both sides,
            // the quiet period is **waited out rather than skipped**, and both
            // sides are asked again: a path written before the verb and left
            // alone since is carried, and a path still being written stays in
            // flight — which is what a snapshot capture must refuse on, and
            // what the debounce exists to keep from being read torn.
            //
            // A guest whose watch does not answer within the bound is asked
            // once more, and if the last ask is still unanswered the pass says
            // so ([`Report::unanswered`]): its unreported writes are unknown,
            // and a capture must refuse rather than leave them out.
            let mut unanswered = None;
            let flush = serving > *syncer.served.borrow();
            if flush {
                let mut answered = true;
                for round in 0..2 {
                    if round == 1 {
                        if answered && host_debounce.is_empty() && guest_debounce.is_empty() {
                            break;
                        }
                        tokio::time::sleep(QUIET).await;
                    }
                    answered = true;
                    let now = Instant::now();
                    for event in host_watch.settle() {
                        match event {
                            HostEvent::Touched(path) => host_debounce.touch(path, now),
                            HostEvent::Directory(path) => {
                                rescan.dirs.insert(path);
                            }
                            HostEvent::Rescan => rescan.host = true,
                        }
                    }
                    if let Some(watch) = guest_watch.as_deref_mut() {
                        match settle_guest(
                            watch,
                            &mut draining,
                            &mut guest_debounce,
                            &mut rescan.guest,
                            syncer.settle,
                            workspace.preconditions.windows,
                        )
                        .await
                        {
                            Ok(said) => answered = said,
                            // A dropped watch means a walk, which answers
                            // what the guest did without asking the watch.
                            Err(e) => drop_watch(
                                &mut guest_watch,
                                &mut rescan.guest,
                                &events,
                                &workspace,
                                &syncer,
                                e,
                            ),
                        }
                    }
                }
                if !answered {
                    unanswered = Some(format!(
                        "The guest's watch did not answer within {} s, so writes the guest has \
                         not reported yet are unknown to the host and would be missing from it",
                        syncer.settle.as_secs_f64(),
                    ));
                }
                let now = Instant::now();
                host_dirty.extend(host_debounce.settled(now));
                owed.extend(guest_debounce.settled(now));
            }
            let drained = std::mem::take(&mut owed);
            let resolutions = syncer.take_resolutions();
            let now = Instant::now();
            deletions.begin(now, syncer.hold);
            // A verb's pass decides: `flush` promises that what the guest did
            // before it has been carried or refused, not that it is waiting.
            let ripe = (!flush).then(|| deletions.ripe(now, syncer.hold));
            match pass(
                &workspace,
                sessions.as_ref(),
                &events,
                &host_watch,
                &Pending {
                    guest_dirty: &drained,
                    host_dirty: &host_dirty,
                    in_flight: host_debounce
                        .in_flight()
                        .union(&guest_debounce.in_flight())
                        .cloned()
                        .collect(),
                    rescan: &rescan,
                    listing,
                    unwitnessed: rescan.any() && unwitnessed,
                    flush,
                    lock_candidates: &lock_candidates,
                    refused: &refused,
                    links_refused: &links_refused,
                    sighted: &sighted,
                    resolved: &resolutions,
                    deletions: &deletions,
                    ripe: ripe.as_ref(),
                    previous_halt: syncer.report().halt,
                    marker: marker.clone(),
                },
                &mut ledger,
                &mut learned,
            )
            .await
            {
                Ok(done) => {
                    passes += 1;
                    deletions.record(&done, Instant::now());
                    if std::mem::take(&mut left_owed)
                        && let Err(e) = ledger.save(&workspace.ledger_path)
                    {
                        tracing::warn!(
                            "{}: clearing what the last stop left owed: {e:#}",
                            workspace.machine
                        );
                    }
                    if rescan.any() {
                        rescans += 1;
                        if flush {
                            // The walk recovered paths whose events were
                            // lost. Give them a quiet window and a retry even
                            // if the writer sends no further notification.
                            let now = Instant::now();
                            for path in &done.deferred {
                                guest_debounce.touch(path.clone(), now);
                            }
                        }
                    }
                    // The barrier lifts only on a completed walk.
                    rescan = Rescan::default();
                    listing = false;
                    unwitnessed = false;
                    // Nothing the pass declined to decide is forgotten.
                    owed.extend(done.deferred);
                    host_dirty = done.host_deferred;
                    lock_candidates = done.locks;
                    refused = done.refused;
                    links_refused = done.report.symlinks_refused.clone();
                    sighted = done.sighted;
                    // Found moved with no event behind them: their quiet
                    // period starts here, and an event that does arrive
                    // starts it again. The guest's are in flight from now on,
                    // so they are listed as unsynced below.
                    let now = Instant::now();
                    for path in done.found_host {
                        host_debounce.touch(path, now);
                    }
                    for path in done.found_guest {
                        guest_debounce.touch(path, now);
                    }
                    look_again = [
                        lock_retry(&mut lock_delay, done.lock_deferred),
                        done.rule_deferred.then_some(FIRST_RETRY),
                        done.report.trouble.as_ref().map(|_| RETRY),
                    ]
                    .into_iter()
                    .flatten()
                    .min()
                    .map(|delay| now + delay);
                    marker = done.marker;
                    syncer.restore_resolutions(done.unresolved);
                    // Guest-side work the canonical copy has not seen: owed
                    // from this pass, plus whatever the guest is still writing.
                    // What a snapshot capture refuses on, so it is assembled
                    // where the whole of it is known rather than inside the
                    // pass, which sees only its own half.
                    //
                    // **Guest-side only.** A host-side save inside its own
                    // debounce window means the *guest* is momentarily behind,
                    // which a restore fixes and a capture does not lose — and
                    // counting it would let an editor open on the host refuse
                    // a capture that has no flag to answer it with.
                    let unsynced: BTreeSet<String> = owed
                        .iter()
                        .cloned()
                        .chain(guest_debounce.in_flight())
                        .collect();
                    syncer.publish(Report {
                        rescan: None,
                        reseed: None,
                        rescans,
                        passes,
                        unsynced: unsynced.into_iter().collect(),
                        unanswered,
                        ..done.report
                    });
                    let _ = syncer.served.send(serving);
                    if done.prune != prune {
                        // The rules changed under the syncer, so the guest is
                        // watching the wrong shape of tree. The new watch
                        // needs a walk to recover changes across the reopen.
                        prune = done.prune;
                        prune_reopen = guest_watch.take().is_some();
                        continue;
                    }
                }
                Err(e) => {
                    // A pass that could not reach the guest agreed to nothing,
                    // so the next one starts over — which is what "resume is
                    // re-transfer" means in practice. What it drained is owed
                    // again, and so is every resolution it was carrying: a
                    // developer must not have to type `resolve` twice because
                    // a channel blinked.
                    owed = drained;
                    syncer.restore_resolutions(resolutions);
                    syncer.publish(Report {
                        trouble: Some(format!("{e:#}")),
                        rescans,
                        passes,
                        ..syncer.report()
                    });
                    // Answered even though it failed: a `dev sync flush`
                    // waiting on this pass wants the trouble, not a timeout.
                    let _ = syncer.served.send(serving);
                    events.emit(
                        "workspace.deferred",
                        json!({
                            "machine": workspace.machine,
                            "reason": format!("{e:#}"),
                            "retry_in_s": RETRY.as_secs(),
                        }),
                    );
                    tokio::select! {
                        _ = tokio::time::sleep(RETRY) => {}
                        _ = stop.changed() => return,
                    }
                    due = true;
                    continue;
                }
            }
        }

        let now = Instant::now();
        let wake = [
            host_debounce.next_wake(now),
            guest_debounce.next_wake(now),
            // A held lock clears itself, but only a pass can notice: the loop
            // re-arms so the mutable set is not stalled until whenever the
            // developer next types.
            look_again.map(|at| at.saturating_duration_since(now)),
            // A held deletion is carried out by a pass too, and nothing else
            // asks for one once the guest has gone quiet.
            deletions
                .ripens(syncer.hold)
                .map(|at| at.saturating_duration_since(now)),
        ]
        .into_iter()
        .flatten()
        .min();
        let woke = tokio::select! {
            _ = stop.changed() => Woke::Stopped,
            _ = syncer.wake.notified() => Woke::Asked,
            event = host_watch.events.recv() => Woke::Host(event),
            report = next_report(&mut guest_watch) => Woke::Guest(report),
            _ = sleep_for(wake) => Woke::Quiet,
        };
        match woke {
            Woke::Stopped => return,
            // A verb wants a pass now: `flush` drains what is pending, and
            // `resolve` has just handed in the input that clears a halt.
            Woke::Asked => {
                due = true;
                let request = syncer.suspend.lock().expect("workspace suspension").take();
                if let Some(reply) = request {
                    let mut report = syncer.report();
                    let settled = match guest_watch.as_deref_mut() {
                        Some(watch) => {
                            settle_guest(
                                watch,
                                &mut draining,
                                &mut guest_debounce,
                                &mut rescan.guest,
                                syncer.settle,
                                workspace.preconditions.windows,
                            )
                            .await
                        }
                        None => Ok(false),
                    };
                    if !matches!(settled, Ok(true)) || rescan.guest {
                        report.unanswered = Some(
                            "The guest watch could not confirm the final restore drain".into(),
                        );
                    }
                    if let Err(e) = settled {
                        drop_watch(
                            &mut guest_watch,
                            &mut rescan.guest,
                            &events,
                            &workspace,
                            &syncer,
                            e,
                        );
                    }
                    report.unsynced.extend(guest_debounce.in_flight());
                    report.unsynced.extend(owed.iter().cloned());
                    let result = refuse(
                        super::bracket::Outstanding::unsaved(&workspace.machine, &report)
                            .map(super::bracket::RestoreOutstanding),
                    );
                    let clean = result.is_ok();
                    if reply.send(result).is_ok() && clean {
                        return;
                    }
                }
            }
            Woke::Host(Some(HostEvent::Touched(path))) => {
                host_debounce.touch(path, Instant::now());
            }
            Woke::Host(Some(HostEvent::Directory(path))) => {
                rescan.dirs.insert(path);
                due = true;
            }
            // Coverage was lost host-side, whichever way. The tree is walked
            // again, which is also what re-registers the watch.
            Woke::Host(Some(HostEvent::Rescan)) => {
                rescan.host = true;
                due = true;
            }
            Woke::Host(None) => continue,
            Woke::Guest(Some(report)) => {
                match report {
                    // The set went empty → non-empty. Draining now is what
                    // makes an idle workspace feel immediate; under load the
                    // set batches itself and this fires once.
                    WatchReport::Dirty => {
                        draining += 1;
                        if let Some(watch) = &guest_watch
                            && let Err(e) = watch.drain().await
                        {
                            drop_watch(
                                &mut guest_watch,
                                &mut rescan.guest,
                                &events,
                                &workspace,
                                &syncer,
                                e,
                            );
                        }
                    }
                    // Each record carries the path's stat, and only the path
                    // is kept. Two reasons, both about *when* and *as whom*
                    // it was taken: the debounce means the pass reads it a
                    // quiet period later, by which time the stat describes a
                    // file that was still being written; and the watch runs
                    // as the agent identity, so its stat can describe a file
                    // the login the pass transfers under cannot even open.
                    // The pass re-reads both, and that is where the named
                    // skip comes from.
                    WatchReport::Batch(entries) => {
                        draining = draining.saturating_sub(1);
                        record_guest_paths(
                            &mut guest_debounce,
                            entries.into_iter().map(|entry| entry.path),
                            workspace.preconditions.windows,
                        );
                    }
                    // Overflow. It **warns and never halts** — a build burst
                    // is wanted work that happens to be large, and halting
                    // would let a compile stop the dev machine — but it does
                    // block both directions until the walk completes.
                    WatchReport::Rescan => {
                        draining = draining.saturating_sub(1);
                        let why = "the guest's watch lost coverage, so the guest tree is walked \
                                   again; both directions wait for the walk rather than \
                                   propagating over changes the host cannot see yet";
                        events.emit(
                            "workspace.rescan",
                            json!({"machine": workspace.machine, "reason": why}),
                        );
                        // Said as a *state*, not just as an event: a surface
                        // asked "why is nothing moving" during the barrier has
                        // to be able to answer without reading a log.
                        syncer.publish(Report {
                            rescan: Some(why.to_string()),
                            ..syncer.report()
                        });
                        rescan.guest = true;
                        due = true;
                    }
                    WatchReport::Error(msg) => {
                        drop_watch(
                            &mut guest_watch,
                            &mut rescan.guest,
                            &events,
                            &workspace,
                            &syncer,
                            anyhow::anyhow!(msg),
                        );
                    }
                }
            }
            // The channel is gone. Reopening it is a discontinuity, so the
            // next pass walks — which is how the loss self-heals with no ack
            // and no resync token.
            Woke::Guest(None) => {
                guest_watch = None;
                rescan.guest = true;
            }
            Woke::Quiet => {
                // Something has gone quiet: that is the pass's trigger, and
                // everything still moving stays deferred inside it.
                let now = Instant::now();
                if look_again.is_some_and(|at| at <= now) {
                    look_again = None;
                    due = true;
                }
                if deletions.ripens(syncer.hold).is_some_and(|at| at <= now) {
                    due = true;
                }
                let ready = host_debounce.settled(now);
                if !ready.is_empty() {
                    host_dirty.extend(ready);
                    due = true;
                }
                let ready = guest_debounce.settled(now);
                if !ready.is_empty() {
                    owed.extend(ready);
                    due = true;
                }
            }
        }
    }
}

/// Report the watch as gone and arrange for the walk that re-establishes
/// agreement. Never a halt: the guest kept running, and what it did while the
/// channel was down is exactly what a stat-walk answers.
fn drop_watch(
    guest_watch: &mut Option<Box<dyn GuestWatch>>,
    rescan: &mut bool,
    events: &EventLog,
    workspace: &Workspace,
    syncer: &Syncer,
    why: anyhow::Error,
) {
    *guest_watch = None;
    *rescan = true;
    let said = format!(
        "the guest's watch channel failed ({why:#}), so the guest tree is walked again once it \
         reopens"
    );
    events.emit(
        "workspace.rescan",
        json!({"machine": workspace.machine, "reason": said}),
    );
    syncer.publish(Report {
        rescan: Some(said),
        ..syncer.report()
    });
}

/// Only workspace-relative paths can enter the guest debounce set.
fn record_guest_paths(debounce: &mut Debounce, paths: impl Iterator<Item = String>, windows: bool) {
    let now = Instant::now();
    for path in paths {
        if path
            .split('/')
            .all(|component| validate_entry_name(component, windows).is_ok())
            && !is_syncer_own(&path)
        {
            debounce.touch(path, now);
        }
    }
}

/// Ask the guest for its dirty set and wait for that answer, so a verb's pass
/// sees every guest-side write the agent had noticed when the verb arrived.
///
/// Every drain already on the wire is answered first, in order, and a nudge
/// that arrives meanwhile is answered with a drain of its own rather than
/// swallowed — the agent sends one per window, and a lost one would leave
/// its set undrained. Bounded by `bound` ([`SETTLE`]): a guest slow to answer
/// never holds the verb. It returns `false` when the bound ran out with drains
/// still unanswered, so the caller can say that the guest's unreported writes
/// are unknown (a capture refuses on that) rather than pass over them.
async fn settle_guest(
    watch: &mut dyn GuestWatch,
    draining: &mut u32,
    debounce: &mut Debounce,
    rescan: &mut bool,
    bound: Duration,
    windows: bool,
) -> Result<bool> {
    watch.drain().await?;
    *draining += 1;
    let answered = async {
        while *draining > 0 {
            match watch.recv().await {
                Some(WatchReport::Dirty) => {
                    watch.drain().await?;
                    *draining += 1;
                }
                Some(WatchReport::Batch(entries)) => {
                    *draining -= 1;
                    record_guest_paths(
                        debounce,
                        entries.into_iter().map(|entry| entry.path),
                        windows,
                    );
                }
                Some(WatchReport::Rescan) => {
                    *draining -= 1;
                    *rescan = true;
                }
                Some(WatchReport::Error(msg)) => anyhow::bail!(msg),
                None => anyhow::bail!("the guest's watch channel closed"),
            }
        }
        Ok(())
    };
    match tokio::time::timeout(bound, answered).await {
        Ok(done) => done.map(|()| true),
        Err(_) => Ok(false),
    }
}

/// The next thing the guest's watch says, or nothing at all while there is no
/// watch to say it — the loop reopens one at the top rather than here.
async fn next_report(watch: &mut Option<Box<dyn GuestWatch>>) -> Option<WatchReport> {
    match watch {
        Some(watch) => watch.recv().await,
        None => std::future::pending().await,
    }
}

/// `None` means "nothing pending, wait for an event" rather than "wake now".
async fn sleep_for(wake: Option<Duration>) {
    match wake {
        Some(wake) => tokio::time::sleep(wake).await,
        None => std::future::pending().await,
    }
}

/// Root preparation must not turn a vanished agreed tree into an empty
/// replacement that reconciliation would interpret as guest deletions.
async fn refuse_vanished_root(
    workspace: &Workspace,
    guest: &dyn GuestFs,
    ledger: &Ledger,
) -> Result<()> {
    if !ledger.entries.is_empty()
        && guest
            .lstat(&workspace.guest_root)
            .await
            .context("checking the agreed guest workspace root")?
            .is_none()
    {
        anyhow::bail!(
            "the workspace directory {} is gone from the guest; refusing to propagate deletions from a missing tree",
            workspace.guest_root
        );
    }
    Ok(())
}

/// The guest workspace root, made to exist before a watch is opened on it.
///
/// The agent refuses a watch on a root that does not exist, and the pass that
/// would otherwise create it runs only once a watch is open — so a first sync
/// onto a guest with no root would wait for it forever. The root is created
/// here, through the same preparation the pass runs, so it is the default
/// login's and carries the case-sensitivity flag. A root the ledger says was
/// already agreed is refused by name rather than recreated empty.
async fn ready_root(
    workspace: &Workspace,
    sessions: &dyn GuestSessions,
    events: &EventLog,
    ledger: &Ledger,
    learned: &mut Learned,
) -> Result<()> {
    let guest = sessions
        .open()
        .await
        .context("opening a file session as the machine's default login")?;
    if guest.lstat(&workspace.guest_root).await?.is_some() {
        return Ok(());
    }
    refuse_vanished_root(workspace, guest.as_ref(), ledger).await?;
    sessions
        .claim_root(&workspace.guest_root)
        .await
        .with_context(|| format!("claiming the workspace root {}", workspace.guest_root))?;
    preconditions(workspace, sessions, guest.as_ref(), events, learned).await
}

/// §19.6's Windows actions, ahead of the pass that depends on them.
///
/// **Before the plan, not after the applies.** Whether this guest will really
/// make a directory case-sensitive is what decides whether a case collision is
/// an ordinary pair of paths or a refusal, and a syncer that discovered the
/// answer from a failed `mkdir` halfway through would already have landed one
/// of the pair on top of the other. So the workspace root is prepared and the
/// flag is probed first, and the plan is computed from what came back.
///
/// The line-ending setting is attempted every pass until it takes, because a
/// machine whose git arrives later in `provision {}` is the normal case and
/// giving up once would leave the tree quietly converting for the life of the
/// machine. Its warning is said once, not once a pass.
async fn preconditions(
    workspace: &Workspace,
    sessions: &dyn GuestSessions,
    guest: &dyn GuestFs,
    events: &EventLog,
    learned: &mut Learned,
) -> Result<()> {
    let available = prepare_root(
        guest,
        &workspace.guest_root,
        workspace.preconditions.case_sensitive_dirs,
    )
    .await?;
    if available != learned.case_sensitive_dirs {
        learned.case_sensitive_dirs = available;
        if !available {
            events.emit(
                "workspace.degraded",
                json!({
                    "machine": workspace.machine,
                    "path": workspace.guest_root,
                    "reason": "this guest will not make a directory case-sensitive, so two host \
                               paths differing only in case cannot both land and are refused by \
                               name",
                }),
            );
        }
    }

    if !learned.line_endings_off {
        match set_line_endings(sessions).await {
            None => learned.line_endings_off = true,
            Some(why) if !learned.line_endings_said => {
                learned.line_endings_said = true;
                events.emit(
                    "workspace.degraded",
                    json!({
                        "machine": workspace.machine,
                        "reason": format!(
                            "the guest's line-ending conversion is not off yet, so a guest-side \
                             checkout would rewrite the whole tree to CRLF and sync every file \
                             back as modified — retried every pass until it takes: {why}"
                        ),
                    }),
                );
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// A walk is a barrier for both sides, but only lost watch coverage makes
/// every cached digest on a side suspect. Keep overlapping gaps until success.
#[derive(Default)]
struct Rescan {
    host: bool,
    guest: bool,
    dirs: BTreeSet<String>,
}

impl Rescan {
    fn both() -> Self {
        Self {
            host: true,
            guest: true,
            dirs: BTreeSet::new(),
        }
    }

    fn any(&self) -> bool {
        self.host || self.guest || !self.dirs.is_empty()
    }

    fn scan_ledgers(
        &self,
        ledger: &Ledger,
        host_dirty: &BTreeSet<String>,
        guest_dirty: &BTreeSet<String>,
    ) -> (Ledger, Ledger) {
        // Only the scans use these copies. Reconciliation needs the original
        // agreement even where a watch has lost every event.
        let cache = |lost: bool| {
            let mut scan = Ledger::about_nothing();
            if !lost {
                scan.entries.clone_from(&ledger.entries);
                // A dirty path can have the same size and timestamp as its
                // agreement. Check both copies before deciding its direction.
                for path in host_dirty.iter().chain(guest_dirty) {
                    scan.entries.remove(path);
                }
            }
            scan
        };
        let mut host = cache(self.host);
        if !self.dirs.is_empty() {
            // A directory moved into place can replace an entire subtree
            // without a single event naming its children.
            host.entries.retain(|path, _| {
                !self.dirs.contains(path)
                    && !path
                        .match_indices('/')
                        .any(|(i, _)| self.dirs.contains(&path[..i]))
            });
        }
        (host, cache(self.guest))
    }
}

/// What the loop knows that the pass cannot work out for itself.
struct Pending<'a> {
    /// Guest paths the drain reported and the debounce has let settle.
    guest_dirty: &'a BTreeSet<String>,
    /// Settled host writes invalidate the size and mtime digest prefilter.
    host_dirty: &'a BTreeSet<String>,
    /// Paths on either side that are still moving. Deferred, never guessed
    /// at: a file being written is not a file to read.
    in_flight: BTreeSet<String>,
    /// Take the stat-walk rather than probing named paths, and do not
    /// propagate anything until it has completed.
    rescan: &'a Rescan,
    /// List the guest tree by name, against the ledger as it stands, rather
    /// than probing named paths: the first pass under the watch that opens
    /// behind a re-seed. It finds what the guest made between the re-seed's
    /// own look at a directory and that open. **Not the stat-walk**: nothing
    /// the ledger vouches for is hashed again, nothing is unwitnessed, and a
    /// name it finds waits out a quiet period like any change no event named.
    listing: bool,
    /// The walk follows startup or a channel failure. Agreements it finds
    /// present are confirmed, and missing paths get the unwitnessed-absence
    /// policy ([`Inputs::unwitnessed`](super::plan::Inputs::unwitnessed), #190).
    unwitnessed: bool,
    /// A verb is waiting: a walk cannot establish a guest path's quiet period.
    flush: bool,
    /// Guest-side git locks seen on an earlier pass and not yet observed gone.
    lock_candidates: &'a BTreeSet<String>,
    /// Guest files the size guard refused on the last pass. The host holds
    /// none of them and no agreement names them, so the steady state asks
    /// about each by name, or the refusal would be said once and forgotten.
    refused: &'a [Oversize],
    /// Host symlinks the guest refused on an earlier pass and that still
    /// stand, so a pass names a refusal once and not every time it meets it.
    links_refused: &'a [Failure],
    /// What earlier passes saw at each path that had moved, and since when.
    sighted: &'a Sighted,
    /// Who wins where, as the developer has already said.
    resolved: &'a BTreeMap<String, Winner>,
    /// What earlier passes did with the guest's deletions.
    deletions: &'a Deletions,
    /// The held deletions that have waited long enough, `None` where this
    /// pass holds nothing back ([`Deleting::ripe`]).
    ripe: Option<&'a BTreeSet<String>>,
    /// Conflicts a deferred comparison cannot clear.
    previous_halt: Option<Halt>,
    /// What the guest's halt marker currently says, so an unchanged halt does
    /// not rewrite it once a pass.
    marker: Option<String>,
}

/// The guest's deletions across passes (§19.6, [`Deleting`]).
///
/// One **run** of deletions is everything the guest deletes without stopping
/// for a hold period. The mass guard is asked about the run: what it has
/// already had carried onto the host, and what is waiting for it to end.
///
/// Kept by the loop and not on the ledger. A syncer that starts again walks
/// the guest after a break, and that walk deletes nothing on the host that it
/// did not see go (#190), so there is no run for it to inherit.
#[derive(Debug, Default)]
struct Deletions {
    /// Guest→host removals carried out in this run.
    carried: usize,
    /// When a pass last carried one out.
    last: Option<Instant>,
    /// Removals held back, and since when each has been.
    held: BTreeMap<String, Instant>,
    /// The last pass halted on the mass guard. The run cannot end under a
    /// halt: its count is what the halt was decided on, and forgetting it
    /// would let the rest through as a smaller deletion of a smaller tree.
    withheld: bool,
}

impl Deletions {
    /// End the run where the guest has stopped deleting: nothing is held,
    /// nothing is withheld, and nothing was carried out for a hold period.
    fn begin(&mut self, now: Instant, hold: Duration) {
        let quiet = self
            .last
            .is_none_or(|last| now.saturating_duration_since(last) >= hold);
        if self.held.is_empty() && !self.withheld && quiet {
            self.carried = 0;
            self.last = None;
        }
    }

    /// When the held removals have all waited a hold period, with nothing
    /// having joined them since.
    fn ripens(&self, hold: Duration) -> Option<Instant> {
        self.held.values().max().map(|newest| *newest + hold)
    }

    /// The held removals a pass may now carry out: all of them or none,
    /// because one that joined late says the guest was still deleting.
    fn ripe(&self, now: Instant, hold: Duration) -> BTreeSet<String> {
        if self.ripens(hold).is_some_and(|at| at <= now) {
            self.held.keys().cloned().collect()
        } else {
            BTreeSet::new()
        }
    }

    /// Take in what a completed pass did.
    fn record(&mut self, done: &Passed, now: Instant) {
        if done.host_removed > 0 {
            self.carried += done.host_removed;
            self.last = Some(now);
        }
        self.held = done
            .held
            .iter()
            .map(|path| {
                let since = self.held.get(path).copied().unwrap_or(now);
                (path.clone(), since)
            })
            .collect();
        self.withheld = done
            .report
            .halt
            .as_ref()
            .is_some_and(|halt| halt.bulk_delete.is_some());
    }
}

/// What a pass saw at one path that had moved against the ledger, and when it
/// first saw exactly that.
#[derive(Debug, Clone)]
struct Sighting {
    /// `None` where the side no longer holds the path.
    state: Option<State>,
    since: Instant,
}

/// Each side's moved paths as the passes have seen them.
///
/// **The debounce's rule, for a change no event has named yet.** A steady
/// pass stats every agreed path, so it finds a file that moved whether or not
/// the watch has reported it — and the report may simply not have arrived:
/// the loop reads one event a turn, and a pass another path asked for can run
/// while the event for this one waits in the channel. Deciding such a path at
/// once would read a file in the middle of being written. So a moved path
/// with no settled event behind it is decided only once a pass has seen it in
/// the same state a quiet period earlier, and until then it is deferred and
/// handed to the debounce like a reported one.
///
/// The record is what keeps that from repeating. A path that differs from
/// the ledger for good and that no action clears — a file the size guard
/// refuses, say — would otherwise be found afresh by every pass and never
/// read as still.
#[derive(Debug, Clone, Default)]
struct Sighted {
    host: BTreeMap<String, Sighting>,
    guest: BTreeMap<String, Sighting>,
}

/// One side's moved paths this pass, and which of them moved with nothing to
/// say they have stopped.
struct Unsettled {
    /// Every moved path, for the next pass to compare against.
    sighted: BTreeMap<String, Sighting>,
    /// The ones to defer: no settled event, not already in flight, and not
    /// seen in this state a quiet period ago.
    found: BTreeSet<String>,
    /// Deferred without a quiet period of their own: gone from under a
    /// directory that is itself still in one, and decided with it.
    riding: BTreeSet<String>,
}

/// Work out one side's [`Unsettled`].
///
/// `reported` is what the watch named and the debounce let settle, `waiting`
/// what is in a quiet period already, and `decided` the paths whose state an
/// earlier pass has put in front of the developer — a halted path, or one a
/// resolution names — which a second quiet period would only keep halted for
/// one pass more.
///
/// **A directory's report speaks for what went with it.** A delete expands
/// through the ledger rather than through the event stream, because the
/// platforms disagree about whether a removed tree is reported entry by entry.
/// So a path this side no longer holds, under a directory the watch named, is
/// reported when that directory is, and waits exactly as long as it does.
fn unsettled(
    tree: &BTreeMap<String, State>,
    ledger: &Ledger,
    before: &BTreeMap<String, Sighting>,
    reported: &BTreeSet<String>,
    waiting: &BTreeSet<String>,
    decided: &dyn Fn(&str) -> bool,
    now: Instant,
) -> Unsettled {
    let mut out = Unsettled {
        sighted: BTreeMap::new(),
        found: BTreeSet::new(),
        riding: BTreeSet::new(),
    };
    let under = |path: &str, dirs: &BTreeSet<String>| {
        path.match_indices('/')
            .any(|(end, _)| dirs.contains(&path[..end]))
    };
    let paths: BTreeSet<&String> = tree.keys().chain(ledger.entries.keys()).collect();
    for path in paths {
        let state = tree.get(path);
        if !has_moved(state, ledger.entries.get(path)) {
            continue;
        }
        let since = before
            .get(path)
            .filter(|seen| seen.state.as_ref() == state)
            .map(|seen| seen.since);
        let still = since.is_some_and(|since| now.duration_since(since) >= QUIET);
        if !still && !reported.contains(path) && !waiting.contains(path) && !decided(path) {
            if state.is_none() && under(path, waiting) {
                out.riding.insert(path.clone());
            } else if !(state.is_none() && under(path, reported)) {
                out.found.insert(path.clone());
            }
        }
        out.sighted.insert(
            path.clone(),
            Sighting {
                state: state.cloned(),
                since: since.unwrap_or(now),
            },
        );
    }
    out
}

/// What a completed pass tells the loop.
struct Passed {
    /// The prune list as the rules now stand. A change reopens the watch.
    prune: Vec<String>,
    /// Drained paths this pass declined to decide — still moving, a named
    /// skip, or anything at all while the workspace is halted. Handed back so
    /// they are **de-prioritised rather than dropped**: a path nothing touches
    /// again would otherwise wait for a discontinuity to be noticed at all.
    deferred: BTreeSet<String>,
    /// Keep retry reasons separate even when the report truncates its paths.
    lock_deferred: bool,
    rule_deferred: bool,
    /// Host writes whose decisions were deferred still need fresh digests.
    host_deferred: BTreeSet<String>,
    /// Guest-side locks still held, to re-ask about next pass.
    locks: BTreeSet<String>,
    /// Guest files the size guard refuses as things stand, to re-ask about
    /// next pass.
    refused: Vec<Oversize>,
    /// Each side's moved paths as this pass saw them.
    sighted: Sighted,
    /// Host paths that moved with no settled event: their quiet period starts
    /// now.
    found_host: BTreeSet<String>,
    /// The same on the guest's side.
    found_guest: BTreeSet<String>,
    /// Resolutions to hand back: their apply failed, so the developer's answer
    /// has not been carried out yet.
    unresolved: BTreeMap<String, Winner>,
    /// Guest→host removals this pass held back for the guest to stop deleting.
    held: Vec<String>,
    /// How many removals this pass carried out on the host.
    host_removed: usize,
    /// What the marker now says, `None` where there is none.
    marker: Option<String>,
    report: Report,
}

/// One reconciliation, end to end.
async fn pass(
    workspace: &Workspace,
    sessions: &dyn GuestSessions,
    events: &EventLog,
    watch: &HostWatch,
    pending: &Pending<'_>,
    ledger: &mut Ledger,
    learned: &mut Learned,
) -> Result<Passed> {
    let _reconciling = lock_reconciliation(&workspace.host_root).await?;
    let guest = sessions
        .open()
        .await
        .context("opening a file session as the machine's default login")?;
    refuse_vanished_root(workspace, guest.as_ref(), ledger).await?;
    preconditions(workspace, sessions, guest.as_ref(), events, learned).await?;

    let root = workspace.host_root.clone();
    let (host_ledger, scan_ledger) =
        pending
            .rescan
            .scan_ledgers(ledger, pending.host_dirty, pending.guest_dirty);
    let cap = workspace.max_file_bytes;
    let resolved = pending.resolved.clone();
    let windows = guest.windows_names() || workspace.preconditions.windows;
    let (scan, ignores) = tokio::task::spawn_blocking(move || {
        host_scan_resolving(&root, &host_ledger, cap, &resolved, windows)
    })
    .await
    .map_err(|e| anyhow::anyhow!("the workspace scan panicked: {e}"))?
    .with_context(|| format!("walking {}", workspace.host_root.display()))?;

    for failed in watch.register(&workspace.host_root, &scan.dirs) {
        // Never quietly: an unwatched subtree is a subtree that silently
        // stops syncing.
        events.emit(
            "workspace.unwatched",
            json!({"machine": workspace.machine, "directory": failed}),
        );
    }

    // A walk and a post-reseed listing both need every name. Only a gap in
    // guest coverage requires rechecking every guest digest.
    let mut probe = if pending.rescan.any() || pending.listing {
        guest_walk(
            guest.as_ref(),
            &workspace.guest_root,
            &ignores,
            &scan_ledger,
            !ledger.entries.is_empty(),
            workspace.max_file_bytes,
        )
        .await
        .with_context(|| format!("walking the guest tree at {}", workspace.guest_root))?
    } else {
        // What the drain reported joins the host's own set and the ledger's.
        // The obvious exclusions go before the round trip; the rest is
        // decided below, once the kind is known.
        // A directory left standing has no agreement, and the guest may be
        // the side that kept it: it is asked about by name, or its record
        // would read as a directory gone from both sides.
        let mut paths: BTreeSet<String> = scan
            .tree
            .keys()
            .chain(ledger.entries.keys())
            .chain(ledger.left_standing.keys())
            .cloned()
            .chain(
                pending
                    .guest_dirty
                    .iter()
                    .chain(pending.refused.iter().map(|refusal| &refusal.path))
                    .filter(|path| !ignores.verdict(path, false).is_guest_owned())
                    .cloned(),
            )
            .collect();
        // A child's event can arrive before its new directory's. Discover
        // the parents too so they can settle and be planned first.
        for path in pending.guest_dirty {
            for (end, _) in path.match_indices('/') {
                let parent = &path[..end];
                if !ignores.verdict(parent, true).is_guest_owned() {
                    paths.insert(parent.to_owned());
                }
            }
        }
        probe_guest(
            guest.as_ref(),
            &workspace.guest_root,
            &paths,
            &scan_ledger,
            workspace.max_file_bytes,
        )
        .await
    };

    // **Filtering stays host-side**, and it happens *on receipt*: the guest
    // reported what it holds and was never asked to decide whether any of it
    // is in the synced set. That decision is the ignore set, and a guest that
    // held half of it would leave build output in one tree and out of the
    // other. It needs the entry's kind, which is why it is here and not in
    // the path set above — `build/` says nothing about a *file* called
    // `build`.
    probe.tree.retain(|path, state| {
        !ignores
            .verdict(path, state.kind == Kind::Dir)
            .is_guest_owned()
    });

    // A walk can discover edits without a named event. Keep their digest
    // invalidations until the path is decided, including across a halt.
    // What the rules make guest-owned is dropped from the guest's set: it is
    // never decided, so carrying it would keep it owed — and listed as
    // unsynced — forever.
    let mut rehash_host = pending.host_dirty.clone();
    let mut rehash_guest: BTreeSet<String> = pending
        .guest_dirty
        .iter()
        .filter(|path| !ignores.verdict(path, false).is_guest_owned())
        .cloned()
        .collect();
    for (tree, skips, rehash) in [
        (&scan.tree, &scan.skipped, &mut rehash_host),
        (&probe.tree, &probe.skipped, &mut rehash_guest),
    ] {
        rehash.extend(
            tree.iter()
                .filter(|(path, state)| {
                    ledger.entries.get(*path).is_none_or(|agreed| {
                        state.kind != agreed.kind
                            || state
                                .digest
                                .as_ref()
                                .is_some_and(|digest| digest != &agreed.digest)
                    })
                })
                .map(|(path, _)| path.clone()),
        );
        rehash.extend(skips.iter().map(|skip| skip.path.clone()));
    }

    // The ignore rules live in the tree and change under the syncer. A ledger
    // path the developer has just ignored is not a delete on either side: it
    // leaves the ledger and both copies stay where they are.
    let guest_owned: BTreeSet<String> = ledger
        .entries
        .iter()
        .filter(|(path, agreed)| {
            ignores
                .verdict(path, agreed.kind == Kind::Dir)
                .is_guest_owned()
        })
        .map(|(path, _)| path.clone())
        .collect();

    // Everything neither side can be read for, plus everything still being
    // written: deferred, never guessed at.
    let mut undecided = pending.in_flight.clone();

    // A path that moved with no settled event behind it is still being
    // written for all this pass can tell ([`Sighted`]). Walks check guest
    // file transfers below, after deciding conflicts and absences.
    let mut sighted = pending.sighted.clone();
    let (mut found_host, mut found_guest) = (BTreeSet::new(), BTreeSet::new());
    if !pending.rescan.any() {
        let now = Instant::now();
        let unread: BTreeSet<&str> = scan
            .skipped
            .iter()
            .chain(probe.skipped.iter())
            .map(|skip| skip.path.as_str())
            .collect();
        let decided = |path: &str| {
            pending.resolved.contains_key(path)
                || ledger.halted.iter().any(|halted| halted == path)
                || guest_owned.contains(path)
                || unread.contains(path)
        };
        let host = unsettled(
            &scan.tree,
            ledger,
            &pending.sighted.host,
            pending.host_dirty,
            &pending.in_flight,
            &decided,
            now,
        );
        let guest = unsettled(
            &probe.tree,
            ledger,
            &pending.sighted.guest,
            pending.guest_dirty,
            &pending.in_flight,
            &decided,
            now,
        );
        undecided.extend(host.riding);
        undecided.extend(guest.riding);
        (found_host, found_guest) = (host.found, guest.found);
        sighted = Sighted {
            host: host.sighted,
            guest: guest.sighted,
        };
        let found = found_host.len() + found_guest.len();
        if found > 0 {
            events.emit(
                "workspace.deferred",
                json!({
                    "machine": workspace.machine,
                    "reason": format!(
                        "{found} path(s) changed with no report from the watch yet, so they wait \
                         out a quiet period rather than being read while they may still be \
                         written"
                    ),
                    "paths": found_host
                        .iter()
                        .chain(found_guest.iter())
                        .take(REPORTED)
                        .collect::<Vec<_>>(),
                }),
            );
            undecided.extend(found_host.iter().chain(found_guest.iter()).cloned());
        }
    }
    if pending.rescan.any() && pending.flush {
        // An overflow loses the named events that would have kept these
        // paths in the debounce set. A walk finds their current contents,
        // but cannot prove they have stopped changing. Leave them owed so
        // this flush (and therefore capture) cannot declare them in step.
        rehash_guest.extend(
            ledger
                .entries
                .keys()
                .filter(|path| !probe.tree.contains_key(*path))
                .filter(|path| !ignores.verdict(path, false).is_guest_owned())
                .cloned(),
        );
        undecided.extend(rehash_guest.iter().cloned());
    }
    let skipped: Vec<Skip> = scan
        .skipped
        .iter()
        .chain(probe.skipped.iter())
        .cloned()
        .collect();
    undecided.extend(skipped.iter().map(|skip| skip.path.clone()));
    if !probe.unlisted_dirs.is_empty() {
        // The listing says nothing about paths below a skipped directory.
        // Defer existing agreements, host-only paths and reported guest
        // paths under it until their presence can be checked.
        undecided.extend(
            scan.tree
                .keys()
                .chain(ledger.entries.keys())
                .chain(rehash_guest.iter())
                .filter(|path| {
                    path.match_indices('/')
                        .any(|(end, _)| probe.unlisted_dirs.contains(&path[..end]))
                })
                .cloned(),
        );
    }
    // Escaped host names are diagnostic labels only. Refused rule files are
    // still sync objects: only their reading as rules was declined.
    let skipped: Vec<Skip> = skipped
        .into_iter()
        .chain(scan.unrepresentable.iter().cloned())
        .chain(scan.refused_rules.iter().cloned())
        .collect();
    for skip in &skipped {
        events.emit(
            "workspace.skipped",
            json!({"machine": workspace.machine, "path": skip.path, "reason": skip.why}),
        );
    }

    // `.git`'s mutable set, while either side holds a lock on it. **Timing,
    // not a conflict**: the paths are left exactly as they are on both sides
    // and the next pass reconsiders them, so nothing is reported as needing a
    // developer and nothing can be resolved.
    let mut held = scan.locks.clone();
    held.extend(probe.locks.iter().cloned());
    if !pending.rescan.any() {
        // The steady state never walks, so a lock is only known from the
        // watcher having named it once — which means re-asking about the ones
        // already seen rather than waiting to be told again. A lock still
        // inside its debounce window counts too: the debounce exists to stop
        // the syncer *reading* a file mid-write, and a lock is never read, only
        // noticed.
        //
        // And a lock whose own event has not been drained yet is asked for by
        // name wherever the mutable set moved, on either side: the pass would
        // otherwise carry `index` and `HEAD` out from under a commit because
        // the report of `index.lock` was one turn of the loop behind them.
        let candidates: BTreeSet<String> = pending
            .lock_candidates
            .iter()
            .chain(
                pending
                    .guest_dirty
                    .iter()
                    .chain(pending.in_flight.iter())
                    .filter(|path| locks::is_lock(path)),
            )
            .cloned()
            .chain(locks::candidates(
                sighted.host.keys().chain(sighted.guest.keys()),
            ))
            .collect();
        held.extend(guest_locks(guest.as_ref(), &workspace.guest_root, &candidates).await);
    }
    let deferred = locks::deferred(
        &held,
        scan.tree
            .keys()
            .chain(probe.tree.keys())
            .chain(ledger.entries.keys()),
    );
    if !deferred.is_empty() {
        events.emit(
            "workspace.deferred",
            json!({
                "machine": workspace.machine,
                "reason": locks::why(&held, deferred.len()),
                "paths": deferred.iter().take(REPORTED).collect::<Vec<_>>(),
            }),
        );
        undecided.extend(deferred.iter().cloned());
    }

    // A settled child cannot be placed through a missing host directory.
    // Keep it owed until the parent's debounce wakes the loop. Reconciliation
    // can then order the directory and its children in the same pass.
    for path in probe.tree.keys() {
        if path.match_indices('/').any(|(end, _)| {
            let parent = &path[..end];
            undecided.contains(parent) && !scan.tree.contains_key(parent)
        }) {
            undecided.insert(path.clone());
        }
    }

    // The walk after a break is the one look at the guest that can bear an
    // agreement out: a path still there once the watch, or the machine, has
    // been away and come back was durably there. What it finds missing keeps
    // its mark, which is what tells the plan to copy it again (#190).
    let mut bookkeeping = false;
    if pending.unwitnessed {
        let before = ledger.unconfirmed.len();
        ledger
            .unconfirmed
            .retain(|path| !probe.tree.contains_key(path));
        bookkeeping = ledger.unconfirmed.len() != before;
    }

    let mut plan = reconcile(&Inputs {
        host: &scan.tree,
        guest: &probe.tree,
        ledger,
        undecided: &undecided,
        guest_owned: &guest_owned,
        resolved: pending.resolved,
        deleting: Deleting {
            carried: pending.deletions.carried,
            ripe: pending.ripe,
        },
        max_file_bytes: workspace.max_file_bytes,
        case_folding: learned.case_folding(),
        unwitnessed: pending.unwitnessed,
    });
    // Said when the held set grows and not once a pass: the same paths are
    // held by every pass until the guest goes quiet.
    if plan
        .held
        .iter()
        .any(|path| !pending.deletions.held.contains_key(path))
    {
        events.emit(
            "workspace.deferred",
            json!({
                "machine": workspace.machine,
                "reason": format!(
                    "the guest deleted {} path(s), which is a deletion large enough to wait for: \
                     they are removed on the host once the guest has deleted nothing more for a \
                     moment, so a deletion that is still running is judged whole",
                    plan.held.len() + pending.deletions.carried,
                ),
                "held": plan.held.len(),
                "paths": plan.held.iter().take(REPORTED).collect::<Vec<_>>(),
            }),
        );
    }
    // A flush that overlaps a watch reopen defers changed guest paths for
    // another quiet window. Keep their known conflicts until a pass can
    // compare the copies, so this pass cannot resume transfers or accept the
    // new ignore digest while the conflict is still unresolved.
    if let Some(previous) = &pending.previous_halt {
        plan.conflicts.extend(
            previous
                .conflicts
                .iter()
                .filter(|conflict| {
                    undecided.contains(&conflict.path) && !guest_owned.contains(&conflict.path)
                })
                .cloned(),
        );
        plan.conflicts.sort_by(|a, b| a.path.cmp(&b.path));
    }

    // Before the transfer, always, and naming the file and both ways out.
    for refusal in &plan.oversize {
        events.emit(
            "workspace.refused",
            json!({
                "machine": workspace.machine,
                "path": refusal.path,
                "size": refusal.size,
                "cap": refusal.cap,
                "reason": refusal.to_string(),
            }),
        );
    }
    // Refuse-at-seed, loudly, naming every path: where the case-sensitivity
    // flag could not be set, a collision is the one thing that must never be
    // allowed to happen quietly.
    // Its own event rather than the size guard's: the two refusals name
    // different things and offer different ways out, and one payload shape
    // that sometimes has a `size` is how a surface ends up sniffing keys.
    for collision in &plan.collisions {
        events.emit(
            "workspace.case_collision",
            json!({
                "machine": workspace.machine,
                "paths": collision.paths,
                "reason": collision.to_string(),
            }),
        );
    }
    // A burst warns and carries on. The distinction that decides it: the size
    // guard refuses because a 4 GB `.vhdx` is unwanted work, where a build
    // burst is wanted work that happens to be large — and halting here would
    // let a `cargo build` into an un-ignored `target/` stop the dev machine.
    if let Some(volume) = &plan.volume {
        events.emit(
            "workspace.volume",
            json!({
                "machine": workspace.machine,
                "path": volume.prefix,
                "paths": volume.paths,
                "bytes": volume.bytes,
                "reason": volume.to_string(),
            }),
        );
    }

    // **Scan then halt**, naming every conflicting path in the batch: a
    // host-side `git pull` collides in batches, and halting on the first would
    // turn one pull into thirty resolve-and-resume round trips. The rules'
    // digest in the ledger is what lets this say *these conflict because you
    // just changed the rules* — the un-ignored `.env` case, where the two
    // sides differing is the normal situation.
    let rules = ignores.digest();
    let rules_changed = !ledger.ignore_digest.is_empty() && ledger.ignore_digest != rules;
    let halt = Halt::of(&workspace.machine, &plan, rules_changed);
    if let Some(halt) = &halt {
        events.emit(
            "workspace.halted",
            json!({
                "machine": workspace.machine,
                "reason": halt.headline(),
                "rules_changed": halt.rules_changed,
                "paths": halt.reasons().into_iter().take(REPORTED).map(|(path, why)| json!({
                    "path": path,
                    "reason": why,
                })).collect::<Vec<_>>(),
                "total": halt.paths().len(),
                "resolve": halt.routes(),
            }),
        );
    }

    // **The whole workspace stops, both directions.** What still runs is only
    // what moves nothing the developer did not ask for: the ledger-only work,
    // which is what makes *make the two sides identical by hand* a resolution
    // route needing no verb, and the actions at paths a resolution names.
    //
    // Nothing is interrupted to get here. A pass scans, reconciles and only
    // then applies, so the halt is decided before this pass has transferred
    // anything and the previous pass's transfers completed long ago — which is
    // §19.6's *finish the file in flight* as a property of the shape rather
    // than as a thing to remember.
    let mut carried = match halt {
        Some(_) => plan.while_halted(pending.resolved),
        None => plan.clone(),
    };
    // A walk can find a guest writer before its first notification. Start
    // the usual timer even if the walk was caused by our own host mkdir.
    // Keep rule files visible to the ordering check below, and hold any
    // removal paired with a deferred replacement at the same path.
    if pending.rescan.any() {
        for action in &plan.actions {
            if let Action::PutFile {
                direction: Direction::ToHost,
                path,
                ..
            } = action
                && !pending.guest_dirty.contains(path)
                && !pending.resolved.contains_key(path)
            {
                found_guest.insert(path.clone());
                undecided.insert(path.clone());
            }
        }
    }
    // Commit guest rule files before copying guest output in their scope.
    // The next host scan reads the committed rules, including their normal
    // precedence and pruning. An unsettled rule can arrive in the same batch
    // as settled output, so hold that output while the rule settles too.
    let rule_dirs: BTreeSet<String> = carried
        .actions
        .iter()
        .filter_map(|action| match action {
            Action::PutFile {
                direction: Direction::ToHost,
                path,
                ..
            } => rule_dir(path),
            _ => None,
        })
        .chain(pending.in_flight.iter().filter_map(|path| rule_dir(path)))
        .map(str::to_owned)
        .collect();
    let rule_deferred: BTreeSet<String> = carried
        .actions
        .iter()
        .filter(|action| action.direction() == Direction::ToHost)
        .map(Action::path)
        // A removal without a guest copy brings no output across. It may
        // also clear a child of a directory being replaced by a rule file.
        .filter(|path| probe.tree.contains_key(*path))
        .filter(|path| {
            let own_dir = rule_dir(path);
            std::iter::once("")
                .chain(path.match_indices('/').map(|(end, _)| &path[..end]))
                .any(|dir| own_dir != Some(dir) && rule_dirs.contains(dir))
        })
        .map(str::to_owned)
        .collect();
    carried.actions.retain(|action| {
        !rule_deferred.contains(action.path()) && !found_guest.contains(action.path())
    });
    undecided.extend(rule_deferred.iter().cloned());
    let applied = apply(
        guest.as_ref(),
        &Target {
            host_root: workspace.host_root.clone(),
            guest_root: workspace.guest_root.clone(),
            case_sensitive_dirs: learned.case_sensitive_dirs,
        },
        &carried,
        ledger,
    )
    .await;

    for path in &applied.left_standing {
        events.emit(
            "workspace.left_standing",
            json!({
                "machine": workspace.machine,
                "path": path,
                "reason": "one side dropped this directory, but the other still holds its own \
                           content in it",
            }),
        );
    }
    // Attempted, and named where it did not take: §19.4 makes a
    // symlink-capable image a precondition, and vmlab does not work around it
    // silently.
    // Said once: a link the pass meets again, because the host still differs
    // from the ledger there, is the same refusal.
    for refused in &applied.symlinks_refused {
        if pending
            .links_refused
            .iter()
            .any(|said| said.path == refused.path)
        {
            continue;
        }
        events.emit(
            "workspace.symlink_refused",
            json!({"machine": workspace.machine, "path": refused.path, "reason": refused.why}),
        );
    }
    // One directory the guest would not take the flag on, where the probe
    // said it would. Rare enough to be worth naming individually — the
    // machine-wide answer was already settled before the plan.
    for degraded in &applied.case_insensitive_dirs {
        learned.case_sensitive_dirs = false;
        events.emit(
            "workspace.degraded",
            json!({"machine": workspace.machine, "path": degraded.path, "reason": degraded.why}),
        );
    }
    for failure in &applied.failures {
        events.emit(
            "workspace.failed",
            json!({"machine": workspace.machine, "path": failure.path, "reason": failure.why}),
        );
    }

    // Written after the applies, so every agreement in it is one whose rename
    // completed. Losing this file loses agreements, which the next pass
    // re-derives by digest; writing it early would lose work.
    //
    // The **rules' digest** is the one field a halted pass leaves alone. The
    // ledger records what the two sides have agreed *under* a set of rules, and
    // a halt is precisely the state of not having agreed under the new ones —
    // recording them anyway would cost the halt its own explanation on the very
    // next pass, which is the sentence a developer who just edited
    // `.vmlabignore` needs most.
    let prune = ignores.prune_list(&scan.pruned);
    //
    // So does a pass that left a path the ledger has never held waiting out
    // its quiet period. A path the new rules bring into scope is exactly
    // that, it may be the conflict they cause, and it has not been compared
    // yet — the next pass has to be able to say why it halts.
    let uncompared = pending
        .in_flight
        .iter()
        .chain(found_host.iter())
        .chain(found_guest.iter())
        .any(|path| !ledger.entries.contains_key(path));
    let record_rules = if halt.is_some() || (rules_changed && uncompared) {
        ledger.ignore_digest.clone()
    } else {
        rules
    };
    // The halted paths ride the ledger for the snapshot bracket's sake
    // (§19.6): a restore refuses while a halt stands, and `vmlab down` takes
    // the syncer holding it — so without this, stopping a machine would be a
    // way to lose the refusal along with it.
    let halted_now = halt.as_ref().map(Halt::paths).unwrap_or_default();
    // Absences nothing saw stay withheld by name, because the break that made
    // them unwitnessed is over by the next pass.
    if ledger.withheld != plan.withheld {
        ledger.withheld = plan.withheld.clone();
        bookkeeping = true;
    }
    if !plan.nothing_to_record()
        || bookkeeping
        || ledger.ignore_digest != record_rules
        || ledger.prune != prune
        || ledger.halted != halted_now
    {
        ledger.ignore_digest = record_rules;
        ledger.prune = prune.clone();
        ledger.halted = halted_now;
        ledger
            .save(&workspace.ledger_path)
            .with_context(|| format!("saving {}", workspace.ledger_path.display()))?;
    }

    if applied.moved() {
        events.emit(
            "workspace.synced",
            json!({
                "machine": workspace.machine,
                "guest_placed": applied.to_guest.placed,
                "guest_removed": applied.to_guest.removed,
                "host_placed": applied.to_host.placed,
                "host_removed": applied.to_host.removed,
                "adopted": applied.adopted,
            }),
        );
    }

    // The guest's only view of a halt (§19.6). Written after the applies so it
    // describes a state that has settled, and only when it changes — a file
    // rewritten every pass would churn the editor and the guest's own
    // `git status` for nothing.
    let wanted = halt.as_ref().map(halt::marker);
    if wanted != pending.marker {
        match place_marker(guest.as_ref(), &workspace.guest_root, wanted.as_deref()).await {
            Ok(()) => {}
            // Never a reason to stop: the halt itself is already reported
            // host-side, and losing the guest's copy of the news is worse
            // handled by pretending the halt did not happen.
            Err(e) => events.emit(
                "workspace.failed",
                json!({
                    "machine": workspace.machine,
                    "path": join_guest(&workspace.guest_root, halt::MARKER),
                    "reason": format!(
                        "the halt marker could not be written into the guest, so from inside the \
                         machine this halt is invisible: {e:#}"
                    ),
                }),
            ),
        }
    }

    // Keep resolutions that were deferred or failed to apply. They still
    // need to be carried out.
    let mut unresolved: BTreeMap<String, Winner> = applied
        .failures
        .iter()
        .chain(&applied.symlinks_refused)
        .filter_map(|failure| {
            pending
                .resolved
                .get(&failure.path)
                .map(|winner| (failure.path.clone(), *winner))
        })
        .collect();
    unresolved.extend(
        pending
            .resolved
            .iter()
            .filter(|(path, _)| undecided.contains(*path))
            .map(|(path, winner)| (path.clone(), *winner)),
    );

    // A symlink the guest refused is not among them: it warns and carries on
    // (§19.4), it holds no guest work, and it does not end until the image
    // changes, so neither trouble nor a retry is any use (labd-sync-2 F19).
    let failed: Vec<_> = applied.failures.iter().collect();
    // A refusal stands until a pass acts at the path again, or the host no
    // longer holds a link there.
    let mut symlinks_refused = applied.symlinks_refused.clone();
    symlinks_refused.extend(
        pending
            .links_refused
            .iter()
            .filter(|said| {
                carried
                    .actions
                    .iter()
                    .all(|action| action.path() != said.path)
            })
            .filter(|said| {
                std::fs::symlink_metadata(workspace.host_root.join(&said.path))
                    .is_ok_and(|meta| meta.file_type().is_symlink())
            })
            .cloned(),
    );
    symlinks_refused.sort_by(|a, b| a.path.cmp(&b.path));
    let trouble = (!failed.is_empty()).then(|| {
        format!(
            "{} workspace actions failed: {}",
            failed.len(),
            failed
                .iter()
                .take(REPORTED)
                .map(|failure| failure.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        )
    });
    let mut owed = match halt {
        // Keep guest work and known deletions across the halt. An untracked
        // path absent on both sides has nothing left to reconcile.
        Some(_) => rehash_guest
            .into_iter()
            .filter(|path| {
                scan.tree.contains_key(path)
                    || probe.tree.contains_key(path)
                    || ledger.entries.contains_key(path)
                    || undecided.contains(path)
            })
            .collect::<BTreeSet<_>>(),
        None => rehash_guest.intersection(&undecided).cloned().collect(),
    };
    // A full walk can discover a new guest file without a dirty notification.
    // Keep failures directly so the next named probe still includes that file.
    owed.extend(failed.iter().map(|failure| failure.path.clone()));
    owed.extend(rule_deferred.iter().cloned());
    // A held deletion is guest work the host has not taken, and is listed as
    // such until a pass carries it out.
    owed.extend(plan.held.iter().cloned());

    // A refusal this pass could not look at again still stands: the path is
    // inside a quiet period or behind a lock, and nothing has said the file
    // is gone or smaller.
    let mut oversize = plan.oversize.clone();
    let carried: Vec<Oversize> = pending
        .refused
        .iter()
        .filter(|refusal| undecided.contains(&refusal.path))
        .filter(|refusal| oversize.iter().all(|said| said.path != refusal.path))
        .cloned()
        .collect();
    oversize.extend(carried);
    oversize.sort_by(|a, b| a.path.cmp(&b.path));

    Ok(Passed {
        prune,
        host_deferred: match halt {
            Some(_) => rehash_host.clone(),
            None => rehash_host.intersection(&undecided).cloned().collect(),
        },
        deferred: owed,
        lock_deferred: !deferred.is_empty(),
        rule_deferred: !rule_deferred.is_empty(),
        locks: held,
        refused: guest_refusals(&oversize),
        sighted,
        found_host,
        found_guest,
        unresolved,
        held: plan.held.clone(),
        host_removed: applied.to_host.removed,
        marker: wanted,
        report: Report {
            trouble,
            halt,
            volume: plan.volume.clone(),
            skipped: skipped.into_iter().take(REPORTED).collect(),
            oversize,
            symlinks_refused,
            deferred: deferred
                .into_iter()
                .chain(rule_deferred)
                .take(REPORTED)
                .collect(),
            ..Report::default()
        },
    })
}

/// The refusals that name a file only the guest holds.
fn guest_refusals(oversize: &[Oversize]) -> Vec<Oversize> {
    oversize
        .iter()
        .filter(|refusal| refusal.direction == Direction::ToHost)
        .cloned()
        .collect()
}

fn rule_dir(path: &str) -> Option<&str> {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    matches!(name, GIT_IGNORE | VMLAB_IGNORE).then_some(dir)
}

/// The bracket's re-seed as one pass: the whole workspace carried back to the
/// canonical copy after a snapshot restore (§19.6, [`reseed`](super::reseed)).
///
/// It stands in for a reconciliation rather than beside one, and the two
/// differences are the point. It asks the guest nothing it would act on — the
/// tree is walked only to decide what to overwrite and delete — and it takes no
/// stat-walk in the ordinary sense, because there is no question about what
/// happened to that tree: vmlab did it.
///
/// The halt marker is not written or read here. A restore that reached this
/// point either had no halt or was asked for it explicitly, and the halt it
/// discarded is gone with the guest state it was about — so the marker goes
/// with the rest of the rolled-back tree, as an ordinary removal or an
/// overwrite, and the loop's own `marker` starts empty on the restarted loop.
async fn reconverge(
    workspace: &Workspace,
    sessions: &dyn GuestSessions,
    events: &EventLog,
    ledger: &mut Ledger,
    learned: &mut Learned,
) -> Result<Report> {
    let _reconciling = lock_reconciliation(&workspace.host_root).await?;
    let guest = sessions
        .open()
        .await
        .context("opening a file session as the machine's default login")?;
    // Before the re-seed for the same reason it comes before an ordinary pass:
    // whether this guest will hold two names differing only in case decides
    // whether a colliding pair is transferred or refused, and finding out from
    // a failed `mkdir` half way through means one of them has already landed
    // on the other.
    preconditions(workspace, sessions, guest.as_ref(), events, learned).await?;

    let done = super::reseed::reconverge(
        guest.as_ref(),
        workspace,
        learned.case_sensitive_dirs,
        learned.case_folding(),
        ledger,
    )
    .await?;
    if let Err(error) = ledger.save(&workspace.ledger_path) {
        ledger.reseed_owed = true;
        return Err(error).with_context(|| format!("saving {}", workspace.ledger_path.display()));
    }

    events.emit(
        if done.complete() {
            "workspace.reconverged"
        } else {
            "workspace.deferred"
        },
        json!({
            "machine": workspace.machine,
            "placed": done.placed,
            "removed": done.removed,
            "adopted": done.adopted,
            "reason": done.headline(&workspace.machine),
        }),
    );
    for refusal in &done.oversize {
        events.emit(
            "workspace.refused",
            json!({
                "machine": workspace.machine,
                "path": refusal.path,
                "size": refusal.size,
                "cap": refusal.cap,
                "reason": refusal.to_string(),
            }),
        );
    }
    for collision in &done.collisions {
        events.emit(
            "workspace.case_collision",
            json!({
                "machine": workspace.machine,
                "paths": collision.paths,
                "reason": collision.to_string(),
            }),
        );
    }
    for skip in done.skipped.iter().chain(done.refused_rules.iter()) {
        events.emit(
            "workspace.skipped",
            json!({"machine": workspace.machine, "path": skip.path, "reason": skip.why}),
        );
    }
    // Attempted, and named where it did not take, as in an ordinary pass.
    for refused in &done.symlinks_refused {
        events.emit(
            "workspace.symlink_refused",
            json!({"machine": workspace.machine, "path": refused.path, "reason": refused.why}),
        );
    }
    // Failed paths stay under host-authoritative reseeding on every retry.
    for failure in &done.failures {
        events.emit(
            "workspace.failed",
            json!({"machine": workspace.machine, "path": failure.path, "reason": failure.why}),
        );
    }

    Ok(Report {
        reseed: (!done.complete()).then(|| RESEEDING.to_string()),
        trouble: (!done.complete()).then(|| {
            format!(
                "{} Failures: {}. Skipped: {}. Oversize: {}. Case collisions: {}.",
                done.headline(&workspace.machine),
                done.failures
                    .iter()
                    .take(REPORTED)
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
                done.skipped
                    .iter()
                    .take(REPORTED)
                    .map(|skip| format!("{}: {}", skip.path, skip.why))
                    .collect::<Vec<_>>()
                    .join("; "),
                done.oversize
                    .iter()
                    .take(REPORTED)
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
                done.collisions
                    .iter()
                    .take(REPORTED)
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; "),
            )
        }),
        // A restore discards the guest side of the workspace, so whatever the
        // two sides were disagreeing about before it is not a disagreement any
        // more. There is nothing left for a developer to resolve.
        halt: None,
        skipped: done
            .skipped
            .into_iter()
            .chain(done.refused_rules)
            .take(REPORTED)
            .collect(),
        oversize: done.oversize,
        symlinks_refused: done.symlinks_refused,
        ..Report::default()
    })
}

/// Put the halt marker at the guest's workspace root, or take it away.
///
/// Temp-then-rename in the target's own directory, like every other apply and
/// for the same reason: an editor watching the tree must never see a
/// half-written one. Both names are in the ignore floor, so neither the temp
/// nor the marker itself can become a sync object.
async fn place_marker(guest: &dyn GuestFs, guest_root: &str, body: Option<&str>) -> Result<()> {
    let marker = join_guest(guest_root, halt::MARKER);
    let Some(body) = body else {
        return guest.remove(&marker).await;
    };
    let scratch = tempfile::NamedTempFile::new().context("a host scratch file for the marker")?;
    std::fs::write(scratch.path(), body).context("writing the marker")?;
    let temp = join_guest(guest_root, &format!("{TEMP_PREFIX}halt"));
    guest.push(scratch.path(), &temp).await?;
    guest.rename(&temp, &marker).await
}

#[cfg(test)]
mod tests {
    use super::super::guest::fake::{FakeGuest, FakeWatcher, Node};
    use super::*;
    use crate::labd::workspace::ledger::Ledger;
    use crate::labd::workspace::plan::{Conflict, ConflictKind};

    #[test]
    fn workspace_lock_child_probe() {
        let Some(path) = std::env::var_os("VMLAB_TEST_WORKSPACE_LOCK") else {
            return;
        };
        let file = std::fs::OpenOptions::new().write(true).open(path).unwrap();
        let lock = nix::fcntl::Flock::lock(file, nix::fcntl::FlockArg::LockExclusiveNonblock);
        if std::env::var("VMLAB_TEST_WORKSPACE_LOCK_FREE").as_deref() == Ok("yes") {
            assert!(lock.is_ok(), "the workspace lock was not released");
        } else {
            let (_, error) = lock.expect_err("another process acquired the held workspace lock");
            assert_eq!(error, nix::errno::Errno::EWOULDBLOCK);
        }
    }

    #[tokio::test]
    async fn workspace_reconciliation_lock_excludes_other_processes() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().canonicalize().unwrap();
        let child = parent.join("child");
        std::fs::create_dir(&child).unwrap();
        let alias = parent.join("alias");
        std::os::unix::fs::symlink(&child, &alias).unwrap();
        let guard = lock_reconciliation(&alias).await.unwrap();
        let probe = |root: &Path, free: &str| {
            let path = reconciliation_lock_path(&reconciliation_lock_dir(), root);
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "labd::workspace::syncer::tests::workspace_lock_child_probe",
                    "--nocapture",
                ])
                .env("VMLAB_TEST_WORKSPACE_LOCK", &path)
                .env("VMLAB_TEST_WORKSPACE_LOCK_FREE", free)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}\n{}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            );
        };
        probe(&child, "no");
        probe(&parent, "no");
        drop(guard);
        probe(&child, "yes");
        probe(&parent, "yes");
    }

    /// One shared fake guest behind every session, so each pass sees what
    /// the last one wrote — which is what a real guest does — and one shared
    /// watcher, so a test can say "the guest noticed this" to a watch the
    /// syncer is already holding.
    struct OneFake {
        guest: Arc<FakeGuest>,
        watcher: Arc<FakeWatcher>,
        before_watch: fn(&FakeGuest, &[String]),
        /// The prune list of every watch that has been opened, in order.
        opens: std::sync::Mutex<Vec<Vec<String>>>,
        /// How many guest writes had already happened when each watch opened.
        ///
        /// How a test says *the re-seed completed before the watch reopened*
        /// as a fact rather than as a hope: the ordering is the whole of
        /// §19.6's rule, and without this a test could only observe that both
        /// things eventually happened.
        opened_after: std::sync::Mutex<Vec<usize>>,
        /// Every root the syncer asked to have claimed, in order.
        claims: std::sync::Mutex<Vec<String>>,
    }

    impl OneFake {
        fn new(guest: Arc<FakeGuest>) -> Arc<OneFake> {
            let watcher = FakeWatcher::new(guest.clone(), "/src");
            Arc::new(OneFake {
                guest,
                watcher,
                before_watch: |_, _| {},
                opens: std::sync::Mutex::new(Vec::new()),
                opened_after: std::sync::Mutex::new(Vec::new()),
                claims: std::sync::Mutex::new(Vec::new()),
            })
        }

        fn claims(&self) -> Vec<String> {
            self.claims.lock().expect("claims").clone()
        }

        fn opens(&self) -> Vec<Vec<String>> {
            self.opens.lock().expect("opens").clone()
        }

        fn opened_after(&self) -> Vec<usize> {
            self.opened_after.lock().expect("opened_after").clone()
        }
    }

    #[async_trait]
    impl GuestSessions for OneFake {
        async fn open(&self) -> Result<Box<dyn GuestFs>> {
            Ok(Box::new(self.guest.clone()))
        }

        async fn watch(&self, root: &str, prune: Vec<String>) -> Result<Box<dyn GuestWatch>> {
            // What the real agent does: a watch has to be opened on a root
            // that already exists.
            if !matches!(self.guest.get(root), Some(Node::Dir)) {
                anyhow::bail!("watch root {root}: No such file or directory (os error 2)");
            }
            (self.before_watch)(&self.guest, &prune);
            self.opens.lock().expect("opens").push(prune);
            self.opened_after
                .lock()
                .expect("opened_after")
                .push(self.guest.writes().len());
            Ok(self.watcher.session())
        }

        async fn claim_root(&self, root: &str) -> Result<()> {
            self.claims.lock().expect("claims").push(root.to_string());
            self.guest.dir(root);
            Ok(())
        }
    }

    #[async_trait]
    impl GuestRun for OneFake {
        async fn run(&self, argv: Vec<String>) -> Result<super::super::windows::Ran> {
            let ok = self.guest.ran(argv);
            Ok(super::super::windows::Ran {
                exit_code: if ok { 0 } else { 127 },
                stderr: if ok {
                    String::new()
                } else {
                    "'git' is not recognized".into()
                },
            })
        }
    }

    struct PausedSession {
        sessions: Arc<OneFake>,
        opened: Arc<Notify>,
        release: Option<Arc<Notify>>,
    }

    #[async_trait]
    impl GuestRun for PausedSession {
        async fn run(&self, argv: Vec<String>) -> Result<super::super::windows::Ran> {
            self.sessions.run(argv).await
        }
    }

    #[async_trait]
    impl GuestSessions for PausedSession {
        async fn open(&self) -> Result<Box<dyn GuestFs>> {
            self.opened.notify_one();
            if let Some(release) = &self.release {
                release.notified().await;
            }
            self.sessions.open().await
        }

        async fn watch(&self, root: &str, prune: Vec<String>) -> Result<Box<dyn GuestWatch>> {
            self.sessions.watch(root, prune).await
        }

        async fn claim_root(&self, root: &str) -> Result<()> {
            self.sessions.claim_root(root).await
        }
    }

    async fn isolated_pass(
        ws: Workspace,
        sessions: Arc<dyn GuestSessions>,
        events: Arc<EventLog>,
    ) -> Passed {
        isolated_walk(ws, sessions, events, &[], &[]).await
    }

    async fn isolated_walk(
        ws: Workspace,
        sessions: Arc<dyn GuestSessions>,
        events: Arc<EventLog>,
        settled: &[&str],
        waiting: &[&str],
    ) -> Passed {
        let watch = HostWatch::start(&ws.host_root).unwrap();
        let mut ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        let mut learned = Learned::from(ws.preconditions);
        pass(
            &ws,
            sessions.as_ref(),
            &events,
            &watch,
            &Pending {
                guest_dirty: &settled.iter().map(|p| p.to_string()).collect(),
                host_dirty: &BTreeSet::new(),
                in_flight: waiting.iter().map(|p| p.to_string()).collect(),
                rescan: &Rescan::both(),
                listing: false,
                unwitnessed: false,
                flush: false,
                lock_candidates: &BTreeSet::new(),
                refused: &[],
                links_refused: &[],
                sighted: &Sighted::default(),
                resolved: &BTreeMap::new(),
                deletions: &Deletions::default(),
                ripe: None,
                previous_halt: None,
                marker: None,
            },
            &mut ledger,
            &mut learned,
        )
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn disjoint_workspace_opens_while_another_guest_is_silent() {
        let root_a = tempfile::tempdir().unwrap();
        let root_b = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let a = workspace(root_a.path(), state.path());
        let b = Workspace {
            machine: "dev02".into(),
            ledger_path: Ledger::path(state.path(), "dev02"),
            ..workspace(root_b.path(), state.path())
        };
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let entered_a = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let pass_a = tokio::spawn(isolated_pass(
            a,
            Arc::new(PausedSession {
                sessions: OneFake::new(Arc::new(FakeGuest::new())),
                opened: entered_a.clone(),
                release: Some(release.clone()),
            }),
            events.clone(),
        ));
        entered_a.notified().await;

        let entered_b = Arc::new(Notify::new());
        let pass_b = isolated_pass(
            b,
            Arc::new(PausedSession {
                sessions: OneFake::new(Arc::new(FakeGuest::new())),
                opened: entered_b.clone(),
                release: None,
            }),
            events,
        );
        tokio::pin!(pass_b);
        // Drive the second pass to its first wait while the first guest stays silent.
        let done_b = tokio::select! {
            biased;
            done = &mut pass_b => Some(done),
            () = std::future::ready(()) => None,
        };
        let opened = tokio::select! {
            biased;
            () = entered_b.notified() => true,
            () = std::future::ready(()) => false,
        };
        release.notify_one();
        pass_a.await.unwrap();
        if done_b.is_none() {
            pass_b.await;
        }
        assert!(opened, "the silent guest blocked a disjoint workspace");
    }

    #[tokio::test]
    async fn competing_guest_edits_sharing_a_host_root_are_serialized() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "baseline").unwrap();
        let a = workspace(dir.path(), state.path());
        let b = Workspace {
            machine: "dev02".into(),
            ledger_path: Ledger::path(state.path(), "dev02"),
            ..a.clone()
        };
        let guest_a = Arc::new(FakeGuest::new());
        let guest_b = Arc::new(FakeGuest::new());
        let sessions_a = OneFake::new(guest_a.clone());
        let sessions_b = OneFake::new(guest_b.clone());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        isolated_pass(a.clone(), sessions_a.clone(), events.clone()).await;
        isolated_pass(b.clone(), sessions_b.clone(), events.clone()).await;
        guest_a.file("/src/main.rs", "guest A edit", 42);
        guest_b.file("/src/main.rs", "guest B edit", 43);
        let entered_a = Arc::new(Notify::new());
        let entered_b = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let task_a = tokio::spawn(isolated_walk(
            a,
            Arc::new(PausedSession {
                sessions: sessions_a,
                opened: entered_a.clone(),
                release: Some(release.clone()),
            }),
            events.clone(),
            &["main.rs"],
            &[],
        ));
        entered_a.notified().await;
        let task_b = tokio::spawn(isolated_pass(
            b,
            Arc::new(PausedSession {
                sessions: sessions_b,
                opened: entered_b.clone(),
                release: None,
            }),
            events,
        ));
        let overlapped = tokio::time::timeout(Duration::from_millis(50), entered_b.notified())
            .await
            .is_ok();
        release.notify_one();
        let done_a = task_a.await.unwrap();
        let done_b = task_b.await.unwrap();
        assert!(
            !overlapped,
            "the second machine entered reconciliation before the first completed"
        );
        assert!(done_a.report.halt.is_none());
        assert!(
            done_b.report.halt.is_some(),
            "the competing edit must conflict with the first committed edit"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "guest A edit"
        );
        assert_eq!(
            guest_b.text("/src/main.rs").as_deref(),
            Some("guest B edit")
        );
    }

    /// The stop of a machine takes its syncer's last pass and then waits for
    /// the loop to end. A guest that never answers held that second wait for
    /// good, so the stop wait the lab daemon reports was no bound at all
    /// (docs/reviews/lab-lifecycle-2.md F15). The clock is paused: the limit
    /// below is virtual time, and it is the bound the daemon reports.
    #[tokio::test(start_paused = true)]
    async fn a_stop_ends_within_its_bound_for_a_guest_that_never_answers() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();
        let ws = workspace(dir.path(), state.path());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let opened = Arc::new(Notify::new());
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                ws.clone(),
                Arc::new(PausedSession {
                    sessions: OneFake::new(Arc::new(FakeGuest::new())),
                    opened: opened.clone(),
                    // Never notified: the guest takes the session and says
                    // nothing more.
                    release: Some(Arc::new(Notify::new())),
                }),
                events,
            )
            .await;
        opened.notified().await;

        let stopped = tokio::time::timeout(
            LAST_PASS_BOUND + Duration::from_secs(1),
            syncers.stop_before_machine("dev01", true),
        )
        .await;
        assert!(
            stopped.is_ok(),
            "the stop outlasted the bound the lab daemon reports for it"
        );
        assert!(!syncers.is_running("dev01").await);
        // The pass that was cut off carried nothing, and the record says so.
        let ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        assert!(
            ledger.left_owed.is_some(),
            "a last pass that did not complete left no record on the ledger"
        );
    }

    fn workspace(dir: &std::path::Path, lab_local: &std::path::Path) -> Workspace {
        Workspace {
            machine: "dev01".into(),
            host_root: dir.to_path_buf(),
            guest_root: "/src".into(),
            ledger_path: Ledger::path(lab_local, "dev01"),
            max_file_bytes: 1 << 30,
            preconditions: Preconditions::default(),
        }
    }

    /// The same, on a machine whose guest family and login make §19.6's three
    /// Windows actions apply.
    fn windows_workspace(
        dir: &std::path::Path,
        lab_local: &std::path::Path,
        windows: Preconditions,
    ) -> Workspace {
        Workspace {
            preconditions: windows,
            ..workspace(dir, lab_local)
        }
    }

    /// Every event the lab emitted, as `(name, data)`.
    fn events_of(state: &std::path::Path) -> Vec<(String, serde_json::Value)> {
        let path = state.join("events.jsonl");
        std::fs::read_to_string(path)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
            .map(|ev| {
                (
                    ev["event"].as_str().unwrap_or_default().to_string(),
                    ev["data"].clone(),
                )
            })
            .collect()
    }

    /// Wait for a predicate to hold, so the test asserts on the syncer's
    /// output rather than on a sleep.
    async fn eventually(mut check: impl FnMut() -> bool) -> bool {
        for _ in 0..200 {
            if check() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        check()
    }

    /// The same, where the question has to be *asked* — a syncer's report
    /// lives behind an async lookup, so `eventually`'s sync closure cannot
    /// reach it.
    async fn eventually_async<F, Fut>(mut check: F) -> bool
    where
        F: FnMut() -> Fut,
        Fut: std::future::Future<Output = bool>,
    {
        for _ in 0..200 {
            if check().await {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        check().await
    }

    /// The whole acceptance case in one: the declared workspace appears in
    /// the guest, and a later host-side edit lands too — with the loop owned
    /// by nothing but the lab daemon.
    #[tokio::test]
    async fn a_workspace_seeds_and_then_follows_host_side_edits() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/main.rs"), "fn main() {}").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                workspace(dir.path(), state.path()),
                OneFake::new(guest.clone()),
                events,
            )
            .await;

        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/src/main.rs").is_some()).await
        };
        assert!(seeded, "the seed never landed: {:?}", guest.paths());
        assert!(syncers.is_running("dev01").await);

        std::fs::write(dir.path().join("src/main.rs"), "fn main() { work() }").unwrap();
        let followed = {
            let guest = guest.clone();
            eventually(move || {
                guest.text("/src/src/main.rs").as_deref() == Some("fn main() { work() }")
            })
            .await
        };
        assert!(followed, "the host-side edit never propagated");

        syncers.stop("dev01").await;
        assert!(!syncers.is_running("dev01").await);
    }

    /// A guest with no workspace root yet gets one before the watch opens,
    /// because the agent refuses a watch on a root that does not exist. It is
    /// claimed once, and a root that is already there is left alone.
    #[tokio::test]
    async fn a_missing_guest_root_is_claimed_before_the_watch_opens() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let sessions = OneFake::new(guest.clone());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;

        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/main.rs").is_some()).await
        };
        assert!(seeded, "the seed never landed: {:?}", guest.paths());
        assert_eq!(sessions.claims(), ["/src"]);
        assert_eq!(sessions.opens().len(), 1, "the watch opened once");
        syncers.stop("dev01").await;

        // A second run finds the root and claims nothing.
        let (events, _rx) = EventLog::recording("lab", state.path().join("events2.jsonl"));
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;
        let reopened = {
            let sessions = sessions.clone();
            eventually(move || sessions.opens().len() == 2).await
        };
        assert!(reopened, "the second run never opened its watch");
        assert_eq!(sessions.claims(), ["/src"]);
        syncers.stop("dev01").await;
    }

    /// The other direction, and the one where authoring actually happens: the
    /// developer is attached *into* the guest, so a guest-side save has to
    /// reach the canonical copy through the same ledger discipline.
    #[tokio::test]
    async fn a_guest_side_edit_reaches_the_canonical_copy() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "fn main() {}").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let sessions = OneFake::new(guest.clone());
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;

        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/main.rs").is_some()).await
        };
        assert!(seeded, "the seed never landed");

        // The developer types, guest-side, and the guest's watcher notices.
        guest.file("/src/main.rs", "fn main() { typed_in_the_guest() }", 42);
        guest.file("/src/new.rs", "fn new() {}", 42);
        sessions.watcher.mark("main.rs");
        sessions.watcher.mark("new.rs");

        let landed = {
            let dir = dir.path().to_path_buf();
            eventually(move || {
                std::fs::read_to_string(dir.join("main.rs")).unwrap_or_default()
                    == "fn main() { typed_in_the_guest() }"
                    && dir.join("new.rs").is_file()
            })
            .await
        };
        assert!(landed, "the guest-side edit never reached the host");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new.rs")).unwrap(),
            "fn new() {}"
        );
        syncers.stop("dev01").await;

        // It arrived through the drain rather than through a walk: the steady
        // state asks about named paths, and the stat-walk is the exception.
        assert!(sessions.watcher.drains() > 0, "nothing was ever drained");

        // Under the same ledger discipline: the agreement records each side
        // from that side.
        let ledger = Ledger::load(&Ledger::path(state.path(), "dev01"), dir.path(), "/src");
        assert_eq!(ledger.entries["new.rs"].guest.mtime_ns, 42);
        assert_ne!(ledger.entries["new.rs"].host.mtime_ns, 42);
    }

    #[tokio::test]
    async fn a_walk_defers_a_guest_edit_until_the_file_settles() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path(), state.path());
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "baseline").unwrap();
        let guest = Arc::new(FakeGuest::new());
        let sessions = OneFake::new(guest.clone());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        isolated_pass(ws.clone(), sessions.clone(), events.clone()).await;
        guest.file("/src/main.rs", "partial", 42);
        let walk = isolated_pass(ws.clone(), sessions.clone(), events.clone()).await;
        assert!(walk.found_guest.contains("main.rs"));
        assert!(walk.deferred.contains("main.rs"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "baseline");
        guest.file("/src/main.rs", "complete", 43);
        isolated_walk(ws, sessions, events, &["main.rs"], &[]).await;
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "complete");
    }

    #[tokio::test]
    async fn a_settled_guest_file_waits_for_its_missing_host_parent() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path(), state.path());
        let guest = Arc::new(FakeGuest::new());
        guest.dir("/src/pkg");
        guest.file("/src/pkg/new.rs", "guest work", 42);
        let sessions = OneFake::new(guest);
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let first = isolated_walk(
            ws.clone(),
            sessions.clone(),
            events.clone(),
            &["pkg/new.rs"],
            &["pkg"],
        )
        .await;
        assert!(first.report.trouble.is_none());
        assert!(first.deferred.contains("pkg/new.rs"));
        assert!(!dir.path().join("pkg").exists());
        let next = isolated_walk(ws, sessions, events, &["pkg", "pkg/new.rs"], &[]).await;
        assert!(next.report.trouble.is_none());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("pkg/new.rs")).unwrap(),
            "guest work"
        );
    }

    #[tokio::test]
    async fn failed_new_guest_pulls_remain_pending_after_dirty_and_full_walk_passes() {
        for rescan in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let state = tempfile::tempdir().unwrap();
            let ws = workspace(dir.path(), state.path());
            let guest = Arc::new(FakeGuest::new());
            guest.dir("/src");
            guest.file("/src/new.rs", "guest work", 42);
            guest.fail_pull("/src/new.rs");
            let sessions = OneFake::new(guest);
            let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
            let watch = HostWatch::start(&ws.host_root).unwrap();
            let mut ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
            let mut learned = Learned::from(ws.preconditions);
            let dirty = BTreeSet::from(["new.rs".into()]);
            let coverage = if rescan {
                Rescan::both()
            } else {
                Rescan::default()
            };
            let mut pending = Pending {
                guest_dirty: &dirty,
                host_dirty: &BTreeSet::new(),
                in_flight: BTreeSet::new(),
                rescan: &coverage,
                listing: false,
                unwitnessed: false,
                flush: false,
                lock_candidates: &BTreeSet::new(),
                refused: &[],
                links_refused: &[],
                sighted: &Sighted::default(),
                resolved: &BTreeMap::new(),
                deletions: &Deletions::default(),
                ripe: None,
                previous_halt: None,
                marker: None,
            };
            let failed = pass(
                &ws,
                sessions.as_ref(),
                &events,
                &watch,
                &pending,
                &mut ledger,
                &mut learned,
            )
            .await
            .unwrap();
            assert!(!dir.path().join("new.rs").exists());
            assert!(
                failed.deferred.contains("new.rs"),
                "failed pull was forgotten; rescan={rescan}"
            );
            assert!(
                failed
                    .report
                    .trouble
                    .as_deref()
                    .is_some_and(|why| why.contains("new.rs"))
            );
            let report = Report {
                passes: 1,
                unsynced: failed.deferred.iter().cloned().collect(),
                ..failed.report
            };
            assert!(super::super::bracket::Outstanding::of("dev01", &report).is_some());
            pending.guest_dirty = &failed.deferred;
            let covered = Rescan::default();
            pending.rescan = &covered;
            let retried = pass(
                &ws,
                sessions.as_ref(),
                &events,
                &watch,
                &pending,
                &mut ledger,
                &mut learned,
            )
            .await
            .unwrap();
            assert_eq!(
                std::fs::read_to_string(dir.path().join("new.rs")).unwrap(),
                "guest work"
            );
            assert!(retried.deferred.is_empty());
            assert!(retried.report.trouble.is_none());
        }
    }

    #[tokio::test]
    async fn failed_guest_pull_retries_without_another_watch_event() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "seed").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        guest.file("/src/new.rs", "guest work", 42);
        guest.fail_pull("/src/new.rs");
        sessions.watcher.mark("new.rs");
        assert!(eventually(|| syncer.report().trouble.is_some()).await);
        assert!(syncer.report().unsynced.contains(&"new.rs".into()));
        guest.fail_pull("/src/new.rs");
        assert!(syncers.before_capture("dev01", None, false).await.is_err());
        tokio::time::timeout(RETRY + Duration::from_secs(3), async {
            loop {
                if std::fs::read_to_string(dir.path().join("new.rs"))
                    .ok()
                    .as_deref()
                    == Some("guest work")
                    && syncer.report().trouble.is_none()
                    && syncer.report().unsynced.is_empty()
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .expect("the failed pull must retry without another event or flush");
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn changed_guest_root_stops_before_the_watch_and_preserves_the_rewind() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path(), state.path());
        Ledger::mark_rewound(&ws.ledger_path, dir.path(), "/old").unwrap();
        let syncer = Arc::new(Syncer::new(ws.clone(), SETTLE));
        let sessions = OneFake::new(Arc::new(FakeGuest::new()));
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let (_stop, halted) = watch::channel(false);
        run(syncer.clone(), sessions, events, halted, |_| {
            panic!("must not watch the new tree")
        })
        .await;
        let report = syncer.pass_now().await.unwrap();
        assert!(report.trouble.unwrap().contains("/old"));
        assert!(Ledger::load(&ws.ledger_path, dir.path(), "/old").reseed_owed);
    }

    #[tokio::test]
    async fn fatal_host_watch_read_error_reopens_and_rescans() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let guest = Arc::new(FakeGuest::new());
        let sessions = OneFake::new(guest.clone());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncer = Arc::new(Syncer::new(workspace(dir.path(), state.path()), SETTLE));
        let (stop, halted) = watch::channel(false);
        let mut first = true;
        let task = tokio::spawn(run(syncer.clone(), sessions, events, halted, move |root| {
            if std::mem::take(&mut first) {
                HostWatch::start_with_reader(root, |_| Err(nix::errno::Errno::EIO))
            } else {
                HostWatch::start(root)
            }
        }));
        assert!(eventually(|| syncer.report().rescans > 0).await);
        let rescans = syncer.report().rescans;

        std::fs::write(dir.path().join("missed.txt"), "missed edit").unwrap();
        assert!(eventually(|| syncer.report().rescans > rescans).await);
        assert!(
            eventually(|| guest.text("/src/missed.txt").as_deref() == Some("missed edit")).await
        );

        std::fs::write(dir.path().join("later.txt"), "later edit").unwrap();
        assert!(eventually(|| guest.text("/src/later.txt").as_deref() == Some("later edit")).await);
        stop.send(true).unwrap();
        task.await.unwrap();
    }

    #[tokio::test]
    async fn flush_carries_writes_made_just_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "seed").unwrap();
        let guest = Arc::new(FakeGuest::new());
        let sessions = OneFake::new(guest.clone());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        assert_eq!(guest.text("/src/main.rs").as_deref(), Some("seed"));
        // Written and flushed at once: the path is still inside its quiet
        // period when the flush's pass is computed.
        for round in 0..5 {
            let text = format!("edit {round}");
            std::fs::write(dir.path().join("f.txt"), &text).unwrap();
            let report = syncer.pass_now().await.unwrap();
            assert_eq!(
                guest.text("/src/f.txt").as_deref(),
                Some(text.as_str()),
                "flush answered before carrying a write made before it"
            );
            assert!(report.unsynced.is_empty(), "{:?}", report.unsynced);

            // The guest half: noticed by the agent, not yet drained.
            guest.file(&format!("/src/g{round}.txt"), &text, 42 + round);
            sessions.watcher.mark(&format!("g{round}.txt"));
            let report = syncer.pass_now().await.unwrap();
            assert_eq!(
                std::fs::read_to_string(dir.path().join(format!("g{round}.txt"))).ok(),
                Some(text.clone()),
                "flush answered before carrying a guest write made before it"
            );
            assert!(report.unsynced.is_empty(), "{:?}", report.unsynced);
        }
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn flush_leaves_a_guest_path_still_being_written_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "seed").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        let writer = {
            let (guest, watcher) = (guest.clone(), sessions.watcher.clone());
            tokio::spawn(async move {
                for i in 0..40 {
                    guest.file("/src/busy.txt", &i.to_string(), 100 + i);
                    watcher.mark("busy.txt");
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
            })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        let report = syncer.pass_now().await.unwrap();
        assert!(
            report.unsynced.contains(&"busy.txt".to_string()),
            "a path still moving must not be read by a flush: {:?}",
            report.unsynced
        );
        writer.abort();
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn capture_refuses_a_guest_writer_after_overflow_during_flush() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "seed").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();

        // Hold the flush's first answer so the discontinuity happens while
        // capture is waiting, rather than on an earlier background pass.
        sessions.watcher.mute();
        let drains = sessions.watcher.drains();
        let capture = syncers.before_capture("dev01", None, false);
        let overflow = async {
            tokio::time::timeout(Duration::from_secs(5), async {
                while sessions.watcher.drains() == drains {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .expect("capture did not ask the guest watch");
            guest.file("/src/busy.txt", "writing", 100);
            sessions.watcher.overflow();
            sessions.watcher.unmute();
            let (guest, watcher) = (guest.clone(), sessions.watcher.clone());
            (tokio::spawn(async move {
                for i in 0..100 {
                    guest.file("/src/busy.txt", &i.to_string(), 101 + i);
                    // Like a saturated queue, give no usable named events.
                    watcher.overflow();
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            }),)
        };
        let (result, (writer,)) = tokio::join!(capture, overflow);
        writer.abort();
        let refused = result.expect_err("overflow must not let a moving file into capture");
        let said = format!("{refused:#}");
        assert!(said.contains("Still owed: busy.txt"), "{said}");

        // The deferred path is retained and a later flush can carry it once
        // the writer has stopped, without needing a new named event.
        syncer.pass_now().await.unwrap();
        syncers.before_capture("dev01", None, false).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("busy.txt")).unwrap(),
            guest.text("/src/busy.txt").unwrap(),
        );
        syncers.stop("dev01").await;
    }

    /// VML-110: a guest whose watch does not answer the pre-flight flush
    /// within the bound (a very slow guest) refuses the capture and says why,
    /// rather than capturing a tree with the guest's unreported writes left
    /// out. Once the guest catches up, the capture goes through with the write
    /// carried.
    #[tokio::test]
    async fn a_capture_refuses_while_the_guest_watch_does_not_answer() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "seed").unwrap();
        let settle = Duration::from_millis(300);
        let (syncers, guest, sessions) =
            seeded_lab_settling(dir.path(), state.path(), "/src/main.rs", Some(settle)).await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        syncers.before_capture("dev01", None, false).await.unwrap();

        sessions.watcher.mute();
        guest.file("/src/late.txt", "written in the guest", 42);
        sessions.watcher.mark("late.txt");
        let started = Instant::now();
        let refused = syncers
            .before_capture("dev01", None, false)
            .await
            .expect_err("a capture must refuse while the guest's watch does not answer");
        let said = format!("{refused:#}");
        assert!(said.contains("watch did not answer within 0.3 s"), "{said}");
        assert!(said.contains("no flag for this"), "{said}");
        // Two bounded asks and one quiet period, never the verb timeout.
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "{:?}",
            started.elapsed()
        );
        assert!(!dir.path().join("late.txt").exists());
        assert!(syncer.report().unanswered.is_some());

        // Flush and status must give the same reason as capture, including
        // through the serialized status the daemon sends to the CLI.
        let flush = syncer.pass_now().await.unwrap().project();
        let status = syncer.report().project();
        for report in [flush, status] {
            let wire = serde_json::to_value(report).unwrap();
            let report = serde_json::from_value(wire).unwrap();
            let said = crate::cli::dev::sync_report("dev01", &report);
            assert!(
                said.contains("waiting: The guest's watch did not answer"),
                "{said}"
            );
            assert!(said.contains("not reported yet are unknown"), "{said}");
            assert!(!said.contains("in step"), "{said}");
        }

        sessions.watcher.unmute();
        assert!(
            eventually(|| std::fs::read_to_string(dir.path().join("late.txt"))
                .ok()
                .as_deref()
                == Some("written in the guest"))
            .await,
            "the late answer was not carried"
        );
        syncers.before_capture("dev01", None, false).await.unwrap();
        assert!(syncer.report().unanswered.is_none());
        let flush = syncer.pass_now().await.unwrap().project();
        let status = syncer.report().project();
        for report in [flush, status] {
            let said = crate::cli::dev::sync_report("dev01", &report);
            assert!(!said.contains("watch did not answer"), "{said}");
            assert!(said.contains("in step"), "{said}");
        }
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn walks_rehash_only_paths_with_lost_coverage_or_dirty_events() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path(), state.path());
        let guest = Arc::new(FakeGuest::new());
        let sessions = OneFake::new(guest.clone());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        std::fs::create_dir(dir.path().join("lib")).unwrap();
        for path in ["lib/a", "library", "dirty"] {
            std::fs::write(dir.path().join(path), "baseline").unwrap();
        }
        isolated_pass(ws.clone(), sessions, events).await;
        let ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        let mut walk = Rescan::default();
        walk.dirs.insert("lib".into());
        let dirty = BTreeSet::from(["dirty".into()]);
        let (host, remote) = walk.scan_ledgers(&ledger, &BTreeSet::new(), &dirty);
        let (scan, ignores) = super::super::scan::host_scan(dir.path(), &host, u64::MAX).unwrap();
        assert!(scan.tree["lib/a"].digest.is_some());
        assert!(scan.tree["library"].digest.is_none());
        guest.file(
            "/src/dirty",
            "guestnew",
            ledger.entries["dirty"].guest.mtime_ns,
        );
        let probe = guest_walk(guest.as_ref(), "/src", &ignores, &remote, true, u64::MAX)
            .await
            .unwrap();
        assert!(probe.tree["lib/a"].digest.is_none());
        assert!(probe.tree["library"].digest.is_none());
        assert!(probe.tree["dirty"].digest.is_some());

        walk.guest = true;
        let (host, remote) = walk.scan_ledgers(&ledger, &BTreeSet::new(), &dirty);
        assert!(host.entries.contains_key("library"));
        assert!(remote.entries.is_empty());
        assert!(ledger.entries.contains_key("dirty"));
    }

    #[tokio::test]
    async fn watcher_events_detect_edits_with_unchanged_size_and_mtime() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "baseline").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        let ws = workspace(dir.path(), state.path());
        let ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        guest.file(
            "/src/main.rs",
            "guestnew",
            ledger.entries["main.rs"].guest.mtime_ns,
        );
        sessions.watcher.mark("main.rs");
        assert!(
            eventually(|| std::fs::read_to_string(&path).unwrap() == "guestnew").await,
            "guest dirty event did not invalidate the cached digest"
        );
        syncer.pass_now().await.unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "hostedit").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        assert!(
            eventually(|| guest.text("/src/main.rs").as_deref() == Some("hostedit")).await,
            "host dirty event did not invalidate the cached digest"
        );
        syncer.pass_now().await.unwrap();
        let ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        guest.file(
            "/src/main.rs",
            "overflow",
            ledger.entries["main.rs"].guest.mtime_ns,
        );
        sessions.watcher.overflow();
        assert!(
            eventually(|| std::fs::read_to_string(&path).unwrap() == "overflow").await,
            "watch discontinuity did not invalidate the cached digest"
        );
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn rescan_rehash_keeps_a_missing_guest_root_from_deleting_host_files() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "baseline").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        guest.unlink("/src/main.rs");
        guest.unlink("/src");
        sessions.watcher.overflow();
        assert!(
            eventually(|| syncer.report().trouble.is_some()).await,
            "the missing root must fail the rescan"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "baseline"
        );
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn a_rule_file_the_guest_wrote_is_applied_before_its_siblings_are_carried() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path(), state.path());
        let guest = Arc::new(FakeGuest::new());
        guest.file("/src/.gitignore", "target/\n", 60);
        guest.dir("/src/target");
        guest.file("/src/target/out.bin", "build output", 61);
        guest.file("/src/main.rs", "source", 62);
        let sessions = OneFake::new(guest);
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let first = isolated_pass(ws.clone(), sessions.clone(), events.clone()).await;
        assert!(first.found_guest.contains(".gitignore"));
        assert!(!dir.path().join("target").exists());
        assert!(!dir.path().join(".gitignore").exists());
        let settled = &[".gitignore", "target/out.bin", "main.rs"];
        isolated_walk(ws.clone(), sessions.clone(), events.clone(), settled, &[]).await;
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".gitignore")).unwrap(),
            "target/\n"
        );
        assert!(!dir.path().join("target").exists());
        isolated_walk(ws, sessions, events, settled, &[]).await;
        assert!(!dir.path().join("target").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "source"
        );
    }

    #[tokio::test]
    async fn rescan_rehash_keeps_discovered_conflicts_on_the_next_named_pass() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "baseline").unwrap();
        let ws = workspace(dir.path(), state.path());
        let guest = Arc::new(FakeGuest::new());
        let sessions = OneFake::new(guest.clone());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        isolated_pass(ws.clone(), sessions.clone(), events.clone()).await;
        let mut ledger = Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root);
        let mut learned = Learned::from(ws.preconditions);
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::fs::write(&path, "hostedit").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();
        guest.file(
            "/src/main.rs",
            "guestnew",
            ledger.entries["main.rs"].guest.mtime_ns,
        );
        std::fs::write(dir.path().join(".gitignore"), "build/\n").unwrap();
        let agreed_rules = ledger.ignore_digest.clone();
        let watch = HostWatch::start(&ws.host_root).unwrap();
        let mut pending = Pending {
            guest_dirty: &BTreeSet::new(),
            host_dirty: &BTreeSet::new(),
            in_flight: BTreeSet::new(),
            rescan: &Rescan::both(),
            listing: false,
            unwitnessed: false,
            flush: false,
            lock_candidates: &BTreeSet::new(),
            refused: &[],
            links_refused: &[],
            sighted: &Sighted::default(),
            resolved: &BTreeMap::new(),
            deletions: &Deletions::default(),
            ripe: None,
            previous_halt: None,
            marker: None,
        };
        let first = pass(
            &ws,
            sessions.as_ref(),
            &events,
            &watch,
            &pending,
            &mut ledger,
            &mut learned,
        )
        .await
        .unwrap();
        assert!(
            first
                .report
                .halt
                .as_ref()
                .is_some_and(|halt| halt.rules_changed)
        );
        pending.flush = true;
        pending.previous_halt = first.report.halt;
        pending.marker = first.marker;
        let flushed = pass(
            &ws,
            sessions.as_ref(),
            &events,
            &watch,
            &pending,
            &mut ledger,
            &mut learned,
        )
        .await
        .unwrap();
        assert!(flushed.deferred.contains("main.rs"));
        assert_eq!(flushed.report.halt, pending.previous_halt);
        assert_eq!(ledger.ignore_digest, agreed_rules);

        let covered = Rescan::default();
        pending.rescan = &covered;
        pending.flush = false;
        pending.guest_dirty = &flushed.deferred;
        pending.host_dirty = &flushed.host_deferred;
        pending.previous_halt = flushed.report.halt;
        pending.marker = flushed.marker;
        let second = pass(
            &ws,
            sessions.as_ref(),
            &events,
            &watch,
            &pending,
            &mut ledger,
            &mut learned,
        )
        .await
        .unwrap();
        assert!(
            second.report.halt.is_some(),
            "the rescan's conflict vanished without resolution"
        );
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hostedit");
        assert_eq!(guest.text("/src/main.rs").as_deref(), Some("guestnew"));
    }

    /// **The guest is never asked to decide**, and the answer it gives is
    /// filtered host-side on receipt. A build writing into a guest-owned
    /// directory reaches the drain like anything else, and it is the host that
    /// declines to carry it — which is what keeps build output out of the
    /// canonical tree without the guest holding any part of the ignore set.
    #[tokio::test]
    async fn a_guest_owned_path_the_guest_reported_is_filtered_host_side() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "build/\n*.log\n").unwrap();
        std::fs::write(dir.path().join("app.rs"), "x").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let sessions = OneFake::new(guest.clone());
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/app.rs").is_some()).await
        };
        assert!(seeded);

        // A guest-side build, and a real edit alongside it.
        guest.dir("/src/build");
        guest.file("/src/build/app.o", "object code", 9);
        guest.file("/src/debug.log", "noise", 9);
        guest.file("/src/app.rs", "edited", 9);
        for path in ["build", "build/app.o", "debug.log", "app.rs"] {
            sessions.watcher.mark(path);
        }

        let edited = {
            let dir = dir.path().to_path_buf();
            eventually(move || {
                std::fs::read_to_string(dir.join("app.rs")).unwrap_or_default() == "edited"
            })
            .await
        };
        assert!(edited, "the real edit never landed");
        assert!(!dir.path().join("build").exists(), "build output crossed");
        assert!(!dir.path().join("debug.log").exists());
        syncers.stop("dev01").await;
    }

    /// A channel that dies is a **watch discontinuity** like any other: the
    /// watch reopens and the next pass walks, because the guest kept running
    /// and may have moved underneath us. That is the whole recovery — there is
    /// no ack for a batch and no resync token, because the loss self-heals
    /// through a path that has to exist anyway.
    #[tokio::test]
    async fn a_dropped_watch_channel_reopens_and_walks() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "a").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let sessions = OneFake::new(guest.clone());
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/a.rs").is_some()).await
        };
        assert!(seeded);

        // The agent restarted. What the guest did while the channel was down
        // was reported to nobody.
        guest.file("/src/while-down.rs", "written with no watch", 55);
        sessions.watcher.fail("the agent restarted");

        let found = {
            let dir = dir.path().to_path_buf();
            eventually(move || dir.join("while-down.rs").is_file()).await
        };
        assert!(found, "the reopen never walked, so the change never synced");
        assert!(
            sessions.opens().len() > 1,
            "the watch never reopened: {:?}",
            sessions.opens()
        );
        syncers.stop("dev01").await;
    }

    /// A guest-side delete propagates, and a *directory* delete expands
    /// through the **ledger** rather than through an event stream — the two
    /// platforms disagree about whether children are reported at all, and the
    /// ledger knows exactly what was agreed to be in there.
    #[tokio::test]
    async fn a_guest_side_directory_delete_expands_through_the_ledger() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("old")).unwrap();
        std::fs::write(dir.path().join("old/a.rs"), "a").unwrap();
        std::fs::write(dir.path().join("old/b.rs"), "b").unwrap();
        std::fs::write(dir.path().join("keep.rs"), "keep").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let sessions = OneFake::new(guest.clone());
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;

        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/old/b.rs").is_some()).await
        };
        assert!(seeded, "the seed never landed: {:?}", guest.paths());

        // `rm -rf old` in the guest. One platform reports the children, the
        // other reports the directory — so the host is told only the
        // directory, which is the harder of the two.
        for path in ["/src/old/a.rs", "/src/old/b.rs", "/src/old"] {
            guest.unlink(path);
        }
        sessions.watcher.mark("old");

        let gone = {
            let dir = dir.path().to_path_buf();
            eventually(move || !dir.join("old").exists()).await
        };
        assert!(gone, "the guest-side delete never reached the host");
        assert!(
            dir.path().join("keep.rs").exists(),
            "it took the wrong tree"
        );
        syncers.stop("dev01").await;
    }

    /// A directory the guest deleted, that the host cannot drop because it
    /// still holds ignored content there, stays deleted in the guest (review
    /// #380 F11). No later pass and no walk makes it again, until a synced
    /// file has to land under it.
    #[tokio::test]
    async fn a_directory_left_standing_is_not_made_again() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "target/\n").unwrap();
        std::fs::create_dir_all(dir.path().join("crate/target")).unwrap();
        std::fs::write(dir.path().join("crate/target/host.o"), "host build").unwrap();
        std::fs::write(dir.path().join("crate/a.rs"), "a").unwrap();
        let (syncers, guest, sessions) =
            seeded_lab(dir.path(), state.path(), "/src/crate/a.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();

        guest.unlink("/src/crate/a.rs");
        guest.unlink("/src/crate");
        sessions.watcher.mark("crate/a.rs");
        sessions.watcher.mark("crate");
        let removed = {
            let dir = dir.path().to_path_buf();
            eventually(move || !dir.join("crate/a.rs").exists()).await
        };
        assert!(removed, "the guest delete never reached the host");

        // Past the quiet period a path with no agreement waits out, more
        // than once, and then through a walk of both trees.
        for _ in 0..3 {
            tokio::time::sleep(QUIET * 2).await;
            syncer.pass_now().await.unwrap();
        }
        assert!(
            guest.get("/src/crate").is_none(),
            "the directory the guest deleted is back: {:?}",
            guest.paths()
        );
        sessions.watcher.overflow();
        tokio::time::sleep(QUIET * 2).await;
        let report = syncer.pass_now().await.unwrap();
        assert!(
            guest.get("/src/crate").is_none(),
            "a walk made the directory the guest deleted again: {:?}",
            guest.paths()
        );
        assert!(dir.path().join("crate/target/host.o").exists());
        assert!(report.halt.is_none(), "{:?}", report.halt);
        assert!(report.unsynced.is_empty(), "{:?}", report.unsynced);

        // A synced file under it is work for the guest, and brings the
        // directory with it.
        std::fs::write(dir.path().join("crate/b.rs"), "b").unwrap();
        let landed = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/crate/b.rs").as_deref() == Some("b")).await
        };
        assert!(
            landed,
            "a new file under it never landed: {:?}",
            guest.paths()
        );
        syncers.stop("dev01").await;
    }

    /// An overflow **warns and never halts** — a build burst is wanted work
    /// that happens to be large — but it *is* a barrier: nothing propagates
    /// in either direction until the walk that re-establishes agreement has
    /// completed, or the host would see "host changed, guest unchanged" and
    /// overwrite guest work through the ledger with no conflict raised.
    #[tokio::test]
    async fn an_overflow_forces_a_walk_that_finds_what_the_events_lost() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.rs"), "a").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, mut rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let sessions = OneFake::new(guest.clone());
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/a.rs").is_some()).await
        };
        assert!(seeded);

        // A build burst: the guest wrote far more than its set could hold, so
        // no path was reported at all. Only the walk can find this.
        guest.file("/src/burst.rs", "written during the burst", 77);
        sessions.watcher.overflow();

        let found = {
            let dir = dir.path().to_path_buf();
            eventually(move || dir.join("burst.rs").is_file()).await
        };
        assert!(found, "the walk never ran, so the lost path never synced");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("burst.rs")).unwrap(),
            "written during the burst"
        );

        let mut warned = false;
        while let Ok(event) = rx.try_recv() {
            warned |= event.event == "workspace.rescan";
        }
        assert!(warned, "the overflow was not reported");
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn an_unreadable_guest_directory_never_deletes_host_files() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("lib/nested")).unwrap();
        let source = dir.path().join("lib/nested/a.rs");
        std::fs::write(&source, "a").unwrap();
        std::fs::write(dir.path().join("main.rs"), "m").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        assert_eq!(guest.text("/src/lib/nested/a.rs").as_deref(), Some("a"));

        guest.unreadable("/src/lib");
        guest.file("/src/lib-extra.rs", "found by the walk", 77);
        sessions.watcher.overflow();
        let reported = eventually(|| {
            let report = syncer.report();
            report.skipped.iter().any(|skip| skip.path == "lib")
        })
        .await;
        assert!(reported, "the walk must report the unreadable directory");
        assert!(eventually(|| dir.path().join("lib-extra.rs").exists()).await);
        syncers.stop("dev01").await;
        assert_eq!(
            std::fs::read_to_string(&source)
                .expect("the host file must survive the failed listing"),
            "a"
        );
        assert_eq!(guest.text("/src/lib/nested/a.rs").as_deref(), Some("a"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("lib-extra.rs")).unwrap(),
            "found by the walk"
        );
    }

    /// The prune list is computed host-side and handed to the guest, which is
    /// never asked to decide anything. A rules change reopens the watch on
    /// the new list, because a prefix cannot be edited in place.
    #[tokio::test]
    async fn the_watch_opens_on_a_host_computed_prune_list_and_reopens_when_it_changes() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), "node_modules/\n").unwrap();
        std::fs::write(dir.path().join("app.js"), "x").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let sessions = OneFake::new(guest.clone());
        syncers
            .start(
                workspace(dir.path(), state.path()),
                sessions.clone(),
                events,
            )
            .await;

        let pruned = {
            let sessions = sessions.clone();
            eventually(move || {
                sessions
                    .opens()
                    .iter()
                    .any(|p| p == &["node_modules".to_string()])
            })
            .await
        };
        assert!(
            pruned,
            "the guest was never handed the prune list: {:?}",
            sessions.opens()
        );

        std::fs::write(dir.path().join(".gitignore"), "node_modules/\ntarget/\n").unwrap();
        let reopened = {
            let sessions = sessions.clone();
            eventually(move || {
                sessions
                    .opens()
                    .iter()
                    .any(|p| p == &["node_modules".to_string(), "target".to_string()])
            })
            .await
        };
        assert!(
            reopened,
            "the watch never reopened on the new rules: {:?}",
            sessions.opens()
        );
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn a_guest_delete_across_a_prune_reopen_reaches_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let source = dir.path().join("old.rs");
        std::fs::write(&source, "agreed").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let mut sessions = OneFake::new(guest.clone());
        Arc::get_mut(&mut sessions).unwrap().before_watch = |guest, prune| {
            if prune.iter().any(|prefix| prefix == "build") {
                guest.unlink("/src/old.rs");
            }
        };
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(workspace(dir.path(), state.path()), sessions, events)
            .await;
        let syncer = syncers.get("dev01").await.unwrap();
        assert!(
            eventually(|| syncer.report().rescans == 1).await,
            "the initial walk did not finish"
        );
        assert_eq!(guest.text("/src/old.rs").as_deref(), Some("agreed"));

        std::fs::write(dir.path().join(".vmlabignore"), "build/\n").unwrap();
        assert!(
            eventually(|| syncer.report().rescans >= 2).await,
            "the walk after the prune reopen did not finish"
        );
        syncers.stop("dev01").await;
        assert!(syncer.report().halt.is_none());
        assert!(!source.exists(), "the guest deletion must reach the host");
        assert!(guest.get("/src/old.rs").is_none());
    }

    /// The ledger is written where `destroy` will wipe it, and it survives a
    /// restart of the syncer — a settled workspace transfers nothing.
    #[tokio::test]
    async fn the_ledger_lands_in_lab_local_state_and_is_reused() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                workspace(dir.path(), state.path()),
                OneFake::new(guest.clone()),
                events.clone(),
            )
            .await;

        let path = Ledger::path(state.path(), "dev01");
        let landed = {
            let path = path.clone();
            eventually(move || path.is_file()).await
        };
        assert!(landed, "no ledger was written");
        syncers.stop("dev01").await;

        let ledger = Ledger::load(&path, dir.path(), "/src");
        assert!(ledger.entries.contains_key("a.txt"));

        // Restarting places nothing new: both sides are already agreed. Only
        // the temp names count — the root is re-asserted every pass, which is
        // one idempotent `mkdir` rather than a transfer.
        let placed = |writes: Vec<String>| {
            writes
                .into_iter()
                .filter(|w| w.contains(".vmlab-sync."))
                .count()
        };
        let before = placed(guest.writes());
        syncers
            .start(
                workspace(dir.path(), state.path()),
                OneFake::new(guest.clone()),
                events,
            )
            .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        syncers.stop("dev01").await;
        assert_eq!(
            placed(guest.writes()),
            before,
            "a settled workspace re-pushed"
        );
    }

    /// §19.6's third Windows action: git for Windows ships `core.autocrlf`
    /// on, which would rewrite the whole tree on the first guest-side
    /// checkout and sync every file back as modified.
    #[tokio::test]
    async fn a_windows_workspace_turns_the_guests_line_ending_conversion_off() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                windows_workspace(
                    dir.path(),
                    state.path(),
                    Preconditions {
                        windows: true,
                        case_sensitive_dirs: true,
                        symlinks: true,
                    },
                ),
                OneFake::new(guest.clone()),
                events,
            )
            .await;

        let set = {
            let guest = guest.clone();
            eventually(move || !guest.commands().is_empty()).await
        };
        assert!(set, "the guest's git config was never touched");
        syncers.stop("dev01").await;
        assert_eq!(
            guest.commands(),
            vec![
                super::super::windows::GIT_LINE_ENDINGS
                    .iter()
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>()
            ],
            "once, and nothing else"
        );
    }

    /// A guest whose git arrives later in `provision {}` is the normal case,
    /// not a failure to give up on: the setting is retried until it takes,
    /// and warned about **once** rather than once a pass.
    #[tokio::test]
    async fn the_line_ending_setting_is_retried_until_it_takes_and_warned_about_once() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();

        let guest = Arc::new(FakeGuest::new());
        guest.fail_runs(1);
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                windows_workspace(
                    dir.path(),
                    state.path(),
                    Preconditions {
                        windows: true,
                        case_sensitive_dirs: true,
                        symlinks: true,
                    },
                ),
                OneFake::new(guest.clone()),
                events,
            )
            .await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/a.txt").is_some()).await
        };
        assert!(seeded);

        // A second pass, which is where the retry happens.
        std::fs::write(dir.path().join("a.txt"), "again").unwrap();
        let retried = {
            let guest = guest.clone();
            eventually(move || guest.commands().len() >= 2).await
        };
        assert!(retried, "the setting was attempted once and abandoned");
        // A third pass must not attempt it a third time: it took.
        std::fs::write(dir.path().join("a.txt"), "and again").unwrap();
        let followed = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/a.txt").as_deref() == Some("and again")).await
        };
        assert!(followed);
        syncers.stop("dev01").await;

        assert_eq!(guest.commands().len(), 2, "it kept trying after it took");
        assert_eq!(
            events_of(state.path())
                .iter()
                .filter(|(name, _)| name == "workspace.degraded")
                .count(),
            1,
            "warned once a pass rather than once"
        );
    }

    /// A Linux guest costs none of the three: no flag to ask for, no
    /// privilege to warn about, and git converts nothing.
    #[tokio::test]
    async fn a_linux_workspace_runs_no_guest_commands_and_reports_no_degradation() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                workspace(dir.path(), state.path()),
                OneFake::new(guest.clone()),
                events,
            )
            .await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/a.txt").is_some()).await
        };
        assert!(seeded);
        syncers.stop("dev01").await;

        assert_eq!(guest.commands(), Vec::<Vec<String>>::new());
        assert!(
            !events_of(state.path())
                .iter()
                .any(|(name, _)| name == "workspace.degraded")
        );
    }

    /// **Up front, before either can fail at a random path hours in**: a
    /// login declared `elevated = false` degrades the workspace in exactly
    /// two named ways, and the syncer says both before its first pass.
    #[tokio::test]
    async fn a_non_elevated_login_reports_both_degradations_before_it_syncs_anything() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();

        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                windows_workspace(
                    dir.path(),
                    state.path(),
                    Preconditions {
                        windows: true,
                        case_sensitive_dirs: false,
                        symlinks: false,
                    },
                ),
                OneFake::new(guest.clone()),
                events,
            )
            .await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/a.txt").is_some()).await
        };
        assert!(seeded);
        syncers.stop("dev01").await;

        let emitted = events_of(state.path());
        let degraded: Vec<&serde_json::Value> = emitted
            .iter()
            .filter(|(name, _)| name == "workspace.degraded")
            .map(|(_, data)| data)
            .collect();
        assert_eq!(degraded.len(), 2, "{emitted:?}");
        let said = format!("{degraded:?}");
        assert!(said.contains("case-sensitive"), "{said}");
        assert!(said.contains("symlink"), "{said}");

        // And before anything was synced, not after it broke.
        let first_sync = emitted
            .iter()
            .position(|(name, _)| name == "workspace.synced")
            .expect("nothing synced");
        let last_degraded = emitted
            .iter()
            .rposition(|(name, _)| name == "workspace.degraded")
            .expect("nothing degraded");
        assert!(last_degraded < first_sync, "reported after the fact");
    }

    /// How many held-deletion notices the lab has emitted.
    fn held_notices(state: &std::path::Path) -> usize {
        events_of(state)
            .iter()
            .filter(|(name, data)| name == "workspace.deferred" && data["held"].is_u64())
            .count()
    }

    /// Review labd-sync-2 F12 (card 952): the mass guard counted one pass, so
    /// an `rm -rf` that a pass saw part of was carried out part by part. The
    /// guest deletes 45 of 100 files, a pass sees them, and then it deletes
    /// the other 55. The first part is under the proportion on its own, and it
    /// is still not removed on the host: it waits for the guest to stop, and
    /// the whole deletion is what the guard judges.
    #[tokio::test]
    async fn a_guest_deletion_that_spans_passes_is_held_as_one() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        for n in 0..100 {
            std::fs::write(dir.path().join(format!("f{n:03}.rs")), "x").unwrap();
        }
        // A hold the test cannot outlast, so the second part never arrives
        // "too late" on a slow host.
        let hold = Duration::from_secs(24 * 60 * 60);
        let (syncers, guest, sessions) =
            seeded_lab_holding(dir.path(), state.path(), "/src/f099.rs", hold).await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        let on_host = |dir: &std::path::Path| std::fs::read_dir(dir).unwrap().count();
        assert_eq!(on_host(dir.path()), 100);

        // The guest's `rm -rf` has removed 45 files when the first pass looks.
        for n in 0..45 {
            guest.unlink(&format!("/src/f{n:03}.rs"));
            sessions.watcher.mark(&format!("f{n:03}.rs"));
        }
        // A pass has decided the first part, one way or the other: it holds
        // it, or (the fault) it has removed it from the host.
        let decided = {
            let (dir, state) = (dir.path().to_path_buf(), state.path().to_path_buf());
            eventually(move || {
                held_notices(&state) > 0 || std::fs::read_dir(&dir).unwrap().count() < 100
            })
            .await
        };
        assert!(decided, "no pass looked at the first part");
        let after_first = on_host(dir.path());

        // And the rest by the next.
        for n in 45..100 {
            guest.unlink(&format!("/src/f{n:03}.rs"));
            sessions.watcher.mark(&format!("f{n:03}.rs"));
        }
        let halt = halt_of(&syncers, "dev01").await;
        syncers.stop("dev01").await;

        assert_eq!(after_first, 100, "the first part was removed on the host");
        let halt = halt.expect("the deletion was not caught");
        let bulk = halt.bulk_delete.clone().expect("not the mass guard");
        assert_eq!((bulk.paths.len(), bulk.carried, bulk.agreed), (100, 0, 100));
        assert_eq!(on_host(dir.path()), 100, "the canonical copy lost files");
    }

    /// The other half of the hold: a deletion past the floor that stays under
    /// the proportion is ordinary work, and it reaches the host once the guest
    /// has stopped deleting, with no halt and nothing asked of the developer.
    #[tokio::test]
    async fn a_held_deletion_is_carried_out_once_the_guest_stops_deleting() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        for n in 0..100 {
            std::fs::write(dir.path().join(format!("f{n:03}.rs")), "x").unwrap();
        }
        let hold = Duration::from_millis(100);
        let (syncers, guest, sessions) =
            seeded_lab_holding(dir.path(), state.path(), "/src/f099.rs", hold).await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();

        for n in 0..30 {
            guest.unlink(&format!("/src/f{n:03}.rs"));
            sessions.watcher.mark(&format!("f{n:03}.rs"));
        }
        let carried = {
            let dir = dir.path().to_path_buf();
            eventually(move || std::fs::read_dir(&dir).unwrap().count() == 70).await
        };
        let report = syncer.report();
        syncers.stop("dev01").await;

        assert!(carried, "the held deletion never reached the host");
        assert!(report.halt.is_none(), "{:?}", report.halt);
        assert_eq!(held_notices(state.path()), 1, "said once, not once a pass");
    }

    /// Start a syncer over the host tree already laid out in `dir`, and wait
    /// until `landed` — a guest path — proves the seed went through.
    ///
    /// Every halt test starts from an *agreed* workspace, because a halt is
    /// about two sides diverging from something they had settled: seeding is
    /// the precondition rather than the subject.
    async fn seeded_lab(
        dir: &std::path::Path,
        state: &std::path::Path,
        landed: &str,
    ) -> (WorkspaceSyncers, Arc<FakeGuest>, Arc<OneFake>) {
        seeded_lab_settling(dir, state, landed, None).await
    }

    /// [`seeded_lab`] with the syncer's settle bound set, so a test of a guest
    /// watch that never answers does not wait out the real [`SETTLE`] twice.
    async fn seeded_lab_settling(
        dir: &std::path::Path,
        state: &std::path::Path,
        landed: &str,
        settle: Option<Duration>,
    ) -> (WorkspaceSyncers, Arc<FakeGuest>, Arc<OneFake>) {
        seeded_lab_with(dir, state, landed, settle, None).await
    }

    /// [`seeded_lab`] with the deletion hold set: long, so a test of what a
    /// held deletion does is not racing the hold's end, or short, so a test of
    /// the end does not wait out the real [`DELETE_HOLD`].
    async fn seeded_lab_holding(
        dir: &std::path::Path,
        state: &std::path::Path,
        landed: &str,
        hold: Duration,
    ) -> (WorkspaceSyncers, Arc<FakeGuest>, Arc<OneFake>) {
        seeded_lab_with(dir, state, landed, None, Some(hold)).await
    }

    async fn seeded_lab_with(
        dir: &std::path::Path,
        state: &std::path::Path,
        landed: &str,
        settle: Option<Duration>,
        hold: Option<Duration>,
    ) -> (WorkspaceSyncers, Arc<FakeGuest>, Arc<OneFake>) {
        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.join("events.jsonl"));
        let syncers = WorkspaceSyncers {
            settle,
            hold,
            ..WorkspaceSyncers::default()
        };
        let sessions = OneFake::new(guest.clone());
        syncers
            .start(workspace(dir, state), sessions.clone(), events)
            .await;
        let seeded = {
            let (guest, landed) = (guest.clone(), landed.to_string());
            eventually(move || guest.get(&landed).is_some()).await
        };
        assert!(seeded, "the seed never landed: {:?}", guest.paths());
        (syncers, guest, sessions)
    }

    /// Review dev-machines F1 (card 690): a `.vmlab` directory in the host
    /// tree is a lab's state, and it is in the floor. With no rule at all the
    /// seed leaves it on the host. A `.vmlabignore` the guest writes syncs to
    /// the host and beats `.gitignore`, and a negation in it still does not
    /// bring the directory in. A guest file at the same path is the guest's
    /// own and never reaches the host.
    ///
    /// Every wait is a pass the test asked for, so no assertion depends on a
    /// clock.
    #[tokio::test]
    async fn the_lab_state_directory_never_syncs_whatever_the_rules_say() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".vmlab/smb")).unwrap();
        std::fs::write(dir.path().join(".vmlab/smb/creds"), "host-secret").unwrap();
        std::fs::write(dir.path().join("main.rs"), "m").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        let seeded = guest.paths();

        let rules = "!.vmlab\n!.vmlab/\n!.vmlab/**\n";
        guest.file("/src/.vmlabignore", rules, 7);
        sessions.watcher.mark(".vmlabignore");
        // One pass carries the rule file to the host, and a later one reads it.
        for _ in 0..3 {
            syncer.pass_now().await.unwrap();
        }
        let rules_on_host = std::fs::read_to_string(dir.path().join(".vmlabignore")).ok();
        let after_rules = guest.paths();

        guest.file("/src/.vmlab/smb/creds", "guest-wrote-this", 9);
        guest.file("/src/new.rs", "n", 10);
        sessions.watcher.mark(".vmlab/smb/creds");
        sessions.watcher.mark("new.rs");
        for _ in 0..3 {
            syncer.pass_now().await.unwrap();
        }
        let report = syncer.report();
        syncers.stop("dev01").await;

        let in_state = |paths: &[String]| -> Vec<String> {
            paths
                .iter()
                .filter(|p| p.starts_with("/src/.vmlab/") || p.as_str() == "/src/.vmlab")
                .cloned()
                .collect()
        };
        assert!(
            in_state(&seeded).is_empty(),
            "the seed carried the state directory into the guest: {seeded:?}"
        );
        // The guest's rule did reach the host, so the passes above ran under it.
        assert_eq!(rules_on_host.as_deref(), Some(rules));
        assert!(
            in_state(&after_rules).is_empty(),
            "a guest rule brought the state directory into the guest: {after_rules:?}"
        );
        // The passes took guest work, and not the guest's file under `.vmlab`.
        assert_eq!(
            std::fs::read_to_string(dir.path().join("new.rs"))
                .ok()
                .as_deref(),
            Some("n"),
            "{report:?}"
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".vmlab/smb/creds")).unwrap(),
            "host-secret",
            "the guest's bytes reached the lab's state: {report:?}"
        );
        assert!(report.halt.is_none(), "{:?}", report.halt);
    }

    /// The one-file version, which is every test whose subject is one path
    /// both sides moved.
    async fn halted_lab(
        dir: &std::path::Path,
        state: &std::path::Path,
    ) -> (WorkspaceSyncers, Arc<FakeGuest>, Arc<OneFake>) {
        std::fs::write(dir.join("main.rs"), "agreed").unwrap();
        seeded_lab(dir, state, "/src/main.rs").await
    }

    /// Both sides edit the same file to different content, which is the
    /// anomaly the whole policy is built around.
    fn diverge(dir: &std::path::Path, guest: &FakeGuest, sessions: &OneFake) {
        std::fs::write(dir.join("main.rs"), "the host's version").unwrap();
        guest.file("/src/main.rs", "the guest's version", 500);
        sessions.watcher.mark("main.rs");
    }

    /// Wait for one machine's syncer to report a halt.
    async fn halt_of(syncers: &WorkspaceSyncers, machine: &str) -> Option<Halt> {
        eventually_async(|| async {
            syncers
                .get(machine)
                .await
                .is_some_and(|s| s.report().halt.is_some())
        })
        .await;
        syncers.get(machine).await.and_then(|s| s.report().halt)
    }

    /// **Halt and surface.** Both copies survive untouched, both directions
    /// stop, the paths are named, and no third file is invented anywhere.
    #[tokio::test]
    async fn a_conflict_halts_the_workspace_and_writes_over_neither_copy() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;

        diverge(dir.path(), &guest, &sessions);

        let halt = halt_of(&syncers, "dev01").await.expect("nothing halted");
        assert_eq!(halt.machine, "dev01");
        assert_eq!(halt.paths(), vec!["main.rs".to_string()]);

        // A second, uncontested file, written once the halt is in force, so
        // the halt can be seen to stop the whole workspace rather than one
        // path. Written before the halt, it could cross first and rightly.
        std::fs::write(dir.path().join("other.rs"), "host only").unwrap();

        // Neither copy was written and neither was deleted.
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "the host's version"
        );
        assert_eq!(
            guest.text("/src/main.rs").as_deref(),
            Some("the guest's version")
        );
        // …and the other direction is stopped too: an uncontested host file
        // does not cross while the workspace is halted.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(
            guest.get("/src/other.rs").is_none(),
            "the halt was per path, not per workspace: {:?}",
            guest.paths()
        );
        // No conflict copies: the two copies already exist, one per side.
        assert!(
            !guest.paths().iter().any(|p| p.contains("conflict")),
            "{:?}",
            guest.paths()
        );
        assert!(
            !dir.path().join("main.rs.conflict-guest").exists(),
            "a conflict copy was written host-side"
        );
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn resolution_refuses_a_one_sided_edit_and_rejects_typos_before_queuing() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;
        let syncer = syncers.get("dev01").await.unwrap();
        assert!(
            syncer
                .resolve(vec!["main.rs".into()], None, Winner::Host)
                .await
                .is_err()
        );
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.unwrap();
        guest.file("/src/guest.rs", "guest edit", 501);
        sessions.watcher.mark("guest.rs");
        syncer.pass_now().await.unwrap();
        for path in ["guest.rs", "./main.rs", "typo.rs"] {
            let error = syncer
                .resolve(vec!["main.rs".into(), path.into()], None, Winner::Host)
                .await
                .unwrap_err();
            assert!(error.to_string().contains(path), "{error}");
        }
        let report = syncer.pass_now().await.unwrap();
        assert_eq!(report.halt.unwrap().paths(), ["main.rs"]);
        assert_eq!(guest.text("/src/guest.rs").as_deref(), Some("guest edit"));
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn resolve_all_refuses_a_change_beyond_the_preview_limit() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let syncer = Syncer::new(workspace(dir.path(), state.path()), SETTLE);
        for count in [2, REPORTED + 1] {
            let mut halt = Halt {
                machine: "dev01".into(),
                conflicts: (0..count)
                    .map(|i| Conflict {
                        path: format!("file{i}"),
                        kind: ConflictKind::BothModified,
                    })
                    .collect(),
                bulk_delete: None,
                rules_changed: false,
            };
            let preview = Report {
                halt: Some(halt.clone()),
                ..Report::default()
            }
            .project();
            halt.conflicts.last_mut().unwrap().path = "replacement".into();
            syncer.publish(Report {
                halt: Some(halt),
                ..Report::default()
            });
            let error = syncer
                .resolve(Vec::new(), preview.halt_digest.as_deref(), Winner::Guest)
                .await
                .unwrap_err();
            assert!(
                error.to_string().contains("differs from preview"),
                "{error}"
            );
            assert!(syncer.take_resolutions().is_empty());
        }
    }

    /// **The guest-side signal.** From inside the guest a halt is otherwise
    /// nothing happening, and ADR-0013 leaves no control path to tell it — so
    /// a marker lands at the workspace root, lists the halted paths, and goes
    /// when the halt does.
    #[tokio::test]
    async fn the_guest_gets_a_marker_naming_the_halted_paths_and_loses_it_on_resolution() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.expect("nothing halted");

        let marker = format!("/src/{}", halt::MARKER);
        let written = {
            let guest = guest.clone();
            let marker = marker.clone();
            eventually(move || guest.text(&marker).is_some()).await
        };
        assert!(written, "no marker: {:?}", guest.paths());
        let said = guest.text(&marker).unwrap();
        assert!(said.contains("main.rs"), "{said}");
        assert!(said.contains("dev01"), "{said}");
        assert!(said.contains("dev sync resolve"), "{said}");

        // The developer picks a side, host-side, because there is no other
        // side to pick it from.
        let syncer = syncers.get("dev01").await.expect("no syncer");
        let report = syncer
            .resolve(vec!["main.rs".into()], None, Winner::Guest)
            .await
            .expect("the resolution never completed");
        assert!(report.halt.is_none(), "{:?}", report.halt);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "the guest's version",
            "the winner never reached the canonical copy"
        );
        assert!(
            guest.text(&marker).is_none(),
            "the marker outlived the halt"
        );
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn guest_resolution_replaces_an_oversize_host_file() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let mut ws = workspace(dir.path(), state.path());
        ws.max_file_bytes = 8;
        let path = dir.path().join("main.rs");
        std::fs::write(&path, "over the limit").unwrap();
        let guest = Arc::new(FakeGuest::new());
        guest.dir("/src");
        guest.file("/src/main.rs", "guest", 500);
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers.start(ws, OneFake::new(guest), events).await;
        let halt = halt_of(&syncers, "dev01").await.unwrap();
        let syncer = syncers.get("dev01").await.unwrap();
        let report = syncer
            .resolve(halt.paths(), None, Winner::Guest)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(path).unwrap(),
            "guest",
            "{report:?}"
        );
        assert!(report.halt.is_none());
        syncers.stop("dev01").await;
    }

    /// The other route: the host copy wins, and the guest's working copy is
    /// overwritten with it.
    #[tokio::test]
    async fn resolving_toward_the_host_carries_the_canonical_copy_into_the_guest() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.expect("nothing halted");

        let syncer = syncers.get("dev01").await.expect("no syncer");
        let report = syncer
            .resolve(vec!["main.rs".into()], None, Winner::Host)
            .await
            .expect("the resolution never completed");
        assert!(report.halt.is_none(), "{:?}", report.halt);
        assert_eq!(
            guest.text("/src/main.rs").as_deref(),
            Some("the host's version")
        );
        syncers.stop("dev01").await;
    }

    /// The marker, and the temp it is renamed from, are the syncer's own
    /// writes: the guest's watch reports them like any other, and a halted
    /// workspace must not then list them as work the guest owes.
    #[tokio::test]
    async fn the_halt_marker_is_never_listed_as_unsynced_work() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.expect("nothing halted");
        let marker = format!("/src/{}", halt::MARKER);
        assert!(guest.text(&marker).is_some(), "no marker was written");
        sessions.watcher.mark(&format!("{TEMP_PREFIX}halt"));
        sessions.watcher.mark(halt::MARKER);

        let syncer = syncers.get("dev01").await.expect("no syncer");
        let report = syncer.pass_now().await.expect("no pass");
        assert!(report.halt.is_some(), "the halt cleared by itself");
        assert!(
            report
                .unsynced
                .iter()
                .all(|p| !p.starts_with(".vmlab-sync")),
            "{:?}",
            report.unsynced
        );
        assert!(
            report.unsynced.contains(&"main.rs".to_string()),
            "{:?}",
            report.unsynced
        );
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn guest_watch_drops_invalid_paths_on_receipt() {
        let guest = Arc::new(FakeGuest::new());
        let sessions = OneFake::new(guest);
        for path in [
            "",
            "/absolute",
            "../outside",
            "nested/./file",
            "nested//file",
            "valid.rs",
        ] {
            sessions.watcher.mark(path);
        }
        let mut watch = sessions.watcher.session();
        let mut debounce = Debounce::default();
        assert!(
            settle_guest(
                watch.as_mut(),
                &mut 0,
                &mut debounce,
                &mut false,
                SETTLE,
                false
            )
            .await
            .unwrap()
        );
        assert_eq!(debounce.in_flight(), BTreeSet::from(["valid.rs".into()]));
    }

    #[tokio::test]
    async fn guest_watch_drops_absent_paths_during_a_halt() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.expect("nothing halted");
        guest.file("/src/new.rs", "guest work", 501);
        sessions.watcher.mark("new.rs");
        for n in 0..3_000 {
            sessions.watcher.mark(&format!("absent-{n}"));
        }

        let syncer = syncers.get("dev01").await.expect("no syncer");
        for _ in 0..2 {
            let report = syncer.pass_now().await.expect("no pass");
            assert!(report.halt.is_some());
            assert_eq!(report.unsynced.len(), 2);
            assert!(report.unsynced.iter().any(|path| path == "main.rs"));
            assert!(report.unsynced.iter().any(|path| path == "new.rs"));
        }
        syncers.stop("dev01").await;
    }

    /// **A free third route needing no verb**: make the two sides identical by
    /// hand and the next pass adopts them as agreed. Which is also why
    /// ledger-only work survives a halt at all.
    #[tokio::test]
    async fn making_both_sides_identical_by_hand_clears_the_halt() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.expect("nothing halted");

        std::fs::write(dir.path().join("main.rs"), "settled by hand").unwrap();
        guest.file("/src/main.rs", "settled by hand", 900);
        sessions.watcher.mark("main.rs");

        let cleared = eventually_async(|| async {
            syncers
                .get("dev01")
                .await
                .is_some_and(|s| s.report().halt.is_none())
        })
        .await;
        assert!(cleared, "the halt outlived the disagreement");
        assert!(
            guest.text(&format!("/src/{}", halt::MARKER)).is_none(),
            "the marker outlived the halt"
        );
        syncers.stop("dev01").await;
    }

    /// **The guards on deletion are asymmetric on purpose.** The guest is
    /// reconstructible and the host is not, so mass arriving from the guest
    /// stops the workspace rather than being replicated onto the one copy
    /// nothing re-derives.
    #[tokio::test]
    async fn a_guest_side_mass_deletion_halts_before_it_reaches_the_canonical_copy() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        for i in 0..40 {
            std::fs::write(dir.path().join(format!("f{i:02}.rs")), "content").unwrap();
        }
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/f39.rs").await;

        // `rm -rf *` in the guest.
        for i in 0..40 {
            guest.unlink(&format!("/src/f{i:02}.rs"));
            sessions.watcher.mark(&format!("f{i:02}.rs"));
        }

        let halt = halt_of(&syncers, "dev01")
            .await
            .expect("the mass deletion was not caught");
        assert!(halt.bulk_delete.is_some(), "{halt:?}");
        assert_eq!(halt.paths().len(), 40);
        assert!(
            dir.path().join("f00.rs").exists() && dir.path().join("f39.rs").exists(),
            "the canonical copy was deleted anyway"
        );

        // …and `--all --guest` is the way out, because wanting the deletion is
        // a perfectly ordinary thing to want.
        let syncer = syncers.get("dev01").await.expect("no syncer");
        syncer
            .resolve(
                Vec::new(),
                Some(&halt_digest(&halt.reasons())),
                Winner::Guest,
            )
            .await
            .expect("the resolution never completed");
        assert!(
            !dir.path().join("f00.rs").exists(),
            "the deletion never went"
        );
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn confirmed_all_restores_even_unlisted_bulk_deletions() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        for i in 0..=REPORTED {
            std::fs::write(dir.path().join(format!("f{i:04}")), "content").unwrap();
        }
        let last = format!("/src/f{REPORTED:04}");
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), &last).await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        for i in 0..=REPORTED {
            guest.unlink(&format!("/src/f{i:04}"));
            sessions.watcher.mark(&format!("f{i:04}"));
        }
        let preview = syncer.pass_now().await.unwrap().project();
        assert_eq!(preview.conflicts.len(), REPORTED);
        assert_eq!(preview.conflicts_total, REPORTED + 1);
        let report = syncer
            .resolve(Vec::new(), preview.halt_digest.as_deref(), Winner::Host)
            .await
            .unwrap();
        assert!(report.halt.is_none(), "{report:?}");
        for i in 0..=REPORTED {
            let copy = guest.text(&format!("/src/f{i:04}"));
            assert_eq!(copy.as_deref(), Some("content"), "file {i}");
        }
        syncers.stop("dev01").await;
    }

    /// **An interrupted pass never costs the host a file** (#190). The machine
    /// stops and comes back without a file the guest had already answered
    /// for — a guest stopped hard loses what it had not written out — while
    /// the ledger still agrees about it. The new syncer's walk finds an
    /// agreed path the guest does not hold, and that used to read as a
    /// guest-side delete and remove the canonical copy. The agreement had
    /// never been borne out, so the path is copied again instead.
    #[tokio::test]
    async fn a_machine_stopped_mid_seed_loses_no_host_file_and_resumes_the_copy() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("kept.rs"), "kept").unwrap();
        std::fs::write(dir.path().join("lost.rs"), "source nobody deleted").unwrap();
        let (syncers, guest, _sessions) =
            seeded_lab(dir.path(), state.path(), "/src/lost.rs").await;
        let ledger_path = Ledger::path(state.path(), "dev01");
        let recorded = {
            let (path, root) = (ledger_path.clone(), dir.path().to_path_buf());
            eventually(move || {
                Ledger::load(&path, &root, "/src")
                    .entries
                    .contains_key("lost.rs")
            })
            .await
        };
        assert!(recorded, "the seed was never recorded");
        syncers.stop("dev01").await;

        // The machine went down hard, and came back without it.
        guest.unlink("/src/lost.rs");

        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                workspace(dir.path(), state.path()),
                OneFake::new(guest.clone()),
                events,
            )
            .await;
        let copied = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/lost.rs").is_some()).await
        };
        assert!(copied, "the copy never resumed: {:?}", guest.paths());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("lost.rs")).unwrap(),
            "source nobody deleted",
            "the canonical copy was touched"
        );
        let report = syncers.get("dev01").await.expect("no syncer").report();
        assert!(report.halt.is_none(), "{:?}", report.halt);
        syncers.stop("dev01").await;
    }

    /// The other half: an agreement a restart **had** borne out, and the
    /// guest's copy gone at the next one with nothing having seen it go. That
    /// may be a deletion, and it may be a disk that came back older — the
    /// host cannot tell, and one of the two destroys the only good copy. So a
    /// single path is held, the host file stays, and it stays held on the
    /// passes after the break until the developer answers.
    #[tokio::test]
    async fn a_guest_copy_missing_after_a_restart_is_held_rather_than_deleted_on_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "agreed").unwrap();
        std::fs::write(dir.path().join("other.rs"), "other").unwrap();
        let (syncers, guest, _sessions) =
            seeded_lab(dir.path(), state.path(), "/src/other.rs").await;
        let ledger_path = Ledger::path(state.path(), "dev01");
        let on_disk = {
            let (path, root) = (ledger_path.clone(), dir.path().to_path_buf());
            move || Ledger::load(&path, &root, "/src")
        };
        let recorded = {
            let on_disk = on_disk.clone();
            eventually(move || on_disk().entries.len() == 2).await
        };
        assert!(recorded, "the seed was never recorded");
        syncers.stop("dev01").await;

        // A clean restart: the walk finds both files, which bears them out.
        let start = |guest: Arc<FakeGuest>| {
            let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
            let syncers = WorkspaceSyncers::default();
            let sessions = OneFake::new(guest);
            let ws = workspace(dir.path(), state.path());
            async move {
                syncers.start(ws, sessions.clone(), events).await;
                (syncers, sessions)
            }
        };
        let (syncers, _sessions) = start(guest.clone()).await;
        let borne_out = {
            let on_disk = on_disk.clone();
            eventually(move || on_disk().unconfirmed.is_empty()).await
        };
        assert!(borne_out, "the restart never bore the agreements out");
        syncers.stop("dev01").await;

        // Down again, and this time one file is not there afterwards.
        guest.unlink("/src/main.rs");
        let (syncers, _sessions) = start(guest.clone()).await;
        let halt = halt_of(&syncers, "dev01")
            .await
            .expect("an unwitnessed absence was not held");
        assert_eq!(halt.paths(), vec!["main.rs".to_string()]);
        assert_eq!(halt.conflicts[0].kind, ConflictKind::MissingUnseen);
        assert!(dir.path().join("main.rs").exists(), "the host copy went");

        // An ordinary pass later — the break is over — it is still held.
        let syncer = syncers.get("dev01").await.expect("no syncer");
        let report = syncer.pass_now().await.expect("no pass");
        assert!(report.halt.is_some(), "the halt lasted one pass");
        assert!(dir.path().join("main.rs").exists(), "the host copy went");

        // `--host` puts the guest's copy back; nothing was ever lost.
        syncer
            .resolve(vec!["main.rs".into()], None, Winner::Host)
            .await
            .expect("the resolution never completed");
        assert_eq!(guest.text("/src/main.rs").as_deref(), Some("agreed"));
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "agreed"
        );
        syncers.stop("dev01").await;
    }

    /// Review labd-sync-2 F13 (card 953): the guest loses an agreed file
    /// across a break and the host edits the same path. The start's own pass
    /// halts on "one side changed it and the other deleted it". Taking the
    /// host edit back is the natural answer to that, and it must not turn the
    /// absence nothing saw into a deletion on the canonical copy.
    #[tokio::test]
    async fn an_unwitnessed_absence_stays_withheld_when_the_host_also_changed_it() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "agreed").unwrap();
        std::fs::write(dir.path().join("other.rs"), "other").unwrap();
        let (syncers, guest, sessions) =
            seeded_lab(dir.path(), state.path(), "/src/other.rs").await;
        let ws = workspace(dir.path(), state.path());
        let on_disk = {
            let (path, root) = (
                Ledger::path(state.path(), "dev01"),
                dir.path().to_path_buf(),
            );
            move || Ledger::load(&path, &root, "/src")
        };
        let recorded = {
            let on_disk = on_disk.clone();
            eventually(move || on_disk().entries.len() == 2).await
        };
        assert!(recorded, "the seed was never recorded");
        syncers.stop("dev01").await;

        // A clean restart: the walk finds both files, which bears them out.
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        syncers.start(ws.clone(), sessions.clone(), events).await;
        let borne_out = {
            let on_disk = on_disk.clone();
            eventually(move || on_disk().unconfirmed.is_empty()).await
        };
        assert!(borne_out, "the restart never bore the agreements out");
        syncers.stop("dev01").await;

        // The machine is away. The guest loses the file with nothing
        // watching, and the host edits it.
        guest.unlink("/src/main.rs");
        std::fs::write(dir.path().join("main.rs"), "edited on the host").unwrap();
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        syncers.start(ws.clone(), sessions.clone(), events).await;
        // The start's own pass, with no verb asking for it: a flush holds
        // every missing guest path back and would hide the fault.
        let halt = halt_of(&syncers, "dev01")
            .await
            .expect("an edit against an absence did not halt");
        assert_eq!(halt.paths(), vec!["main.rs".to_string()]);
        assert_eq!(halt.conflicts[0].kind, ConflictKind::ModifiedAndDeleted);
        assert!(
            on_disk().withheld.contains("main.rs"),
            "the absence nothing saw is not held by name"
        );

        // The developer takes the host edit back.
        std::fs::write(dir.path().join("main.rs"), "agreed").unwrap();
        let syncer = syncers.get("dev01").await.expect("no syncer");
        let held = eventually(|| {
            syncer.report().halt.is_some_and(|halt| {
                halt.conflicts
                    .iter()
                    .any(|c| c.path == "main.rs" && c.kind == ConflictKind::MissingUnseen)
            })
        })
        .await;
        assert!(
            dir.path().join("main.rs").exists(),
            "the host copy was deleted for an absence nothing saw"
        );
        assert!(held, "the workspace did not halt on the unseen absence");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "agreed"
        );
        assert_eq!(guest.text("/src/main.rs"), None);
        syncers.stop("dev01").await;
    }

    #[test]
    fn persistent_git_lock_backs_off_until_the_deferral_clears() {
        let mut delay = FIRST_RETRY;
        for seconds in [1, 2, 4, 8, 16, 30, 30] {
            let expected = Duration::from_secs(seconds);
            assert_eq!(lock_retry(&mut delay, true), Some(expected));
        }
        assert_eq!(lock_retry(&mut delay, false), None);
        assert_eq!(lock_retry(&mut delay, true), Some(Duration::from_secs(1)));
    }

    /// **Never sync `*.lock`, and defer the mutable set while one is held** —
    /// which is *timing*, not a conflict: nothing is reported as needing a
    /// developer, and it clears itself.
    #[tokio::test]
    async fn a_held_git_lock_defers_the_mutable_set_without_halting() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        std::fs::write(dir.path().join(".git/index"), "agreed").unwrap();
        std::fs::write(dir.path().join("main.rs"), "code").unwrap();

        let (syncers, guest, sessions) =
            seeded_lab(dir.path(), state.path(), "/src/.git/index").await;

        // Guest-side git takes the lock and starts rewriting.
        guest.file("/src/.git/index.lock", "pid", 600);
        sessions.watcher.mark(".git/index.lock");
        std::fs::write(
            dir.path().join(".git/index"),
            "a host-side fetch wrote this",
        )
        .unwrap();

        let syncer = syncers.get("dev01").await.expect("no syncer");
        let deferred = {
            let syncer = syncer.clone();
            eventually(move || syncer.report().deferred.iter().any(|p| p == ".git/index")).await
        };
        assert!(
            deferred,
            "the mutable set was not deferred: {:?}",
            syncer.report()
        );
        assert!(
            syncer.report().halt.is_none(),
            "a deferral is not a halt: {:?}",
            syncer.report()
        );
        assert_eq!(
            guest.text("/src/.git/index").as_deref(),
            Some("agreed"),
            "the mutable set crossed mid-rewrite"
        );
        // The lock itself never syncs, whatever else happens.
        assert!(!dir.path().join(".git/index.lock").exists());

        // git lets go, and the deferral clears itself with no developer in it.
        guest.unlink("/src/.git/index.lock");
        let flowed = {
            let guest = guest.clone();
            eventually(move || {
                guest.text("/src/.git/index").as_deref() == Some("a host-side fetch wrote this")
            })
            .await
        };
        assert!(flowed, "the deferral never cleared");
        syncers.stop("dev01").await;
    }

    /// **A path is only reconciled once it has stopped moving**, and that holds
    /// for a change the watch has not reported yet. A steady pass stats every
    /// agreed path, so a pass another path asked for finds a guest file that
    /// is in the middle of being written — its event is still on its way. It
    /// must not carry that file: the copy would be a torn one, on the
    /// canonical side. The file waits out a quiet period like a reported one,
    /// and is carried after it.
    #[tokio::test]
    async fn a_guest_change_found_by_the_probe_waits_out_a_quiet_period() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "whole").unwrap();
        std::fs::write(dir.path().join("other.rs"), "one").unwrap();
        let (syncers, guest, _sessions) =
            seeded_lab(dir.path(), state.path(), "/src/other.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();
        let before = events_of(state.path()).len();

        // The guest is writing main.rs, and no event for it has reached the
        // host: no quiet period has started for it.
        guest.file("/src/main.rs", "written in the guest", 70);
        // An unrelated host edit asks for a pass.
        std::fs::write(dir.path().join("other.rs"), "two").unwrap();

        let landed = {
            let dir = dir.path().to_path_buf();
            eventually(move || {
                std::fs::read_to_string(dir.join("main.rs")).unwrap_or_default()
                    == "written in the guest"
            })
            .await
        };
        assert!(landed, "the guest's change never reached the host");
        syncers.stop("dev01").await;

        // The pass the host edit asked for carried the host edit and nothing
        // else: the guest's file crossed in a later pass, a quiet period on.
        let synced: Vec<serde_json::Value> = events_of(state.path())
            .into_iter()
            .skip(before)
            .filter(|(name, _)| name == "workspace.synced")
            .map(|(_, data)| data)
            .collect();
        let asked = synced
            .iter()
            .find(|data| data["guest_placed"] == 1)
            .unwrap_or_else(|| panic!("the host edit was never carried: {synced:?}"));
        assert_eq!(
            asked["host_placed"], 0,
            "a guest file with no settled event was carried in the pass another path asked \
             for: {synced:?}"
        );
        assert!(
            synced.iter().any(|data| data["host_placed"] == 1),
            "{synced:?}"
        );
    }

    /// The same gap, for `.git`: a guest-side lock is known from the watch
    /// having named it, and a pass can run before that name is drained. The
    /// pass asks for the lock by name wherever the mutable set moved, so
    /// `index` does not cross while guest git still holds `index.lock`.
    #[tokio::test]
    async fn a_git_lock_found_by_the_probe_defers_the_mutable_set() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git/HEAD"), "ref: refs/heads/main").unwrap();
        std::fs::write(dir.path().join(".git/index"), "agreed").unwrap();
        std::fs::write(dir.path().join("main.rs"), "code").unwrap();
        let (syncers, guest, sessions) =
            seeded_lab(dir.path(), state.path(), "/src/.git/index").await;
        let syncer = syncers.get("dev01").await.expect("no syncer");
        syncer.pass_now().await.unwrap();

        // Guest-side git takes the lock and rewrites the index. The index's
        // own event arrives; the lock's has not been drained.
        guest.file("/src/.git/index.lock", "pid", 600);
        guest.file("/src/.git/index", "half of a commit", 601);
        sessions.watcher.mark(".git/index");

        let deferred = {
            let syncer = syncer.clone();
            eventually(move || syncer.report().deferred.iter().any(|p| p == ".git/index")).await
        };
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".git/index")).unwrap(),
            "agreed",
            "the mutable set crossed while the guest held the lock"
        );
        assert!(
            deferred,
            "the mutable set was not deferred: {:?}",
            syncer.report()
        );
        assert!(syncer.report().halt.is_none(), "{:?}", syncer.report());

        // git lets go, and what it wrote crosses with no developer in it.
        guest.unlink("/src/.git/index.lock");
        let flowed = {
            let dir = dir.path().to_path_buf();
            eventually(move || {
                std::fs::read_to_string(dir.join(".git/index")).unwrap_or_default()
                    == "half of a commit"
            })
            .await
        };
        assert!(flowed, "the deferral never cleared");
        syncers.stop("dev01").await;
    }

    /// A resolution is carried out **while the workspace is still halted on
    /// other paths**, or per-path `--host`/`--guest` would be a flag that does
    /// nothing until the last one — and it lands even where the directory it
    /// belongs in went with the rest of the guest's deletion, because both
    /// sides' applies make the parents they need.
    #[tokio::test]
    async fn one_resolution_lands_while_the_rest_of_the_batch_is_still_halted() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("pkg")).unwrap();
        std::fs::write(dir.path().join("pkg/a.rs"), "agreed").unwrap();
        std::fs::write(dir.path().join("other.rs"), "agreed").unwrap();

        let (syncers, guest, sessions) =
            seeded_lab(dir.path(), state.path(), "/src/pkg/a.rs").await;

        // The guest drops the whole directory while the host edits what was
        // in it; and a second path diverges, so the halt outlives the first
        // resolution.
        std::fs::write(dir.path().join("pkg/a.rs"), "the host's version").unwrap();
        std::fs::write(dir.path().join("other.rs"), "host").unwrap();
        guest.unlink("/src/pkg/a.rs");
        guest.unlink("/src/pkg");
        guest.file("/src/other.rs", "guest", 500);
        for path in ["pkg", "pkg/a.rs", "other.rs"] {
            sessions.watcher.mark(path);
        }
        let halt = halt_of(&syncers, "dev01").await.expect("nothing halted");
        assert!(halt.paths().contains(&"pkg/a.rs".to_string()), "{halt:?}");

        let syncer = syncers.get("dev01").await.expect("no syncer");
        let report = syncer
            .resolve(vec!["pkg/a.rs".into()], None, Winner::Host)
            .await
            .expect("the resolution never completed");
        assert_eq!(
            guest.text("/src/pkg/a.rs").as_deref(),
            Some("the host's version"),
            "the resolution never landed: {:?}",
            guest.paths()
        );
        // …and the workspace is still stopped on the path nobody answered for.
        let halt = report.halt.expect("the rest of the batch resumed unasked");
        assert_eq!(halt.paths(), vec!["other.rs".to_string()]);
        syncers.stop("dev01").await;
    }

    /// **Entering scope is a conflict**, and the halt says the rules changed.
    ///
    /// The files most likely to be un-ignored are `.env`, local certs and
    /// `appsettings.Development.json`, where the two sides differing is the
    /// *normal* situation — so picking a winner silently would overwrite a
    /// working local config with a stale one, and the halt has to explain
    /// itself or it reads as vmlab breaking for no reason.
    #[tokio::test]
    async fn un_ignoring_a_populated_path_halts_and_says_the_rules_changed() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(".gitignore"), ".env\n").unwrap();
        std::fs::write(dir.path().join(".env"), "HOST=canonical").unwrap();
        std::fs::write(dir.path().join("app.rs"), "code").unwrap();

        let (syncers, guest, _sessions) = seeded_lab(dir.path(), state.path(), "/src/app.rs").await;
        // Guest-owned, so the guest has been holding its own all along.
        assert!(guest.get("/src/.env").is_none());
        guest.file("/src/.env", "GUEST=the one that works here", 400);

        // The developer wants it guest-side after all.
        std::fs::write(dir.path().join(".gitignore"), "").unwrap();

        let halt = halt_of(&syncers, "dev01")
            .await
            .expect("entering scope did not halt");
        assert_eq!(halt.paths(), vec![".env".to_string()]);
        assert!(halt.rules_changed, "{halt:?}");
        assert!(
            halt.headline().contains("ignore rules changed"),
            "{}",
            halt.headline()
        );

        // Neither local config was overwritten with the other.
        assert_eq!(
            std::fs::read_to_string(dir.path().join(".env")).unwrap(),
            "HOST=canonical"
        );
        assert_eq!(
            guest.text("/src/.env").as_deref(),
            Some("GUEST=the one that works here")
        );

        // …and the halt keeps saying so pass after pass, because the ledger
        // does not record rules the two sides have not agreed under.
        let syncer = syncers.get("dev01").await.expect("no syncer");
        let again = syncer.pass_now().await.expect("no pass");
        assert!(
            again.halt.is_some_and(|halt| halt.rules_changed),
            "the explanation was lost on the next pass"
        );
        syncers.stop("dev01").await;
    }

    /// **One halt per machine.** Two dev machines may share one host
    /// workspace, because the host is a hub rather than a peer — so A halting
    /// on its own divergence must leave B syncing.
    #[tokio::test]
    async fn two_machines_on_one_workspace_halt_independently() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "agreed").unwrap();

        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let a_guest = Arc::new(FakeGuest::new());
        let a = OneFake::new(a_guest.clone());
        let b_guest = Arc::new(FakeGuest::new());
        let b = OneFake::new(b_guest.clone());
        syncers
            .start(
                workspace(dir.path(), state.path()),
                a.clone(),
                events.clone(),
            )
            .await;
        syncers
            .start(
                Workspace {
                    machine: "dev02".into(),
                    ledger_path: Ledger::path(state.path(), "dev02"),
                    ..workspace(dir.path(), state.path())
                },
                b.clone(),
                events,
            )
            .await;
        let seeded = {
            let (a_guest, b_guest) = (a_guest.clone(), b_guest.clone());
            eventually(move || {
                a_guest.text("/src/main.rs").is_some() && b_guest.text("/src/main.rs").is_some()
            })
            .await
        };
        assert!(seeded, "one of the two never seeded");

        // A diverges from the host; B is untouched.
        std::fs::write(dir.path().join("main.rs"), "the host's version").unwrap();
        a_guest.file("/src/main.rs", "dev01's version", 500);
        a.watcher.mark("main.rs");

        let halted = halt_of(&syncers, "dev01")
            .await
            .expect("dev01 never halted");
        assert_eq!(
            halted.machine, "dev01",
            "the halt does not name the machine"
        );
        assert!(
            syncers
                .get("dev02")
                .await
                .expect("no dev02 syncer")
                .report()
                .halt
                .is_none(),
            "dev01's divergence stopped dev02"
        );
        // …and B kept following the host through it.
        let followed = {
            let b_guest = b_guest.clone();
            eventually(move || {
                b_guest.text("/src/main.rs").as_deref() == Some("the host's version")
            })
            .await
        };
        assert!(followed, "dev02 stopped syncing because dev01 halted");
        syncers.stop("dev01").await;
        syncers.stop("dev02").await;
    }

    /// The refusal that stands in for the flag, end to end: two paths
    /// differing only in case reach the developer by name, and neither copy
    /// is written.
    #[tokio::test]
    async fn a_case_collision_reaches_the_developer_by_name() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Foo.cs"), "upper").unwrap();
        std::fs::write(dir.path().join("foo.cs"), "lower").unwrap();
        std::fs::write(dir.path().join("ok.cs"), "fine").unwrap();

        let guest = Arc::new(FakeGuest::new());
        guest.folding();
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                windows_workspace(
                    dir.path(),
                    state.path(),
                    Preconditions {
                        windows: true,
                        case_sensitive_dirs: false,
                        symlinks: false,
                    },
                ),
                OneFake::new(guest.clone()),
                events,
            )
            .await;
        let landed = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/ok.cs").is_some()).await
        };
        assert!(landed, "the rest of the tree never arrived");
        syncers.stop("dev01").await;

        let refused: Vec<serde_json::Value> = events_of(state.path())
            .into_iter()
            .filter(|(name, _)| name == "workspace.case_collision")
            .map(|(_, data)| data)
            .collect();
        assert!(!refused.is_empty(), "the collision was silent");
        let said = refused[0]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(said.contains("Foo.cs") && said.contains("foo.cs"), "{said}");
        assert!(guest.get("/src/Foo.cs").is_none(), "{:?}", guest.paths());
        assert!(guest.get("/src/foo.cs").is_none());
    }

    /// **On the pass that needs it, not the one after.** A guest whose login
    /// is elevated but whose filesystem will not take the flag is only found
    /// out by asking, and asking *after* the seed would mean one of the
    /// colliding pair had already landed on top of the other.
    #[tokio::test]
    async fn a_guest_that_lies_about_the_flag_still_refuses_on_the_first_pass() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("Foo.cs"), "upper").unwrap();
        std::fs::write(dir.path().join("foo.cs"), "lower").unwrap();
        std::fs::write(dir.path().join("ok.cs"), "fine").unwrap();

        let guest = Arc::new(FakeGuest::new());
        // Elevated, so the declaration promises the flag — and the guest's
        // filesystem has no concept of it.
        guest.folding().refuse_case_flag();
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers
            .start(
                windows_workspace(
                    dir.path(),
                    state.path(),
                    Preconditions {
                        windows: true,
                        case_sensitive_dirs: true,
                        symlinks: true,
                    },
                ),
                OneFake::new(guest.clone()),
                events,
            )
            .await;
        let landed = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/ok.cs").is_some()).await
        };
        assert!(landed);
        syncers.stop("dev01").await;

        // Neither ever reached the guest — not "the second overwrote the
        // first and the next pass complained".
        assert!(guest.get("/src/Foo.cs").is_none(), "{:?}", guest.paths());
        assert!(guest.get("/src/foo.cs").is_none());

        let emitted = events_of(state.path());
        assert!(
            emitted
                .iter()
                .any(|(name, _)| name == "workspace.case_collision"),
            "{emitted:?}"
        );
        // …and the guest disagreeing with its own declaration is itself said.
        assert!(
            emitted
                .iter()
                .any(|(name, data)| name == "workspace.degraded"
                    && data["reason"]
                        .as_str()
                        .unwrap_or_default()
                        .contains("will not make a directory case-sensitive")),
            "{emitted:?}"
        );
    }

    // ---- the snapshot bracket (§19.6) -------------------------------------

    /// Roll the guest back the way a snapshot restore does: the tree it was
    /// holding at capture time, complete with an older clock and work the host
    /// has never seen.
    fn rewind(guest: &FakeGuest) {
        guest.file("/src/main.rs", "the version in the snapshot", 1);
        guest.file("/src/experiment.rs", "never synced anywhere", 1);
    }

    /// The sequence `Lab::restore` performs around a rewind (§19.6): take the
    /// syncer off the workspace and wait for it, *then* note the rewind on the
    /// ledger, rewind, and put the syncer back.
    ///
    /// Spelled out here rather than hidden behind a helper on the syncers,
    /// because the ordering **is** the safety argument and a test that took a
    /// convenient order would prove nothing about the real one. The suspend
    /// comes first for two reasons at once: no pass may be in flight while the
    /// guest is rewound, and a pass that finished after the note was written
    /// would save its own in-memory ledger over it — leaving a resumed syncer
    /// to stat-walk a rolled-back tree with no idea anything had happened.
    async fn restore_bracket<T>(
        syncers: &WorkspaceSyncers,
        ws: &Workspace,
        rewind_guest: impl FnOnce() -> T,
    ) -> T {
        let bracket = syncers
            .suspend(&ws.machine)
            .await
            .expect("a workspace to hold");
        assert!(!syncers.is_running(&ws.machine).await);
        syncers.mark_rewound(ws).await.unwrap();
        let observed = rewind_guest();
        syncers.resume(bracket).await;
        observed
    }

    /// The whole hazard in one test. A restore rewinds the guest by files the
    /// syncer cannot tell from edits; the bracket makes the tree re-converge
    /// **from the host**, and the canonical copy is not touched at all.
    #[tokio::test]
    async fn a_restore_re_converges_the_guest_and_never_writes_to_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "the canonical version").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;

        // vmlab performs the restore, so it brackets it: the syncer comes off
        // the workspace first, and no pass can be in flight while the guest is
        // rewound.
        let ws = workspace(dir.path(), state.path());
        restore_bracket(&syncers, &ws, || rewind(&guest)).await;

        let converged = {
            let guest = guest.clone();
            eventually(move || {
                guest.text("/src/main.rs").as_deref() == Some("the canonical version")
                    && guest.get("/src/experiment.rs").is_none()
            })
            .await
        };
        assert!(
            converged,
            "the guest was left rolled back: {:?}",
            guest.paths()
        );

        // **Nothing flows guest→host.** The rolled-back copy and the guest's
        // own unsynced file both end here, and neither reached the tree
        // nothing re-derives.
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "the canonical version",
        );
        assert!(!dir.path().join("experiment.rs").exists());
        syncers.stop("dev01").await;
        let _ = sessions;
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn a_re_seed_completes_beside_a_socket_and_an_oversize_file() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "canonical").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let mut ws = workspace(dir.path(), state.path());
        ws.max_file_bytes = 64;
        let opens = sessions.opens().len();
        syncers.stop("dev01").await;
        syncers.mark_rewound(&ws).await.unwrap();
        rewind(&guest);
        let _socket =
            std::os::unix::net::UnixListener::bind(dir.path().join("monitor.sock")).unwrap();
        std::fs::write(dir.path().join("big.bin"), [0; 128]).unwrap();
        guest.dir("/src/big.bin");
        guest.file("/src/big.bin/child", "keep this", 1);
        guest.file("/src/large.tmp", &"x".repeat(128), 1);
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        syncers.start(ws.clone(), sessions.clone(), events).await;

        let syncer = syncers.get("dev01").await.unwrap();
        assert!(eventually(|| syncer.report().passes > 0).await);
        let report = syncer.report();
        assert_eq!(guest.text("/src/main.rs").as_deref(), Some("canonical"));
        assert!(guest.get("/src/experiment.rs").is_none());
        assert!(report.reseed.is_none(), "the re-seed barrier never lifted");
        assert!(!Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root).reseed_owed);
        assert!(eventually(|| sessions.opens().len() > opens).await);
        assert_eq!(
            guest.text("/src/big.bin/child").as_deref(),
            Some("keep this")
        );
        assert!(guest.get("/src/large.tmp").is_none());
        assert!(!dir.path().join("large.tmp").exists());
        syncers.stop("dev01").await;
        let events = events_of(state.path());
        assert!(
            events.iter().any(|(name, data)| {
                name == "workspace.skipped" && data["path"] == "monitor.sock"
            })
        );
        assert!(
            events
                .iter()
                .any(|(name, data)| { name == "workspace.refused" && data["path"] == "big.bin" })
        );
    }

    #[tokio::test]
    async fn raising_the_cap_after_a_reseed_cannot_import_restored_files() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "canonical").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        syncers.stop("dev01").await;
        let mut ws = workspace(dir.path(), state.path());
        ws.max_file_bytes = 64;
        syncers.mark_rewound(&ws).await.unwrap();
        guest.file("/src/main.rs", &"x".repeat(128), 1);
        guest.file("/src/old.tmp", &"y".repeat(128), 1);
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        syncers.start(ws.clone(), sessions.clone(), events).await;
        let syncer = syncers.get("dev01").await.unwrap();
        assert!(eventually(|| syncer.report().passes > 0).await);
        syncers.stop("dev01").await;
        assert!(!Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root).reseed_owed);

        ws.max_file_bytes = 256;
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        syncers.start(ws, sessions, events).await;
        let syncer = syncers.get("dev01").await.unwrap();
        assert!(eventually(|| syncer.report().passes > 0).await);
        syncers.stop("dev01").await;
        assert!(!dir.path().join("old.tmp").exists());
        assert!(guest.get("/src/old.tmp").is_none());
        assert_eq!(guest.text("/src/main.rs").as_deref(), Some("canonical"));
    }

    /// A lab whose size cap is 64 bytes, seeded, with a 128-byte `dump.sql`
    /// the guest has just made and the watch has reported: the size guard
    /// has refused it once.
    async fn lab_with_a_refused_guest_file(
        dir: &std::path::Path,
        state: &std::path::Path,
    ) -> (WorkspaceSyncers, Arc<FakeGuest>, Arc<OneFake>, Workspace) {
        std::fs::write(dir.join("main.rs"), "seed").unwrap();
        let ws = Workspace {
            max_file_bytes: 64,
            ..workspace(dir, state)
        };
        let guest = Arc::new(FakeGuest::new());
        let (events, _rx) = EventLog::recording("lab", state.join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let sessions = OneFake::new(guest.clone());
        syncers.start(ws.clone(), sessions.clone(), events).await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.get("/src/main.rs").is_some()).await
        };
        assert!(seeded, "the seed never landed: {:?}", guest.paths());

        guest.file("/src/dump.sql", &"x".repeat(128), 900);
        sessions.watcher.mark("dump.sql");
        let syncer = syncers.get("dev01").await.unwrap();
        let refused = eventually(move || names_dump(&syncer.report())).await;
        assert!(refused, "the size guard never refused the guest file");
        (syncers, guest, sessions, ws)
    }

    fn names_dump(report: &Report) -> bool {
        report
            .oversize
            .iter()
            .any(|refusal| refusal.path == "dump.sql" && refusal.direction == Direction::ToHost)
    }

    /// Review labd-sync-2 F16 (card 957): a guest file the size guard
    /// refused is in no agreement and not on the host, so nothing asked the
    /// guest about it again and the next report forgot it. It stays reported
    /// for as long as the guest holds it, and no longer.
    #[tokio::test]
    async fn a_refused_guest_file_stays_reported() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions, _ws) =
            lab_with_a_refused_guest_file(dir.path(), state.path()).await;
        let syncer = syncers.get("dev01").await.unwrap();

        for pass in 1..=3 {
            let report = syncer.pass_now().await.unwrap();
            assert!(
                names_dump(&report),
                "pass {pass} after the refusal forgot the file: {report:?}"
            );
            let status = report.project();
            assert!(
                status.skipped.iter().any(|skip| skip.path == "dump.sql"),
                "`dev sync status` does not name it: {:?}",
                status.skipped
            );
        }
        // Refused is not owed: once the path is still, nothing waits on it.
        let settled = {
            let syncer = syncer.clone();
            eventually(move || {
                let report = syncer.report();
                names_dump(&report) && report.unsynced.is_empty() && report.trouble.is_none()
            })
            .await
        };
        assert!(settled, "{:?}", syncer.report());
        assert!(!dir.path().join("dump.sql").exists());
        assert!(guest.get("/src/dump.sql").is_some());

        // Gone from the guest: the refusal goes with it.
        guest.unlink("/src/dump.sql");
        sessions.watcher.mark("dump.sql");
        let cleared = {
            let syncer = syncer.clone();
            eventually(move || syncer.report().oversize.is_empty()).await
        };
        assert!(cleared, "{:?}", syncer.report());
        let report = syncer.pass_now().await.unwrap();
        assert!(report.oversize.is_empty(), "{report:?}");
        syncers.stop("dev01").await;
    }

    /// The other half of F16: the guest's copy of a refused file is the only
    /// one, so a restore and a `destroy` refuse on it and name the flag,
    /// running or stopped. A capture keeps the file and goes ahead.
    #[tokio::test]
    async fn a_restore_and_a_destroy_refuse_on_a_guest_file_the_size_guard_refused() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, _sessions, ws) =
            lab_with_a_refused_guest_file(dir.path(), state.path()).await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();

        let said_by = |refused: anyhow::Error| {
            let said = format!("{refused:#}");
            assert!(said.contains("dump.sql"), "{said}");
            assert!(said.contains("size guard"), "{said}");
            assert!(said.contains(super::super::bracket::DISCARD_FLAG), "{said}");
        };
        said_by(
            syncers
                .before_restore("dev01", false, None, true)
                .await
                .expect_err("a restore deletes the only copy of the refused file"),
        );
        said_by(
            syncers
                .before_destroy("dev01", false, None)
                .await
                .expect_err("a destroy deletes the only copy of the refused file"),
        );
        syncers
            .before_restore("dev01", true, None, true)
            .await
            .unwrap();
        syncers.before_destroy("dev01", true, None).await.unwrap();
        // A capture holds the guest's copy, so the file is no reason to
        // refuse one once the path is still.
        let asked = &syncers;
        let captured =
            eventually_async(|| async { asked.before_capture("dev01", None, true).await.is_ok() })
                .await;
        assert!(captured, "{:?}", syncer.report());

        // Stopped, the syncer that knew is gone: the stop wrote it down.
        syncers.stop_before_machine("dev01", true).await;
        said_by(
            syncers
                .before_restore("dev01", false, Some(&ws), false)
                .await
                .expect_err("a restore of the stopped machine deletes the file too"),
        );
        said_by(
            syncers
                .before_destroy("dev01", false, Some(&ws))
                .await
                .expect_err("a destroy of the stopped machine deletes the file too"),
        );
        assert!(guest.get("/src/dump.sql").is_some());
        assert!(!dir.path().join("dump.sql").exists());
    }

    /// Review labd-sync-2 F19 (card 957): the two degradations a Windows
    /// login with `elevated = false` brings do not hold the re-seed. A refused
    /// symlink and a case collision are both said by name, the barrier lifts
    /// and the watch opens.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_re_seed_completes_beside_a_refused_symlink_and_a_case_collision() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "canonical").unwrap();
        let degraded = Preconditions {
            windows: true,
            case_sensitive_dirs: false,
            symlinks: false,
        };
        let ws = windows_workspace(dir.path(), state.path(), degraded);
        let guest = Arc::new(FakeGuest::new());
        guest.folding().refuse_symlinks();
        let sessions = OneFake::new(guest.clone());
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        syncers.start(ws.clone(), sessions.clone(), events).await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.text("/src/main.rs").is_some()).await
        };
        assert!(seeded, "the seed never landed: {:?}", guest.paths());

        let opens = sessions.opens().len();
        restore_bracket(&syncers, &ws, || {
            rewind(&guest);
            // The rolled-back tree holds a copy at one of the colliding
            // names, which must not outlive the re-seed.
            guest.file("/src/foo.cs", "the version in the snapshot", 1);
            std::os::unix::fs::symlink("main.rs", dir.path().join("link.rs")).unwrap();
            std::fs::write(dir.path().join("Foo.cs"), "upper").unwrap();
            std::fs::write(dir.path().join("foo.cs"), "lower").unwrap();
        })
        .await;

        let syncer = syncers.get("dev01").await.unwrap();
        let lifted = {
            let syncer = syncer.clone();
            eventually(move || syncer.report().passes > 0 && syncer.report().reseed.is_none()).await
        };
        assert!(
            lifted,
            "the re-seed barrier never lifted: {:?}",
            syncer.report()
        );
        assert!(!Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root).reseed_owed);
        let reopened = {
            let sessions = sessions.clone();
            eventually(move || sessions.opens().len() > opens).await
        };
        assert!(reopened, "the watch never came back");
        assert_eq!(guest.text("/src/main.rs").as_deref(), Some("canonical"));
        assert!(guest.get("/src/experiment.rs").is_none());
        assert!(guest.get("/src/foo.cs").is_none(), "{:?}", guest.paths());
        assert!(guest.get("/src/Foo.cs").is_none(), "{:?}", guest.paths());
        assert!(guest.get("/src/link.rs").is_none(), "{:?}", guest.paths());
        syncers.stop("dev01").await;

        // Nothing of the rolled-back tree reached the canonical copy.
        assert!(!dir.path().join("experiment.rs").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("foo.cs")).unwrap(),
            "lower"
        );
        let events = events_of(state.path());
        assert!(
            events
                .iter()
                .any(|(name, _)| name == "workspace.reconverged"),
            "{events:?}"
        );
        assert!(
            events.iter().any(|(name, data)| {
                name == "workspace.symlink_refused" && data["path"] == "link.rs"
            }),
            "{events:?}"
        );
        assert!(
            events.iter().any(|(name, data)| {
                name == "workspace.case_collision"
                    && data["paths"] == serde_json::json!(["Foo.cs", "foo.cs"])
            }),
            "{events:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_incomplete_reseed_keeps_the_loop_and_restart_behind_the_barrier() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "canonical").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let ws = workspace(dir.path(), state.path());
        let opens = sessions.opens().len();
        // A failure that can end, and has not: a refused symlink is not one
        // (docs/reviews/labd-sync-2.md F19).
        restore_bracket(&syncers, &ws, || {
            rewind(&guest);
            guest.fail_pushes();
        })
        .await;
        for restart in [false, true] {
            if restart {
                syncers.stop("dev01").await;
                let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
                syncers.start(ws.clone(), sessions.clone(), events).await;
            }
            let syncer = syncers.get("dev01").await.unwrap();
            assert!(eventually(|| syncer.report().passes > 0).await);
            assert!(
                syncer.report().reseed.is_some(),
                "partial reseed released the barrier"
            );
            assert!(super::super::bracket::Outstanding::of("dev01", &syncer.report()).is_some());
            assert_eq!(
                sessions.opens().len(),
                opens,
                "watch opened over a partial reseed"
            );
            assert!(Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root).reseed_owed);
            assert!(!dir.path().join("experiment.rs").exists());
            assert_eq!(
                std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
                "canonical"
            );
        }
        syncers.stop("dev01").await;
        assert!(
            !events_of(state.path())
                .iter()
                .any(|(name, _)| name == "workspace.reconverged")
        );
    }

    /// **The re-seed completes before the watch reopens**, or the syncer's own
    /// writes fill a fresh dirty set with tens of thousands of self-inflicted
    /// paths — and **a restore takes the bracket's re-seed rather than a
    /// stat-walk**, because vmlab already knows what is in that tree.
    #[tokio::test]
    async fn the_re_seed_finishes_before_the_watch_reopens_and_takes_no_stat_walk() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "the canonical version").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;

        let opens_before = sessions.opens().len();
        let ws = workspace(dir.path(), state.path());
        let writes_before = restore_bracket(&syncers, &ws, || {
            rewind(&guest);
            guest.writes().len()
        })
        .await;

        let converged = {
            let guest = guest.clone();
            eventually(move || {
                guest.text("/src/main.rs").as_deref() == Some("the canonical version")
            })
            .await
        };
        assert!(converged);
        let reopened = {
            let sessions = sessions.clone();
            eventually(move || sessions.opens().len() > opens_before).await
        };
        assert!(reopened, "the watch never came back");

        // The watch that follows the restore opened only after the re-seed had
        // already written the tree back.
        let after = sessions.opened_after();
        assert!(
            after[opens_before] > writes_before,
            "the watch reopened before the re-seed wrote anything: {after:?} against \
             {writes_before} writes",
        );

        // And no walk was taken for it. A rescan is what answers *we do not
        // know what the guest did*; here vmlab does.
        let syncer = syncers.get("dev01").await.expect("still running");
        let settled = eventually_async(|| async { syncer.report().passes > 0 }).await;
        assert!(settled);
        assert_eq!(
            syncer.report().rescans,
            0,
            "a restore must not answer itself with a stat-walk",
        );
        assert!(syncer.report().reseed.is_none(), "the barrier never lifted");
        syncers.stop("dev01").await;
    }

    /// The re-seed reads the guest with the watch closed, and a restore of an
    /// online snapshot resumes the guest's processes: a build that was running
    /// at the capture writes while the re-seed runs. A file it makes after the
    /// re-seed listed its directory is in no dirty set, on no ledger and not
    /// on the host, so the first pass under the new watch lists the guest tree
    /// — and the file reaches the host, with no stat-walk taken for it.
    ///
    /// The hook makes the file at the last moment nothing is watching: as the
    /// watch opens behind the re-seed.
    #[tokio::test]
    async fn a_guest_file_made_during_a_re_seed_reaches_the_host() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "the canonical version").unwrap();
        let guest = Arc::new(FakeGuest::new());
        let mut sessions = OneFake::new(guest.clone());
        Arc::get_mut(&mut sessions).unwrap().before_watch = |guest, _| {
            if guest.get("/restored").is_some() && guest.get("/src/late.rs").is_none() {
                guest.file("/src/late.rs", "written while the re-seed ran", 7);
            }
        };
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        let syncers = WorkspaceSyncers::default();
        let ws = workspace(dir.path(), state.path());
        syncers.start(ws.clone(), sessions.clone(), events).await;
        let seeded = {
            let guest = guest.clone();
            eventually(move || guest.get("/src/main.rs").is_some()).await
        };
        assert!(seeded, "the seed never landed: {:?}", guest.paths());
        syncers
            .get("dev01")
            .await
            .unwrap()
            .pass_now()
            .await
            .unwrap();

        restore_bracket(&syncers, &ws, || {
            rewind(&guest);
            // Outside the workspace, so the re-seed leaves it: how the hook
            // knows the restore has happened.
            guest.file("/restored", "", 1);
        })
        .await;
        let syncer = syncers.get("dev01").await.unwrap();
        let reopened = {
            let guest = guest.clone();
            eventually(move || guest.get("/src/late.rs").is_some()).await
        };
        assert!(reopened, "the watch never reopened after the re-seed");

        // The first flush finds the file and gives it its quiet period, the
        // second carries it.
        let found = syncer.pass_now().await.unwrap();
        let report = syncer.pass_now().await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("late.rs"))
                .ok()
                .as_deref(),
            Some("written while the re-seed ran"),
            "the host never received the file the guest made during the re-seed: after the \
             first flush unsynced was {:?}, after the second {:?}",
            found.unsynced,
            report.unsynced,
        );
        assert!(report.unsynced.is_empty(), "{:?}", report.unsynced);
        assert!(report.reseed.is_none(), "the barrier never lifted");
        assert_eq!(
            report.rescans, 0,
            "the listing behind a re-seed is not a stat-walk",
        );
        // The re-seed itself still discarded what the snapshot held.
        assert!(guest.get("/src/experiment.rs").is_none());
        assert!(!dir.path().join("experiment.rs").exists());
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "the canonical version",
        );
        syncers.stop("dev01").await;
    }

    /// A restore discards the guest side by design, so the halt it was
    /// carrying goes with it: a developer who asked for the restore has
    /// already answered the question the halt was asking.
    #[tokio::test]
    async fn a_restore_clears_the_halt_it_discarded() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.expect("nothing halted");

        // Refused while the halt stands…
        let refused = syncers
            .before_restore("dev01", false, None, false)
            .await
            .expect_err("a halted workspace refuses an unasked restore");
        assert!(
            refused
                .to_string()
                .contains(super::super::bracket::DISCARD_FLAG),
            "{refused:#}"
        );
        // …and allowed once it is asked for by name.
        syncers
            .before_restore("dev01", true, None, false)
            .await
            .unwrap();

        let ws = workspace(dir.path(), state.path());
        restore_bracket(&syncers, &ws, || {}).await;

        let cleared = eventually_async(|| async {
            syncers
                .get("dev01")
                .await
                .is_some_and(|s| s.report().passes > 0 && s.report().halt.is_none())
        })
        .await;
        assert!(cleared, "the halt outlived the restore that discarded it");
        assert_eq!(
            guest.text("/src/main.rs").as_deref(),
            Some("the host's version"),
            "the guest kept the copy the restore was told to throw away",
        );
        syncers.stop("dev01").await;
    }

    /// **Capture refuses with no escape** when the guest holds work the
    /// canonical copy has never seen — and lets an in-step workspace through,
    /// which is the case that must stay cheap.
    #[tokio::test]
    async fn a_capture_flushes_first_and_refuses_on_unsynced_guest_work() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;

        // In step: the pre-flight flush is the whole of the check, and it
        // passes.
        syncers.before_capture("dev01", None, false).await.unwrap();

        // A guest-side save that has not drained yet. The flush carries it,
        // which is the other half of the bracket: flushing before capture is
        // what makes the snapshot coherent with the host tree.
        guest.file("/src/main.rs", "typed just now", 900);
        sessions.watcher.mark("main.rs");
        syncers.before_capture("dev01", None, false).await.unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "typed just now",
            "the pre-flight flush did not carry the guest's work",
        );

        // A halt, which the flush cannot clear: refused, and with no flag on
        // offer.
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.expect("nothing halted");
        let refused = syncers
            .before_capture("dev01", None, false)
            .await
            .expect_err("a halted workspace is not a coherent capture");
        let said = format!("{refused:#}");
        assert!(said.contains("no flag for this"), "{said}");
        assert!(said.contains(super::super::bracket::NOT_A_BACKUP), "{said}");
        syncers.stop("dev01").await;
    }

    /// Review labd-sync-2 F19, the open part (card 1445): in normal syncing a
    /// host symlink the guest refuses (§19.4) set `trouble` and stayed owed,
    /// so every snapshot capture of such a guest was refused. It is a warning
    /// like a named skip: said once, kept in the report, and the capture goes
    /// ahead beside it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_symlink_the_guest_refuses_in_normal_syncing_does_not_block_a_capture() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "seed").unwrap();
        let (syncers, guest, _sessions) =
            seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        let settled = {
            let syncer = syncer.clone();
            eventually(move || syncer.report().passes > 0).await
        };
        assert!(settled, "{:?}", syncer.report());

        guest.refuse_symlinks();
        std::os::unix::fs::symlink("main.rs", dir.path().join("link.rs")).unwrap();
        let refused = {
            let syncer = syncer.clone();
            eventually(move || {
                syncer
                    .report()
                    .symlinks_refused
                    .iter()
                    .any(|said| said.path == "link.rs")
            })
            .await
        };
        assert!(
            refused,
            "the refusal was never reported: {:?}",
            syncer.report()
        );

        // Two captures, each with its pre-flight flush: both go ahead.
        syncers.before_capture("dev01", None, false).await.unwrap();
        syncers.before_capture("dev01", None, false).await.unwrap();
        let report = syncer.report();
        assert!(report.trouble.is_none(), "{:?}", report.trouble);
        assert!(report.unsynced.is_empty(), "{:?}", report.unsynced);
        assert_eq!(
            report
                .symlinks_refused
                .iter()
                .map(|said| said.path.as_str())
                .collect::<Vec<_>>(),
            ["link.rs"],
        );
        let projected = report.project();
        assert!(
            projected
                .skipped
                .iter()
                .any(|skip| skip.path == "link.rs" && skip.reason.contains("§19.4")),
            "{:?}",
            projected.skipped
        );
        assert!(guest.get("/src/link.rs").is_none(), "{:?}", guest.paths());

        // Said once, across the passes the captures ran.
        let said = events_of(state.path())
            .into_iter()
            .filter(|(name, data)| name == "workspace.symlink_refused" && data["path"] == "link.rs")
            .count();
        assert_eq!(said, 1);

        // The link goes from the host, and the warning goes with it.
        std::fs::remove_file(dir.path().join("link.rs")).unwrap();
        syncers.before_capture("dev01", None, false).await.unwrap();
        let cleared = {
            let syncer = syncer.clone();
            eventually(move || syncer.report().symlinks_refused.is_empty()).await
        };
        assert!(cleared, "{:?}", syncer.report());
        syncers.stop("dev01").await;
    }

    #[tokio::test]
    async fn a_restore_flushes_first_and_refuses_on_unsynced_guest_work() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "seed").unwrap();
        let (syncers, guest, sessions) = seeded_lab_settling(
            dir.path(),
            state.path(),
            "/src/main.rs",
            Some(Duration::from_millis(300)),
        )
        .await;
        syncers.before_capture("dev01", None, false).await.unwrap();

        guest.file("/src/main.rs", "typed just now", 900);
        sessions.watcher.mark("main.rs");
        syncers
            .before_restore("dev01", false, None, false)
            .await
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "typed just now",
            "restore did not flush the guest's work",
        );

        sessions.watcher.mute();
        guest.file("/src/late.txt", "written in the guest", 901);
        sessions.watcher.mark("late.txt");
        let refused = syncers
            .before_restore("dev01", false, None, false)
            .await
            .expect_err("restore must refuse while the guest's watch does not answer");
        let said = format!("{refused:#}");
        assert!(said.contains("watch did not answer"), "{said}");
        assert!(said.contains(super::super::bracket::DISCARD_FLAG), "{said}");
        assert!(said.contains(super::super::bracket::NOT_A_BACKUP), "{said}");
        assert_eq!(
            guest.text("/src/late.txt").as_deref(),
            Some("written in the guest"),
        );
        assert!(!dir.path().join("late.txt").exists());
        syncers
            .before_restore("dev01", true, None, false)
            .await
            .unwrap();
        syncers.stop("dev01").await;
    }

    /// A machine that is not a dev machine, or has no workspace, has nothing
    /// to bracket — and snapshotting one must not grow a dev machine's costs.
    #[tokio::test]
    async fn a_machine_with_no_workspace_brackets_nothing() {
        let syncers = WorkspaceSyncers::default();
        syncers
            .before_capture("plain-vm", None, false)
            .await
            .unwrap();
        syncers
            .before_restore("plain-vm", false, None, false)
            .await
            .unwrap();
        assert!(syncers.suspend("plain-vm").await.is_none());
    }

    /// **A restore does not need a running machine.** `vmlab down` takes the
    /// syncer with it, so the fact that the guest was rewound rides the
    /// ledger — otherwise the next `up` would start a syncer that stat-walks a
    /// rolled-back tree, read five hundred old files as guest-side edits, and
    /// carry them onto the canonical copy. Which is the whole hazard.
    #[tokio::test]
    async fn a_restore_of_a_stopped_machine_still_owes_the_re_seed_when_it_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "the canonical version").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;

        // The machine goes down, taking its syncer with it.
        syncers.stop("dev01").await;
        assert!(syncers.suspend("dev01").await.is_none());

        // …and is restored while stopped. All the restore can do is leave the
        // note, which is exactly what it does.
        let ws = workspace(dir.path(), state.path());
        syncers.mark_rewound(&ws).await.unwrap();
        rewind(&guest);

        // `up` again.
        let (events, _rx) = EventLog::recording("lab", state.path().join("events.jsonl"));
        syncers.start(ws.clone(), sessions.clone(), events).await;

        let converged = {
            let guest = guest.clone();
            eventually(move || {
                guest.text("/src/main.rs").as_deref() == Some("the canonical version")
                    && guest.get("/src/experiment.rs").is_none()
            })
            .await
        };
        assert!(
            converged,
            "the note on the ledger bought nothing: {:?}",
            guest.paths()
        );
        assert_eq!(
            std::fs::read_to_string(dir.path().join("main.rs")).unwrap(),
            "the canonical version",
            "the rolled-back copy reached the canonical tree",
        );
        // …and the note is spent, so an ordinary restart does not re-seed
        // again.
        let syncer = syncers.get("dev01").await.expect("running");
        assert!(eventually_async(|| async { syncer.report().passes > 0 }).await);
        assert!(
            !Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root).reseed_owed,
            "the re-seed never cleared its own note",
        );
        syncers.stop("dev01").await;
    }

    /// The mirror case: a halt must not be lost by stopping the machine, or
    /// the very next restore destroys the guest copy of every conflicting path
    /// unasked.
    #[tokio::test]
    async fn a_halt_survives_the_machine_stopping_so_a_restore_still_refuses() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let (syncers, guest, sessions) = halted_lab(dir.path(), state.path()).await;
        diverge(dir.path(), &guest, &sessions);
        halt_of(&syncers, "dev01").await.expect("nothing halted");
        syncers.stop("dev01").await;

        let ws = workspace(dir.path(), state.path());
        let refused = syncers
            .before_restore("dev01", false, Some(&ws), false)
            .await
            .expect_err("a halt outlives the machine that was holding it");
        let said = format!("{refused:#}");
        assert!(said.contains("main.rs"), "{said}");
        assert!(said.contains(super::super::bracket::DISCARD_FLAG), "{said}");
        // A capture of a stopped machine refuses on the same recorded halt —
        // it cannot flush one, but it can still decline to freeze a
        // disagreement.
        assert!(
            syncers
                .before_capture("dev01", Some(&ws), false)
                .await
                .is_err(),
            "a stopped, halted workspace is not a coherent capture",
        );
        // …and the flag answers it, as it does for a running one.
        syncers
            .before_restore("dev01", true, Some(&ws), false)
            .await
            .unwrap();
    }

    /// A stopped machine whose workspace agrees with itself is snapshottable.
    /// Refusing every down dev machine would be a bigger obstruction than the
    /// incoherence it guards against.
    #[tokio::test]
    async fn a_stopped_machine_in_step_is_still_snapshottable() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "agreed").unwrap();
        let (syncers, _guest, _sessions) =
            seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        syncers.stop("dev01").await;

        let ws = workspace(dir.path(), state.path());
        syncers
            .before_capture("dev01", Some(&ws), false)
            .await
            .unwrap();
        syncers
            .before_restore("dev01", false, Some(&ws), false)
            .await
            .unwrap();
    }

    /// **The note cannot be written under a running syncer**, and the refusal
    /// is a check rather than a comment.
    ///
    /// A running loop holds the ledger in memory and saves it whole, so a note
    /// written while a pass was still in flight is erased by that pass when it
    /// completes — and nothing says so: the resumed syncer simply stat-walks a
    /// rolled-back tree and carries every file in it onto the canonical copy.
    /// A comment would have been one edit away from being wrong, and the
    /// failure it guards is silent, which is the combination §19.6 refuses.
    #[tokio::test]
    async fn the_rewind_note_refuses_to_be_written_under_a_running_syncer() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "the canonical version").unwrap();
        let (syncers, _guest, _sessions) =
            seeded_lab(dir.path(), state.path(), "/src/main.rs").await;

        let ws = workspace(dir.path(), state.path());
        let refused = syncers
            .mark_rewound(&ws)
            .await
            .expect_err("the syncer is still running");
        let said = format!("{refused:#}");
        assert!(said.contains("still running"), "{said}");
        assert!(said.contains("Suspend first"), "{said}");
        assert!(
            !Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root).reseed_owed,
            "the note was written anyway",
        );

        // …and it lands once the syncer is off, which is the order the bracket
        // takes.
        let bracket = syncers.suspend("dev01").await.expect("a workspace to hold");
        syncers.mark_rewound(&ws).await.unwrap();
        assert!(Ledger::load(&ws.ledger_path, &ws.host_root, &ws.guest_root).reseed_owed);
        syncers.resume(bracket).await;
        syncers.stop("dev01").await;
    }

    /// A machine that owes a re-seed holds neither version whole, so capturing
    /// it would freeze a tree mid-rewrite. The `up` that runs the re-seed is
    /// the way out, and the refusal says so rather than offering a flag.
    #[tokio::test]
    async fn a_stopped_machine_that_still_owes_a_re_seed_refuses_a_capture() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "agreed").unwrap();
        let (syncers, _guest, _sessions) =
            seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        syncers.stop("dev01").await;

        let ws = workspace(dir.path(), state.path());
        syncers.mark_rewound(&ws).await.unwrap();

        let refused = syncers
            .before_capture("dev01", Some(&ws), false)
            .await
            .expect_err("a tree that has not re-converged is not a coherent capture");
        let said = format!("{refused:#}");
        assert!(said.contains("has not been carried back"), "{said}");
        assert!(said.contains("no flag for this"), "{said}");

        // …and a *restore* is not refused for it: it is about to ask for
        // another re-seed, and the second answers the first.
        syncers
            .before_restore("dev01", false, Some(&ws), false)
            .await
            .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_host_name_that_is_not_utf8_is_a_named_skip() {
        use std::os::unix::ffi::OsStrExt;

        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "canonical").unwrap();
        let (syncers, guest, _) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let invalid = dir.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9.txt"));
        std::fs::write(&invalid, "local only").unwrap();

        let syncer = syncers.get("dev01").await.unwrap();
        let first = syncer.pass_now().await.unwrap();
        let second = syncer.pass_now().await.unwrap();
        for report in [first, second] {
            assert!(report.trouble.is_none(), "{:?}", report.trouble);
            assert!(
                report.skipped.iter().any(|skip| {
                    skip.path.contains(r"caf\xE9.txt") && skip.why.contains("UTF-8")
                }),
                "{:?}",
                report.skipped
            );
        }
        assert!(guest.get("/src/caf�.txt").is_none());
        syncers.before_capture("dev01", None, false).await.unwrap();
        assert_eq!(std::fs::read_to_string(invalid).unwrap(), "local only");
        syncers.stop("dev01").await;
    }

    /// Review labd-sync-2 F20: the scan gives a guest link the length of its
    /// target as its size, and a guest's `lstat` need not agree — a symlink
    /// on NTFS reports 0. The check before an overwrite or a removal must
    /// compare the link by its target, or no synced link can be changed or
    /// removed on such a guest.
    #[tokio::test]
    async fn a_guest_link_is_compared_by_its_target_not_its_lstat_size() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("main.rs"), "m").unwrap();
        let (syncers, guest, _sessions) =
            seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        guest.report_size("/src/link", 0);

        // A pass count bounds each step, not a clock.
        let link = dir.path().join("link");
        std::os::unix::fs::symlink("first-target", &link).unwrap();
        let mut report = syncer.pass_now().await.unwrap();
        for _ in 0..3 {
            if guest.get("/src/link").is_some() {
                break;
            }
            report = syncer.pass_now().await.unwrap();
        }
        assert_eq!(
            guest.get("/src/link"),
            Some(Node::Symlink("first-target".into())),
            "the first placement: {:?}",
            report.trouble
        );

        std::fs::remove_file(&link).unwrap();
        std::os::unix::fs::symlink("another-target", &link).unwrap();
        for _ in 0..4 {
            report = syncer.pass_now().await.unwrap();
            if guest.get("/src/link") == Some(Node::Symlink("another-target".into())) {
                break;
            }
        }
        assert_eq!(
            guest.get("/src/link"),
            Some(Node::Symlink("another-target".into())),
            "the guest link gets the new target: {:?}",
            report.trouble
        );
        assert!(report.trouble.is_none(), "{:?}", report.trouble);

        std::fs::remove_file(&link).unwrap();
        for _ in 0..4 {
            report = syncer.pass_now().await.unwrap();
            if guest.get("/src/link").is_none() {
                break;
            }
        }
        assert_eq!(
            guest.get("/src/link"),
            None,
            "the guest link is removed: {:?}",
            report.trouble
        );
        assert!(report.trouble.is_none(), "{:?}", report.trouble);
        assert!(report.halt.is_none(), "{:?}", report.halt);
        syncers.stop("dev01").await;
    }

    /// A rule file is read by the host, and a symlink syncs guest to host
    /// verbatim — so a guest that plants `.vmlabignore` as a link to a host
    /// file must never get that file's lines back as a prune list (review
    /// labd-sync F2). The link itself stays a sync object. Its rules are
    /// refused, and the pass says so by name.
    #[tokio::test]
    async fn a_symlinked_rule_file_is_never_read_through() {
        let dir = tempfile::tempdir().unwrap();
        let state = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let secret = outside.path().join("secret");
        std::fs::write(&secret, "hunter2-token\nsecond/line\n").unwrap();
        std::fs::write(dir.path().join("main.rs"), "m").unwrap();
        let (syncers, guest, sessions) = seeded_lab(dir.path(), state.path(), "/src/main.rs").await;
        let syncer = syncers.get("dev01").await.unwrap();
        syncer.pass_now().await.unwrap();

        guest.put(
            "/src/.vmlabignore",
            Node::Symlink(secret.display().to_string()),
            5,
        );
        sessions.watcher.mark(".vmlabignore");
        let link = dir.path().join(".vmlabignore");
        let landed = {
            let link = link.clone();
            eventually(move || link.symlink_metadata().is_ok()).await
        };
        assert!(landed, "the link is a sync object and still crosses");
        assert_eq!(std::fs::read_link(&link).unwrap(), secret);

        // Two host scans with the link in place: the one that would read it,
        // and the one after any watch reopen that reading it would cause.
        syncer.pass_now().await.unwrap();
        let report = syncer.pass_now().await.unwrap();
        let named = {
            let syncer = syncer.clone();
            eventually(move || {
                syncer
                    .report()
                    .skipped
                    .iter()
                    .any(|skip| skip.path == ".vmlabignore" && skip.why.contains("symlink"))
            })
            .await
        };
        let opens = sessions.opens();
        syncers.stop("dev01").await;

        for prune in &opens {
            for prefix in prune {
                assert!(
                    prefix != "hunter2-token" && prefix != "second/line",
                    "a line of a host file outside the workspace reached the guest: {opens:?}"
                );
            }
        }
        assert!(
            named,
            "the refused rule file is named: {:?}",
            report.skipped
        );
        assert!(report.halt.is_none(), "{:?}", report.halt);
        assert!(report.trouble.is_none(), "{:?}", report.trouble);
    }
}
