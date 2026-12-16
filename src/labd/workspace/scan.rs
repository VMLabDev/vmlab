//! What each side is holding — the input the reconciliation reasons over
//! (PRD §19.6).
//!
//! Three walks with one vocabulary. The host's is a real directory descent
//! that reads the ignore rules as it goes. The guest has two, and which one
//! runs is the difference between the steady state and the exception path:
//!
//! - [`probe_guest`] asks about **paths already named** — the host's tree, the
//!   ledger's, and whatever the guest's own watcher drained. That is the
//!   steady state, and it costs one round trip per path in a window.
//! - [`guest_walk`] is the **stat-walk**: the guest reports its tree and the
//!   host applies the ignore set *on receipt*. It runs on a watch
//!   discontinuity and nowhere else — first sync, ledger loss, overflow, a
//!   dropped channel — so there is no resync token, because that list is
//!   exactly the list of discontinuities and a token would be surface with no
//!   consumer.
//!
//! A Merkle tree was designed and rejected for the reason the walk keeps: a
//! comparable subtree root requires the guest to decide, **for a file it
//! created itself**, whether that file is in the synced set — and that
//! decision *is* the ignore set. Keeping ignore semantics out of the guest was
//! worth more than an O(depth) root comparison.
//!
//! Three rules both sides obey:
//!
//! - **Symlinks are never followed.** Never-follow is the load-bearing half: a
//!   link pointing at `/` that the syncer followed would walk the entire host
//!   filesystem into the guest. The target string is *content*, digested like
//!   any other and never translated across the seam.
//! - **Special files are skipped loudly** — FIFOs, sockets, device nodes. A
//!   build leaving a `.sock` in the tree is normal and must not stop a dev
//!   machine; omitting it silently is the failure mode §19.6 keeps rejecting.
//!   They never enter the ledger, so they cannot produce a phantom conflict.
//! - **A path that cannot be read is a loud, named skip, not a halt**, and it
//!   is left strictly alone — never mistaken for absence, which would seed
//!   straight over whatever is really there.
//!
//! **Digests only for suspects.** Regular files reuse a matching local
//! `(size, mtime)` pair only where the caller retained the agreement in the
//! scan cache after accounting for watch events and gaps in coverage.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use anyhow::{Context, Result};
use futures::stream::StreamExt;

use crate::labd::vm_agent::{ErrorCode, FileOpsError};

use super::guest::GuestFs;
use super::ignore::{Ignores, Verdict, join_rel};
use super::ledger::{Kind, Ledger, Side};
use super::plan::{State, Winner, needs_digest};

/// How many guest probes ride the channel at once. The session is pipelined
/// and replies may complete out of order, so the window is what turns the
/// round trip from a per-path cost into a one-off.
const PROBE_WINDOW: usize = 32;

/// What a suspect's second round trip answers with: the content digest, plus
/// the link target where it is a symlink (whose target string *is* its
/// content).
type Content = (String, Option<String>);

/// A reported path the syncer declined to process, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skip {
    pub path: String,
    pub why: String,
}

impl std::fmt::Display for Skip {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.why)
    }
}

/// The host tree as it stands.
#[derive(Debug, Default)]
pub struct HostScan {
    /// Every synced path, keyed `/`-separated relative to the workspace root.
    pub tree: BTreeMap<String, State>,
    /// Every directory inside the workspace, `""` for the root — what the
    /// watcher registers on, already pruned of everything guest-owned.
    pub dirs: Vec<String>,
    /// Every directory the walk declined to enter because it is guest-owned.
    /// One of the two sources of the guest's prune list — the one that catches
    /// a rule matching at a depth its own text does not name.
    pub pruned: Vec<String>,
    pub skipped: Vec<Skip>,
    /// Names outside the UTF-8 path space. Their escaped labels are for
    /// reporting only and can coincide with valid UTF-8 paths.
    pub unrepresentable: Vec<Skip>,
    /// Rule files whose rules were refused — a `.gitignore` or `.vmlabignore`
    /// that is a symlink, is not a regular file or is over the bound — and
    /// rule files with lines the pattern parser refused, which were skipped.
    /// Reported like a skip, and apart from
    /// [`skipped`](HostScan::skipped) because the path itself is still an
    /// ordinary sync object: only its reading as rules was declined.
    pub refused_rules: Vec<Skip>,
    /// Git lock files this side is holding right now (§19.6). They never sync
    /// — the ignore floor sees to that — and their *presence* is the only
    /// thing read off them: it defers `.git`'s mutable set until git lets go.
    pub locks: BTreeSet<String>,
}

/// What the guest holds at the paths it was asked about.
#[derive(Debug, Default)]
pub struct GuestProbe {
    pub tree: BTreeMap<String, State>,
    pub skipped: Vec<Skip>,
    /// Directories whose entries could not be listed. Their descendants
    /// are unknown even though the parent listing reported the directory.
    pub unlisted_dirs: BTreeSet<String>,
    /// As [`HostScan::locks`], for the other side. A lock is one side's local
    /// claim, so either side holding one defers the set for both.
    pub locks: BTreeSet<String>,
}

