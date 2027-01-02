//! The part that asks Windows.

use std::ffi::{OsStr, OsString};
use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};
use std::os::windows::fs::OpenOptionsExt as _;
use std::os::windows::io::AsRawHandle as _;
use std::os::windows::process::CommandExt as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr::{null, null_mut};

use vmlab_windows::{
    Problem, VARIABLE, WSLENV, distribution, exit_code, handed, own_words, quote, words, wslenv,
};
use windows_sys::Win32::Foundation::{ERROR_SUCCESS, TRUE};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_FLAG_BACKUP_SEMANTICS, FILE_NAME_NORMALIZED, GetFinalPathNameByHandleW,
};
use windows_sys::Win32::System::Console::{CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler};
use windows_sys::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey,
    RegGetValueW, RegOpenKeyExW,
};
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::core::BOOL;

/// Where WSL keeps its distributions, for the user, and itself, for the computer.
const LXSS: &str = r"Software\Microsoft\Windows\CurrentVersion\Lxss";

pub fn run() -> Result<i32, Problem> {
    let id = own_distribution()?;
    if !has_key(HKEY_CURRENT_USER, &format!(r"{LXSS}\{id}")) {
        return Err(Problem::Removed);
    }
    let wsl = wsl().ok_or(Problem::NoWsl)?;
    let mut command = Command::new(wsl);
    for word in words(&id, []) {
        raw(&mut command, OsStr::new(word));
    }
    let program = std::env::current_exe().unwrap_or_default();
    for word in own_words(&program, std::env::args_os().skip(1)) {
        raw(&mut command, &word);
    }
    let own = std::env::var_os(WSLENV).map(|own| own.to_string_lossy().into_owned());
    command
        .env(VARIABLE, handed(&folder()))
        .env(WSLENV, wslenv(own.as_deref()));
    // SAFETY: the handler is a function of this program and uses no data.
    unsafe { SetConsoleCtrlHandler(Some(on_control), TRUE) };
    let status = command.status();
    let status = status.map_err(|error| Problem::NotStarted(error.to_string()))?;
    exit_code(status.code())
}

/// Ctrl-C goes to all programs of the console. vmlab decides what it does, and this
/// program waits for it.
unsafe extern "system" fn on_control(event: u32) -> BOOL {
    BOOL::from(event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT)
}

fn raw(command: &mut Command, word: &OsStr) {
    let letters: Vec<u16> = word.encode_wide().collect();
    match quote(&letters) {
        Some(quoted) => command.raw_arg(OsString::from_wide(&quoted)),
        None => command.raw_arg(word),
    };
}

/// The id beside this program, which the installer wrote (C5).
fn own_distribution() -> Result<String, Problem> {
    let own = std::env::current_exe().unwrap_or_default();
    let file = own.with_file_name("distribution");
    let text = std::fs::read_to_string(&file).unwrap_or_default();
    distribution(&text)
        .map(str::to_owned)
        .ok_or_else(|| Problem::NoDistribution(file.display().to_string()))
}

/// The present folder as Windows really names it. Without an answer as the caller
/// named it: then vmlab says what is wrong with it.
fn folder() -> String {
    let folder = std::env::current_dir().unwrap_or_default();
    let real = real_path(&folder).unwrap_or_else(|| folder.into_os_string());
    real.to_string_lossy().into_owned()
}

fn real_path(folder: &Path) -> Option<OsString> {
    let open = std::fs::OpenOptions::new()
        // Only to ask for its name.
        .access_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
        .open(folder)
        .ok()?;
    text(|buffer, size| {
        // SAFETY: the handle is open, and the buffer has this size.
        unsafe {
            GetFinalPathNameByHandleW(open.as_raw_handle(), buffer, size, FILE_NAME_NORMALIZED)
        }
    })
}

/// `wsl.exe` by its full path: that of the package of Microsoft, and else the one that
/// Windows brings (C1).
fn wsl() -> Option<PathBuf> {
    let package = value(
        HKEY_LOCAL_MACHINE,
        &format!(r"{LXSS}\MSI"),
        "InstallLocation",
    );
    let windows = text(|buffer, size| {
        // SAFETY: the buffer has this size.
        unsafe { GetSystemDirectoryW(buffer, size) }
    });
    let folders = [package, windows].into_iter().flatten().map(PathBuf::from);
    folders
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join("wsl.exe"))
        .find(|wsl| wsl.is_file())
}

/// Calls a function of Windows that fills a buffer and answers with the length, or with
/// the size that it needs.
fn text(fill: impl Fn(*mut u16, u32) -> u32) -> Option<OsString> {
    let mut buffer = vec![0_u16; 512];
    loop {
        let length = fill(buffer.as_mut_ptr(), buffer.len() as u32) as usize;
        match length {
            0 => return None,
            _ if length < buffer.len() => return Some(OsString::from_wide(&buffer[..length])),
            _ => buffer.resize(length + 1, 0),
        }
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

fn has_key(root: HKEY, path: &str) -> bool {
    let mut key = null_mut();
    // SAFETY: the path ends with 0, and the key is closed when it was opened.
    unsafe {
        let is_open = RegOpenKeyExW(root, wide(path).as_ptr(), 0, KEY_READ, &mut key);
        is_open == ERROR_SUCCESS && RegCloseKey(key) == ERROR_SUCCESS
    }
}

fn value(root: HKEY, path: &str, name: &str) -> Option<OsString> {
    let mut buffer = vec![0_u16; 1024];
    let mut size = (buffer.len() * 2) as u32;
    // SAFETY: both texts end with 0, and the buffer has this size in bytes.
    let result = unsafe {
        RegGetValueW(
            root,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            RRF_RT_REG_SZ,
            null::<u32>().cast_mut(),
            buffer.as_mut_ptr().cast(),
            &mut size,
        )
    };
    let length = (size as usize / 2).checked_sub(1)?;
    (result == ERROR_SUCCESS).then(|| OsString::from_wide(&buffer[..length]))
}
