//! Autologon of the machine's default login (apps console H7): what the
//! Winlogon values and the LSA secret must become for Windows to log an
//! account on at the console at boot and after a logoff.
//!
//! The decisions are here, compiled and tested on every host. The Windows
//! half (`windows/autologon.rs`) only reads the current state and performs
//! the steps. The password goes into the LSA secret `DefaultPassword` and
//! never into a registry value: a plain `DefaultPassword` value is removed,
//! because Winlogon prefers it to the secret.

/// The Winlogon key under `HKLM`.
pub const WINLOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
/// The LSA secret Winlogon reads the autologon password from.
pub const SECRET: &str = "DefaultPassword";

pub const AUTO_ADMIN_LOGON: &str = "AutoAdminLogon";
pub const DEFAULT_USER_NAME: &str = "DefaultUserName";
pub const DEFAULT_DOMAIN_NAME: &str = "DefaultDomainName";
/// A plain-text password value. Winlogon reads it before the secret.
pub const PLAIN_PASSWORD: &str = "DefaultPassword";
/// Counts autologons down and turns autologon off at zero.
pub const AUTO_LOGON_COUNT: &str = "AutoLogonCount";

/// What the guest holds now. `None` is a value or secret that is absent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Current {
    pub auto_admin_logon: Option<String>,
    pub user_name: Option<String>,
    pub domain_name: Option<String>,
    pub plain_password: bool,
    pub auto_logon_count: bool,
    pub secret: Option<String>,
}

/// One write the guest needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Set a `REG_SZ` value under [`WINLOGON`].
    SetValue(&'static str, String),
    /// Remove a value under [`WINLOGON`].
    DeleteValue(&'static str),
    /// Store the LSA secret [`SECRET`].
    StoreSecret(String),
}

/// The Winlogon user and domain for a declared account: `DOMAIN\user` gives
/// both, `user@domain` is a UPN that Winlogon takes as the user with an
/// empty domain, and a bare `user` (or `.\user`) is a local account of
/// `computer`.
pub fn split_account(account: &str, computer: &str) -> (String, String) {
    match account.split_once('\\') {
        Some((".", user)) | Some(("", user)) => (user.to_string(), computer.to_string()),
        Some((domain, user)) => (user.to_string(), domain.to_string()),
        None if account.contains('@') => (account.to_string(), String::new()),
        None => (account.to_string(), computer.to_string()),
    }
}

/// The steps that make `current` log `account` on with `secret`, in the
/// order they are performed: the secret before the switch, so Winlogon never
/// sees `AutoAdminLogon` with a stale password. Empty when nothing differs.
pub fn plan(current: &Current, account: &str, secret: &str, computer: &str) -> Vec<Step> {
    let (user, domain) = split_account(account, computer);
    let mut steps = Vec::new();
    if current.secret.as_deref() != Some(secret) {
        steps.push(Step::StoreSecret(secret.to_string()));
    }
    if current.plain_password {
        steps.push(Step::DeleteValue(PLAIN_PASSWORD));
    }
    if current.auto_logon_count {
        steps.push(Step::DeleteValue(AUTO_LOGON_COUNT));
    }
    if !same_name(current.user_name.as_deref(), &user) {
        steps.push(Step::SetValue(DEFAULT_USER_NAME, user));
    }
    if !same_name(current.domain_name.as_deref(), &domain) {
        steps.push(Step::SetValue(DEFAULT_DOMAIN_NAME, domain));
    }
    if current.auto_admin_logon.as_deref() != Some("1") {
        steps.push(Step::SetValue(AUTO_ADMIN_LOGON, "1".to_string()));
    }
    steps
}

/// Windows account and domain names compare without case.
fn same_name(current: Option<&str>, wanted: &str) -> bool {
    current.is_some_and(|c| c.eq_ignore_ascii_case(wanted))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(user: &str, domain: &str, secret: &str) -> Current {
        Current {
            auto_admin_logon: Some("1".into()),
            user_name: Some(user.into()),
            domain_name: Some(domain.into()),
            plain_password: false,
            auto_logon_count: false,
            secret: Some(secret.into()),
        }
    }

    #[test]
    fn accounts_split_into_winlogon_user_and_domain() {
        assert_eq!(
            split_account(r"PROBE\dev", "WIN11"),
            ("dev".into(), "PROBE".into())
        );
        assert_eq!(
            split_account("dev", "WIN11"),
            ("dev".into(), "WIN11".into())
        );
        assert_eq!(
            split_account(r".\dev", "WIN11"),
            ("dev".into(), "WIN11".into())
        );
        assert_eq!(
            split_account("dev@probe.local", "WIN11"),
            ("dev@probe.local".into(), String::new())
        );
    }

    #[test]
    fn a_fresh_guest_gets_the_secret_first_and_the_switch_last() {
        assert_eq!(
            plan(&Current::default(), "dev", "pw", "WIN11"),
            vec![
                Step::StoreSecret("pw".into()),
                Step::SetValue(DEFAULT_USER_NAME, "dev".into()),
                Step::SetValue(DEFAULT_DOMAIN_NAME, "WIN11".into()),
                Step::SetValue(AUTO_ADMIN_LOGON, "1".into()),
            ]
        );
    }

    #[test]
    fn a_guest_already_set_needs_nothing() {
        assert!(plan(&set("Dev", "win11", "pw"), "dev", "pw", "WIN11").is_empty());
    }

    #[test]
    fn a_plain_password_and_a_countdown_are_removed() {
        let mut current = set("dev", "WIN11", "pw");
        current.plain_password = true;
        current.auto_logon_count = true;
        assert_eq!(
            plan(&current, "dev", "pw", "WIN11"),
            vec![
                Step::DeleteValue(PLAIN_PASSWORD),
                Step::DeleteValue(AUTO_LOGON_COUNT),
            ]
        );
    }

    #[test]
    fn only_what_differs_is_written() {
        let mut current = set("dev", "WIN11", "old");
        current.auto_admin_logon = Some("0".into());
        assert_eq!(
            plan(&current, r"PROBE\dev", "new", "WIN11"),
            vec![
                Step::StoreSecret("new".into()),
                Step::SetValue(DEFAULT_DOMAIN_NAME, "PROBE".into()),
                Step::SetValue(AUTO_ADMIN_LOGON, "1".into()),
            ]
        );
    }
}
