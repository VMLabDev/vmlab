//! Windows setup gate before a machine's provisions and autologon (#1472).
//!
//! A clone of a sysprep-generalised Windows template replays specialize and
//! OOBE on its first boot, and vmlab's agent answers while they still run. A
//! template whose first-boot provision waits them out (the newer ones) is
//! ready only after setup, but one without (windows-server-2016) is ready at
//! the first handshake. A step that runs then sees a half-made machine (`net
//! user ... /add` exits 2), and a restart then, autologon's above all, stops
//! the guest for good at "The computer restarted unexpectedly or encountered
//! an unexpected error. Windows installation cannot proceed", where no agent
//! ever answers again.
//!
//! So `up` waits, before a Windows machine's provisions, playbooks and
//! autologon, until `HKLM\SYSTEM\Setup` says neither `SystemSetupInProgress`
//! nor `OOBEInProgress`. A guest that is past setup answers that at the first
//! probe and costs one `reg query`.
//!
//! The wait is [`settle`], over the [`Probe`] seam, so it is tested without
//! a guest.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};
use tokio::time::Instant;

use super::guest_os::GuestOs;
use super::machine::Machine;

/// How often the guest is asked while setup runs.
const POLL: Duration = Duration::from_secs(5);
/// How long the agent has to answer one probe.
const REQUEST: Duration = Duration::from_secs(30);

/// Where Windows setup stands, as `reg query HKLM\SYSTEM\Setup` says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SetupState {
    /// `SystemSetupInProgress` is non-zero: specialize or OOBE runs.
    pub setup: bool,
    /// `OOBEInProgress` is non-zero: the out-of-box experience runs.
    pub oobe: bool,
}

impl SetupState {
    /// Whether setup has finished: nothing is in progress.
    pub fn done(self) -> bool {
        !self.setup && !self.oobe
    }

    /// The words for what still runs.
    fn describe(self) -> &'static str {
        match (self.setup, self.oobe) {
            (_, true) => "OOBE",
            (true, false) => "specialize",
            (false, false) => "nothing",
        }
    }
}

/// The state in the output of `reg query HKLM\SYSTEM\Setup`: one line per
/// value, `<name> REG_DWORD 0x<n>`. A value that is absent is not in
/// progress, so a guest whose key has neither (an older Windows) is done.
pub fn parse(stdout: &str) -> SetupState {
    let flag = |name: &str| {
        stdout.lines().any(|line| {
            let mut words = line.split_whitespace();
            words.next().is_some_and(|n| n.eq_ignore_ascii_case(name))
                && words.next() == Some("REG_DWORD")
                && words.next().is_some_and(|v| {
                    let hex = v.trim_start_matches("0x").trim_start_matches("0X");
                    u32::from_str_radix(hex, 16).is_ok_and(|n| n != 0)
                })
        })
    };
    SetupState {
        setup: flag("SystemSetupInProgress"),
        oobe: flag("OOBEInProgress"),
    }
}

/// Whether `up` waits for Windows setup on a machine of this OS and
/// profile. Every Windows profile but the legacy agent tier's: `windows-9x`,
/// whose registry has no setup key, and `windows-xp` (NT4 through XP/2003),
/// where NT4 has no `reg.exe` and Windows 2000 has it only from the Support
/// Tools, so the probe could never answer and `up` would wait out the ready
/// timeout and fail.
pub fn applies(os: GuestOs, profile: Option<&str>) -> bool {
    os == GuestOs::Windows && !matches!(profile, Some("windows-9x" | "windows-xp"))
}

/// One look at the guest.
trait Probe {
    /// The setup state, or the error of a probe that got no answer (an
    /// agent away across a specialize restart).
    async fn probe(&self) -> Result<SetupState>;
}

/// What [`settle`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Settled {
    /// Setup had finished at the first probe.
    Already,
    /// Setup finished after this long.
    After(Duration),
}