#[cfg(test)]
pub fn host_scan(root: &Path, ledger: &Ledger, max_file_bytes: u64) -> Result<(HostScan, Ignores)> {
    host_scan_resolving(root, ledger, max_file_bytes, &BTreeMap::new(), false)
}

/// Walk the host tree, applying the ignore rules as the descent learns them.
///
/// Blocking, deliberately: it is filesystem work, and the caller runs it off
/// the runtime rather than pretending otherwise.
pub fn host_scan_resolving(
    root: &Path,
    ledger: &Ledger,
    max_file_bytes: u64,
    resolved: &BTreeMap<String, Winner>,
    windows: bool,
) -> Result<(HostScan, Ignores)> {
    let mut ignores = Ignores::new();
    let mut scan = HostScan::default();
    let mut queue = vec![String::new()];
    while let Some(dir) = queue.pop() {
        ignores.read_dir_rules(root, &dir)?;
        let here = if dir.is_empty() {
            root.to_path_buf()
        } else {
            root.join(&dir)
        };
        let entries = std::fs::read_dir(&here)
            .with_context(|| format!("reading directory {}", here.display()))?;
        for entry in entries {
            let entry = entry.with_context(|| format!("reading directory {}", here.display()))?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                scan.unrepresentable.push(Skip {
                    path: format!("{:?}", Path::new(&dir).join(&name)),
                    why: "host: name is not UTF-8".into(),
                });
                continue;
            };
            let rel = join_rel(&dir, name);
            let path = entry.path();
            // Never followed, so a link is an entry to record rather than a
            // directory to descend.
            let meta = match std::fs::symlink_metadata(&path) {
                Ok(meta) => meta,
                Err(e) => {
                    scan.skipped.push(Skip {
                        path: rel,
                        why: format!("host: cannot read it ({e})"),
                    });
                    continue;
                }
            };
            let kind = if meta.is_dir() {
                Kind::Dir
            } else if meta.is_symlink() {
                Kind::Symlink
            } else if meta.is_file() {
                Kind::File
            } else {
                scan.skipped.push(Skip {
                    path: rel,
                    why: "host: not a file, directory or symlink".into(),
                });
                continue;
            };
            if ignores.verdict(&rel, kind == Kind::Dir).is_guest_owned() {
                // Guest-owned, not skipped: the guest is expected to hold its
                // own diverging content here, so neither direction descends.
                if kind == Kind::Dir {
                    scan.pruned.push(rel);
                } else if super::locks::is_lock(&rel) {
                    // Ignored *and* noticed: it must never cross the seam, and
                    // its presence is what defers `.git`'s mutable set.
                    scan.locks.insert(rel);
                }
                continue;
            }
            // A Windows separator or stream delimiter would address a
            // different object. Refuse the directory before descending.
            if windows && super::ignore::validate_entry_name(name, true).is_err() {
                scan.skipped.push(Skip {
                    path: rel,
                    why: "host: Windows cannot represent this name literally".into(),
                });
                continue;
            }
            let side = Side::new(meta.len(), mtime_ns(&meta));
            let mut state = State {
                kind,
                size: side.size,
                mtime_ns: side.mtime_ns,
                digest: None,
                target: None,
                oversize: false,
            };
            if kind == Kind::Symlink {
                match std::fs::read_link(&path) {
                    Ok(target) => {
                        let target = target.to_string_lossy().into_owned();
                        state.size = target.len() as u64;
                        state.digest = Some(digest_of_target(&target));
                        state.target = Some(target);
                    }
                    Err(e) => {
                        scan.skipped.push(Skip {
                            path: rel,
                            why: format!("host: cannot read the link target ({e})"),
                        });
                        continue;
                    }
                }
            } else if needs_digest(ledger.entries.get(&rel), kind, side, true) {
                state.oversize = side.size > max_file_bytes;
                // A losing host file never crosses the channel. Apply still
                // needs its digest to verify what it removes or displaces.
                if !state.oversize || resolved.get(&rel) == Some(&Winner::Guest) {
                    match digest_file(&path) {
                        Ok(digest) => state.digest = Some(digest),
                        Err(e) => {
                            scan.skipped.push(Skip {
                                path: rel,
                                why: format!("host: cannot read it ({e:#})"),
                            });
                            continue;
                        }
                    }
                }
            }
            if kind == Kind::Dir {
                queue.push(rel.clone());
                scan.dirs.push(rel.clone());
            }
            scan.tree.insert(rel, state);
        }
    }
    scan.dirs.push(String::new());
    scan.dirs.sort();
    scan.pruned.sort();
    scan.refused_rules = ignores
        .refused()
        .iter()
        .map(|(path, why)| Skip {
            path: path.clone(),
            why: why.clone(),
        })
        .collect();
    Ok((scan, ignores))
}

