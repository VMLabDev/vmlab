//! Autologon of a machine's default login at `up` (apps console H7, Q2).
//!
//! A Windows machine whose default `login {}` sets `autologon = true` gets
//! its account logged on at the console session, which is where an app of
//! the console path runs (D3). The agent stores the password as the LSA
//! secret `DefaultPassword` and sets the Winlogon values
//! ([`super::vm_agent::AgentHandle::set_autologon`]). Windows reads them at
//! boot and after a logoff, so a guest that is at the logon screen needs one
//! restart. It runs once the machine's provisions and playbooks are done, so
//! a step can create the account it logs on. `up` restarts the guest when
//! the values changed, or when nobody has logged on within [`GRACE`] of the
//! values being in place, and then waits for the login at the console.
//!
//! The decision loop is [`converge`], over the [`Console`] seam, so it is
//! tested without a guest.

use std::sync::Arc;
use std::time::Duration;

use anyhow::{Result, bail};

use super::machine::Machine;
use super::vm_agent::Logon;
use crate::config::model::{Login, default_login};

/// How long a guest whose values were already in place has to log on by
/// itself before `up` restarts it: the logon of a boot that `up` has just
/// started is still under way when the agent first answers.
pub const GRACE: Duration = Duration::from_secs(120);
/// How often the console session is asked.
const POLL: Duration = Duration::from_secs(2);
/// How long the agent has to answer one request.
const REQUEST: Duration = Duration::from_secs(60);
/// Restarts `up` makes before it gives up. The second is for a fresh clone
/// whose out-of-box experience removed the values on the first restart
/// (the manual's troubleshooting page has the cause).
const MAX_RESTARTS: u32 = 2;

/// The logon a machine's autologon names: its default login, when that
/// login sets `autologon`. `None` when the machine has no autologon.
pub fn wanted(logins: &[Login]) -> Option<Logon> {
    let login = default_login(logins).filter(|l| l.autologon)?;
    Some(Logon {
        user: login.user.clone(),
        secret: login.password.clone().unwrap_or_default(),
        elevated: false,
    })
}

/// Whether the console's account, as the agent reports it (`DOMAIN\user`),
/// is the declared `account` (`DOMAIN\user`, `user@domain` or `user`).
/// Windows names compare without case, and a declared account with no
/// domain, or the local `.`, matches any domain.
pub fn is_account(console: &str, account: &str) -> bool {
    let (console_domain, console_user) = console.rsplit_once('\\').unwrap_or(("", console));
    let (domain, user) = match account.split_once('\\') {
        Some((domain, user)) => (domain, user),
        None => ("", account.split('@').next().unwrap_or(account)),
    };
    console_user.eq_ignore_ascii_case(user)
        && (domain.is_empty() || domain == "." || console_domain.eq_ignore_ascii_case(domain))
}

/// What [`converge`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Outcome {
    /// The account is logged on at the console, after this many restarts.
    LoggedOn { restarts: u32 },
    /// Another account holds the console. Autologon takes effect at its
    /// next logoff or boot; `up` restarts nobody's session.
    Other(String),
}

/// The three things [`converge`] does to a guest.
trait Console {
    /// Put the autologon values in place; whether anything changed.
    async fn set(&self) -> Result<bool>;
    /// The account at the console session, `None` with nobody.
    async fn console(&self) -> Result<Option<String>>;
    /// Restart the guest and wait until its new boot's agent answers.
    async fn restart(&self) -> Result<()>;
}

