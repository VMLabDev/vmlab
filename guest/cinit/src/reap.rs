//! PID 1 serializes spawn and registration with consuming an exit. A child
//! can die immediately, but its PID and status stay in the kernel until its
//! subscriber is installed. Unrelated orphan exits need no storage.

use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, Sender, channel};

use nix::errno::Errno;
use nix::sys::wait::{WaitStatus, waitpid};
use nix::unistd::Pid;

#[derive(Default)]
pub struct Reaper {
    subscribers: Mutex<HashMap<i32, Sender<i32>>>,
}

impl Reaper {
    pub fn spawn(&self, start: impl FnOnce() -> Option<Pid>) -> Option<Receiver<i32>> {
        let (tx, rx) = channel();
        let mut subscribers = self.subscribers.lock().unwrap();
        let pid = start()?;
        subscribers.insert(pid.as_raw(), tx);
        Some(rx)
    }

    /// Only the main thread waits. Sleep outside the lock and leave the
    /// zombie in place until we can consume and route its status together.
    fn wait_for_exit() -> nix::Result<()> {
        let mut info = std::mem::MaybeUninit::uninit();
        // SAFETY: waitid writes siginfo to the supplied buffer on success.
        Errno::result(unsafe {
            libc::waitid(
                libc::P_ALL,
                0,
                info.as_mut_ptr(),
                libc::WEXITED | libc::WNOWAIT,
            )
        })?;
        Ok(())
    }

    pub fn reap(&self) -> nix::Result<WaitStatus> {
        Self::wait_for_exit()?;
        let mut subscribers = self.subscribers.lock().unwrap();
        let status = waitpid(None::<Pid>, None)?;
        if let Some((pid, code)) = exit_code(&status)
            && let Some(tx) = subscribers.remove(&pid)
        {
            let _ = tx.send(code);
        }
        Ok(status)
    }
}

/// Exit code from a wait status, unix-style: `128 + signal` for signal
/// deaths. `None` for stop/continue notifications.
pub fn exit_code(status: &WaitStatus) -> Option<(i32, i32)> {
    match *status {
        WaitStatus::Exited(pid, code) => Some((pid.as_raw(), code)),
        WaitStatus::Signaled(pid, sig, _) => Some((pid.as_raw(), 128 + sig as i32)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn immediate_exit_cannot_be_evicted_by_orphans() {
        use std::process::Command;

        // Isolate waitpid(-1) from children of parallel tests.
        const CHILD: &str = "CINIT_REAPER_TEST";
        if std::env::var_os(CHILD).is_none() {
            let status = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "reap::tests::immediate_exit_cannot_be_evicted_by_orphans",
                ])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }

        let r = Reaper::default();
        let rx = r
            .spawn(|| {
                let child = Command::new("sh").args(["-c", "exit 3"]).spawn().unwrap();
                Reaper::wait_for_exit().unwrap();
                assert!(r.subscribers.try_lock().is_err());
                let pid = Pid::from_raw(child.id() as i32);
                drop(child);
                Some(pid)
            })
            .unwrap();
        r.reap().unwrap();
        for _ in 0..80 {
            drop(Command::new("true").spawn().unwrap());
            r.reap().unwrap();
        }
        assert_eq!(rx.try_recv().unwrap(), 3);
        assert!(r.subscribers.lock().unwrap().is_empty());
    }
}