/// Ask the guest what it holds at each of `paths` — the host's tree plus
/// everything the ledger remembers.
///
/// An answer that cannot be got is a named skip rather than an assumption of
/// absence: "nothing is there" and "I could not look" produce opposite
/// actions, and only one of them is recoverable.
pub async fn probe_guest(
    files: &dyn GuestFs,
    guest_root: &str,
    paths: &BTreeSet<String>,
    ledger: &Ledger,
    max_file_bytes: u64,
) -> GuestProbe {
    let mut probe = GuestProbe::default();
    // The ledger can still name paths that the host scan refused.
    let windows = files.windows_names();
    let stats: Vec<(String, Result<Option<crate::labd::vm_agent::Attrs>>)> =
        futures::stream::iter(paths.iter().cloned())
            .map(|rel| async move {
                let attrs = match super::ignore::validate_relative_path(&rel, windows) {
                    Ok(()) => files.lstat(&join_guest(guest_root, &rel)).await,
                    Err(e) => Err(e),
                };
                (rel, attrs)
            })
            .buffered(PROBE_WINDOW)
            .collect()
            .await;

    let mut suspects: Vec<(String, State)> = Vec::new();
    for (rel, attrs) in stats {
        let attrs = match attrs {
            Ok(Some(attrs)) => attrs,
            // Absent is an answer: either this direction is about to create
            // it, or the guest has deleted what the ledger remembers.
            Ok(None) => continue,
            Err(e) => {
                probe.skipped.push(Skip {
                    path: rel,
                    why: format!("guest: cannot read it ({e:#})"),
                });
                continue;
            }
        };
        match classify(rel, &attrs, ledger, max_file_bytes) {
            Ok(seen) if seen.suspect => suspects.push((seen.rel, seen.state)),
            Ok(seen) => {
                probe.tree.insert(seen.rel, seen.state);
            }
            Err(skip) => probe.skipped.push(skip),
        }
    }
    resolve(files, guest_root, suspects, &mut probe).await;
    probe
}

/// Which of these guest-side lock paths are still there.
///
/// The steady state never walks, so a lock the guest took is only known from
/// the watcher having named it — and a watcher names a path *once*, at the
/// moment it appeared. A lock held across several passes therefore has to be
/// re-asked about rather than re-reported, which is what this is for: the
/// caller keeps the candidates it has seen and drops the ones this answers
/// `None` for.
///
/// An unreadable lock counts as held. The deferral costs a pass; guessing that
/// an unanswerable path is absent would carry half of `.git` mid-rewrite.
pub async fn guest_locks(
    files: &dyn GuestFs,
    guest_root: &str,
    candidates: &BTreeSet<String>,
) -> BTreeSet<String> {
    futures::stream::iter(candidates.iter().cloned())
        .map(|rel| async move {
            let held = !matches!(files.lstat(&join_guest(guest_root, &rel)).await, Ok(None));
            (rel, held)
        })
        .buffered(PROBE_WINDOW)
        .collect::<Vec<(String, bool)>>()
        .await
        .into_iter()
        .filter(|(_, held)| *held)
        .map(|(rel, _)| rel)
        .collect()
}

