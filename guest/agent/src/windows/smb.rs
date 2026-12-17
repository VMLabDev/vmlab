//! Windows SMB authentication (§7.5). SYSTEM's private entries must survive
//! guest reboots because only up runs the mount plan. Other logons get IPC$.

use std::io::{self, Read};
use std::ptr::null_mut;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_FILE_NOT_FOUND, ERROR_SUCCESS, HANDLE,
};
use windows_sys::Win32::NetworkManagement::WNet::{
    NETRESOURCEW, RESOURCETYPE_ANY, WNetAddConnection2W,
};
use windows_sys::Win32::Security::Credentials::{
    CRED_TYPE_GENERIC, CredFree, CredReadW, CredWriteW,
};
use windows_sys::Win32::Security::{ImpersonateLoggedOnUser, RevertToSelf};
use windows_sys::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, KEY_SET_VALUE, RegCloseKey, RegDeleteValueW, RegOpenKeyExW,
};
use windows_sys::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTSEnumerateSessionsW, WTSFreeMemory, WTSQueryUserToken,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::port::wide;
use super::proc::Owned;
use crate::logon::wipe;
use crate::smb::TARGET;

/// Remove the two public copies left by older versions before mapping.
fn retire_public_copies() -> io::Result<()> {
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Run");
    let mut handle = null_mut();
    // SAFETY: terminated names, closing only a successfully opened key.
    let status = unsafe {
        match RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            key.as_ptr(),
            0,
            KEY_SET_VALUE,
            &mut handle,
        ) {
            ERROR_SUCCESS => {
                let result = RegDeleteValueW(handle, wide("vmlab-shares").as_ptr());
                RegCloseKey(handle);
                result
            }
            error => error,
        }
    };
    if !matches!(status, ERROR_SUCCESS | ERROR_FILE_NOT_FOUND) {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    match std::fs::remove_file(r"C:\Users\Public\Desktop\vmlab-shares.cmd") {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

/// Run by the host through exec as SYSTEM. The redirector uses the domain
/// entry. Only the generic entry can be read back by SYSTEM for new logons.
pub fn install(args: &[String]) -> io::Result<()> {
    let [gateway, user] = args else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let gateway: std::net::Ipv4Addr = gateway.parse().map_err(|_| io::ErrorKind::InvalidInput)?;
    retire_public_copies()?;
    let mut bytes = Vec::new();
    io::stdin().take(513).read_to_end(&mut bytes)?;
    if bytes.is_empty() || bytes.len() > 512 || !bytes.is_ascii() || bytes.contains(&0) {
        wipe(&mut bytes);
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let mut password: Vec<u16> = bytes.iter().copied().map(u16::from).chain([0]).collect();
    wipe(&mut bytes);
    let result = crate::smb::write_credentials(gateway, user, &mut password, |cred| {
        // SAFETY: write_credentials keeps each field alive through this call.
        if unsafe { CredWriteW(cred, 0) } == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        }
    });
    wipe(&mut password);
    result?;

    // A desktop may already be open when the host sends the credential.
    let mut sessions = null_mut();
    let mut count = 0;
    // SAFETY: WTS owns the array until we release it below.
    unsafe {
        if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut sessions, &mut count) != 0 {
            for i in 0..count {
                connect_session((*sessions.add(i as usize)).SessionId);
            }
            WTSFreeMemory(sessions.cast());
        }
    }
    Ok(())
}

pub fn connect_session(session: u32) {
    let mut token = Owned(null_mut());
    // SAFETY: token owns the returned handle on success.
    if unsafe { WTSQueryUserToken(session, &mut token.0) } != 0 {
        // UAC gives the elevated and filtered tokens separate SMB sessions.
        let linked = super::logon::linked_primary(token.0).map(Owned);
        connect(token);
        if let Some(linked) = linked {
            connect(linked);
        }
    }
}

/// A network logon cannot store credentials. Establish IPC$ before spawning
/// as that user, bounding the wait while the logon cache is locked.
pub fn connect_logon(token: HANDLE) {
    let mut copy = Owned(null_mut());
    // SAFETY: duplicate the borrowed token so the worker can outlive the wait.
    unsafe {
        let process = GetCurrentProcess();
        if DuplicateHandle(
            process,
            token,
            process,
            &mut copy.0,
            0,
            0,
            DUPLICATE_SAME_ACCESS,
        ) == 0
        {
            return;
        }
    }
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        connect(copy);
        let _ = tx.send(());
    });
    let _ = rx.recv_timeout(Duration::from_secs(15));
}

fn connect(token: Owned) {
    let mut entry = null_mut();
    // SAFETY: read as SYSTEM before impersonating. The credential and all
    // its fields stay allocated until CredFree. Never run a user command.
    unsafe {
        if CredReadW(wide(TARGET).as_ptr(), CRED_TYPE_GENERIC, 0, &mut entry) == 0 {
            return;
        }
        let cred = &*entry;
        let size = cred.CredentialBlobSize as usize;
        if !cred.Comment.is_null()
            && !cred.UserName.is_null()
            && !cred.CredentialBlob.is_null()
            && size >= 4
            && size.is_multiple_of(2)
            && cred
                .CredentialBlob
                .add(size - 2)
                .cast::<u16>()
                .read_unaligned()
                == 0
            && ImpersonateLoggedOnUser(token.0) != 0
        {
            let resource = NETRESOURCEW {
                dwType: RESOURCETYPE_ANY,
                lpRemoteName: cred.Comment,
                ..Default::default()
            };
            WNetAddConnection2W(&resource, cred.CredentialBlob.cast(), cred.UserName, 0);
            if RevertToSelf() == 0 {
                std::process::abort();
            }
        }
        CredFree(entry.cast());
    }
}
