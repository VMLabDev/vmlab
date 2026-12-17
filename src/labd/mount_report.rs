//! What `up` says about a machine's share mounts before it calls the lab up
//! (PRD §7.5).
//!
//! The mounts run in a task of their own, outside the wave, because a mount
//! step may retry for minutes. That task records each share's progress in a
//! [`MountReport`]; `up` waits a bounded [`MOUNT_REPORT_HOLD`] for the tasks
//! to finish and then prints [`MountReport::lines`] — a warning for every
//! share that will not mount, and one for every share still failing when the
//! wait ran out, so neither is left for the user to discover by using it.
//!
//! A machine's provisions and playbooks wait for its mount task to settle
//! ([`MountReport::settled`]) and print its report there, since a step that
//! reads a share must not race the mount; the end of `up` then reports only
//! the machines no step waited on.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How long `up`, once everything else is done, waits for the mount tasks to
/// finish. Long enough for a ready Linux guest's mounts, which take a second;
/// a share still retrying at the end of it is reported as such, never dropped.
pub const MOUNT_REPORT_HOLD: Duration = Duration::from_secs(30);

/// One machine's share mounts as far as they have got.
#[derive(Debug, Default)]
pub struct MountReport {
    inner: Mutex<Inner>,
    /// The mount task has ended, however it ended.
    done: AtomicBool,
    settle: tokio::sync::Notify,
    /// `up` has printed this report's lines.
    reported: AtomicBool,
}

/// Settles a [`MountReport`] when dropped, so a mount task that ends by panic
/// or abort still releases whatever waits on it.
pub struct SettleOnDrop(pub std::sync::Arc<MountReport>);

impl Drop for SettleOnDrop {
    fn drop(&mut self) {
        self.0.done.store(true, Ordering::SeqCst);
        self.0.settle.notify_waiters();
    }
}

#[derive(Debug, Default)]
struct Inner {
    /// Whether the guest has become ready, which is when mounting starts.
    ready: bool,
    /// The retry policy's per-step deadline, for "1m20s of up to 5 min".
    window: Duration,
    shares: BTreeMap<String, ShareState>,
    /// Modern Windows SMB shares that must be usable before provisioning.
    required: BTreeSet<String>,
    /// Refusals that name no share of their own: a plan note, or a step
    /// shared by every share (the WinFsp registration).
    notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ShareState {
    /// Not mounted yet; `last` is the most recent failure, if any.
    Mounting {
        attempt: u32,
        /// How long the failing step has been retried.
        elapsed: Duration,
        last: Option<String>,
    },
    Mounted,
    Unmountable(String),
}

impl MountReport {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    pub fn require_for_provisioning(&self, share: &str) {
        self.lock().required.insert(share.to_owned());
    }

    /// Check after the mount task settles, including when it was interrupted.
    pub fn check_provisioning_mounts(&self, machine: &str) -> anyhow::Result<()> {
        let inner = self.lock();
        for share in &inner.required {
            let reason = match inner.shares.get(share) {
                Some(ShareState::Mounted) => continue,
                Some(ShareState::Unmountable(reason)) => reason.as_str(),
                Some(ShareState::Mounting {
                    last: Some(reason), ..
                }) => reason.as_str(),
                _ => "the mount task ended before the share was mounted",
            };
            anyhow::bail!(
                "\"{machine}\": cannot start provisions or playbooks because SMB share \
                 \"{share}\" did not mount: {reason}"
            );
        }
        Ok(())
    }

    /// `shares` are about to be mounted and `unsupported` never will be.
    /// Replaces the shares a previous call named: before readiness they are
    /// the declared names, after it the plan's own (a virtiofs mount tag),
    /// which are what a `share.unmountable` event names too.
    pub fn planned<'a>(
        &self,
        shares: impl IntoIterator<Item = &'a str>,
        unsupported: &[String],
        window: Duration,
    ) {
        let mut inner = self.lock();
        inner.window = window;
        // A share deferred by reload has no guest command. Keep its reason
        // when the guest plan replaces the declared names.
        inner
            .shares
            .retain(|_, state| matches!(state, ShareState::Unmountable(_)));
        for share in shares {
            inner.shares.insert(
                share.to_string(),
                ShareState::Mounting {
                    attempt: 0,
                    elapsed: Duration::ZERO,
                    last: None,
                },
            );
        }
        inner.notes.extend(unsupported.iter().cloned());
    }