/// The **stat-walk**: what the guest holds, everywhere, as its own tree.
///
/// The guest reports; the **host** applies the ignore set on receipt and asks
/// for a digest only where the pre-filter cannot vouch for the path. The guest
/// is never asked to decide anything — it is handed no rules and answers no
/// questions about them, which is the property the whole design rests on.
///
/// An absent root is an empty tree **only where nothing was ever agreed**: on
/// a first sync the workspace directory is exactly what this pass is about to
/// create. With a ledger behind it, an absent root is the workspace directory
/// having *gone*, and it fails by name — the same distinction §19.5 makes when
/// a vanished watch root fails its channel rather than degrading to a rescan,
/// so what surfaces is *the workspace directory is gone* and not *the guest
/// deleted 4 000 files*.
///
/// A root that exists and cannot be *read* is a failure for the same reason:
/// "I could not look" and "nothing is there" produce opposite actions, and
/// only one of them is recoverable.
/// `had_agreement` comes from the durable ledger, independently of the scan
/// cache, which a watcher discontinuity may have invalidated.
pub async fn guest_walk(
    files: &dyn GuestFs,
    guest_root: &str,
    ignores: &Ignores,
    ledger: &Ledger,
    had_agreement: bool,
    max_file_bytes: u64,
) -> Result<GuestProbe> {
    let mut probe = GuestProbe::default();
    match files.lstat(guest_root).await {
        Ok(Some(_)) => {}
        // Nothing there yet: the seed is about to make it.
        Ok(None) if !had_agreement => return Ok(probe),
        Ok(None) => {
            return Err(anyhow::anyhow!(
                "the workspace directory {guest_root} is gone from the guest: every path this \
                 machine had agreed would otherwise read as a guest-side delete and take the \
                 canonical copy with it"
            ));
        }
        Err(e) => return Err(e).with_context(|| format!("reading the guest tree at {guest_root}")),
    }

    let mut suspects: Vec<(String, State)> = Vec::new();
    let mut entry_count = 0usize;
    let mut level = vec![String::new()];
    while !level.is_empty() {
        // One level at a time, every directory in it at once: a source tree
        // is wide and shallow, so the window pays the round trip off across
        // siblings rather than across depth.
        let mut listings = futures::stream::iter(std::mem::take(&mut level))
            .map(|dir| async move {
                let entries = files.readdir(&join_guest(guest_root, &dir)).await;
                (dir, entries)
            })
            .buffered(PROBE_WINDOW);

        while let Some((dir, entries)) = listings.next().await {
            let entries = match entries {
                Ok(entries) => entries,
                // A directory the login cannot traverse is a named skip, not
                // a halt — and emphatically not an empty listing, which would
                // read as the guest having deleted everything under it.
                Err(e)
                    if !dir.is_empty()
                        && e.downcast_ref::<FileOpsError>().is_some_and(|error| {
                            matches!(
                                error.code,
                                ErrorCode::PermissionDenied
                                    | ErrorCode::NoSuchFile
                                    | ErrorCode::NotADirectory
                            )
                        }) =>
                {
                    probe.unlisted_dirs.insert(dir.clone());
                    probe.skipped.push(Skip {
                        path: dir,
                        why: format!("guest: cannot read the directory ({e:#})"),
                    });
                    continue;
                }
                // A failed root listing or session leaves the walk unusable.
                Err(e) => {
                    return Err(e).with_context(|| {
                        format!("listing guest directory {}", join_guest(guest_root, &dir))
                    });
                }
            };
            super::ignore::entry_budget(0, entries.len(), super::ignore::MAX_DIRECTORY_ENTRIES)?;
            entry_count = super::ignore::entry_budget(
                entry_count,
                entries.len(),
                super::ignore::MAX_SCAN_ENTRIES,
            )?;
            for entry in entries {
                super::ignore::validate_entry_name(&entry.name, files.windows_names())?;
                let rel = join_rel(&dir, &entry.name);
                let is_dir = entry.attrs.kind == crate::labd::vm_agent::EntryKind::Dir;
                if ignores.verdict(&rel, is_dir) == Verdict::GuestOwned {
                    // Guest-owned: the guest holds its own diverging content
                    // here on purpose, and the walk does not descend it. A
                    // lock is the one thing read off this side of the line —
                    // never carried, only noticed.
                    if super::locks::is_lock(&rel) {
                        probe.locks.insert(rel);
                    }
                    continue;
                }
                match classify(rel, &entry.attrs, ledger, max_file_bytes) {
                    Ok(seen) => {
                        if is_dir {
                            level.push(seen.rel.clone());
                        }
                        if seen.suspect {
                            suspects.push((seen.rel, seen.state));
                        } else {
                            probe.tree.insert(seen.rel, seen.state);
                        }
                    }
                    Err(skip) => probe.skipped.push(skip),
                }
            }
        }
    }
    resolve(files, guest_root, suspects, &mut probe).await;
    Ok(probe)
}

/// One guest entry, as the reconciliation wants it.
struct Seen {
    rel: String,
    state: State,
    /// It still has to be hashed before anything can be concluded about it —
    /// the pre-filter's one and only power.
    suspect: bool,
}

/// Read one guest entry, or the reason it is skipped by name.
fn classify(
    rel: String,
    attrs: &crate::labd::vm_agent::Attrs,
    ledger: &Ledger,
    max_file_bytes: u64,
) -> std::result::Result<Seen, Skip> {
    let Some(kind) = Kind::of(attrs.kind) else {
        return Err(Skip {
            path: rel,
            why: "guest: not a file, directory or symlink".into(),
        });
    };
    let side = Side::new(attrs.size, attrs.mtime_ns);
    // The size guard is symmetric: hashing four gigabytes guest-side to then
    // refuse to carry them wastes the same ten minutes the guard exists to
    // save, in the direction where the *canonical* copy is the target.
    let oversize = kind == Kind::File && side.size > max_file_bytes;
    let state = State {
        kind,
        size: side.size,
        mtime_ns: side.mtime_ns,
        digest: None,
        target: None,
        oversize,
    };
    let suspect = !oversize
        && (kind == Kind::Symlink || needs_digest(ledger.entries.get(&rel), kind, side, false));
    Ok(Seen {
        rel,
        state,
        suspect,
    })
}

