//! Windows SMB credential records. Only the writer calls Windows APIs.

use std::io;
use std::net::Ipv4Addr;

use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_DOMAIN_PASSWORD, CRED_TYPE_GENERIC, CREDENTIALW,
};

pub const TARGET: &str = "vmlab-smb";

/// The user name of the domain password record: `<gateway>\<user>`. With a
/// bare name the redirector finds the record but cannot use it as SYSTEM: it
/// fails with STATUS_NO_SUCH_LOGON_SESSION, and `net use` reports error 1223.
/// A name that has a domain already stays as it is.
fn domain_user(gateway: Ipv4Addr, user: &str) -> String {
    if user.contains('\\') {
        user.to_owned()
    } else {
        format!(r"{gateway}\{user}")
    }
}

/// The redirector uses the domain password. SYSTEM reads the generic copy
/// to authenticate new logons, including after a guest-initiated reboot. That
/// copy keeps the bare name: `connect` gives it to WNetAddConnection2W
/// together with the password, so Windows looks up no record.
pub fn write_credentials(
    gateway: Ipv4Addr,
    user: &str,
    password: &mut [u16],
    mut write: impl FnMut(&CREDENTIALW) -> io::Result<()>,
) -> io::Result<()> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut server = wide(&gateway.to_string());
    let mut domain_username = wide(&domain_user(gateway, user));
    let mut username = wide(user);
    let mut target = wide(TARGET);
    let mut ipc = wide(&format!(r"\\{gateway}\IPC$"));
    // The domain password excludes the terminator. WNet needs it in the copy.
    let mut cred = CREDENTIALW {
        Type: CRED_TYPE_DOMAIN_PASSWORD,
        TargetName: server.as_mut_ptr(),
        UserName: domain_username.as_mut_ptr(),
        CredentialBlob: password.as_mut_ptr().cast(),
        CredentialBlobSize: ((password.len() - 1) * 2) as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    write(&cred)?;
    cred.Type = CRED_TYPE_GENERIC;
    cred.TargetName = target.as_mut_ptr();
    cred.UserName = username.as_mut_ptr();
    cred.Comment = ipc.as_mut_ptr();
    cred.CredentialBlobSize += 2;
    write(&cred)
}

#[test]
fn system_and_new_logons_keep_credentials_across_guest_reboots() {
    let mut records = Vec::new();
    write_credentials(Ipv4Addr::LOCALHOST, "user", &mut [0], |cred| {
        records.push((cred.Type, cred.Persist));
        Ok(())
    })
    .unwrap();
    assert_eq!(
        records,
        [
            (CRED_TYPE_DOMAIN_PASSWORD, CRED_PERSIST_LOCAL_MACHINE),
            (CRED_TYPE_GENERIC, CRED_PERSIST_LOCAL_MACHINE),
        ]
    );
}

#[test]
fn only_the_domain_record_has_a_qualified_user_name() {
    let names = |user: &str| {
        let mut records = Vec::new();
        write_credentials(Ipv4Addr::new(10, 0, 0, 1), user, &mut [0], |cred| {
            // SAFETY: write_credentials passes terminated names that live
            // through this call.
            let name: Vec<u16> = unsafe {
                (0..)
                    .map(|i| *cred.UserName.add(i))
                    .take_while(|c| *c != 0)
                    .collect()
            };
            records.push((cred.Type, String::from_utf16(&name).unwrap()));
            Ok(())
        })
        .unwrap();
        records
    };
    assert_eq!(
        names("user"),
        [
            (CRED_TYPE_DOMAIN_PASSWORD, r"10.0.0.1\user".to_string()),
            (CRED_TYPE_GENERIC, "user".to_string()),
        ]
    );
    assert_eq!(
        names(r"CORP\user"),
        [
            (CRED_TYPE_DOMAIN_PASSWORD, r"CORP\user".to_string()),
            (CRED_TYPE_GENERIC, r"CORP\user".to_string()),
        ]
    );
}
