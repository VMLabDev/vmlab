//! Executing a reconciliation against both sides (PRD §19.6).
//!
//! Two invariants this module exists to hold, in this order:
//!
//! 1. **Every apply is temp-name-then-rename, with the temp in the same
//!    directory as its target** — in *both* directions, so the rename is
//!    atomic rather than a cross-volume copy, and on Windows it inherits the
//!    case-sensitivity flag set at `mkdir`. The temp name is in the ignore
//!    floor, so it never becomes a sync object itself. Guest→host it is
//!    load-bearing for a second reason: the target is the canonical copy, and
//!    a torn half-written file there is the one loss nothing re-derives.
//! 2. **The ledger records agreement only after the rename**, never after the
//!    last write. Otherwise a crash between the two leaves the ledger claiming
//!    agreement on a file that was never placed, the next pass concludes
//!    "unchanged", and the divergence is permanent and silent.
//!
//! The asymmetry between the two failure directions is the whole design. A
//! ledger that has *not yet* recorded an agreement costs a digest comparison
//! on the next pass, which then adopts the two matching sides for free. A
//! ledger that recorded one too early costs the developer their work. So the
//! entry is written after the rename lands and never before, and a pass that
//! dies part-way is re-derived rather than trusted.
//!
//! **Resume is re-transfer, not offset-resume**: a dropped channel leaves a
//! temp file nobody will finish, the target untouched, and the ledger silent —
//! and the next pass starts the whole file again, because the source may have
//! changed while the channel was down and there is no cheap way to know which
//! prefix is still valid.
//!
//! **Host→guest deletes are unguarded** (the guard on mass deletion is
//! guest→host's, where the copy being replicated over is the canonical one):
//! a `git checkout` removing 400 files just removes them.
//!
//! What the two directions do *not* share is where the receiving side's own
//! `(size, mtime)` comes from: each is read back from the side that took the
//! rename, because a side's record is only ever compared against itself.
//!
//! Both are equally **idempotent** — an already-absent removal and an
//! already-present directory are the state the action asked for, so both are
//! successes. Guest-side that rule lives one layer down, in the file session
//! itself; host-side it is spelled out here, because `std::fs` has no opinion.

use std::path::PathBuf;

use super::guest::GuestFs;
use super::ignore::TEMP_PREFIX;
use super::ledger::{Agreed, Keeper, Kind, Ledger, Side};
use super::plan::{Action, Direction, Plan, State};
use super::scan::{join_guest, mtime_ns};
use crate::labd::vm_agent::{ErrorCode, FileOpsError, LinkKind};

/// Where a workspace's two copies live, and how the guest wants them made.
pub struct Target {
    /// The canonical host directory.
    pub host_root: PathBuf,
    /// Where the working copy lands in the guest.
    pub guest_root: String,
    /// Create directories case-sensitive (§19.6). NTFS accepts the flag only
    /// while a directory is empty, which the syncer's always is, so it rides
    /// every `mkdir` — **per directory, never by inheritance**, because
    /// Microsoft's own documentation contradicts itself on whether
    /// inheritance holds and setting it each time costs nothing.
    pub case_sensitive_dirs: bool,
}

/// Keep the resolved parent alive across async transfers and renames. The
/// proc-fd path addresses that directory, not a re-traversal of guest names.
struct HostPath {
    _parent: rustix::fd::OwnedFd,
    path: PathBuf,
}

fn host_path(root: &std::path::Path, rel: &str) -> anyhow::Result<HostPath> {
    use rustix::fs::{Mode, OFlags, ResolveFlags, open, openat2};
    use std::os::fd::AsRawFd;

    super::ignore::validate_relative_path(rel, false)?;
    let rel = std::path::Path::new(rel);
    let root = open(
        root,
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let parent = openat2(
        &root,
        rel.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(std::path::Path::new(".")),
        OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
        ResolveFlags::BENEATH | ResolveFlags::NO_SYMLINKS,
    )?;
    let path = PathBuf::from(format!("/proc/self/fd/{}", parent.as_raw_fd())).join(
        rel.file_name()
            .ok_or_else(|| anyhow::anyhow!("empty apply path"))?,
    );
    Ok(HostPath {
        _parent: parent,
        path,
    })
}

/// One thing that did not land, named. Never a halt on its own: the rest of
/// the pass still runs, and the path is simply not agreed, so the next pass
/// tries it again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub path: String,
    pub why: String,
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.path, self.why)
    }
}

/// What happened to one side's copy.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub placed: usize,
    pub removed: usize,
}

impl Counts {
    fn quiet(&self) -> bool {
        self.placed == 0 && self.removed == 0
    }
}

/// What one pass actually did. Counted per direction, because "the workspace
/// moved 400 files" says nothing about which copy just changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Applied {
    pub to_guest: Counts,
    pub to_host: Counts,
    /// Paths adopted as agreed without a transfer, because both sides already
    /// held the same content.
    pub adopted: usize,
    /// Directories one side dropped that the other still holds its own
    /// content in — left standing, named, and out of the ledger.
    pub left_standing: Vec<String>,
    /// Symlinks that were attempted and did not take (§19.6, §19.4). Held
    /// apart from [`failures`](Applied::failures) because the remedy is not
    /// the same: a symlink-capable image is a documented precondition, and
    /// naming the link is how vmlab declines to work around it silently.
    pub symlinks_refused: Vec<Failure>,
    /// Directories that had to be created without the case-sensitivity flag
    /// because the guest would not take it. The declaration said the flag was
    /// available and the guest disagreed, so the workspace is degraded from
    /// here on and collisions become refusals.
    pub case_insensitive_dirs: Vec<Failure>,
    pub failures: Vec<Failure>,
}

impl Applied {
    /// Whether anything at all moved, in either direction.
    pub fn moved(&self) -> bool {
        !self.to_guest.quiet() || !self.to_host.quiet() || self.adopted > 0
    }

    /// The tally the actions going this way land in.
    fn counts(&mut self, direction: Direction) -> &mut Counts {
        match direction {
            Direction::ToGuest => &mut self.to_guest,
            Direction::ToHost => &mut self.to_host,
        }
    }
}

/// Carry out `plan` against both sides, updating `ledger` as each apply lands.
///
/// The ledger is mutated in place and left to the caller to persist; every
/// entry in it by the time this returns is one whose rename completed. A pass
/// that dies before the caller saves loses agreements rather than inventing
/// them, and the next pass re-derives them by digest — which costs a hash and
/// no transfer.
pub async fn apply(
    guest: &dyn GuestFs,
    target: &Target,
    plan: &Plan,
    ledger: &mut Ledger,
) -> Applied {
    let mut done = Applied::default();
    let mut expected = plan.expected.clone();

    // The workspace root is already there, made with the flag by
    // [`prepare_root`](super::windows::prepare_root) before the plan this is
    // carrying out was computed — because whether the flag takes is one of
    // that plan's inputs.

    // Adoptions are not applies: both sides already hold the same content, so
    // the agreement is all there is to record.
    for (path, agreed) in &plan.adopt {
        let checked = async {
            for (direction, side) in [
                (Direction::ToHost, agreed.host),
                (Direction::ToGuest, agreed.guest),
            ] {
                verify_copy(
                    guest,
                    target,
                    path,
                    direction,
                    Some(&State {
                        kind: agreed.kind,
                        size: side.size,
                        mtime_ns: side.mtime_ns,
                        digest: Some(agreed.digest.clone()),
                        target: None,
                        oversize: false,
                    }),
                )
                .await?;
            }
            anyhow::Ok(())
        }
        .await;
        if let Err(e) = checked {
            done.failures.push(Failure {
                path: path.clone(),
                why: format!("{e:#}"),
            });
            continue;
        }
        ledger.agree(path, agreed.clone());
        done.adopted += 1;
    }
    for path in &plan.forget {
        ledger.forget(path);
    }

    for action in &plan.actions {
        let path = action.path();
        let direction = action.direction();
        let Some(before) = expected.get(path) else {
            done.failures.push(Failure {
                path: path.into(),
                why: "the action has no destination precondition".into(),
            });
            continue;
        };
        // Only a successful directory removal clears the precondition.
        // Exchanging a directory left standing would hide its ignored children.
        if matches!(action, Action::PutFile { .. } | Action::PutSymlink { .. })
            && before.as_ref().is_some_and(|old| old.kind == Kind::Dir)
        {
            done.failures.push(Failure {
                path: path.into(),
                why: "cannot replace a directory that is still present".into(),
            });
            continue;
        }
        if let Err(e) = verify_copy(guest, target, path, direction, before.as_ref()).await {
            done.failures.push(Failure {
                path: path.into(),
                why: format!("{e:#}"),
            });
            continue;
        }
        let landed = match direction {
            Direction::ToGuest => {
                into_guest(
                    guest,
                    target,
                    action,
                    before.as_ref(),
                    &mut done.case_insensitive_dirs,
                )
                .await
            }
            Direction::ToHost => onto_host(guest, target, action, before.as_ref()).await,
        };
        match landed {
            Ok(Landed::Removed) => {
                expected.insert(path.into(), None);
                ledger.forget(path);
                done.counts(direction).removed += 1;
            }
            // The other side still holds content of its own in there — a
            // guest-owned `node_modules` under a directory the host just
            // dropped, or a host-side `target/` under one the guest did.
            // Neither direction touches guest-owned paths, so the directory
            // stays and the *agreement* about it goes: a removal that can
            // never succeed must not be retried on every pass for the life of
            // the machine. The ledger keeps which side still holds it, so the
            // next pass does not read it as created there and make it again
            // on the side that deleted it.
            Ok(Landed::LeftStanding) => {
                let keeper = match direction {
                    Direction::ToGuest => Keeper::Guest,
                    Direction::ToHost => Keeper::Host,
                };
                ledger.leave_standing(path, keeper);
                done.left_standing.push(path.to_string());
            }
            Ok(Landed::Placed { kind, digest, side }) => {
                // Only now, with the rename behind us: what the *receiving*
                // side reports for its own copy is what the ledger records
                // for that side, because a side's record is only ever
                // compared against itself.
                match verified_receiving_side(guest, target, path, direction, kind, &digest).await {
                    Ok(other) => {
                        let (host, guest_side) = if direction.source_is_host() {
                            (side, other)
                        } else {
                            (other, side)
                        };
                        ledger.agree(
                            path,
                            Agreed {
                                kind,
                                digest,
                                host,
                                guest: guest_side,
                            },
                        );
                        done.counts(direction).placed += 1;
                    }
                    // Placed but unverifiable: leaving the agreement out is
                    // the safe direction — the next pass hashes both sides
                    // and adopts them if they match.
                    Err(e) => {
                        ledger.forget(path);
                        done.failures.push(Failure {
                            path: path.to_string(),
                            why: format!("{e:#}"),
                        });
                    }
                }
            }
            // A symlink the *guest* would not create is the one failure with
            // its own name: §19.4 makes a symlink-capable image a
            // precondition, and vmlab warns rather than working around it.
            // Only that way round — a link the host refuses is an ordinary
            // host-side failure, and no image precondition is at stake.
            // Everything else about it is ordinary too: nothing is agreed, so
            // the next pass tries again.
            Err(e) if refused_symlink(action) => done.symlinks_refused.push(Failure {
                path: path.to_string(),
                why: format!(
                    "the guest would not create this symlink, which a dev-capable image must be \
                     able to do (§19.4): {e:#}"
                ),
            }),
            Err(e) => done.failures.push(Failure {
                path: path.to_string(),
                why: format!("{e:#}"),
            }),
        }
    }
    done
}