/// Ask the guest for the content of everything the pre-filter could not vouch
/// for, a window at a time.
async fn resolve(
    files: &dyn GuestFs,
    guest_root: &str,
    suspects: Vec<(String, State)>,
    probe: &mut GuestProbe,
) {
    let answered: Vec<(String, State, Result<Content>)> = futures::stream::iter(suspects)
        .map(|(rel, state)| {
            let guest_path = join_guest(guest_root, &rel);
            async move {
                let answer = match state.kind {
                    // A link's target string is its content, so reading it
                    // *is* digesting it — and it is never followed.
                    Kind::Symlink => files
                        .readlink(&guest_path)
                        .await
                        .map(|target| (digest_of_target(&target), Some(target))),
                    _ => files.digest(&guest_path).await.map(|sha256| (sha256, None)),
                };
                (rel, state, answer)
            }
        })
        .buffered(PROBE_WINDOW)
        .collect()
        .await;

    for (rel, mut state, answer) in answered {
        match answer {
            Ok((digest, target)) => {
                if let Some(target) = &target {
                    state.size = target.len() as u64;
                }
                state.digest = Some(digest);
                state.target = target;
                probe.tree.insert(rel, state);
            }
            // The reciprocal of the watch running as the agent identity: a
            // path the login cannot open fails here, and that is a named skip
            // rather than a halt — a build leaving a root-owned artefact in
            // the tree must not stop the dev machine.
            Err(e) => probe.skipped.push(Skip {
                path: rel,
                why: format!("guest: cannot read it ({e:#})"),
            }),
        }
    }
}

/// A guest path from the workspace root and a `/`-separated relative path.
/// Guest paths join with `/` whatever the guest OS; the agent normalises.
pub fn join_guest(root: &str, rel: &str) -> String {
    if rel.is_empty() {
        return root.to_string();
    }
    format!("{}/{rel}", root.trim_end_matches(['/', '\\']))
}

/// The digest of a symlink, which is the digest of its target string — the
/// same answer on both sides of the seam, because vmlab translates nothing.
pub fn digest_of_target(target: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(Sha256::digest(target.as_bytes()))
}

/// SHA-256 of a host file, streamed rather than read whole: the size guard
/// runs against the plan, and a scan must not hold a large file in memory to
/// find out it is large.
fn digest_file(path: &Path) -> Result<String> {
    use nix::fcntl::OFlag;
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;

    // The entry may have changed since symlink_metadata.
    let mut file = std::fs::File::options()
        .read(true)
        .custom_flags((OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK).bits())
        .open(path)?;
    anyhow::ensure!(file.metadata()?.is_file(), "not a regular file");
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hex::encode(hasher.finalize()))
}