    /// The guest answered; the mount steps start now.
    pub fn ready(&self) {
        self.lock().ready = true;
    }

    /// Attempt `attempt` (0 for the first) at one of `share`'s steps
    /// failed, `elapsed` after the step's first attempt started.
    pub fn attempt_failed(&self, share: Option<&str>, attempt: u32, elapsed: Duration, err: &str) {
        let Some(share) = share else { return };
        if let Some(ShareState::Mounting {
            attempt: a,
            elapsed: e,
            last,
        }) = self.lock().shares.get_mut(share)
        {
            *a = attempt + 1;
            *e = elapsed;
            *last = Some(err.trim().to_string());
        }
    }

    /// Every step of `share` succeeded.
    pub fn mounted(&self, share: &str) {
        self.lock()
            .shares
            .insert(share.to_string(), ShareState::Mounted);
    }

    /// A step gave up: `share` will not mount, or with no share, none of the
    /// shares behind it will.
    pub fn gave_up(&self, share: Option<&str>, reason: &str) {
        let mut inner = self.lock();
        match share {
            Some(share) => {
                inner.shares.insert(
                    share.to_string(),
                    ShareState::Unmountable(reason.to_string()),
                );
            }
            None => inner.notes.push(reason.to_string()),
        }
    }

    /// Nothing can mount at all — the guest has no agent to run the steps
    /// through. Every share not yet settled is unmountable for `reason`.
    pub fn abandoned(&self, reason: &str) {
        for state in self.lock().shares.values_mut() {
            if matches!(state, ShareState::Mounting { .. }) {
                *state = ShareState::Unmountable(reason.to_string());
            }
        }
    }

    /// Whether the mount task has ended.
    pub fn is_settled(&self) -> bool {
        self.done.load(Ordering::SeqCst)
    }

    /// Wait for the mount task to end: every share mounted or given up.
    pub async fn settled(&self) {
        loop {
            let notified = self.settle.notified();
            if self.is_settled() {
                return;
            }
            notified.await;
        }
    }

    /// Whether a share is still on its way with nothing wrong yet: the guest
    /// is ready and the share's step has not failed, or has failed only
    /// because Windows' SMB client has not started. `up` waits for such a
    /// share rather than returning with it unmounted (#2300). A share whose
    /// guest is not ready yet, or whose step failed for another reason, is
    /// not one: `up` reports those when its hold runs out.
    pub fn mounting_without_fault(&self) -> bool {
        let inner = self.lock();
        inner.ready
            && inner.shares.values().any(|state| match state {
                ShareState::Mounting { last: None, .. } => true,
                ShareState::Mounting {
                    last: Some(err), ..
                } => is_windows_smb_warm_up(err),
                _ => false,
            })
    }

    /// Claim the printing of this report: true the first time only.
    pub fn take_report(&self) -> bool {
        !self.reported.swap(true, Ordering::SeqCst)
    }

    /// What `up` prints for `machine`: nothing when every share mounted.
    /// `finished` says whether the mount task ended; when it has not, a share
    /// still mounting is reported as still being tried rather than dropped.
    pub fn lines(&self, machine: &str, finished: bool) -> Vec<String> {
        let inner = self.lock();
        let mut out: Vec<String> = inner
            .notes
            .iter()
            .map(|note| format!("WARNING: \"{machine}\": share will not mount: {note}\n"))
            .collect();
        for (share, state) in &inner.shares {
            match state {
                ShareState::Mounted => {}
                ShareState::Unmountable(reason) => out.push(format!(
                    "WARNING: \"{machine}\": share \"{share}\" will not mount: {reason}\n"
                )),
                // Every way out of the mount task settles its shares, so
                // this is a path nobody foresaw: say so rather than nothing.
                ShareState::Mounting { .. } if finished => out.push(format!(
                    "WARNING: \"{machine}\": share \"{share}\" was not mounted; see `vmlab logs`\n"
                )),
                ShareState::Mounting {
                    attempt,
                    elapsed,
                    last,
                } => out.push(match (inner.ready, last) {
                    (false, _) => format!(
                        "\"{machine}\": share \"{share}\" not mounted yet: the guest is not \
                         ready; it mounts once it is, and a share that cannot is reported \
                         in `vmlab logs`\n"
                    ),
                    (true, None) => format!(
                        "\"{machine}\": share \"{share}\" still mounting; a share that \
                         cannot mount is reported in `vmlab logs`\n"
                    ),
                    (true, Some(err)) if is_windows_smb_warm_up(err) => format!(
                        "\"{machine}\": share \"{share}\" not mounted yet: Windows' SMB \
                         client is still starting, which takes a few minutes after boot; \
                         vmlab keeps retrying, and a share that cannot mount is reported \
                         in `vmlab logs`\n"
                    ),
                    (true, Some(err)) => format!(
                        "WARNING: \"{machine}\": share \"{share}\" not mounted yet, still \
                         retrying (attempt {attempt}, {} of up to {}): {err}\n",
                        elapsed_text(*elapsed),
                        window_text(inner.window)
                    ),
                }),
            }
        }
        out
    }
}