/// Whether a failed action was a link this guest was asked to create.
fn refused_symlink(action: &Action) -> bool {
    matches!(action, Action::PutSymlink { direction, .. } if direction.source_is_host())
}

/// Create one directory, asking for the case-sensitivity flag where the
/// machine has been found to take it (§19.6).
///
/// The machine-wide answer is settled before the plan is even computed, so
/// this is the odd directory that disagrees with it. Where the flag was asked
/// for and refused, the directory is created **without** it and said out loud:
/// failing the whole workspace over the flag would be worse than the collision
/// it guards against, and a second attempt that finds the directory already
/// there is success, so the fallback lands whether the first attempt got as
/// far as creating it or not.
async fn make_dir(
    guest: &dyn GuestFs,
    target: &Target,
    guest_path: &str,
    degraded: &mut Vec<Failure>,
) -> anyhow::Result<()> {
    match guest.mkdir(guest_path, target.case_sensitive_dirs).await {
        Ok(()) => Ok(()),
        Err(refused) if !target.case_sensitive_dirs => Err(refused),
        Err(refused) => {
            guest.mkdir(guest_path, false).await.map_err(|_| refused)?;
            degraded.push(Failure {
                path: guest_path.to_string(),
                why: "this guest would not make the directory case-sensitive, so two host paths \
                      differing only in case cannot both land in it and are refused by name"
                    .into(),
            });
            Ok(())
        }
    }
}

/// What one action did to the side it was carried to.
enum Landed {
    Removed,
    /// The directory could not go: the other side owns content in it.
    LeftStanding,
    Placed {
        kind: Kind,
        digest: String,
        /// The **moving** side's own `(size, mtime)`.
        side: Side,
    },
}

/// Carry a host change into the guest's working copy.
///
/// `degraded` collects the directories this guest would not take §19.6's
/// case-sensitivity flag on, where the machine-wide probe said it would: the
/// tree still lands, and the workspace is degraded from there on.
async fn into_guest(
    guest: &dyn GuestFs,
    target: &Target,
    action: &Action,
    expected: Option<&State>,
    degraded: &mut Vec<Failure>,
) -> anyhow::Result<Landed> {
    let path = action.path();
    let guest_path = join_guest(&target.guest_root, path);
    match action {
        Action::Remove { kind, .. } => {
            let removed = match kind {
                Kind::Dir => guest.rmdir(&guest_path).await,
                _ => guest.remove(&guest_path).await,
            };
            match removed {
                Ok(()) => Ok(Landed::Removed),
                Err(e) if is_not_empty(&e) => Ok(Landed::LeftStanding),
                Err(e) => Err(e),
            }
        }
        // A directory needs no temp: creating one destroys nothing, and on
        // NTFS the case-sensitivity flag can only be set on the directory
        // that will actually hold the tree.
        Action::MakeDir { side, .. } => {
            make_dir(guest, target, &guest_path, degraded)
                .await
                .map(|()| Landed::Placed {
                    kind: Kind::Dir,
                    digest: String::new(),
                    side: *side,
                })
        }
        Action::PutFile { side, digest, .. } => {
            place_in_guest(guest, target, action, &guest_path, Placing::File, expected)
                .await
                .map(|()| Landed::Placed {
                    kind: Kind::File,
                    digest: digest.clone(),
                    side: *side,
                })
        }
        Action::PutSymlink {
            target: link_target,
            side,
            digest,
            dir_link,
            ..
        } => place_in_guest(
            guest,
            target,
            action,
            &guest_path,
            Placing::Symlink(link_target, *dir_link),
            expected,
        )
        .await
        .map(|()| Landed::Placed {
            kind: Kind::Symlink,
            digest: digest.clone(),
            side: *side,
        }),
    }
}

/// Carry a guest change onto the canonical copy. Plain host filesystem work,
/// under the same discipline: temp beside the target, then rename.
async fn onto_host(
    guest: &dyn GuestFs,
    target: &Target,
    action: &Action,
    expected: Option<&State>,
) -> anyhow::Result<Landed> {
    let path = action.path();
    let resolved = host_path(&target.host_root, path)?;
    let host_path = resolved.path.clone();
    match action {
        Action::Remove { kind, .. } => {
            let removed = match kind {
                Kind::Dir => std::fs::remove_dir(&host_path),
                _ => std::fs::remove_file(&host_path),
            };
            match removed {
                Ok(()) => Ok(Landed::Removed),
                // Already gone is the state the action asked for.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Landed::Removed),
                Err(e) if host_not_empty(&e) => Ok(Landed::LeftStanding),
                Err(e) => Err(anyhow::Error::new(e).context(format!("removing {path}"))),
            }
        }
        // A directory needs no temp here either: creating one destroys
        // nothing, and one that is already there is the state the action
        // asked for.
        Action::MakeDir { side, .. } => {
            let placed = Landed::Placed {
                kind: Kind::Dir,
                digest: String::new(),
                side: *side,
            };
            match std::fs::create_dir(&host_path) {
                Ok(()) => Ok(placed),
                Err(_) if std::fs::symlink_metadata(&host_path).is_ok_and(|m| m.is_dir()) => {
                    Ok(placed)
                }
                Err(e) => Err(anyhow::Error::new(e).context(format!("creating {path}"))),
            }
        }
        Action::PutFile { side, digest, .. } => {
            place_on_host(&host_path, expected, Kind::File, digest, |temp| {
                let temp = temp.to_path_buf();
                let remote = join_guest(&target.guest_root, path);
                async move {
                    guest.pull(&remote, &temp).await?;
                    verify_host_contents(&temp, Kind::File, digest)?;
                    verify_copy(guest, target, path, Direction::ToHost, expected).await
                }
            })
            .await
            .map(|()| Landed::Placed {
                kind: Kind::File,
                digest: digest.clone(),
                side: *side,
            })
        }
        Action::PutSymlink {
            target: link_target,
            side,
            digest,
            ..
        } => place_on_host(&host_path, expected, Kind::Symlink, digest, |temp| {
            let temp = temp.to_path_buf();
            async move {
                // Verbatim, and never followed. A guest-side link to
                // `C:\Users\dev` lands host-side as that string and dangles,
                // which is correct: vmlab moves what it is told to move and
                // translates nothing.
                std::os::unix::fs::symlink(link_target, &temp).map_err(|e| {
                    anyhow::Error::new(e).context(format!("linking {}", temp.display()))
                })?;
                verify_copy(guest, target, path, Direction::ToHost, expected).await
            }
        })
        .await
        .map(|()| Landed::Placed {
            kind: Kind::Symlink,
            digest: digest.clone(),
            side: *side,
        }),
    }
}

/// The size of a guest symlink: the length of its target string.
///
/// Never the size the guest's `lstat` reports. The scan gives a link the
/// length of its target ([`super::scan`]'s `resolve`), and a guest need not
/// agree: a symlink on NTFS reports 0. Comparing the two made every change
/// and removal of a synced link fail (review labd-sync-2 F20).
async fn guest_link_size(guest: &dyn GuestFs, guest_path: &str) -> anyhow::Result<u64> {
    Ok(guest.readlink(guest_path).await?.len() as u64)
}