/// Modification time in nanoseconds since the Unix epoch, negative before it —
/// the watch vocabulary's spelling, so the two sides' records are the same
/// shape even though they are never compared to each other.
pub(super) fn mtime_ns(meta: &std::fs::Metadata) -> i64 {
    let Ok(mtime) = meta.modified() else {
        return 0;
    };
    match mtime.duration_since(std::time::UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => -i64::try_from(before.duration().as_nanos()).unwrap_or(i64::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::super::guest::fake::FakeGuest;
    use super::*;
    use std::os::unix::fs::symlink;

    fn workspace(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, body) in files {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, body).unwrap();
        }
        dir
    }

    /// A cap no test file comes near, so the guard is out of the way except
    /// where a test is about it.
    const NO_CAP: u64 = u64::MAX;

    #[tokio::test]
    async fn hostile_guest_directory_names_abort_the_walk() {
        use crate::labd::vm_agent::{Attrs, DirEntry, EntryKind};
        for windows in [false, true] {
            for name in [
                "",
                ".",
                "..",
                "/absolute",
                "a/b",
                "a\\b",
                "a\0b",
                "C:escape",
                "a:b",
                "\\absolute",
            ] {
                if !windows && ["a\\b", "C:escape", "a:b", "\\absolute"].contains(&name) {
                    continue;
                }
                let guest = FakeGuest::new();
                if windows {
                    guest.windows();
                }
                guest.dir("/src");
                guest.listing(vec![DirEntry {
                    name: name.into(),
                    attrs: Attrs {
                        kind: EntryKind::Dir,
                        size: 0,
                        mtime_ns: 0,
                        atime_ns: 0,
                        mode: None,
                    },
                }]);
                let ignores = Ignores::new();
                assert!(
                    guest_walk(&guest, "/src", &ignores, &empty_ledger(), false, NO_CAP)
                        .await
                        .is_err(),
                    "{name:?}, windows={windows}"
                );
            }
        }
    }

    #[tokio::test]
    async fn an_oversized_fake_guest_listing_aborts_the_walk() {
        use crate::labd::vm_agent::{Attrs, DirEntry, EntryKind};
        let guest = FakeGuest::new();
        guest.dir("/src");
        guest.listing(vec![
            DirEntry {
                name: "file".into(),
                attrs: Attrs {
                    kind: EntryKind::File,
                    size: 0,
                    mtime_ns: 0,
                    atime_ns: 0,
                    mode: None
                },
            };
            super::super::ignore::MAX_DIRECTORY_ENTRIES + 1
        ]);
        let error = guest_walk(
            &guest,
            "/src",
            &Ignores::new(),
            &empty_ledger(),
            false,
            NO_CAP,
        )
        .await
        .unwrap_err();
        assert!(
            error
                .downcast_ref::<super::super::ignore::GuestListingError>()
                .is_some()
        );
    }

    fn empty_ledger() -> Ledger {
        Ledger::new(Path::new("/lab/src"), "/src")
    }

    #[test]
    fn a_scan_records_every_synced_path_and_the_directories_under_it() {
        let dir = workspace(&[("src/main.rs", "fn main() {}"), ("README.md", "hi")]);
        let (scan, _) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        let paths: Vec<&String> = scan.tree.keys().collect();
        assert_eq!(paths, vec!["README.md", "src", "src/main.rs"]);
        assert_eq!(scan.dirs, vec!["".to_string(), "src".to_string()]);
        assert_eq!(scan.tree["src/main.rs"].size, 12);
        assert!(scan.tree["src/main.rs"].digest.is_some());
    }

    /// Guest-owned means guest-owned: the directory is not descended, so
    /// nothing under it is scanned, digested or watched.
    #[test]
    fn a_guest_owned_directory_is_never_entered() {
        let dir = workspace(&[
            (".gitignore", "node_modules/\n"),
            ("node_modules/pkg/index.js", "x"),
            ("src/main.rs", "y"),
        ]);
        let (scan, _) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        assert!(!scan.tree.contains_key("node_modules"));
        assert!(!scan.tree.contains_key("node_modules/pkg/index.js"));
        assert!(!scan.dirs.iter().any(|d| d.starts_with("node_modules")));
        assert!(scan.tree.contains_key("src/main.rs"));
    }

    /// Never followed. A link at the root pointing at `/` must contribute one
    /// entry, not the entire host filesystem.
    #[test]
    fn a_symlink_is_an_entry_rather_than_a_door() {
        let dir = workspace(&[("src/main.rs", "x")]);
        symlink("/", dir.path().join("everything")).unwrap();
        symlink("../src", dir.path().join("src/self")).unwrap();
        let (scan, _) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        assert_eq!(scan.tree["everything"].kind, Kind::Symlink);
        assert_eq!(scan.tree["everything"].target.as_deref(), Some("/"));
        assert_eq!(scan.tree["everything"].size, 1);
        assert_eq!(scan.tree["src/self"].target.as_deref(), Some("../src"));
        assert!(!scan.tree.keys().any(|p| p.starts_with("everything/")));
    }

    #[test]
    fn host_digest_refuses_a_file_replaced_by_a_symlink() {
        let dir = workspace(&[("file", "original"), ("target", "other")]);
        let path = dir.path().join("file");
        assert!(path.symlink_metadata().unwrap().is_file());
        std::fs::remove_file(&path).unwrap();
        symlink("target", &path).unwrap();
        assert!(digest_file(&path).is_err());
    }

    /// A link's target is content, digested the same way on both sides so the
    /// two records can be compared at all.
    #[test]
    fn a_symlink_is_digested_by_its_target_string() {
        let dir = workspace(&[]);
        symlink("/usr/lib/foo", dir.path().join("lib")).unwrap();
        let (scan, _) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        assert_eq!(
            scan.tree["lib"].digest.as_deref(),
            Some(digest_of_target("/usr/lib/foo").as_str())
        );
    }

    /// A build leaving a socket in the tree is normal; it must not stop a dev
    /// machine, and it must not vanish without a word.
    #[test]
    fn a_special_file_is_skipped_loudly_and_never_recorded() {
        let dir = workspace(&[("src/main.rs", "x")]);
        let fifo = dir.path().join("build.sock");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();
        let (scan, _) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        assert!(!scan.tree.contains_key("build.sock"));
        assert_eq!(scan.skipped.len(), 1);
        assert_eq!(scan.skipped[0].path, "build.sock");
        assert!(scan.skipped[0].to_string().contains("build.sock"));
        assert!(scan.tree.contains_key("src/main.rs"));
    }

    /// Review labd-sync-2 F17: the glob parser refuses rule lines git reads
    /// (a trailing backslash, an unbalanced brace, a reversed range), and a
    /// guest can write one. Such a line must not stop the scan, or every pass
    /// fails from then on. The scan completes, the other lines of the file
    /// apply, and the file and the line are a named skip.
    #[test]
    fn a_rule_line_the_parser_refuses_is_a_named_skip() {
        for (bad, accepted) in [
            ("obj\\", false),
            ("x{y", false),
            ("x}y", false),
            ("[z-a]", false),
            ("a[b", true),
            ("ok/", true),
        ] {
            let rules = format!("target/\n\n{bad}\n*.log\n");
            let dir = workspace(&[
                (".gitignore", rules.as_str()),
                ("target/out", "o"),
                ("build.log", "l"),
                ("src/main.rs", "y"),
            ]);

            let (scan, ignores) = host_scan(dir.path(), &empty_ledger(), NO_CAP)
                .unwrap_or_else(|e| panic!("{bad:?} failed the scan: {e:#}"));

            assert!(scan.tree.contains_key("src/main.rs"), "{bad:?}");
            assert!(scan.tree.contains_key(".gitignore"), "{bad:?}");
            assert!(!scan.tree.contains_key("target/out"), "{bad:?}");
            assert!(!scan.tree.contains_key("build.log"), "{bad:?}");
            assert!(
                ignores
                    .prune_list(&scan.pruned)
                    .contains(&"target".to_string()),
                "{bad:?}"
            );
            if accepted {
                assert!(scan.refused_rules.is_empty(), "{bad:?}");
                continue;
            }
            assert_eq!(scan.refused_rules.len(), 1, "{bad:?}");
            assert_eq!(scan.refused_rules[0].path, ".gitignore", "{bad:?}");
            assert!(
                scan.refused_rules[0].why.contains("line 3"),
                "{bad:?}: {}",
                scan.refused_rules[0].why
            );
        }
    }

    /// A directory or a FIFO named like a rule file holds no rules, and it
    /// must not stop the scan: a guest makes one with `mkdir`, it syncs to the
    /// host, and a scan that failed on it would fail every pass from then on
    /// (review labd-sync F9). The name is a named skip, the directory still
    /// syncs as a directory, and the regular rule file beside it applies.
    #[test]
    fn a_rule_file_that_is_not_a_file_is_a_named_skip() {
        let dir = workspace(&[
            (".gitignore/inner.txt", "x"),
            (".vmlabignore", "target/\n"),
            ("target/out", "o"),
            ("src/main.rs", "y"),
        ]);
        let fifo = dir.path().join("src/.vmlabignore");
        nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::S_IRWXU).unwrap();

        let (scan, ignores) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();

        assert_eq!(scan.tree[".gitignore"].kind, Kind::Dir);
        assert!(scan.tree.contains_key(".gitignore/inner.txt"));
        assert!(scan.tree.contains_key("src/main.rs"));
        assert!(!scan.tree.contains_key("target/out"));
        assert_eq!(ignores.prune_list(&[]), vec!["target".to_string()]);
        let refused: Vec<&str> = scan.refused_rules.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(refused, vec![".gitignore", "src/.vmlabignore"]);
        assert!(scan.refused_rules[0].why.contains("directory"));
        assert!(scan.refused_rules[1].why.contains("not a regular file"));
    }

    /// The pre-filter's whole job: a path whose own recorded pair still
    /// matches is not hashed, and one whose does not is.
    #[test]
    fn only_suspects_are_digested() {
        let dir = workspace(&[("a.txt", "aaa"), ("b.txt", "bbb")]);
        let mut ledger = empty_ledger();
        let meta = std::fs::symlink_metadata(dir.path().join("a.txt")).unwrap();
        ledger.entries.insert(
            "a.txt".into(),
            super::super::ledger::Agreed {
                kind: Kind::File,
                digest: "recorded".into(),
                host: Side::new(meta.len(), mtime_ns(&meta)),
                guest: Side::new(meta.len(), 1),
            },
        );
        let (scan, _) = host_scan(dir.path(), &ledger, NO_CAP).unwrap();
        assert!(scan.tree["a.txt"].digest.is_none(), "vouched for");
        assert!(scan.tree["b.txt"].digest.is_some(), "never agreed");
    }

    /// A file over the cap is recorded, but not hashed: the guard refuses it
    /// before the transfer, and streaming it through SHA-256 first would
    /// spend the ten minutes the guard exists to save.
    #[test]
    fn a_file_over_the_cap_is_never_hashed() {
        let dir = workspace(&[("big.vhdx", "0123456789"), ("small.rs", "x")]);
        let (scan, _) = host_scan(dir.path(), &empty_ledger(), 4).unwrap();
        assert!(scan.tree["big.vhdx"].oversize);
        assert!(scan.tree["big.vhdx"].digest.is_none());
        assert!(!scan.tree["small.rs"].oversize);
        assert!(scan.tree["small.rs"].digest.is_some());
    }

    /// The other source of the prune list: a rule matching at a depth its own
    /// text does not name is still a directory the guest must not watch.
    #[test]
    fn the_scan_records_the_directories_it_declined_to_enter() {
        let dir = workspace(&[
            (".gitignore", "target/\n"),
            ("target/debug/app", "x"),
            ("crates/api/target/debug/app", "x"),
            ("crates/api/src/lib.rs", "y"),
        ]);
        let (scan, ignores) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        assert_eq!(
            scan.pruned,
            vec!["crates/api/target".to_string(), "target".to_string()]
        );
        assert_eq!(
            ignores.prune_list(&scan.pruned),
            vec!["crates/api/target".to_string(), "target".to_string()]
        );
    }

    /// The stat-walk's contract: the **guest** reports its tree and the
    /// **host** applies the ignore set to the answer. A dependency tree the
    /// host has never seen is guest-owned, so the walk never descends it and
    /// nothing under it reaches the reconciliation.
    #[tokio::test]
    async fn the_stat_walk_reports_the_guest_tree_with_the_host_applying_the_rules() {
        let dir = workspace(&[(".gitignore", "node_modules/\n")]);
        let (_, ignores) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        let guest = super::super::guest::fake::FakeGuest::new();
        guest.dir("/src");
        guest.dir("/src/app");
        guest.file("/src/app/main.rs", "guest wrote this", 7);
        guest.dir("/src/node_modules");
        guest.dir("/src/node_modules/pkg");
        guest.file("/src/node_modules/pkg/index.js", "guest-native", 7);

        let walk = guest_walk(&guest, "/src", &ignores, &empty_ledger(), false, NO_CAP)
            .await
            .unwrap();
        let paths: Vec<&String> = walk.tree.keys().collect();
        assert_eq!(paths, vec!["app", "app/main.rs"]);
        assert!(
            walk.tree["app/main.rs"].digest.is_some(),
            "hashed as a suspect"
        );
        assert!(walk.skipped.is_empty(), "{:?}", walk.skipped);
    }

    /// A first sync has no guest tree at all, which is an empty answer rather
    /// than a failure: the seed is what is about to create it.
    #[tokio::test]
    async fn a_stat_walk_against_a_guest_with_no_workspace_yet_is_empty() {
        let dir = workspace(&[]);
        let (_, ignores) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        let guest = super::super::guest::fake::FakeGuest::new();
        let walk = guest_walk(&guest, "/src", &ignores, &empty_ledger(), false, NO_CAP)
            .await
            .unwrap();
        assert!(walk.tree.is_empty());
    }

    /// The reciprocal of the watch running as the agent identity: the walk
    /// sees a superset of what the login can read, so a directory the login
    /// cannot traverse is a **named skip** — never an empty listing, which
    /// would read as the guest having deleted everything under it, and never
    /// a halt, because a build leaving a root-owned artefact in the tree must
    /// not stop a dev machine.
    #[tokio::test]
    async fn a_directory_the_login_cannot_read_is_a_named_skip() {
        let dir = workspace(&[]);
        let (_, ignores) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        let guest = super::super::guest::fake::FakeGuest::new();
        guest.dir("/src");
        guest.dir("/src/root-only");
        guest.file("/src/root-only/secret", "x", 1);
        guest.file("/src/app.rs", "y", 1);
        guest.unreadable("/src/root-only");

        let walk = guest_walk(&guest, "/src", &ignores, &empty_ledger(), false, NO_CAP)
            .await
            .unwrap();
        assert!(walk.tree.contains_key("app.rs"));
        assert!(!walk.tree.contains_key("root-only/secret"));
        assert_eq!(walk.skipped.len(), 1);
        assert_eq!(walk.skipped[0].path, "root-only");
        assert!(
            walk.skipped[0].why.contains("cannot read"),
            "{:?}",
            walk.skipped[0]
        );
    }

    #[tokio::test]
    async fn a_channel_error_during_readdir_fails_the_guest_walk() {
        let dir = workspace(&[]);
        let (_, ignores) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        let guest = super::super::guest::fake::FakeGuest::new();
        guest.dir("/src");
        guest.dir("/src/lib");
        guest.disconnect_on_readdir("/src/lib");

        let error = guest_walk(&guest, "/src", &ignores, &empty_ledger(), true, NO_CAP)
            .await
            .expect_err("a dropped session must fail the walk");
        assert!(format!("{error:#}").contains("file session closed"));
    }

    /// The size guard is symmetric. A guest file over the cap is never hashed
    /// here either: the refusal happens before the transfer, and hashing it
    /// first spends the same time the guard exists to save.
    #[tokio::test]
    async fn a_guest_file_over_the_cap_is_never_hashed() {
        let dir = workspace(&[]);
        let (_, ignores) = host_scan(dir.path(), &empty_ledger(), NO_CAP).unwrap();
        let guest = super::super::guest::fake::FakeGuest::new();
        guest.dir("/src");
        guest.file("/src/big.vhdx", "0123456789", 1);
        guest.file("/src/small.rs", "x", 1);

        let walk = guest_walk(&guest, "/src", &ignores, &empty_ledger(), false, 4)
            .await
            .unwrap();
        assert!(walk.tree["big.vhdx"].oversize);
        assert!(walk.tree["big.vhdx"].digest.is_none());
        assert!(walk.tree["small.rs"].digest.is_some());
    }

    #[test]
    fn guest_paths_join_with_a_forward_slash_whatever_the_root() {
        assert_eq!(join_guest("/src", "a/b.rs"), "/src/a/b.rs");
        assert_eq!(join_guest("/src/", "a"), "/src/a");
        assert_eq!(join_guest("C:\\src", "a/b.rs"), "C:\\src/a/b.rs");
        assert_eq!(join_guest("/src", ""), "/src");
    }
}