/// Bring a guest to a console session of `account`: set the values, then
/// restart when they changed or when nobody logged on within `grace`, and
/// after a restart wait up to `timeout` for the logon.
async fn converge(
    guest: &impl Console,
    account: &str,
    grace: Duration,
    timeout: Duration,
) -> Result<Outcome> {
    let mut restarts = 0;
    let mut changed = guest.set().await?;
    let mut limit = grace;
    let mut waited = Duration::ZERO;
    loop {
        match guest.console().await? {
            Some(user) if is_account(&user, account) => return Ok(Outcome::LoggedOn { restarts }),
            Some(user) => return Ok(Outcome::Other(user)),
            None => {}
        }
        if changed || waited >= limit {
            if restarts == MAX_RESTARTS {
                bail!(
                    "nobody is logged on at the console after {restarts} restarts and {} s; \
                     autologon of {account} did not take effect",
                    waited.as_secs()
                );
            }
            guest.restart().await?;
            restarts += 1;
            changed = guest.set().await?;
            limit = timeout;
            waited = Duration::ZERO;
            continue;
        }
        tokio::time::sleep(POLL).await;
        waited += POLL;
    }
}

/// [`Console`] over a running machine and its agent.
struct Live<'a> {
    machine: &'a Arc<dyn Machine>,
    logon: Logon,
}

impl Console for Live<'_> {
    async fn set(&self) -> Result<bool> {
        let agent = self
            .machine
            .wait_agent(self.machine.ready_timeout())
            .await?;
        agent.set_autologon(self.logon.clone(), REQUEST).await
    }

    async fn console(&self) -> Result<Option<String>> {
        let agent = self
            .machine
            .wait_agent(self.machine.ready_timeout())
            .await?;
        agent.console_user(REQUEST).await
    }

    async fn restart(&self) -> Result<()> {
        let before = self.machine.boot_id().await?;
        let _request = self.machine.reboot_guest().await?;
        self.machine
            .wait_rebooted(&before, self.machine.ready_timeout())
            .await?;
        Ok(())
    }
}