/// The receiving side's own `(size, mtime)`, read back after the rename.
/// A guest symlink's size is [`guest_link_size`].
async fn receiving_side(
    guest: &dyn GuestFs,
    target: &Target,
    path: &str,
    direction: Direction,
    kind: Kind,
) -> anyhow::Result<Side> {
    match direction {
        Direction::ToGuest => {
            let guest_path = join_guest(&target.guest_root, path);
            match guest.lstat(&guest_path).await {
                Ok(Some(attrs)) if kind == Kind::Symlink && Kind::of(attrs.kind) == Some(kind) => {
                    let size = guest_link_size(guest, &guest_path).await?;
                    Ok(Side::new(size, attrs.mtime_ns))
                }
                Ok(Some(attrs)) => Ok(Side::new(attrs.size, attrs.mtime_ns)),
                Ok(None) => Err(anyhow::anyhow!(
                    "the guest reports nothing there after the rename"
                )),
                Err(e) => Err(e.context("placed, but the guest could not be re-read")),
            }
        }
        Direction::ToHost => {
            let resolved = host_path(&target.host_root, path)?;
            let host_path = resolved.path.clone();
            let meta = std::fs::symlink_metadata(&host_path).map_err(|e| {
                anyhow::Error::new(e).context(
                    "placed, but the host copy could not \
                                                            be re-read",
                )
            })?;
            Ok(Side::new(
                host_size(&meta, &host_path, kind),
                mtime_ns(&meta),
            ))
        }
    }
}

/// Check the planned state both before publication and on the entry
/// actually displaced by an exchange.
async fn verify_copy(
    guest: &dyn GuestFs,
    target: &Target,
    path: &str,
    direction: Direction,
    expected: Option<&State>,
) -> anyhow::Result<()> {
    super::ignore::validate_relative_path(path, guest.windows_names())?;
    let resolved = if direction == Direction::ToHost {
        match host_path(&target.host_root, path) {
            Ok(path) => Some(path),
            Err(e)
                if e.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT)
                    && expected.is_none() =>
            {
                return Ok(());
            }
            Err(e) => return Err(e),
        }
    } else {
        None
    };
    let current = match direction {
        Direction::ToGuest => {
            let guest_path = join_guest(&target.guest_root, path);
            match guest.lstat(&guest_path).await? {
                Some(a) => {
                    let kind = Kind::of(a.kind);
                    let size = if kind == Some(Kind::Symlink) {
                        guest_link_size(guest, &guest_path).await?
                    } else {
                        a.size
                    };
                    Some((kind, Side::new(size, a.mtime_ns)))
                }
                None => None,
            }
        }
        Direction::ToHost => match std::fs::symlink_metadata(&resolved.as_ref().unwrap().path) {
            Ok(m) => {
                let kind = if m.is_symlink() {
                    Some(Kind::Symlink)
                } else if m.is_dir() {
                    Some(Kind::Dir)
                } else if m.is_file() {
                    Some(Kind::File)
                } else {
                    None
                };
                let size = kind
                    .map(|k| host_size(&m, &resolved.as_ref().unwrap().path, k))
                    .unwrap_or(m.len());
                Some((kind, Side::new(size, mtime_ns(&m))))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e.into()),
        },
    };
    let Some(expected) = expected else {
        anyhow::ensure!(
            current.is_none(),
            "{path}: destination appeared after scanning; rescan required"
        );
        return Ok(());
    };
    let Some((kind, side)) = current else {
        anyhow::bail!("{path}: destination disappeared after scanning; rescan required");
    };
    anyhow::ensure!(
        kind == Some(expected.kind),
        "{path}: destination kind changed; rescan required"
    );
    if expected.kind == Kind::Dir {
        return Ok(());
    }
    anyhow::ensure!(
        side == expected.side(),
        "{path}: destination changed after scanning; rescan required"
    );
    let digest = expected
        .digest
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("{path}: destination has no verified digest"))?;
    match direction {
        Direction::ToHost => {
            verify_host_contents(&resolved.as_ref().unwrap().path, expected.kind, digest)?
        }
        Direction::ToGuest => {
            let remote = join_guest(&target.guest_root, path);
            let actual = if expected.kind == Kind::Symlink {
                super::scan::digest_of_target(&guest.readlink(&remote).await?)
            } else {
                guest.digest(&remote).await?
            };
            anyhow::ensure!(
                actual == digest,
                "{path}: destination contents changed; rescan required"
            );
        }
    }
    anyhow::ensure!(
        receiving_side(guest, target, path, direction, expected.kind).await? == side,
        "{path}: destination changed while verifying; rescan required"
    );
    Ok(())
}

fn verify_host_contents(path: &std::path::Path, kind: Kind, digest: &str) -> anyhow::Result<()> {
    use sha2::{Digest, Sha256};
    let actual = if kind == Kind::Symlink {
        super::scan::digest_of_target(&std::fs::read_link(path)?.to_string_lossy())
    } else {
        let mut hash = Sha256::new();
        use rustix::fs::{Mode, OFlags, open};
        let file = std::fs::File::from(open(
            path,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )?);
        anyhow::ensure!(file.metadata()?.is_file(), "expected a regular file");
        crate::hashing::feed(file, &mut hash)?;
        hex::encode(hash.finalize())
    };
    anyhow::ensure!(
        actual == digest,
        "{}: contents changed since planning; rescan required",
        path.display()
    );
    Ok(())
}

async fn verified_receiving_side(
    guest: &dyn GuestFs,
    target: &Target,
    path: &str,
    direction: Direction,
    kind: Kind,
    digest: &str,
) -> anyhow::Result<Side> {
    let side = receiving_side(guest, target, path, direction, kind).await?;
    verify_copy(
        guest,
        target,
        path,
        direction,
        Some(&State {
            kind,
            size: side.size,
            mtime_ns: side.mtime_ns,
            digest: Some(digest.into()),
            target: None,
            oversize: false,
        }),
    )
    .await?;
    Ok(side)
}

/// What the host scan will report as this path's size next pass — the link
/// *target's* length for a symlink, because a link's target string is its
/// content and the two records have to be the same shape.
fn host_size(meta: &std::fs::Metadata, path: &std::path::Path, kind: Kind) -> u64 {
    match kind {
        Kind::Symlink => std::fs::read_link(path)
            .map(|t| t.to_string_lossy().len() as u64)
            .unwrap_or(0),
        _ => meta.len(),
    }
}

/// What is being written into place.
enum Placing<'a> {
    File,
    /// The target string, and whether Windows needs a directory link for it —
    /// decided by the plan from the host tree, never by following the link.
    Symlink(&'a str, bool),
}

/// Write it under a temp name in the guest's own directory, then rename it
/// over. The failure path removes the temp: a half-written scratch file left
/// in the tree is litter the developer would have to explain.
async fn place_in_guest(
    guest: &dyn GuestFs,
    target: &Target,
    action: &Action,
    guest_path: &str,
    what: Placing<'_>,
    expected: Option<&State>,
) -> anyhow::Result<()> {
    let rel = action.path();
    let mut scratch = temp_beside(rel, guest.windows_names());
    if expected.is_some() {
        // After an interrupted exchange this name may hold a user's edit.
        scratch.push_str(&format!(".{:032x}", rand::random::<u128>()));
    }
    let temp = if expected.is_some() {
        join_guest(&target.guest_root, &scratch)
    } else {
        let temp = temp_beside(guest_path, guest.windows_names());
        let _ = guest.remove(&temp).await;
        temp
    };
    let written = match what {
        Placing::File => {
            let source = host_path(&target.host_root, rel)?;
            use rustix::fs::{Mode, OFlags, open};
            use std::os::fd::AsRawFd;
            let file = open(
                &source.path,
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?;
            guest
                .push(
                    &PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd())),
                    &temp,
                )
                .await
        }
        // Windows picks a different object for a file link and a directory
        // link at creation and cannot infer which from a target that is not
        // there yet. The plan decided it from the host tree it already holds,
        // without ever following the link. On a Linux guest the kind is
        // ignored outright.
        Placing::Symlink(link, dir) => {
            let kind = if dir { LinkKind::Dir } else { LinkKind::File };
            guest.symlink(link, &temp, kind).await
        }
    };
    if let Err(e) = written {
        let _ = guest.remove(&temp).await;
        return Err(e);
    }
    let checked = async {
        if let Action::PutFile { digest, .. } = action {
            anyhow::ensure!(
                guest.digest(&temp).await? == *digest,
                "{rel}: source changed during transfer; rescan required"
            );
        }
        verify_copy(guest, target, rel, Direction::ToGuest, expected).await
    }
    .await;
    if let Err(e) = checked {
        let _ = guest.remove(&temp).await;
        return Err(e);
    }
    let Some(old) = expected else {
        if let Err(e) = guest.install(&temp, guest_path, false).await {
            let _ = guest.remove(&temp).await;
            return Err(e);
        }
        return Ok(());
    };
    // An RPC error can mean a lost reply. Never blindly unlink the temp
    // once an exchange has been issued.
    guest.install(&temp, guest_path, true).await?;
    if let Err(e) = verify_copy(guest, target, &scratch, Direction::ToGuest, Some(old)).await {
        let (kind, digest) = match action {
            Action::PutFile { digest, .. } => (Kind::File, digest),
            Action::PutSymlink { digest, .. } => (Kind::Symlink, digest),
            _ => unreachable!(),
        };
        // Check both sides of rollback too. A second save must survive
        // even if it lands while we are restoring the first one.
        let restore = async {
            verified_receiving_side(guest, target, rel, Direction::ToGuest, kind, digest).await?;
            guest.install(&temp, guest_path, true).await?;
            verified_receiving_side(guest, target, &scratch, Direction::ToGuest, kind, digest).await
        };
        if let Err(restore) = restore.await {
            anyhow::bail!("{e:#}, recovery entry at {temp}: {restore:#}");
        }
        let _ = guest.remove(&temp).await;
        return Err(e);
    }
    guest.remove(&temp).await
}

