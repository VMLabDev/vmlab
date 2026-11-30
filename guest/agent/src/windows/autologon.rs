//! Autologon on a Windows guest (apps console H7): read the Winlogon values
//! and the LSA secret, perform the steps `crate::autologon::plan` decides,
//! and say who is logged on at the console session. The one policy value
//! the plan sets, `EnableFirstLogonAnimation`, is under [`POLICIES`].
//!
//! The agent runs as LocalSystem, which may open the LSA policy for secrets
//! and write under `HKLM`.

use vmlab_agent_proto::Logon;
use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::Security::Authentication::Identity::{
    LSA_HANDLE, LSA_OBJECT_ATTRIBUTES, LSA_UNICODE_STRING, LsaClose, LsaFreeMemory,
    LsaNtStatusToWinError, LsaOpenPolicy, LsaRetrievePrivateData, LsaStorePrivateData,
    POLICY_CREATE_SECRET, POLICY_GET_PRIVATE_INFORMATION,
};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_QUERY_VALUE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD,
    REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW,
    RegQueryValueExW, RegSetValueExW,
};
use windows_sys::Win32::System::RemoteDesktop::{
    WTS_CURRENT_SERVER_HANDLE, WTSDomainName, WTSFreeMemory, WTSGetActiveConsoleSessionId,
    WTSQuerySessionInformationW, WTSUserName,
};
use windows_sys::Win32::System::SystemInformation::{ComputerNameNetBIOS, GetComputerNameExW};

use super::port::wide;
use crate::autologon::{
    AUTO_ADMIN_LOGON, AUTO_LOGON_COUNT, Current, DEFAULT_DOMAIN_NAME, DEFAULT_USER_NAME,
    FIRST_LOGON_ANIMATION, PLAIN_PASSWORD, Step, plan,
};

/// The Winlogon key under `HKLM`.
const WINLOGON: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Winlogon";
/// The System policies key under `HKLM`.
const POLICIES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System";
/// The LSA secret Winlogon reads the autologon password from.
const SECRET: &str = "DefaultPassword";

/// Make Windows log `logon`'s account on at the console. Returns whether
/// anything was written.
pub fn set(logon: &Logon) -> Result<bool, String> {
    let computer = computer_name()?;
    let current = read_current()?;
    let steps = plan(&current, &logon.user, &logon.secret, &computer);
    for step in &steps {
        match step {
            Step::StoreSecret(secret) => store_secret(secret)?,
            Step::SetValue(name, data) => set_value(name, data)?,
            Step::DeleteValue(name) => delete_value(name)?,
            Step::SetPolicy(name, data) => set_policy(name, *data)?,
        }
    }
    Ok(!steps.is_empty())
}

/// The account at the console session as `DOMAIN\user`, or `None` when the
/// console has nobody logged on.
pub fn console_user() -> Result<Option<String>, String> {
    // SAFETY: no arguments.
    let session = unsafe { WTSGetActiveConsoleSessionId() };
    if session == u32::MAX {
        return Ok(None);
    }
    let user = session_string(session, WTSUserName)?;
    if user.is_empty() {
        return Ok(None);
    }
    let domain = session_string(session, WTSDomainName)?;
    Ok(Some(if domain.is_empty() {
        user
    } else {
        format!(r"{domain}\{user}")
    }))
}

fn session_string(session: u32, class: i32) -> Result<String, String> {
    let mut buf: windows_sys::core::PWSTR = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: out-buffer freed with WTSFreeMemory below.
    let ok = unsafe {
        WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            session,
            class,
            &mut buf,
            &mut len,
        )
    };
    if ok == 0 {
        return Err(format!(
            "WTSQuerySessionInformation: {}",
            std::io::Error::last_os_error()
        ));
    }
    let text = pwstr(buf);
    // SAFETY: the buffer WTSQuerySessionInformationW returned.
    unsafe { WTSFreeMemory(buf as *mut _) };
    Ok(text)
}

