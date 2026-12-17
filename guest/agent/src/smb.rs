//! Windows SMB credential records. Only the writer calls Windows APIs.

use std::io;
use std::net::Ipv4Addr;

use windows_sys::Win32::Security::Credentials::{
    CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_DOMAIN_PASSWORD, CRED_TYPE_GENERIC, CREDENTIALW,
};

pub const TARGET: &str = "vmlab-smb";

/// The redirector uses the domain password. SYSTEM reads the generic copy
/// to authenticate new logons, including after a guest-initiated reboot.
pub fn write_credentials(
    gateway: Ipv4Addr,
    user: &str,
    password: &mut [u16],
    mut write: impl FnMut(&CREDENTIALW) -> io::Result<()>,
) -> io::Result<()> {
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let mut server = wide(&gateway.to_string());
    let mut username = wide(user);
    let mut target = wide(TARGET);
    let mut ipc = wide(&format!(r"\\{gateway}\IPC$"));
    // The domain password excludes the terminator. WNet needs it in the copy.
    let mut cred = CREDENTIALW {
        Type: CRED_TYPE_DOMAIN_PASSWORD,
        TargetName: server.as_mut_ptr(),
        UserName: username.as_mut_ptr(),
        CredentialBlob: password.as_mut_ptr().cast(),
        CredentialBlobSize: ((password.len() - 1) * 2) as u32,
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    write(&cred)?;
    cred.Type = CRED_TYPE_GENERIC;
    cred.TargetName = target.as_mut_ptr();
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