/// The same discipline against the canonical copy: `write` fills a temp beside
/// the target, and only a completed one is renamed over it.
///
/// This is the direction where it matters most. The target here is the copy
/// that survives `destroy`, so a reader catching it half-written — a host-side
/// `cargo build`, a `git status`, the developer's own editor — is reading the
/// one copy nothing re-derives.
async fn place_on_host<F, Fut>(
    host_path: &std::path::Path,
    expected: Option<&State>,
    kind: Kind,
    digest: &str,
    write: F,
) -> anyhow::Result<()>
where
    F: FnOnce(&std::path::Path) -> Fut,
    Fut: std::future::Future<Output = anyhow::Result<()>>,
{
    let dir = host_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."));
    let reservation = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .tempfile_in(dir)?;
    let mut temp = reservation.into_temp_path();
    // Reserve a unique name before handing it to file or symlink creation.
    std::fs::remove_file(&temp)?;
    write(&temp).await?;
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    let Some(old) = expected else {
        renameat_with(CWD, &*temp, CWD, host_path, RenameFlags::NOREPLACE)?;
        return Ok(());
    };
    let exchange =
        |path: &std::path::Path| renameat_with(CWD, path, CWD, host_path, RenameFlags::EXCHANGE);
    exchange(&temp)?;
    temp.disable_cleanup(true);
    let checked = (|| {
        let meta = std::fs::symlink_metadata(&temp)?;
        anyhow::ensure!(
            Side::new(host_size(&meta, &temp, old.kind), mtime_ns(&meta)) == old.side(),
            "destination changed during rename"
        );
        verify_host_contents(&temp, old.kind, old.digest.as_deref().unwrap_or_default())
    })();
    if let Err(e) = checked {
        let restore = (|| {
            verify_host_contents(host_path, kind, digest)?;
            exchange(&temp)?;
            verify_host_contents(&temp, kind, digest)
        })();
        if let Err(restore) = restore {
            let name = temp.file_name().unwrap_or_default().to_string_lossy();
            anyhow::bail!("{e:#}, recovery entry beside target at {name}: {restore:#}");
        }
        temp.disable_cleanup(false);
        return Err(e);
    }
    std::fs::remove_file(&temp)?;
    Ok(())
}

/// A stable temp name for creates. Exchanges append a unique suffix so
/// a retry cannot reclaim an unverified displaced entry.
fn temp_beside(guest_path: &str, windows: bool) -> String {
    use sha2::{Digest, Sha256};
    let tag = hex::encode(&Sha256::digest(guest_path.as_bytes())[..8]);
    match guest_path.rfind(|c| c == '/' || (windows && c == '\\')) {
        Some(cut) => format!("{}{TEMP_PREFIX}{tag}", &guest_path[..cut + 1]),
        None => format!("{TEMP_PREFIX}{tag}"),
    }
}

/// The guest still holds something of its own in there.
fn is_not_empty(e: &anyhow::Error) -> bool {
    e.downcast_ref::<FileOpsError>()
        .is_some_and(|e| e.code == ErrorCode::NotEmpty)
}