fn computer_name() -> Result<String, String> {
    let mut buf = vec![0u16; 64];
    let mut len = buf.len() as u32;
    // SAFETY: a wide buffer of `len` characters.
    let ok = unsafe { GetComputerNameExW(ComputerNameNetBIOS, buf.as_mut_ptr(), &mut len) };
    if ok == 0 {
        return Err(format!(
            "reading the computer name: {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(String::from_utf16_lossy(&buf[..len as usize]))
}

fn read_current() -> Result<Current, String> {
    Ok(Current {
        auto_admin_logon: get_value(AUTO_ADMIN_LOGON)?,
        user_name: get_value(DEFAULT_USER_NAME)?,
        domain_name: get_value(DEFAULT_DOMAIN_NAME)?,
        plain_password: get_value(PLAIN_PASSWORD)?.is_some(),
        auto_logon_count: get_value(AUTO_LOGON_COUNT)?.is_some(),
        secret: retrieve_secret()?,
        first_logon_animation: get_policy(FIRST_LOGON_ANIMATION)?,
    })
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        // SAFETY: a key this module opened.
        unsafe { RegCloseKey(self.0) };
    }
}

fn open_winlogon(access: u32) -> Result<Key, String> {
    open_key(WINLOGON, access)
}

fn open_key(key_path: &str, access: u32) -> Result<Key, String> {
    let path = wide(key_path);
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: out-handle owned by `Key`.
    let rc = unsafe {
        RegOpenKeyExW(
            HKEY_LOCAL_MACHINE,
            path.as_ptr(),
            0,
            access | KEY_WOW64_64KEY,
            &mut hkey,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(r"opening HKLM\{key_path}: {}", win32(rc)));
    }
    Ok(Key(hkey))
}

/// A `DWORD` under [`POLICIES`], `None` where the key or the value is
/// absent, unreadable or not a `DWORD`: the plan then writes it.
fn get_policy(name: &str) -> Result<Option<u32>, String> {
    let key = match open_key(POLICIES, KEY_QUERY_VALUE) {
        Ok(key) => key,
        Err(_) => return Ok(None),
    };
    let v = wide(name);
    let mut kind = 0u32;
    let mut data = [0u8; 4];
    let mut len = data.len() as u32;
    // SAFETY: a fetch into a four-byte buffer whose size is passed.
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            v.as_ptr(),
            std::ptr::null(),
            &mut kind,
            data.as_mut_ptr(),
            &mut len,
        )
    };
    if rc != ERROR_SUCCESS || kind != REG_DWORD || len != 4 {
        return Ok(None);
    }
    Ok(Some(u32::from_le_bytes(data)))
}

/// Write a `DWORD` under [`POLICIES`], creating the key where it is absent.
fn set_policy(name: &str, data: u32) -> Result<(), String> {
    let path = wide(POLICIES);
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: out-handle owned by `Key`.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            path.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE | KEY_WOW64_64KEY,
            std::ptr::null(),
            &mut hkey,
            std::ptr::null_mut(),
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(r"opening HKLM\{POLICIES}: {}", win32(rc)));
    }
    let key = Key(hkey);
    let v = wide(name);
    let bytes = data.to_le_bytes();
    // SAFETY: an open key and a four-byte DWORD with its size.
    let rc = unsafe { RegSetValueExW(key.0, v.as_ptr(), 0, REG_DWORD, bytes.as_ptr(), 4) };
    if rc != ERROR_SUCCESS {
        return Err(format!(r"writing HKLM\{POLICIES}\{name}: {}", win32(rc)));
    }
    Ok(())
}

/// A value of the Winlogon key as text, `None` where it is absent. A
/// `DWORD` (some tools write `AutoLogonCount` as one) reads as its number.
fn get_value(name: &str) -> Result<Option<String>, String> {
    let key = open_winlogon(KEY_QUERY_VALUE)?;
    let v = wide(name);
    let mut kind = 0u32;
    let mut len = 0u32;
    // SAFETY: a size query.
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            v.as_ptr(),
            std::ptr::null(),
            &mut kind,
            std::ptr::null_mut(),
            &mut len,
        )
    };
    match rc {
        ERROR_SUCCESS => {}
        ERROR_FILE_NOT_FOUND => return Ok(None),
        rc => return Err(format!(r"reading HKLM\{WINLOGON}\{name}: {}", win32(rc))),
    }
    let mut buf = vec![0u8; len as usize + 2];
    // SAFETY: a fetch into a buffer of at least `len` bytes.
    let rc = unsafe {
        RegQueryValueExW(
            key.0,
            v.as_ptr(),
            std::ptr::null(),
            &mut kind,
            buf.as_mut_ptr(),
            &mut len,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(r"reading HKLM\{WINLOGON}\{name}: {}", win32(rc)));
    }
    buf.truncate(len as usize);
    if kind == REG_SZ {
        let wide: Vec<u16> = buf
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        return Ok(Some(
            String::from_utf16_lossy(&wide)
                .trim_end_matches('\0')
                .to_string(),
        ));
    }
    if buf.len() == 4 {
        return Ok(Some(
            u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]).to_string(),
        ));
    }
    Ok(Some(String::new()))
}

