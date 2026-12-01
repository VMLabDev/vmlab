//! The two registry calls the agent makes outside autologon: a DWORD under
//! `HKEY_LOCAL_MACHINE` read, and written with its key created. The RTC
//! flag (PRD §7.3) is their one user.

use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_DWORD, REG_OPTION_NON_VOLATILE,
    RRF_RT_REG_DWORD, RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW,
};

use super::port::wide;

/// A DWORD, or `None` where the key or the value does not exist.
pub fn reg_dword(key: &str, value: &str) -> Result<Option<u32>, String> {
    let k = wide(key);
    let v = wide(value);
    let mut out = 0u32;
    let mut len = std::mem::size_of::<u32>() as u32;
    // SAFETY: a DWORD out-param.
    let rc = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            k.as_ptr(),
            v.as_ptr(),
            RRF_RT_REG_DWORD,
            std::ptr::null_mut(),
            &mut out as *mut u32 as *mut _,
            &mut len,
        )
    };
    match rc {
        ERROR_SUCCESS => Ok(Some(out)),
        ERROR_FILE_NOT_FOUND => Ok(None),
        rc => Err(format!(r"reading HKLM\{key}\{value}: {}", win32(rc))),
    }
}

/// Write a DWORD, creating its key if it does not exist yet — the policy
/// key, on a guest no policy has touched.
pub fn set_reg_dword(key: &str, value: &str, data: u32) -> Result<(), String> {
    let k = wide(key);
    let v = wide(value);
    let mut hkey: HKEY = std::ptr::null_mut();
    // SAFETY: out-handle closed below.
    let rc = unsafe {
        RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            k.as_ptr(),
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
        return Err(format!(r"opening HKLM\{key}: {}", win32(rc)));
    }
    // SAFETY: an open key and four bytes of DWORD.
    let rc = unsafe {
        let rc = RegSetValueExW(
            hkey,
            v.as_ptr(),
            0,
            REG_DWORD,
            &data as *const u32 as *const u8,
            std::mem::size_of::<u32>() as u32,
        );
        RegCloseKey(hkey);
        rc
    };
    if rc != ERROR_SUCCESS {
        return Err(format!(r"writing HKLM\{key}\{value}: {}", win32(rc)));
    }
    Ok(())
}

/// A Win32 error as the system words it, code included.
fn win32(code: u32) -> String {
    std::io::Error::from_raw_os_error(code as i32).to_string()
}