/// The same, host-side: a directory the guest dropped that still holds a
/// guest-owned `target/` the syncer has never touched.
fn host_not_empty(e: &std::io::Error) -> bool {
    e.kind() == std::io::ErrorKind::DirectoryNotEmpty
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_paths_are_beneath_and_do_not_follow_symlink_parents() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("escape")).unwrap();
        for rel in [
            "",
            ".",
            "..",
            "../escape",
            "/absolute",
            "a/../b",
            "a\0b",
            "escape/file",
        ] {
            assert!(host_path(root.path(), rel).is_err(), "{rel:?}");
        }
        std::fs::create_dir(root.path().join("safe")).unwrap();
        let pinned = host_path(root.path(), "safe/file").unwrap();
        std::fs::rename(root.path().join("safe"), root.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join("safe")).unwrap();
        std::fs::write(&pinned.path, "inside").unwrap();
        assert!(!outside.path().join("file").exists());
        assert_eq!(
            std::fs::read_to_string(root.path().join("moved/file")).unwrap(),
            "inside"
        );
    }
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::Path;

    use super::super::guest::fake::{FakeGuest, Node};
    use super::super::plan::{Inputs, State, reconcile};
    use super::super::scan::host_scan;

    const CAP: u64 = 1 << 30;

    fn workspace(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, body) in files {
            let file = dir.path().join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, body).unwrap();
        }
        dir
    }

    fn target(root: &Path) -> Target {
        Target {
            host_root: root.to_path_buf(),
            guest_root: "/src".into(),
            case_sensitive_dirs: false,
        }
    }

    /// The same guest, told apart by the flag the syncer asks for.
    fn case_sensitive_target(root: &Path) -> Target {
        Target {
            case_sensitive_dirs: true,
            ..target(root)
        }
    }

    /// One whole pass: scan the host, probe the guest, reconcile, apply.
    async fn pass(root: &Path, guest: &FakeGuest, ledger: &mut Ledger) -> Applied {
        run_pass(root, guest, ledger, target(root), false, false, &[]).await
    }

    /// The same, with `dirty` standing in for what the guest's own watcher
    /// drained — the only way a path the host has never heard of enters a
    /// pass at all.
    async fn pass_with(
        root: &Path,
        guest: &FakeGuest,
        ledger: &mut Ledger,
        dirty: &[&str],
    ) -> Applied {
        run_pass(root, guest, ledger, target(root), false, false, dirty).await
    }

    /// The same, against a guest with §19.6's Windows semantics: the flag the
    /// syncer asks for at every `mkdir`, and whether this guest folds case.
    async fn pass_onto(
        root: &Path,
        guest: &FakeGuest,
        ledger: &mut Ledger,
        target: Target,
        case_folding: bool,
    ) -> Applied {
        run_pass(root, guest, ledger, target, case_folding, false, &[]).await
    }

    async fn run_pass(
        root: &Path,
        guest: &FakeGuest,
        ledger: &mut Ledger,
        mut target: Target,
        case_folding: bool,
        unwitnessed: bool,
        dirty: &[&str],
    ) -> Applied {
        // As the syncer does: the root, and what the guest will really take,
        // before the plan that depends on it.
        target.case_sensitive_dirs = super::super::windows::prepare_root(
            guest,
            &target.guest_root,
            target.case_sensitive_dirs,
        )
        .await
        .unwrap();
        let (scan, ignores) = host_scan(root, ledger, CAP).unwrap();
        let paths: BTreeSet<String> = scan
            .tree
            .keys()
            .chain(ledger.entries.keys())
            .chain(ledger.left_standing.keys())
            .cloned()
            .chain(dirty.iter().map(|p| (*p).to_string()))
            .collect();
        let probe = super::super::scan::probe_guest(guest, "/src", &paths, ledger, CAP).await;
        let undecided: BTreeSet<String> = scan
            .skipped
            .iter()
            .chain(probe.skipped.iter())
            .map(|s| s.path.clone())
            .collect();
        let guest_owned: BTreeSet<String> = ledger
            .entries
            .keys()
            .filter(|path| ignores.verdict(path, false).is_guest_owned())
            .cloned()
            .collect();
        let plan = reconcile(&Inputs {
            host: &scan.tree,
            guest: &probe.tree,
            ledger,
            undecided: &undecided,
            guest_owned: &guest_owned,
            resolved: &BTreeMap::new(),
            deleting: crate::labd::workspace::plan::Deleting::default(),
            max_file_bytes: CAP,
            case_folding,
            unwitnessed,
        });
        apply(guest, &target, &plan, ledger).await
    }

    /// The first pass of a syncer that has just come back: the guest was read
    /// with nothing having watched it in the meantime.
    async fn pass_after_a_break(root: &Path, guest: &FakeGuest, ledger: &mut Ledger) -> Applied {
        run_pass(root, guest, ledger, target(root), false, true, &[]).await
    }

    fn ledger_for(root: &Path) -> Ledger {
        Ledger::new(root, "/src")
    }

    #[tokio::test]
    async fn destination_edits_during_transfer_survive_in_both_directions() {
        for to_host in [true, false] {
            let dir = workspace(&[("a.txt", "original")]);
            let guest = FakeGuest::new();
            let mut ledger = ledger_for(dir.path());
            pass(dir.path(), &guest, &mut ledger).await;
            if to_host {
                guest.file("/src/a.txt", "guest edit", 20);
                guest.edit_host_on_pull(dir.path().join("a.txt"), "host edit");
            } else {
                std::fs::write(dir.path().join("a.txt"), "host edit").unwrap();
                guest.edit_guest_on_push("/src/a.txt", "guest edit");
            }
            let done = pass(dir.path(), &guest, &mut ledger).await;
            assert_eq!(
                std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
                "host edit"
            );
            assert_eq!(guest.text("/src/a.txt").as_deref(), Some("guest edit"));
            assert_eq!(done.failures.len(), 1, "{done:?}");
            let next = pass(dir.path(), &guest, &mut ledger).await;
            assert_eq!(next.to_guest.placed + next.to_host.placed, 0);
        }
    }

    #[tokio::test]
    async fn guest_save_at_install_survives_creation_and_replacement() {
        for replace in [false, true] {
            let dir = workspace(&[("a.txt", "original")]);
            let guest = FakeGuest::new();
            let mut ledger = ledger_for(dir.path());
            if replace {
                pass(dir.path(), &guest, &mut ledger).await;
            }
            let before = ledger.entries.clone();
            std::fs::write(dir.path().join("a.txt"), "host edit").unwrap();
            guest.edit_before_rename("late guest edit");
            let done = pass(dir.path(), &guest, &mut ledger).await;
            assert_eq!(done.failures.len(), 1, "{done:?}");
            assert_eq!(ledger.entries, before);
            assert_eq!(guest.text("/src/a.txt").as_deref(), Some("late guest edit"));
            assert!(!guest.paths().iter().any(|p| p.contains(TEMP_PREFIX)));
        }
    }

    #[tokio::test]
    async fn host_save_at_exchange_survives_even_with_matching_stat() {
        let dir = workspace(&[("a.txt", "original")]);
        let path = dir.path().join("a.txt");
        let meta = std::fs::metadata(&path).unwrap();
        let old = State {
            kind: Kind::File,
            size: meta.len(),
            mtime_ns: mtime_ns(&meta),
            digest: Some(super::super::scan::digest_of_target("original")),
            target: None,
            oversize: false,
        };
        let digest = super::super::scan::digest_of_target("incoming");
        let result = place_on_host(&path, Some(&old), Kind::File, &digest, |temp| {
            let temp = temp.to_owned();
            let dest = path.clone();
            async move {
                std::fs::write(temp, "incoming")?;
                std::fs::write(&dest, "new edit")?;
                std::fs::File::open(dest)?.set_modified(meta.modified()?)?;
                Ok(())
            }
        })
        .await;
        assert!(result.is_err());
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new edit");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[tokio::test]
    async fn post_rename_edits_are_not_recorded_under_the_transferred_digest() {
        let dir = workspace(&[("a.txt", "host contents")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        guest.edit_after_rename("/src/a.txt", "concurrent guest contents");
        let done = pass(dir.path(), &guest, &mut ledger).await;
        assert!(!ledger.entries.contains_key("a.txt"));
        assert_eq!(done.failures.len(), 1, "{done:?}");
        assert_eq!(
            guest.text("/src/a.txt").as_deref(),
            Some("concurrent guest contents")
        );
    }

    #[tokio::test]
    async fn planned_deletions_refuse_new_destination_edits() {
        for to_host in [true, false] {
            let dir = workspace(&[("a.txt", "original")]);
            let guest = FakeGuest::new();
            let mut ledger = ledger_for(dir.path());
            pass(dir.path(), &guest, &mut ledger).await;
            if to_host {
                guest.unlink("/src/a.txt");
            } else {
                std::fs::remove_file(dir.path().join("a.txt")).unwrap();
            }
            let (host, _) = host_scan(dir.path(), &ledger, CAP).unwrap();
            let paths = BTreeSet::from(["a.txt".to_string()]);
            let probe = super::super::scan::probe_guest(&guest, "/src", &paths, &ledger, CAP).await;
            let plan = reconcile(&Inputs {
                host: &host.tree,
                guest: &probe.tree,
                ledger: &ledger,
                undecided: &BTreeSet::new(),
                guest_owned: &BTreeSet::new(),
                resolved: &BTreeMap::new(),
                deleting: crate::labd::workspace::plan::Deleting::default(),
                max_file_bytes: CAP,
                case_folding: false,
                unwitnessed: false,
            });
            assert!(matches!(plan.actions.as_slice(), [Action::Remove { .. }]));
            if to_host {
                std::fs::write(dir.path().join("a.txt"), "new host edit").unwrap();
            } else {
                guest.file("/src/a.txt", "new guest edit", 40);
            }
            let applied = apply(&guest, &target(dir.path()), &plan, &mut ledger).await;
            assert_eq!(applied.failures.len(), 1);
            if to_host {
                assert_eq!(
                    std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
                    "new host edit"
                );
            } else {
                assert_eq!(guest.text("/src/a.txt").as_deref(), Some("new guest edit"));
            }
        }
    }

    #[tokio::test]
    async fn concurrent_host_transfers_commit_their_own_complete_file() {
        use std::io::Write;
        let dir = workspace(&[]);
        let path = dir.path().join("a.txt");
        let (first_ready, first_wait) = tokio::sync::oneshot::channel();
        let (second_ready, second_wait) = tokio::sync::oneshot::channel();
        let (first_done, done_wait) = tokio::sync::oneshot::channel();
        let first = async {
            let result = place_on_host(&path, None, Kind::File, "", |temp| {
                let temp = temp.to_path_buf();
                async move {
                    std::fs::write(temp, "first complete")?;
                    first_ready.send(()).unwrap();
                    second_wait.await.unwrap();
                    Ok(())
                }
            })
            .await;
            let observed = std::fs::read_to_string(&path).unwrap();
            first_done.send(()).unwrap();
            (result, observed)
        };
        let second = async {
            first_wait.await.unwrap();
            place_on_host(&path, None, Kind::File, "", |temp| {
                let temp = temp.to_path_buf();
                async move {
                    let mut file = std::fs::File::create(temp)?;
                    file.write_all(b"second")?;
                    second_ready.send(()).unwrap();
                    done_wait.await.unwrap();
                    file.write_all(b" complete")?;
                    Ok(())
                }
            })
            .await
        };
        let ((first, observed), second) = tokio::join!(first, second);
        assert!(first.is_ok(), "{first:?}");
        assert_eq!(observed, "first complete");
        assert!(second.is_err(), "{second:?}");
        assert_eq!(std::fs::read_to_string(path).unwrap(), "first complete");
    }

    /// The acceptance case: a declared workspace appears in the guest, whole.
    #[tokio::test]
    async fn linux_colon_and_backslash_names_sync_both_ways() {
        let names = ["a:b", "a\\b", "dir:\\name/file:\\name"];
        let dir = workspace(&names.map(|name| (name, "host")));
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        let done = pass(dir.path(), &guest, &mut ledger).await;
        assert!(done.failures.is_empty(), "{:?}", done.failures);
        for name in names {
            assert_eq!(guest.text(&format!("/src/{name}")).as_deref(), Some("host"));
        }
        let (_, ignores) = host_scan(dir.path(), &ledger, CAP).unwrap();
        let probe = super::super::scan::guest_walk(&guest, "/src", &ignores, &ledger, true, CAP)
            .await
            .unwrap();
        for name in names {
            assert!(probe.tree.contains_key(name), "{name:?}");
            guest.file(&format!("/src/{name}"), "guest", 9_999);
        }
        let done = pass(dir.path(), &guest, &mut ledger).await;
        assert!(done.failures.is_empty(), "{:?}", done.failures);
        assert_eq!(done.to_host.placed, names.len());
        for name in names {
            assert_eq!(
                std::fs::read_to_string(dir.path().join(name)).unwrap(),
                "guest"
            );
        }
    }

    #[tokio::test]
    async fn windows_checks_old_paths_before_probe_and_apply() {
        let dir = workspace(&[]);
        let target = target(dir.path());
        let guest = FakeGuest::new();
        let ledger = ledger_for(dir.path());
        let paths = BTreeSet::from([r"a\b/file".to_owned(), "dir/file:stream".to_owned()]);
        for windows in [false, true] {
            if windows {
                guest.windows();
            }
            let probe = super::super::scan::probe_guest(&guest, "/src", &paths, &ledger, CAP).await;
            assert_eq!(probe.skipped.len(), if windows { 2 } else { 0 });
            for path in &paths {
                let check = verify_copy(&guest, &target, path, Direction::ToGuest, None);
                assert_eq!(check.await.is_err(), windows);
            }
        }
    }

    #[tokio::test]
    async fn the_first_pass_seeds_the_guest() {
        let dir = workspace(&[("src/main.rs", "fn main() {}"), ("README.md", "hi")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        let done = pass(dir.path(), &guest, &mut ledger).await;

        assert_eq!(done.failures, vec![]);
        assert_eq!(
            guest.text("/src/src/main.rs").as_deref(),
            Some("fn main() {}")
        );
        assert_eq!(guest.text("/src/README.md").as_deref(), Some("hi"));
        assert_eq!(guest.get("/src/src"), Some(Node::Dir));
        assert_eq!(done.to_guest.placed, 3);
    }

    /// Every apply lands under a temp name in the target's own directory and
    /// is renamed over. Nothing is ever written to the target itself, so a
    /// reader never sees a half-written file.
    #[tokio::test]
    async fn a_file_is_written_beside_its_target_and_renamed_over() {
        let dir = workspace(&[("a.txt", "hello")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        let writes = guest.writes();
        assert!(
            writes.iter().any(|w| w.starts_with("/src/.vmlab-sync.")),
            "{writes:?}"
        );
        assert!(
            !writes.iter().any(|w| w == "/src/a.txt"),
            "the target was written to directly: {writes:?}"
        );
        assert_eq!(guest.text("/src/a.txt").as_deref(), Some("hello"));
        // And the temp is gone: the rename consumed it.
        assert!(
            !guest.paths().iter().any(|p| p.contains(".vmlab-sync.")),
            "{:?}",
            guest.paths()
        );
    }

    /// The ordering the ledger's whole value rests on. A transfer that fails
    /// leaves nothing agreed, so the next pass tries again rather than
    /// concluding "unchanged" about a file that was never placed.
    #[tokio::test]
    async fn a_failed_transfer_agrees_to_nothing_and_resumes_by_re_transfer() {
        let dir = workspace(&[("a.txt", "hello")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        guest.fail_push(&temp_beside("/src/a.txt", false));

        let first = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(first.to_guest.placed, 0);
        assert_eq!(first.failures.len(), 1);
        assert_eq!(first.failures[0].path, "a.txt");
        assert!(!ledger.entries.contains_key("a.txt"), "nothing was agreed");
        assert!(guest.get("/src/a.txt").is_none());
        assert!(
            !guest.paths().iter().any(|p| p.contains(".vmlab-sync.")),
            "the temp was left behind: {:?}",
            guest.paths()
        );

        // Resume is re-transfer: the whole file again, from the start.
        let second = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(second.failures, vec![]);
        assert_eq!(guest.text("/src/a.txt").as_deref(), Some("hello"));
        assert!(ledger.entries.contains_key("a.txt"));
    }

    /// **An interrupted pass never costs the host a file** (#190). The machine
    /// stops part way through the seed: one transfer fails outright, and one
    /// the guest had already answered for is not there when it comes back —
    /// a guest stopped hard loses what it had not written out. The ledger
    /// still agrees about that path, and reading its absence as a guest-side
    /// delete is what removed a source file from the canonical copy. Both are
    /// copied again, and nothing is removed.
    #[tokio::test]
    async fn an_interrupted_pass_resumes_the_copy_and_deletes_nothing_on_the_host() {
        let dir = workspace(&[
            ("answered.rs", "kept on the host"),
            ("failed.rs", "also kept"),
        ]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        guest.fail_push(&temp_beside("/src/failed.rs", false));

        let first = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(first.to_guest.placed, 1);
        assert_eq!(first.failures.len(), 1, "{:?}", first.failures);
        assert!(ledger.entries.contains_key("answered.rs"));
        assert!(
            ledger.unconfirmed.contains("answered.rs"),
            "a fresh agreement is not yet borne out"
        );
        assert!(!ledger.entries.contains_key("failed.rs"));

        // The machine stops, and comes back without the write it answered for.
        guest.unlink("/src/answered.rs");

        let second = pass_after_a_break(dir.path(), &guest, &mut ledger).await;
        assert_eq!(second.failures, vec![]);
        assert_eq!(second.to_host.removed, 0, "the host copy was deleted");
        assert_eq!(second.to_guest.placed, 2);
        for (path, body) in [
            ("answered.rs", "kept on the host"),
            ("failed.rs", "also kept"),
        ] {
            assert_eq!(
                std::fs::read_to_string(dir.path().join(path)).unwrap(),
                body,
                "{path} did not survive on the host"
            );
            assert_eq!(
                guest.text(&format!("/src/{path}")).as_deref(),
                Some(body),
                "{path} was not copied again"
            );
            assert!(ledger.entries.contains_key(path));
        }
    }

    /// The same absence with the copy that fails **again**: the agreement is
    /// already gone, so the pass after it — an ordinary one, the break long
    /// over — still sees a host file the guest lacks rather than a guest-side
    /// delete.
    #[tokio::test]
    async fn a_lost_copy_that_fails_again_is_still_not_a_delete_on_the_next_pass() {
        let dir = workspace(&[("a.rs", "kept")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;
        guest.unlink("/src/a.rs");
        guest.fail_push(&temp_beside("/src/a.rs", false));

        let broken = pass_after_a_break(dir.path(), &guest, &mut ledger).await;
        assert_eq!(broken.failures.len(), 1, "{:?}", broken.failures);
        assert_eq!(broken.to_host.removed, 0);
        assert!(!ledger.entries.contains_key("a.rs"), "the agreement stood");

        let resumed = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(resumed.to_host.removed, 0);
        assert_eq!(resumed.to_guest.placed, 1);
        assert!(dir.path().join("a.rs").exists());
        assert_eq!(guest.text("/src/a.rs").as_deref(), Some("kept"));
    }

    /// Each side's own size and mtime, recorded from that side. The guest's
    /// come from the guest after the rename; the host's from the host scan.
    #[tokio::test]
    async fn the_ledger_records_each_side_from_that_side() {
        let dir = workspace(&[("a.txt", "hello")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        let agreed = &ledger.entries["a.txt"];
        let host_meta = std::fs::symlink_metadata(dir.path().join("a.txt")).unwrap();
        assert_eq!(agreed.host.size, host_meta.len());
        assert_ne!(agreed.host.mtime_ns, agreed.guest.mtime_ns);
        // The fake guest stamps everything it writes with 9.
        assert_eq!(agreed.guest.mtime_ns, 9);
    }

    /// A settled workspace does nothing at all on the next pass: the
    /// pre-filter vouches for both sides and no digest is even asked for.
    #[tokio::test]
    async fn a_settled_workspace_transfers_nothing_on_the_next_pass() {
        let dir = workspace(&[("a.txt", "hello"), ("src/b.rs", "x")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        let again = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(again, Applied::default());
    }

    /// A host-side edit reaches the guest, and the ledger moves with it.
    #[tokio::test]
    async fn a_host_side_edit_propagates() {
        let dir = workspace(&[("a.txt", "one")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        std::fs::write(dir.path().join("a.txt"), "two").unwrap();
        let done = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(done.to_guest.placed, 1);
        assert_eq!(guest.text("/src/a.txt").as_deref(), Some("two"));
    }

    /// A host-side delete just removes it: the guest copy is the
    /// reconstructible one, so this direction's deletes are unguarded.
    #[tokio::test]
    async fn a_host_side_delete_removes_the_guest_copy_and_the_agreement() {
        let dir = workspace(&[("a.txt", "one"), ("b.txt", "two")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        std::fs::remove_file(dir.path().join("a.txt")).unwrap();
        let done = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(done.to_guest.removed, 1);
        assert!(guest.get("/src/a.txt").is_none());
        assert!(!ledger.entries.contains_key("a.txt"));
        assert!(guest.get("/src/b.txt").is_some());
    }

    /// The rule that keeps a wiped `.vmlab/` from eating a developer's work:
    /// matching digests are adopted for free, and differing ones never get
    /// seeded over.
    #[tokio::test]
    async fn a_wiped_ledger_adopts_what_matches_and_refuses_to_seed_over_what_does_not() {
        let dir = workspace(&[("same.txt", "shared"), ("differs.txt", "host side")]);
        let guest = FakeGuest::new();
        guest.dir("/src");
        guest.file("/src/same.txt", "shared", 4);
        guest.file("/src/differs.txt", "guest side", 4);
        let mut ledger = ledger_for(dir.path());

        let (scan, _) = host_scan(dir.path(), &ledger, CAP).unwrap();
        let paths: BTreeSet<String> = scan.tree.keys().cloned().collect();
        let probe = super::super::scan::probe_guest(&guest, "/src", &paths, &ledger, CAP).await;
        let plan = reconcile(&Inputs {
            host: &scan.tree,
            guest: &probe.tree,
            ledger: &ledger,
            undecided: &BTreeSet::new(),
            guest_owned: &BTreeSet::new(),
            resolved: &BTreeMap::new(),
            deleting: crate::labd::workspace::plan::Deleting::default(),
            max_file_bytes: CAP,
            case_folding: false,
            unwitnessed: false,
        });
        let done = apply(&guest, &target(dir.path()), &plan, &mut ledger).await;

        assert_eq!(done.adopted, 1);
        assert!(ledger.entries.contains_key("same.txt"));
        assert_eq!(
            guest.text("/src/differs.txt").as_deref(),
            Some("guest side"),
            "the guest's copy was overwritten"
        );
        assert_eq!(plan.conflicts.len(), 1);
        assert_eq!(plan.conflicts[0].path, "differs.txt");
    }

    /// A guest-side special file is skipped by name and never enters the
    /// ledger — and it is not mistaken for absence, so nothing is written
    /// over it.
    #[tokio::test]
    async fn a_guest_side_special_file_is_skipped_rather_than_overwritten() {
        let dir = workspace(&[("build.sock", "host thinks this is a file")]);
        let guest = FakeGuest::new();
        guest.put("/src/build.sock", Node::Special, 1);
        let mut ledger = ledger_for(dir.path());

        let done = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(done, Applied::default());
        assert_eq!(guest.get("/src/build.sock"), Some(Node::Special));
        assert!(!ledger.entries.contains_key("build.sock"));
    }

    /// A path the login cannot read is a named skip and nothing more — never
    /// a halt, and never a blind overwrite.
    #[tokio::test]
    async fn an_unreadable_guest_path_is_left_alone() {
        let dir = workspace(&[("a.txt", "host")]);
        let guest = FakeGuest::new();
        guest.file("/src/a.txt", "guest", 1);
        guest.unreadable("/src/a.txt");
        let mut ledger = ledger_for(dir.path());

        let done = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(done, Applied::default());
        assert_eq!(guest.text("/src/a.txt").as_deref(), Some("guest"));
    }

    /// Symlinks cross verbatim, are never followed, and their targets are
    /// never translated — a link to `/usr/lib/foo` lands as that string even
    /// where it will dangle.
    #[tokio::test]
    async fn a_symlink_crosses_verbatim() {
        let dir = workspace(&[("src/real.rs", "x")]);
        std::os::unix::fs::symlink("/usr/lib/foo", dir.path().join("lib")).unwrap();
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());

        pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(
            guest.get("/src/lib"),
            Some(Node::Symlink("/usr/lib/foo".into()))
        );
        assert_eq!(ledger.entries["lib"].kind, Kind::Symlink);
    }

    /// Guest-owned means untouched: the guest keeps its own diverging content
    /// and the host never sees it either.
    #[tokio::test]
    async fn a_guest_owned_path_is_never_touched() {
        let dir = workspace(&[(".gitignore", "node_modules/\n"), ("app.js", "x")]);
        let guest = FakeGuest::new();
        guest.file("/src/node_modules/pkg/index.js", "guest-native", 1);
        let mut ledger = ledger_for(dir.path());

        pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(
            guest.text("/src/node_modules/pkg/index.js").as_deref(),
            Some("guest-native")
        );
        assert!(!ledger.entries.keys().any(|p| p.starts_with("node_modules")));
    }

    /// **Leaving scope is free.** Ignoring a path that was already synced
    /// must not read as a host-side delete: the ledger entry goes, and both
    /// copies stay exactly where they are.
    #[tokio::test]
    async fn ignoring_a_synced_path_leaves_both_copies_alone() {
        let dir = workspace(&[("app.log", "logged"), ("app.js", "x")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(guest.text("/src/app.log").as_deref(), Some("logged"));

        std::fs::write(dir.path().join(".gitignore"), "*.log\n").unwrap();
        let done = pass(dir.path(), &guest, &mut ledger).await;

        assert_eq!(done.to_guest.removed, 0, "the guest's copy was deleted");
        assert_eq!(guest.text("/src/app.log").as_deref(), Some("logged"));
        assert!(dir.path().join("app.log").exists());
        assert!(!ledger.entries.contains_key("app.log"));
    }

    /// The host dropping a directory the guest still holds its own content in
    /// leaves it standing — guest-owned paths are never touched — and clears
    /// the agreement, so the removal is not retried for the life of the
    /// machine.
    #[tokio::test]
    async fn a_directory_the_guest_still_owns_content_in_is_left_standing() {
        let dir = workspace(&[("pkg/app.js", "x")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;
        // Guest-owned, so the syncer never saw it and never will.
        guest.file("/src/pkg/target/out", "guest-built", 1);

        std::fs::remove_dir_all(dir.path().join("pkg")).unwrap();
        let done = pass(dir.path(), &guest, &mut ledger).await;

        assert_eq!(done.failures, vec![]);
        assert_eq!(done.left_standing, vec!["pkg".to_string()]);
        assert!(guest.get("/src/pkg/app.js").is_none());
        assert_eq!(
            guest.text("/src/pkg/target/out").as_deref(),
            Some("guest-built")
        );
        assert!(!ledger.entries.contains_key("pkg"));

        // And it is not retried, pass after pass, forever.
        let again = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(again, Applied::default());

        // Nor is the directory the host deleted made again there, where the
        // guest's watch names it (review #380 F11).
        assert_eq!(ledger.left_standing.get("pkg"), Some(&Keeper::Guest));
        let named = pass_with(dir.path(), &guest, &mut ledger, &["pkg"]).await;
        assert_eq!(named, Applied::default());
        assert!(!dir.path().join("pkg").exists());
    }

    #[tokio::test]
    async fn a_replacement_never_exchanges_a_directory_with_ignored_children() {
        for to_host in [false, true] {
            for link in [false, true] {
                let dir = workspace(&[(".gitignore", "target/\n"), ("pkg/app.js", "x")]);
                let guest = FakeGuest::new();
                let mut ledger = ledger_for(dir.path());
                pass(dir.path(), &guest, &mut ledger).await;
                let pkg = dir.path().join("pkg");
                if to_host {
                    std::fs::create_dir(pkg.join("target")).unwrap();
                    std::fs::write(pkg.join("target/out"), "built").unwrap();
                    guest.unlink("/src/pkg/app.js");
                    if link {
                        guest.put("/src/pkg", Node::Symlink("other".into()), 20);
                    } else {
                        guest.file("/src/pkg", "replacement", 20);
                    }
                } else {
                    guest.dir("/src/pkg/target");
                    guest.file("/src/pkg/target/out", "built", 1);
                    std::fs::remove_dir_all(&pkg).unwrap();
                    if link {
                        std::os::unix::fs::symlink("other", &pkg).unwrap();
                    } else {
                        std::fs::write(&pkg, "replacement").unwrap();
                    }
                }

                let writes = guest.writes().len();
                let done = pass(dir.path(), &guest, &mut ledger).await;
                assert_eq!(done.left_standing, ["pkg"], "{done:?}");
                assert_eq!(done.failures.len(), 1, "{done:?}");
                assert_eq!(done.failures[0].path, "pkg");
                assert!(!ledger.entries.contains_key("pkg"));
                // Each pass prepares the root, but must stage no replacement.
                assert_eq!(&guest.writes()[writes..], ["/src"]);
                if to_host {
                    assert_eq!(std::fs::read(pkg.join("target/out")).unwrap(), b"built");
                } else {
                    assert_eq!(guest.get("/src/pkg"), Some(Node::Dir));
                    assert_eq!(guest.text("/src/pkg/target/out").as_deref(), Some("built"));
                }
            }
        }
    }

    /// The size guard refuses the one file, before transfer, and the rest of
    /// the tree still lands.
    #[tokio::test]
    async fn the_size_guard_refuses_before_the_transfer() {
        let dir = workspace(&[("big.vhdx", "0123456789"), ("small.rs", "x")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());

        let (scan, _) = host_scan(dir.path(), &ledger, 4).unwrap();
        let plan = reconcile(&Inputs {
            host: &scan.tree,
            guest: &BTreeMap::<String, State>::new(),
            ledger: &ledger,
            undecided: &BTreeSet::new(),
            guest_owned: &BTreeSet::new(),
            resolved: &BTreeMap::new(),
            deleting: crate::labd::workspace::plan::Deleting::default(),
            max_file_bytes: 4,
            case_folding: false,
            unwitnessed: false,
        });
        apply(&guest, &target(dir.path()), &plan, &mut ledger).await;

        assert!(guest.get("/src/big.vhdx").is_none());
        assert!(guest.get("/src/small.rs").is_some());
        assert_eq!(plan.oversize.len(), 1);
        assert!(plan.oversize[0].to_string().contains("big.vhdx"));
    }

    /// **Every** directory the syncer creates carries the flag, including the
    /// workspace root — and each one is set at its own creation, because
    /// inheritance must not be relied on (§19.6).
    #[tokio::test]
    async fn every_directory_the_syncer_creates_is_made_case_sensitive() {
        let dir = workspace(&[("a/b/c/deep.rs", "x"), ("top.rs", "y")]);
        let guest = FakeGuest::new();
        guest.folding();
        let mut ledger = ledger_for(dir.path());

        let done = pass_onto(
            dir.path(),
            &guest,
            &mut ledger,
            case_sensitive_target(dir.path()),
            false,
        )
        .await;
        assert_eq!(done.failures, vec![]);
        assert_eq!(done.case_insensitive_dirs, vec![]);

        for made in ["/src", "/src/a", "/src/a/b", "/src/a/b/c"] {
            assert!(
                guest.is_case_sensitive(made),
                "{made} was created without the flag: {:?}",
                guest.paths()
            );
        }
    }

    /// The acceptance case the flag exists for: two host paths differing only
    /// in case both land, and neither overwrites the other.
    #[tokio::test]
    async fn two_paths_differing_only_in_case_both_land_and_neither_wins() {
        let dir = workspace(&[("src/Foo.cs", "upper"), ("src/foo.cs", "lower")]);
        let guest = FakeGuest::new();
        // A default NTFS volume: one object for both names, unless the
        // directory was made case-sensitive.
        guest.folding();
        let mut ledger = ledger_for(dir.path());

        let done = pass_onto(
            dir.path(),
            &guest,
            &mut ledger,
            case_sensitive_target(dir.path()),
            false,
        )
        .await;

        assert_eq!(done.failures, vec![]);
        assert_eq!(guest.text("/src/src/Foo.cs").as_deref(), Some("upper"));
        assert_eq!(guest.text("/src/src/foo.cs").as_deref(), Some("lower"));
        assert!(ledger.entries.contains_key("src/Foo.cs"));
        assert!(ledger.entries.contains_key("src/foo.cs"));
    }

    /// Without the flag the same two names *are* one object — which is why
    /// the refusal exists, and why this pass must never be what ships.
    #[tokio::test]
    async fn without_the_flag_the_second_write_would_land_on_the_first() {
        let dir = workspace(&[("src/Foo.cs", "upper"), ("src/foo.cs", "lower")]);
        let guest = FakeGuest::new();
        guest.folding();
        let mut ledger = ledger_for(dir.path());

        // Which is exactly what `case_folding` refuses: nothing is written.
        let done = pass_onto(dir.path(), &guest, &mut ledger, target(dir.path()), true).await;
        assert_eq!(done.to_guest.placed, 1, "only the directory");
        assert!(
            guest.get("/src/src/Foo.cs").is_none(),
            "{:?}",
            guest.paths()
        );
        assert!(guest.get("/src/src/foo.cs").is_none());
        assert!(!ledger.entries.contains_key("src/Foo.cs"));
        assert!(!ledger.entries.contains_key("src/foo.cs"));
    }

    /// One directory the guest refuses the flag on, where the machine-wide
    /// probe said it would take it. The tree still lands — failing the whole
    /// workspace over the flag is worse than the collision it guards against
    /// — and the directory is named, so the refusal can take over from there.
    #[tokio::test]
    async fn a_directory_that_refuses_the_flag_still_lands_and_is_named() {
        let dir = workspace(&[("pkg/app.js", "x")]);
        let guest = FakeGuest::new();
        guest.folding().refuse_case_flag_at("/src/pkg");
        let mut ledger = ledger_for(dir.path());

        let done = pass_onto(
            dir.path(),
            &guest,
            &mut ledger,
            case_sensitive_target(dir.path()),
            false,
        )
        .await;

        assert_eq!(done.failures, vec![], "the tree still landed");
        assert_eq!(guest.text("/src/pkg/app.js").as_deref(), Some("x"));
        let named: Vec<&str> = done
            .case_insensitive_dirs
            .iter()
            .map(|f| f.path.as_str())
            .collect();
        assert_eq!(named, vec!["/src/pkg"]);
        assert!(
            done.case_insensitive_dirs[0].why.contains("case"),
            "{:?}",
            done.case_insensitive_dirs[0]
        );
        // …and the root, which did take it, is unaffected.
        assert!(guest.is_case_sensitive("/src"));
    }

    /// **Attempted, and warned about by name** (§19.6/§19.4). Never worked
    /// around silently, and never a halt: the rest of the tree still lands.
    #[tokio::test]
    async fn a_symlink_that_will_not_take_is_named_rather_than_worked_around() {
        let dir = workspace(&[("src/real.rs", "x")]);
        std::os::unix::fs::symlink("src/real.rs", dir.path().join("lib")).unwrap();
        let guest = FakeGuest::new();
        guest.refuse_symlinks();
        let mut ledger = ledger_for(dir.path());

        let done = pass(dir.path(), &guest, &mut ledger).await;

        assert_eq!(done.failures, vec![], "not an ordinary failure");
        assert_eq!(done.symlinks_refused.len(), 1);
        assert_eq!(done.symlinks_refused[0].path, "lib");
        assert!(
            done.symlinks_refused[0].why.contains("§19.4"),
            "{:?}",
            done.symlinks_refused[0]
        );
        // Nothing agreed, no leftover temp, and the rest of the tree landed.
        assert!(!ledger.entries.contains_key("lib"));
        assert!(
            !guest.paths().iter().any(|p| p.contains(".vmlab-sync.")),
            "{:?}",
            guest.paths()
        );
        assert_eq!(guest.text("/src/src/real.rs").as_deref(), Some("x"));
    }

    /// **The syncer translates no bytes.** Git does all normalisation on both
    /// sides, from settings that now agree; a syncer that rewrote line endings
    /// would make the two sides' digests disagree forever.
    #[tokio::test]
    async fn the_syncer_translates_no_bytes_in_either_direction() {
        let dir = workspace(&[
            ("crlf.txt", "one\r\ntwo\r\n"),
            ("lf.txt", "one\ntwo\n"),
            ("mixed.txt", "one\r\ntwo\nthree\r"),
        ]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        for name in ["crlf.txt", "lf.txt", "mixed.txt"] {
            let host = std::fs::read(dir.path().join(name)).unwrap();
            assert_eq!(
                guest.text(&format!("/src/{name}")).unwrap().as_bytes(),
                host.as_slice(),
                "{name} was rewritten across the seam"
            );
        }
    }

    /// The direction the developer authors in. A guest-side edit lands on the
    /// canonical copy, and the agreement records each side from that side —
    /// the guest's from the guest, the host's read back after the rename.
    #[tokio::test]
    async fn a_guest_side_edit_lands_on_the_canonical_copy() {
        let dir = workspace(&[("a.txt", "one")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        guest.file("/src/a.txt", "two", 4_242);
        let done = pass(dir.path(), &guest, &mut ledger).await;

        assert_eq!(done.to_host.placed, 1);
        assert_eq!(done.to_guest.placed, 0);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "two"
        );
        let agreed = &ledger.entries["a.txt"];
        assert_eq!(agreed.guest, Side::new(3, 4_242), "the guest's own record");
        let meta = std::fs::symlink_metadata(dir.path().join("a.txt")).unwrap();
        assert_eq!(agreed.host, Side::new(meta.len(), mtime_ns(&meta)));
    }

    /// A path only the guest has — the file the developer just created in
    /// their editor — reaches the host through the drained set, with its
    /// directory made first.
    #[tokio::test]
    async fn a_guest_created_tree_reaches_the_host() {
        let dir = workspace(&[("keep.rs", "x")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        guest.dir("/src/feature");
        guest.file("/src/feature/mod.rs", "pub fn f() {}", 9);
        let done = pass_with(
            dir.path(),
            &guest,
            &mut ledger,
            &["feature", "feature/mod.rs"],
        )
        .await;

        assert_eq!(done.failures, vec![]);
        assert_eq!(done.to_host.placed, 2);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("feature/mod.rs")).unwrap(),
            "pub fn f() {}"
        );
        assert!(ledger.entries.contains_key("feature/mod.rs"));
    }

    /// The temp-then-rename discipline, in the direction where it matters
    /// most: the target is the copy that survives `destroy`, so nothing may
    /// ever observe it half-written — and the temp is cleared either way.
    #[tokio::test]
    async fn a_pull_that_fails_leaves_the_canonical_copy_untouched() {
        let dir = workspace(&[("a.txt", "host version")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        guest.file("/src/a.txt", "guest version", 4_242);
        guest.fail_pull("/src/a.txt");
        let done = pass(dir.path(), &guest, &mut ledger).await;

        assert_eq!(done.to_host.placed, 0);
        assert_eq!(done.failures.len(), 1);
        assert_eq!(done.failures[0].path, "a.txt");
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "host version",
            "the canonical copy was written before the transfer finished"
        );
        let left: Vec<String> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with(TEMP_PREFIX))
            .collect();
        assert!(left.is_empty(), "a temp was left behind: {left:?}");

        // Resume is re-transfer: the whole file again, from the start.
        let second = pass(dir.path(), &guest, &mut ledger).await;
        assert_eq!(second.failures, vec![]);
        assert_eq!(
            std::fs::read_to_string(dir.path().join("a.txt")).unwrap(),
            "guest version"
        );
    }

    /// A guest-side delete propagates immediately — the guard §19.6 puts on
    /// this direction is about *mass*, and lands with the halt.
    #[tokio::test]
    async fn a_guest_side_delete_removes_the_host_copy_and_the_agreement() {
        let dir = workspace(&[("a.txt", "one"), ("b.txt", "two")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        guest.unlink("/src/a.txt");
        let done = pass(dir.path(), &guest, &mut ledger).await;

        assert_eq!(done.to_host.removed, 1);
        assert!(!dir.path().join("a.txt").exists());
        assert!(!ledger.entries.contains_key("a.txt"));
        assert!(dir.path().join("b.txt").exists());
    }

    /// A guest-side symlink crosses verbatim in this direction too, and its
    /// target is never translated — the same rule, the same way round.
    #[tokio::test]
    async fn a_guest_side_symlink_crosses_verbatim() {
        let dir = workspace(&[("keep.rs", "x")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;

        guest.put(
            "/src/lib",
            super::super::guest::fake::Node::Symlink("C:\\Users\\dev\\lib".into()),
            5,
        );
        let done = pass_with(dir.path(), &guest, &mut ledger, &["lib"]).await;

        assert_eq!(done.failures, vec![]);
        let link = std::fs::read_link(dir.path().join("lib")).unwrap();
        assert_eq!(link.to_string_lossy(), "C:\\Users\\dev\\lib");
        assert_eq!(ledger.entries["lib"].kind, Kind::Symlink);
    }

    /// The guest dropping a directory the *host* still holds guest-owned
    /// content in leaves it standing, exactly as the mirror case does: a
    /// removal that can never succeed must not be retried forever.
    #[tokio::test]
    async fn a_host_directory_holding_guest_owned_content_is_left_standing() {
        let dir = workspace(&[(".gitignore", "target/\n"), ("pkg/app.js", "x")]);
        let guest = FakeGuest::new();
        let mut ledger = ledger_for(dir.path());
        pass(dir.path(), &guest, &mut ledger).await;
        // Guest-owned host-side: the syncer has never touched it and never
        // will, but it is still in the way of the directory's removal.
        std::fs::create_dir_all(dir.path().join("pkg/target")).unwrap();
        std::fs::write(dir.path().join("pkg/target/out"), "built").unwrap();

        guest.unlink("/src/pkg/app.js");
        guest.unlink("/src/pkg");
        let done = pass(dir.path(), &guest, &mut ledger).await;

        assert_eq!(done.failures, vec![]);
        assert_eq!(done.left_standing, vec!["pkg".to_string()]);
        assert!(!dir.path().join("pkg/app.js").exists());
        assert!(dir.path().join("pkg/target/out").exists());
        assert!(!ledger.entries.contains_key("pkg"));

        assert_eq!(ledger.left_standing.get("pkg"), Some(&Keeper::Host));

        // The removal is not retried, and the directory the guest deleted is
        // not made again there (review #380 F11): nothing moves.
        assert_eq!(
            pass(dir.path(), &guest, &mut ledger).await,
            Applied::default()
        );
        assert!(guest.get("/src/pkg").is_none());

        // The host drops it too: the record has nothing left to be about.
        std::fs::remove_dir_all(dir.path().join("pkg")).unwrap();
        pass(dir.path(), &guest, &mut ledger).await;
        assert!(ledger.left_standing.is_empty());
    }

    /// The temp lives in the target's own directory, so the rename is atomic
    /// rather than a cross-volume copy.
    #[test]
    fn a_temp_name_sits_beside_its_target() {
        let temp = temp_beside("/src/a/b.txt", false);
        assert!(temp.starts_with("/src/a/.vmlab-sync."), "{temp}");
        assert_ne!(temp, temp_beside("/src/a/c.txt", false));
        assert_eq!(
            temp,
            temp_beside("/src/a/b.txt", false),
            "derived, not random"
        );
        assert!(temp_beside("b.txt", false).starts_with(".vmlab-sync."));
        assert!(temp_beside("C:\\src\\b.txt", true).starts_with("C:\\src\\.vmlab-sync."));
        assert!(temp_beside("/src/a\\b", false).starts_with("/src/.vmlab-sync."));
    }
}