fn set_value(name: &str, data: &str) -> Result<(), String> {
    let key = open_winlogon(KEY_SET_VALUE)?;
    let v = wide(name);
    let d = wide(data);
    // SAFETY: an open key and a NUL-terminated wide string with its size.
    let rc = unsafe {
        RegSetValueExW(
            key.0,
            v.as_ptr(),
            0,
            REG_SZ,
            d.as_ptr() as *const u8,
            (d.len() * 2) as u32,
        )
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(r"writing HKLM\{WINLOGON}\{name}: {}", win32(rc)));
    }
    Ok(())
}

fn delete_value(name: &str) -> Result<(), String> {
    let key = open_winlogon(KEY_SET_VALUE)?;
    let v = wide(name);
    // SAFETY: an open key.
    let rc = unsafe { RegDeleteValueW(key.0, v.as_ptr()) };
    match rc {
        ERROR_SUCCESS | ERROR_FILE_NOT_FOUND => Ok(()),
        rc => Err(format!(r"removing HKLM\{WINLOGON}\{name}: {}", win32(rc))),
    }
}

struct Policy(LSA_HANDLE);

impl Drop for Policy {
    fn drop(&mut self) {
        // SAFETY: a policy handle this module opened.
        unsafe { LsaClose(self.0) };
    }
}

fn open_policy(access: u32) -> Result<Policy, String> {
    let attrs = LSA_OBJECT_ATTRIBUTES {
        Length: std::mem::size_of::<LSA_OBJECT_ATTRIBUTES>() as u32,
        ..Default::default()
    };
    let mut handle: LSA_HANDLE = 0;
    // SAFETY: zeroed attributes, as LsaOpenPolicy requires, and an
    // out-handle owned by `Policy`.
    let status = unsafe { LsaOpenPolicy(std::ptr::null(), &attrs, access, &mut handle) };
    if status != 0 {
        return Err(format!("opening the LSA policy: {}", nt(status)));
    }
    Ok(Policy(handle))
}

/// A wide string as an `LSA_UNICODE_STRING` over `buf`, which must outlive
/// it. `buf` carries no NUL.
fn lsa_string(buf: &mut [u16]) -> LSA_UNICODE_STRING {
    let bytes = (buf.len() * 2) as u16;
    LSA_UNICODE_STRING {
        Length: bytes,
        MaximumLength: bytes,
        Buffer: buf.as_mut_ptr(),
    }
}

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn retrieve_secret() -> Result<Option<String>, String> {
    let policy = open_policy(POLICY_GET_PRIVATE_INFORMATION as u32)?;
    let mut name = utf16(SECRET);
    let key = lsa_string(&mut name);
    let mut data: *mut LSA_UNICODE_STRING = std::ptr::null_mut();
    // SAFETY: the out-pointer is freed with LsaFreeMemory below.
    let status = unsafe { LsaRetrievePrivateData(policy.0, &key, &mut data) };
    if status != 0 {
        // STATUS_OBJECT_NAME_NOT_FOUND: no secret stored yet.
        if unsafe { LsaNtStatusToWinError(status) } == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(format!("reading the LSA secret {SECRET}: {}", nt(status)));
    }
    if data.is_null() {
        return Ok(None);
    }
    // SAFETY: LSA returned a string of `Length` bytes.
    let text = unsafe {
        let s = &*data;
        let chars = std::slice::from_raw_parts(s.Buffer, (s.Length / 2) as usize);
        let text = String::from_utf16_lossy(chars);
        LsaFreeMemory(data as *const _);
        text
    };
    Ok(Some(text))
}

fn store_secret(secret: &str) -> Result<(), String> {
    let policy = open_policy(POLICY_CREATE_SECRET as u32)?;
    let mut name = utf16(SECRET);
    let key = lsa_string(&mut name);
    let mut value = utf16(secret);
    let data = lsa_string(&mut value);
    // SAFETY: both strings outlive the call.
    let status = unsafe { LsaStorePrivateData(policy.0, &key, &data) };
    if status != 0 {
        return Err(format!("storing the LSA secret {SECRET}: {}", nt(status)));
    }
    Ok(())
}

fn pwstr(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    // SAFETY: a NUL-terminated wide string the API returned.
    unsafe {
        let mut len = 0;
        while *p.add(len) != 0 {
            len += 1;
        }
        String::from_utf16_lossy(std::slice::from_raw_parts(p, len))
    }
}

fn win32(code: u32) -> String {
    std::io::Error::from_raw_os_error(code as i32).to_string()
}

fn nt(status: i32) -> String {
    // SAFETY: a pure conversion.
    win32(unsafe { LsaNtStatusToWinError(status) })
}