/// Probe until setup is done, at most `timeout`. `waiting` is called once,
/// with what runs, when the first answer is not done. A probe that fails is
/// asked again; the last failure is in the error when time runs out.
async fn settle(
    guest: &impl Probe,
    timeout: Duration,
    waiting: impl FnOnce(SetupState),
) -> Result<Settled> {
    let start = Instant::now();
    let mut waiting = Some(waiting);
    let mut last: Option<String> = None;
    loop {
        match guest.probe().await {
            Ok(state) if state.done() => {
                return Ok(if waiting.is_some() && last.is_none() {
                    Settled::Already
                } else {
                    Settled::After(start.elapsed())
                });
            }
            Ok(state) => {
                if let Some(say) = waiting.take() {
                    say(state);
                }
                last = Some(format!("{} still runs", state.describe()));
            }
            Err(e) => last = Some(format!("the last probe failed: {e:#}")),
        }
        if start.elapsed() >= timeout {
            bail!(
                "Windows setup did not finish within {} s ({}); a step or a restart now \
                 would break the installation",
                timeout.as_secs(),
                last.unwrap_or_default()
            );
        }
        tokio::time::sleep(POLL).await;
    }
}

/// [`Probe`] over a running machine and its agent.
struct Live<'a> {
    machine: &'a Arc<dyn Machine>,
    /// When the whole wait ends: no probe waits for the agent past it.
    deadline: Instant,
}

impl Probe for Live<'_> {
    async fn probe(&self) -> Result<SetupState> {
        let agent = self
            .machine
            .wait_agent(
                self.deadline
                    .saturating_duration_since(Instant::now())
                    .max(REQUEST),
            )
            .await?;
        let argv = ["reg", "query", r"HKLM\SYSTEM\Setup"];
        let out = agent
            .exec(
                argv.iter().map(|a| a.to_string()).collect(),
                Vec::new(),
                None,
                None,
                REQUEST,
                None,
            )
            .await?;
        if out.exit_code != 0 {
            // No setup key: nothing of setup to wait for.
            return Ok(SetupState {
                setup: false,
                oobe: false,
            });
        }
        Ok(parse(&String::from_utf8_lossy(&out.stdout)))
    }
}