/// `up`'s autologon step for `machine`, once its provisioning is done: a
/// no-op without autologon, otherwise [`converge`] with what it did said on
/// `output`. Returns whether the guest was restarted.
pub async fn apply(
    machine: &Arc<dyn Machine>,
    output: &crate::scripting::OutputSink,
) -> Result<bool> {
    let Some(logon) = wanted(&machine.logins()) else {
        return Ok(false);
    };
    let name = machine.name().to_string();
    let account = logon.user.clone();
    let live = Live { machine, logon };
    let outcome = converge(&live, &account, GRACE, machine.ready_timeout())
        .await
        .map_err(|e| anyhow::anyhow!("{name}: autologon: {e:#}"))?;
    let restarted = matches!(outcome, Outcome::LoggedOn { restarts } if restarts > 0);
    match outcome {
        Outcome::LoggedOn { restarts: 0 } => {}
        Outcome::LoggedOn { restarts } => output(format!(
            "{name}: autologon: {account} is logged on at the console (after {restarts} guest \
             restart{})\n",
            if restarts == 1 { "" } else { "s" }
        )),
        Outcome::Other(user) => output(format!(
            "warning: {name}: autologon: {user} is logged on at the console, not {account}; \
             autologon takes effect at the next logoff or boot\n"
        )),
    }
    Ok(restarted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn console_accounts_match_the_declared_account() {
        assert!(is_account(r"WIN11\dev", "dev"));
        assert!(is_account(r"WIN11\Dev", r".\dev"));
        assert!(is_account(r"PROBE\dev", r"probe\DEV"));
        assert!(is_account(r"PROBE\dev", "dev@probe.local"));
        assert!(!is_account(r"PROBE\dev", r"OTHER\dev"));
        assert!(!is_account(r"WIN11\admin", "dev"));
    }

    fn login(label: &str, autologon: bool, default: Option<bool>) -> Login {
        Login {
            label: label.into(),
            user: label.into(),
            password: Some("pw".into()),
            elevated: None,
            default,
            autologon,
            origin: Default::default(),
            span: (0, 0),
        }
    }

    #[test]
    fn only_the_default_login_with_autologon_is_wanted() {
        assert_eq!(wanted(&[login("dev", true, None)]).unwrap().user, "dev");
        assert!(wanted(&[login("dev", false, None)]).is_none());
        assert!(wanted(&[login("dev", true, None), login("admin", false, None)]).is_none());
        let both = [login("dev", true, Some(true)), login("admin", false, None)];
        assert_eq!(wanted(&both).unwrap().secret, "pw");
    }

    /// A guest that logs `dev` on once `logon_after` restarts have
    /// happened, and whose `set` reports a change while `changes` lasts.
    struct Fake {
        changes: Mutex<Vec<bool>>,
        logon_after: Option<u32>,
        other: Option<String>,
        restarts: Mutex<u32>,
    }

    impl Fake {
        fn new(changes: &[bool], logon_after: Option<u32>) -> Self {
            Self {
                changes: Mutex::new(changes.iter().rev().copied().collect()),
                logon_after,
                other: None,
                restarts: Mutex::new(0),
            }
        }
    }

    impl Console for Fake {
        async fn set(&self) -> Result<bool> {
            Ok(self.changes.lock().unwrap().pop().unwrap_or(false))
        }
        async fn console(&self) -> Result<Option<String>> {
            if let Some(other) = &self.other {
                return Ok(Some(other.clone()));
            }
            let restarts = *self.restarts.lock().unwrap();
            Ok(self
                .logon_after
                .filter(|n| restarts >= *n)
                .map(|_| r"WIN11\dev".to_string()))
        }
        async fn restart(&self) -> Result<()> {
            *self.restarts.lock().unwrap() += 1;
            Ok(())
        }
    }

    const LONG: Duration = Duration::from_secs(3600);

    #[tokio::test(start_paused = true)]
    async fn a_logged_on_guest_is_left_alone() {
        let fake = Fake::new(&[false], Some(0));
        let outcome = converge(&fake, "dev", GRACE, LONG).await.unwrap();
        assert_eq!(outcome, Outcome::LoggedOn { restarts: 0 });
    }

    #[tokio::test(start_paused = true)]
    async fn new_values_on_a_guest_at_the_logon_screen_cost_one_restart() {
        let fake = Fake::new(&[true, false], Some(1));
        let outcome = converge(&fake, "dev", GRACE, LONG).await.unwrap();
        assert_eq!(outcome, Outcome::LoggedOn { restarts: 1 });
    }

    #[tokio::test(start_paused = true)]
    async fn unchanged_values_wait_out_the_grace_before_a_restart() {
        let fake = Fake::new(&[false, false], Some(1));
        let outcome = converge(&fake, "dev", GRACE, LONG).await.unwrap();
        assert_eq!(outcome, Outcome::LoggedOn { restarts: 1 });
    }

    /// Values removed again by the first restart (a clone's out-of-box
    /// experience) are written again, and cost a second restart.
    #[tokio::test(start_paused = true)]
    async fn values_lost_across_a_restart_are_written_again() {
        let fake = Fake::new(&[true, true, false], Some(2));
        let outcome = converge(&fake, "dev", GRACE, LONG).await.unwrap();
        assert_eq!(outcome, Outcome::LoggedOn { restarts: 2 });
    }

    #[tokio::test(start_paused = true)]
    async fn a_guest_that_never_logs_on_fails_by_name() {
        let fake = Fake::new(&[true], None);
        let err = converge(&fake, "dev", GRACE, LONG).await.unwrap_err();
        assert!(err.to_string().contains("autologon of dev"), "{err}");
        assert_eq!(*fake.restarts.lock().unwrap(), MAX_RESTARTS);
    }

    #[tokio::test(start_paused = true)]
    async fn another_account_at_the_console_is_reported_not_restarted() {
        let mut fake = Fake::new(&[true], Some(0));
        fake.other = Some(r"WIN11\admin".into());
        let outcome = converge(&fake, "dev", GRACE, LONG).await.unwrap();
        assert_eq!(outcome, Outcome::Other(r"WIN11\admin".into()));
        assert_eq!(*fake.restarts.lock().unwrap(), 0);
    }
}
