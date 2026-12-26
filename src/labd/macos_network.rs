//! The network service of macOS on the Apple M1 machine (card #3277).
//!
//! macOS asks for a DHCP lease only on a port that has a *network service*,
//! and it adds the service of a port that it has not seen before when the
//! hardware is looked for, not when the driver attaches. The disk of a
//! template was installed without a network (TB8 of
//! `hv/docs/plans/phase-macos-m1/DESIGN.md`), so a clone with a `nic` starts
//! with a port that has no service. vmlab therefore has macOS look for new
//! network hardware when the guest's agent first answers. A port that has a
//! service keeps it with its settings.
//!
//! The step runs in the agent's handshake, before the handle is handed out,
//! so a provision and a share mount start after it. It never fails a start:
//! what went wrong is logged.

use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::boot_clock::HandshakeHook;
use super::vm_agent::AgentHandle;
use crate::config::model::{Board, is_macos_m1};

/// The command of macOS that adds a service for each port without one.
const DETECT: [&str; 2] = ["/usr/sbin/networksetup", "-detectnewhardware"];
/// How long one attempt may take, how often it is made, and the pause after
/// a failed one. The agent slot is held meanwhile, so the sum stays short.
const ATTEMPT: Duration = Duration::from_secs(8);
const ATTEMPTS: u32 = 3;
const PAUSE: Duration = Duration::from_secs(2);

/// Whether a VM gets the step: macOS on the M1 machine, with a `nic`.
pub fn needed(board: Option<Board>, profile: Option<&str>, nics: usize) -> bool {
    is_macos_m1(board, profile) && nics > 0
}

/// Run `exec` until it succeeds, at most [`ATTEMPTS`] times. `Err` is why the
/// last attempt failed.
async fn detect<F, Fut>(exec: F) -> Result<(), String>
where
    F: Fn(Vec<String>) -> Fut,
    Fut: Future<Output = Result<(), String>>,
{
    let mut last = String::new();
    for attempt in 0..ATTEMPTS {
        if attempt > 0 {
            tokio::time::sleep(PAUSE).await;
        }
        match exec(DETECT.map(String::from).to_vec()).await {
            Ok(()) => return Ok(()),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// `first`, then the step, once per start: a later handshake of the same
/// start repeats it only when it has not succeeded yet.
pub fn after(first: HandshakeHook, machine: String) -> HandshakeHook {
    let done = Arc::new(AtomicBool::new(false));
    Arc::new(move |agent: AgentHandle| {
        let (first, machine, done) = (first(agent.clone()), machine.clone(), Arc::clone(&done));
        Box::pin(async move {
            first.await;
            if done.load(Ordering::SeqCst) {
                return;
            }
            let agent = &agent;
            let result = detect(|argv| async move {
                match agent.exec(argv, vec![], None, None, ATTEMPT, None).await {
                    Ok(out) if out.exit_code == 0 => Ok(()),
                    Ok(out) => Err(format!(
                        "exit code {}: {}",
                        out.exit_code,
                        String::from_utf8_lossy(&out.stderr).trim()
                    )),
                    Err(e) => Err(format!("{e:#}")),
                }
            })
            .await;
            match result {
                Ok(()) => done.store(true, Ordering::SeqCst),
                Err(e) => tracing::warn!(
                    machine,
                    "macOS did not look for its network port, so it may have no lease: {e}"
                ),
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Only macOS on the M1 machine with a `nic` gets the step: not Linux on
    /// the same board, not macOS on x86, and not a machine without a network.
    #[test]
    fn only_macos_on_the_m1_with_a_nic_looks_for_its_port() {
        let j274 = Some(Board::J274);
        assert!(needed(j274, Some("macos-m1"), 1));
        assert!(!needed(j274, Some("macos-m1"), 0));
        assert!(!needed(j274, Some("asahi"), 1));
        assert!(!needed(None, Some("macos"), 1));
    }

    /// An attempt that fails is made again, a success ends it, and a guest
    /// that always refuses is left after the last attempt with its reason.
    #[tokio::test(start_paused = true)]
    async fn the_step_is_tried_again_and_gives_up() {
        for (failures, attempts, ok) in [(0, 1, true), (2, 3, true), (9, 3, false)] {
            let seen = Mutex::new(Vec::new());
            let result = detect(|argv| {
                let mut seen = seen.lock().unwrap();
                seen.push(argv);
                let fail = seen.len() <= failures;
                async move { if fail { Err("not yet".into()) } else { Ok(()) } }
            })
            .await;
            let seen = seen.into_inner().unwrap();
            assert_eq!(seen.len(), attempts);
            assert!(seen.iter().all(|argv| argv[..] == DETECT));
            assert_eq!(result, if ok { Ok(()) } else { Err("not yet".into()) });
        }
    }
}