/// `up`'s wait for Windows setup on `machine`, before its provisions and
/// autologon: a no-op on a machine it does not apply to, and one probe on a
/// guest past setup. Fails when setup still runs after the machine's ready
/// timeout.
pub async fn wait(machine: &Arc<dyn Machine>, output: &crate::scripting::OutputSink) -> Result<()> {
    if !applies(machine.guest_os(), machine.profile().as_deref()) {
        return Ok(());
    }
    let name = machine.name().to_string();
    let timeout = machine.ready_timeout();
    let live = Live {
        machine,
        deadline: Instant::now() + timeout,
    };
    let settled = settle(&live, timeout, |state| {
        output(format!(
            "{name}: waiting for Windows setup ({}) to finish before its provisions and \
             autologon\n",
            state.describe()
        ))
    })
    .await
    .map_err(|e| anyhow::anyhow!("{name}: {e:#}"))?;
    if let Settled::After(took) = settled {
        output(format!(
            "{name}: Windows setup finished after {} s\n",
            took.as_secs()
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    const IN_OOBE: &str = "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\Setup\r\n    CmdLine    REG_SZ    oobe\\windeploy.exe\r\n    OOBEInProgress    REG_DWORD    0x1\r\n    SetupType    REG_DWORD    0x2\r\n    SystemSetupInProgress    REG_DWORD    0x1\r\n\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\Setup\\Status\r\n";
    const DONE: &str = "\r\nHKEY_LOCAL_MACHINE\\SYSTEM\\Setup\r\n    CmdLine    REG_SZ    \r\n    OOBEInProgress    REG_DWORD    0x0\r\n    SetupType    REG_DWORD    0x0\r\n    SystemSetupInProgress    REG_DWORD    0x0\r\n";

    #[test]
    fn reg_query_output_is_read() {
        assert_eq!(
            parse(IN_OOBE),
            SetupState {
                setup: true,
                oobe: true
            }
        );
        assert!(parse(DONE).done());
        let specialize = "    SystemSetupInProgress    REG_DWORD    0x1\r\n    OOBEInProgress    REG_DWORD    0x0\r\n";
        assert_eq!(parse(specialize).describe(), "specialize");
        // An older Windows has no OOBEInProgress; a key with neither is done.
        assert!(parse("    SystemSetupInProgress    REG_DWORD    0x0\r\n").done());
        assert!(parse("").done());
        // A string value of the same name is not the flag.
        assert!(parse("    OOBEInProgress    REG_SZ    1\r\n").done());
    }

    #[test]
    fn windows_but_not_9x_waits() {
        assert!(applies(GuestOs::Windows, Some("windows-legacy")));
        assert!(applies(GuestOs::Windows, Some("windows-server")));
        // The legacy agent tier: NT4 has no reg.exe (review F1).
        assert!(!applies(GuestOs::Windows, Some("windows-xp")));
        assert!(applies(GuestOs::Windows, None));
        assert!(!applies(GuestOs::Windows, Some("windows-9x")));
        assert!(!applies(GuestOs::Linux, Some("linux-modern")));
        assert!(!applies(GuestOs::Macos, Some("macos")));
    }

    /// A guest that answers from `answers` in turn, the last one forever.
    struct Fake {
        answers: Mutex<Vec<Result<&'static str, &'static str>>>,
        probes: Mutex<u32>,
    }

    impl Fake {
        fn new(answers: &[Result<&'static str, &'static str>]) -> Self {
            Self {
                answers: Mutex::new(answers.iter().rev().cloned().collect()),
                probes: Mutex::new(0),
            }
        }
    }

    impl Probe for Fake {
        async fn probe(&self) -> Result<SetupState> {
            *self.probes.lock().unwrap() += 1;
            let mut answers = self.answers.lock().unwrap();
            let answer = if answers.len() > 1 {
                answers.pop().unwrap()
            } else {
                answers[0]
            };
            answer.map(parse).map_err(|e| anyhow::anyhow!(e))
        }
    }

    const LONG: Duration = Duration::from_secs(1800);

    #[tokio::test(start_paused = true)]
    async fn a_guest_past_setup_costs_one_probe() {
        let fake = Fake::new(&[Ok(DONE)]);
        let mut said = false;
        let settled = settle(&fake, LONG, |_| said = true).await.unwrap();
        assert_eq!(settled, Settled::Already);
        assert!(!said);
        assert_eq!(*fake.probes.lock().unwrap(), 1);
    }

    /// The 2016 clone of #1472: the agent answers in OOBE, and drops away
    /// once on the way; nothing goes on until setup is done.
    #[tokio::test(start_paused = true)]
    async fn a_guest_in_oobe_is_waited_for_across_a_dropped_probe() {
        let fake = Fake::new(&[Ok(IN_OOBE), Err("agent gone"), Ok(IN_OOBE), Ok(DONE)]);
        let mut said = Vec::new();
        let settled = settle(&fake, LONG, |s| said.push(s)).await.unwrap();
        assert_eq!(settled, Settled::After(POLL * 3));
        assert_eq!(
            said,
            vec![SetupState {
                setup: true,
                oobe: true
            }]
        );
        assert_eq!(*fake.probes.lock().unwrap(), 4);
    }

    #[tokio::test(start_paused = true)]
    async fn setup_that_never_ends_fails_by_name() {
        let fake = Fake::new(&[Ok(IN_OOBE)]);
        let err = settle(&fake, Duration::from_secs(60), |_| {})
            .await
            .unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("did not finish within 60 s"), "{msg}");
        assert!(msg.contains("OOBE still runs"), "{msg}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_guest_that_never_answers_fails_with_the_last_error() {
        let fake = Fake::new(&[Err("no handshake")]);
        let err = settle(&fake, Duration::from_secs(20), |_| {})
            .await
            .unwrap_err();
        assert!(err.to_string().contains("no handshake"), "{err}");
    }
}