/// How long a step has been retried, to the second: `45s`, `1m20s`.
pub fn elapsed_text(elapsed: Duration) -> String {
    let secs = elapsed.as_secs();
    match secs {
        0..60 => format!("{secs}s"),
        _ => format!("{}m{:02}s", secs / 60, secs % 60),
    }
}

/// The retry window: `5 min`, or seconds when it is not whole minutes.
pub fn window_text(window: Duration) -> String {
    let secs = window.as_secs();
    if secs >= 60 && secs.is_multiple_of(60) {
        format!("{} min", secs / 60)
    } else {
        format!("{secs}s")
    }
}

/// Whether a failed Windows SMB mount is the client still starting rather
/// than a fault. Early after boot `net use` fails with system error 67 ("The
/// network name cannot be found") until the SMB client service is up, three to
/// four minutes on Server 2025 (see [`crate::smb::steps::RetryPolicy`]), which
/// is past `up`'s wait, so most Windows `up` runs would otherwise warn about a
/// share that mounts moments later. Error 53 ("The network path was not
/// found") is not included: an unreachable gateway reports that, and it is a
/// real fault.
///
/// The mount's first step now waits for the client itself and says
/// [`crate::smb::mount::CLIENT_NOT_RUNNING`] until it runs, so a guest that
/// is starting up is named as such; error 67 stays here for the mapping that
/// follows, which can still race the redirector for a moment.
fn is_windows_smb_warm_up(err: &str) -> bool {
    err.contains(crate::smb::mount::CLIENT_NOT_RUNNING)
        || err.contains("System error 67")
        || err.contains("network name cannot be found")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(shares: &[&str]) -> MountReport {
        let r = MountReport::default();
        r.planned(
            shares.iter().copied(),
            &[],
            crate::smb::steps::RetryPolicy::MOUNT.deadline,
        );
        r
    }

    /// The common case adds nothing to `up`'s output.
    #[test]
    fn every_share_mounted_says_nothing() {
        let r = report(&["src", "docs"]);
        r.ready();
        r.mounted("src");
        r.mounted("docs");
        assert!(r.lines("lin01", true).is_empty());
    }

    /// A share that gave up names the machine, the share and the reason.
    #[test]
    fn a_share_that_gave_up_is_a_warning_naming_machine_share_and_reason() {
        let r = report(&["src", "docs"]);
        r.ready();
        r.mounted("src");
        r.gave_up(Some("docs"), "`mount` refused: exited 64: not empty");
        assert_eq!(
            r.lines("win", true),
            [
                "WARNING: \"win\": share \"docs\" will not mount: `mount` refused: exited 64: not empty\n"
            ]
        );
    }

    /// A share still retrying when `up` stops waiting is reported with its
    /// last error, not dropped.
    #[test]
    fn a_share_still_retrying_at_the_bound_is_reported_with_its_last_error() {
        let r = report(&["src"]);
        r.ready();
        r.attempt_failed(
            Some("src"),
            2,
            Duration::from_secs(80),
            "exited 1: mkdir: can't create directory\n",
        );
        let lines = r.lines("lin01", false);
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            lines[0].starts_with("WARNING: \"lin01\": share \"src\""),
            "{lines:?}"
        );
        assert!(
            lines[0].contains("still retrying (attempt 3, 1m20s of up to 5 min)"),
            "{lines:?}"
        );
        assert!(lines[0].contains("can't create directory\n"), "{lines:?}");
    }

    /// Windows' SMB client takes minutes to start after boot, longer than
    /// `up` waits, and `net use` says error 67 until it has: that is a note,
    /// not a warning. An unreachable gateway (error 53) is still a warning.
    #[test]
    fn windows_smb_warm_up_is_a_note_and_an_unreachable_gateway_is_a_warning() {
        let r = report(&["c_repo", "c_media"]);
        r.ready();
        r.attempt_failed(
            Some("c_repo"),
            4,
            Duration::from_secs(20),
            "exited 2: System error 67 has occurred.\r\n\r\nThe network name cannot be found.\r\n",
        );
        r.attempt_failed(
            Some("c_media"),
            4,
            Duration::from_secs(20),
            "exited 2: System error 53 has occurred.\r\n\r\nThe network path was not found.\r\n",
        );
        let lines = r.lines("win", false);
        assert_eq!(lines.len(), 2, "{lines:?}");
        let media = lines.iter().find(|l| l.contains("\"c_media\"")).unwrap();
        let repo = lines.iter().find(|l| l.contains("\"c_repo\"")).unwrap();
        assert!(media.starts_with("WARNING: \"win\""), "{media}");
        assert!(!repo.starts_with("WARNING"), "{repo}");
        assert!(repo.contains("SMB client is still starting"), "{repo}");
    }

    /// What `up` waits past its hold for (#2300): a share whose step is in
    /// flight or waiting on Windows' SMB client. Not a guest that is not
    /// ready, and not a share whose step failed for another reason.
    #[test]
    fn only_a_share_mounting_without_a_fault_is_waited_for() {
        let r = report(&["data"]);
        assert!(!r.mounting_without_fault(), "the guest is not ready");
        r.ready();
        assert!(r.mounting_without_fault(), "the first attempt is in flight");
        r.attempt_failed(
            Some("data"),
            0,
            Duration::from_secs(1),
            &format!("exited 1: {}", crate::smb::mount::CLIENT_NOT_RUNNING),
        );
        assert!(r.mounting_without_fault(), "the SMB client is starting");
        r.attempt_failed(
            Some("data"),
            1,
            Duration::from_secs(3),
            "exited 2: System error 53 has occurred.\r\n\r\nThe network path was not found.\r\n",
        );
        assert!(
            !r.mounting_without_fault(),
            "an unreachable gateway is a fault"
        );
        r.mounted("data");
        assert!(!r.mounting_without_fault(), "nothing is left to wait for");
    }

    /// Mounting that has not failed yet is said, without a warning.
    #[test]
    fn a_share_not_yet_tried_is_a_note_not_a_warning() {
        let r = report(&["src"]);
        let lines = r.lines("lin01", false);
        assert_eq!(lines.len(), 1);
        assert!(lines[0].contains("the guest is not ready"), "{lines:?}");
        assert!(!lines[0].starts_with("WARNING"), "{lines:?}");
        r.ready();
        assert!(r.lines("lin01", false)[0].contains("still mounting"));
    }

    /// Whatever waits on a mount task is released when the task ends, even
    /// one that ends by being aborted.
    #[tokio::test]
    async fn an_aborted_mount_task_still_settles_its_report() {
        let r = std::sync::Arc::new(report(&["src"]));
        assert!(!r.is_settled());
        let guard = SettleOnDrop(std::sync::Arc::clone(&r));
        let task = tokio::spawn(async move {
            let _guard = guard;
            std::future::pending::<()>().await;
        });
        let waiter = {
            let r = std::sync::Arc::clone(&r);
            tokio::spawn(async move { r.settled().await })
        };
        task.abort();
        tokio::time::timeout(Duration::from_secs(5), waiter)
            .await
            .expect("the waiter was never released")
            .unwrap();
        assert!(r.is_settled());
        assert!(r.take_report());
        assert!(!r.take_report(), "a report is printed once");
    }

    /// Plan notes and share-less steps that gave up are warnings too.
    #[test]
    fn notes_and_shareless_failures_are_warnings() {
        let r = MountReport::default();
        r.planned(
            ["v"],
            &["virtiofs share \"v\": no WinFsp".to_string()],
            crate::smb::steps::RetryPolicy::MOUNT.deadline,
        );
        r.gave_up(
            None,
            "`reg` still failing after 5m02s of retries (31 attempts): denied",
        );
        r.abandoned("no agent to mount through");
        let lines = r.lines("xp", true);
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(
            lines.iter().all(|l| l.starts_with("WARNING: \"xp\"")),
            "{lines:?}"
        );
        assert!(
            lines[2].contains("share \"v\" will not mount: no agent"),
            "{lines:?}"
        );
    }
}
