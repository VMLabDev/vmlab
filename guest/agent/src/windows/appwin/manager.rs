//! The agent's side of the capture helper (DESIGN.md H1, H5, B5): it starts
//! the helper in the console session with the logged-on user's token, talks
//! to it over two one-way named pipes as the clipboard helper does (F7), hands
//! it each app session's job, and routes its lines back to the session they
//! belong to. One helper serves every app session of the machine. The app
//! channel's mode `console` (`console.rs`) is the user of this module.

use std::collections::BTreeMap;
use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock, mpsc};
use std::thread;
use std::time::Duration;

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, FALSE, HANDLE, INVALID_HANDLE_VALUE, LocalFree,
};
use windows_sys::Win32::Security::Authorization::{
    ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{ImpersonateLoggedOnUser, RevertToSelf, SECURITY_ATTRIBUTES};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, OPEN_EXISTING, PIPE_ACCESS_INBOUND,
    PIPE_ACCESS_OUTBOUND,
};
use windows_sys::Win32::System::Environment::{CreateEnvironmentBlock, DestroyEnvironmentBlock};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, PIPE_REJECT_REMOTE_CLIENTS,
};
use windows_sys::Win32::System::RemoteDesktop::{WTSGetActiveConsoleSessionId, WTSQueryUserToken};
use windows_sys::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
    CreateProcessAsUserW, GetCurrentProcess, PROCESS_INFORMATION, ResumeThread, STARTUPINFOW,
    TerminateProcess, WaitForSingleObject,
};

use crate::app::ConsoleEvent;
use crate::appwin::drops::PendingDrops;
use crate::appwin::lines::{FromHelper, ToHelper};
use crate::clipboard::{NO_DESKTOP_LOGON, helper::PIPE_SECURITY, token_failure};
use crate::windows::port::wide;
use crate::windows::proc::Owned;

/// How long a new helper may take to map the device and say `ready`.
const READY: Duration = Duration::from_secs(20);
/// How long a helper ended with `TerminateProcess` may take to go. One that
/// takes longer is stuck in the kernel, most likely in a driver call.
const ENDED: Duration = Duration::from_secs(5);
/// The size past which `appwin.log` is moved to `appwin.log.1`.
const LOG_LIMIT: u64 = 1 << 20;
/// The name of the helper's log beside the agent's executable.
pub const LOG_NAME: &str = "appwin.log";
/// `JOB_OBJECT_QUERY`: all the helper needs of a session's job.
const JOB_OBJECT_QUERY: u32 = 0x0004;

fn os_failure(stage: &str) -> String {
    format!("{stage}: {}", std::io::Error::last_os_error())
}

fn log_path() -> Option<PathBuf> {
    Some(std::env::current_exe().ok()?.parent()?.join(LOG_NAME))
}

/// One line of the capture helper's log, `appwin.log` beside the agent's
/// executable (`C:\ProgramData\vmlab`): every start and end of a helper,
/// each step of its start and every line it says that is not a window's.
/// The service has no stderr, so this file is where a helper that failed or
/// hung is read back (`vmlab exec ... type`).
fn log(text: &str) {
    eprintln!("vmlab-agent: capture helper: {text}");
    static ONE_WRITER: Mutex<()> = Mutex::new(());
    let _one = ONE_WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = log_path() else {
        return;
    };
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > LOG_LIMIT) {
        let _ = std::fs::rename(&path, path.with_extension("log.1"));
    }
    let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) else {
        return;
    };
    // SAFETY: fills a plain structure.
    let t = unsafe {
        let mut t = std::mem::zeroed();
        windows_sys::Win32::System::SystemInformation::GetSystemTime(&mut t);
        t
    };
    let _ = writeln!(
        file,
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z {text}",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds
    );
}

/// Waits for an ended helper to go. `false` when it is still there after
/// `ENDED`.
fn gone(process: &Owned) -> bool {
    // SAFETY: a live process handle of ours.
    unsafe { WaitForSingleObject(process.0, ENDED.as_millis() as u32) == 0 }
}

/// The running helper.
struct Running {
    process: Owned,
    pid: u32,
    session: u32,
    token: Arc<Owned>,
    requests: File,
}

impl Drop for Running {
    fn drop(&mut self) {
        // SAFETY: our own child; ending it releases its mapping of the device.
        unsafe { TerminateProcess(self.process.0, 0) };
    }
}

struct Session {
    pid: u32,
    events: mpsc::Sender<ConsoleEvent>,
    token: Arc<Owned>,
    folder: Option<String>,
    pending: PendingDrops,
}

impl Session {
    fn reply(&self, msg: &FromHelper) {
        if let Some(record) = msg.record() {
            let event = match record {
                Ok(record) => ConsoleEvent::Record(record),
                Err(why) => ConsoleEvent::Failed(format!("the capture helper: {why}")),
            };
            let _ = self.events.send(event);
        }
    }

    fn cancel_drops(&mut self, reason: &str) {
        let folder = self.folder.take();
        for msg in self.pending.cancel(reason, |paths| {
            if let Some(folder) = &folder {
                as_console_user(&self.token, || remove_staged_files(folder, &paths));
            }
        }) {
            if let Some(Ok(record)) = msg.record() {
                let _ = self.events.send(ConsoleEvent::Record(record));
            }
        }
        if let Some(folder) = folder {
            as_console_user(&self.token, || super::helper::remove_drop_folder(&folder));
        }
    }
}

fn as_console_user(token: &Owned, clean: impl FnOnce()) {
    // SAFETY: a live token from WTSQueryUserToken, retained across logoff.
    if unsafe { ImpersonateLoggedOnUser(token.0) } == 0 {
        log(&os_failure(
            "impersonating the console user for drop cleanup",
        ));
        return;
    }
    clean();
    // SAFETY: paired with the impersonation above, on the same thread.
    if unsafe { RevertToSelf() } == 0 {
        std::process::abort();
    }
}

fn remove_staged_files(folder: &str, paths: &[String]) {
    for path in paths {
        let file = Path::new(path);
        if !path.contains("..")
            && file
                .parent()
                .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(folder))
            && let Err(e) = std::fs::remove_file(file)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            log(&format!("removing a staged drop file {path}: {e}"));
        }
    }
}

#[derive(Default)]
struct Inner {
    running: Option<Running>,
    /// Where each app session's lines go.
    sessions: BTreeMap<u32, Session>,
    /// The session of each served window id, for `focused`.
    windows: BTreeMap<u64, u32>,
    /// The helper's `ready` line, for whoever waits on a start.
    ready: Option<mpsc::Sender<Result<FromHelper, String>>>,
    /// The last step of its start the starting helper said it began.
    step: String,
}

/// A helper that `TerminateProcess` did not end within `ENDED`, and the step
/// it was in. The next start says so, as such a helper is stuck in the
/// kernel and may hold the window device.
struct Lingering {
    process: Owned,
    pid: u32,
    step: String,
}

static LINGERING: Mutex<Option<Lingering>> = Mutex::new(None);

/// Ends a helper that did not start, waits for it to go, and says how it
/// went: the end of the error of its start.
fn end_failed_start(process: Owned, pid: u32, step: String) -> String {
    // SAFETY: our own child.
    unsafe { TerminateProcess(process.0, 1) };
    let ended = gone(&process);
    let reached = match step.is_empty() {
        true => "it said no step of its start".to_string(),
        false => format!("its last step: {step}"),
    };
    let how = match ended {
        true => format!("{reached}; it was ended"),
        false => format!(
            "{reached}; it did not end within {} s of TerminateProcess, so it is stuck in \
             the kernel (a driver call), and a guest restart ends it",
            ENDED.as_secs()
        ),
    };
    log(&format!("PID {pid} did not start: {how}"));
    if !ended {
        *LINGERING.lock().unwrap_or_else(|e| e.into_inner()) =
            Some(Lingering { process, pid, step });
    }
    how
}

/// A note for the start of a new helper when one that was ended before is
/// still there, `None` when there is none (any more).
fn lingering() -> Option<String> {
    let mut slot = LINGERING.lock().unwrap_or_else(|e| e.into_inner());
    let old = slot.as_ref()?;
    if gone(&old.process) {
        log(&format!("PID {} ended at last", old.pid));
        *slot = None;
        return None;
    }
    let note = format!(
        "the capture helper before it (PID {}) still runs after TerminateProcess, in the step: {}",
        old.pid, old.step
    );
    log(&note);
    Some(note)
}

static STATE: OnceLock<Arc<Mutex<Inner>>> = OnceLock::new();
static NEXT_SESSION: AtomicU32 = AtomicU32::new(1);
static NEXT_HELPER: AtomicU32 = AtomicU32::new(1);

fn state() -> &'static Arc<Mutex<Inner>> {
    STATE.get_or_init(Default::default)
}

/// One app session's watch on its job. Dropping it ends the session's
/// windows in the helper.
pub struct Watch {
    session: u32,
}

impl Watch {
    pub fn session(&self) -> u32 {
        self.session
    }

    /// Puts the window on top without the focus (B5, `raise`).
    pub fn raise(&self, id: u64) -> Result<(), String> {
        self.send(&ToHelper::Raise { id })
    }

    /// Asks for the foreground; the helper answers `focused` with `seq`.
    pub fn focus(&self, id: u64, seq: u64) -> Result<(), String> {
        self.send(&ToHelper::Focus { id, seq })
    }

    /// Posts `WM_CLOSE` to the window.
    pub fn close(&self, id: u64) -> Result<(), String> {
        self.send(&ToHelper::Close { id })
    }

    /// Sizes the window to its host window (W9, `resize`).
    pub fn resize(&self, id: u64, width: u32, height: u32) -> Result<(), String> {
        self.send(&ToHelper::Resize { id, width, height })
    }

    /// Drops files of the session's drop folder on the window (AC10); the
    /// helper answers `dropped`.
    pub fn drop_files(&self, id: u64, x: u32, y: u32, paths: Vec<String>) -> Result<(), String> {
        let mut inner = state().lock().unwrap();
        let owns_window = inner.windows.get(&id) == Some(&self.session);
        let session = inner
            .sessions
            .get_mut(&self.session)
            .ok_or("the session is closed")?;
        if !owns_window {
            if let Some(folder) = &session.folder {
                as_console_user(&session.token, || remove_staged_files(folder, &paths));
            }
            session.reply(&FromHelper::Dropped {
                id,
                ok: false,
                detail: "no such window in the session".into(),
            });
            return Ok(());
        }
        let pid = session.pid;
        session.pending.push(id, paths.clone());
        // A broken pipe is handled by the reply reader, which cancels every
        // outstanding drop before it reports the helper's exit.
        let _ = inner.send(pid, &ToHelper::Drop { id, x, y, paths });
        Ok(())
    }

    fn send(&self, request: &ToHelper) -> Result<(), String> {
        let mut inner = state().lock().unwrap();
        let pid = inner
            .sessions
            .get(&self.session)
            .ok_or("the session is closed")?
            .pid;
        inner.send(pid, request)
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        let mut inner = state().lock().unwrap();
        let session = self.session;
        if let Some(mut ended) = inner.sessions.remove(&session) {
            ended.cancel_drops("the app session ended");
            inner.windows.retain(|_, s| *s != session);
            let _ = inner.send(ended.pid, &ToHelper::Unwatch { session });
        }
    }
}

impl Inner {
    fn send(&mut self, pid: u32, request: &ToHelper) -> Result<(), String> {
        let running = self
            .running
            .as_mut()
            .filter(|r| r.pid == pid)
            .ok_or("the capture helper is not running")?;
        running
            .requests
            .write_all(format!("{}\n", request.line()).as_bytes())
            .map_err(|e| {
                // SAFETY: our own child. Leave the reader to drain its replies.
                unsafe { TerminateProcess(running.process.0, 1) };
                format!("the capture helper's pipe: {e}")
            })
    }
}

/// A job for one app session's programs, which ends them when it closes
/// (B7: interrupting `app run` ends the program).
pub fn new_job() -> Result<Owned, String> {
    // SAFETY: an unnamed job; the limit structure is plain data.
    unsafe {
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return Err(os_failure("CreateJobObjectW"));
        }
        let job = Owned(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        if SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as *const core::ffi::c_void,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ) == 0
        {
            return Err(os_failure("SetInformationJobObject"));
        }
        Ok(job)
    }
}

/// The token of the user logged on at the console, or why there is none.
fn console_token() -> Result<(u32, Owned), String> {
    // SAFETY: plain queries; the token is owned on success.
    unsafe {
        let session = WTSGetActiveConsoleSessionId();
        if session == u32::MAX {
            return Err(NO_DESKTOP_LOGON.to_string());
        }
        let mut token: HANDLE = std::ptr::null_mut();
        if WTSQueryUserToken(session, &mut token) == 0 {
            return Err(token_failure(
                std::io::Error::last_os_error().raw_os_error().unwrap_or(0),
            ));
        }
        Ok((session, Owned(token)))
    }
}

/// Starts `application` with `command_line` as the console user on
/// `winsta0\default`, suspended, placed in `job` when there is one, then
/// resumed (H5: every program of an app session runs in its job).
fn start_as_console_user(
    token: &Owned,
    application: Option<&[u16]>,
    command_line: &str,
    flags: u32,
    job: Option<&Owned>,
    cwd: Option<&str>,
) -> Result<(Owned, u32), String> {
    let mut cmd = wide(command_line);
    let cwd = cwd.map(wide);
    let mut desktop = wide("winsta0\\default");
    // SAFETY: the console user's profile is loaded; every buffer and the
    // environment block outlive CreateProcessAsUserW.
    unsafe {
        let mut environment = std::ptr::null_mut();
        if CreateEnvironmentBlock(&mut environment, token.0, 0) == 0 {
            return Err(os_failure("CreateEnvironmentBlock"));
        }
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = size_of::<STARTUPINFOW>() as u32;
        si.lpDesktop = desktop.as_mut_ptr();
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let started = CreateProcessAsUserW(
            token.0,
            application.map_or(std::ptr::null(), |a| a.as_ptr()),
            cmd.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            flags | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            environment,
            cwd.as_ref().map_or(std::ptr::null(), |c| c.as_ptr()),
            &si,
            &mut pi,
        ) != 0;
        let error = std::io::Error::last_os_error();
        DestroyEnvironmentBlock(environment);
        if !started {
            return Err(format!("CreateProcessAsUserW {command_line}: {error}"));
        }
        let process = Owned(pi.hProcess);
        let thread = Owned(pi.hThread);
        if let Some(job) = job
            && AssignProcessToJobObject(job.0, process.0) == 0
        {
            let e = os_failure("AssignProcessToJobObject");
            TerminateProcess(process.0, 1);
            return Err(e);
        }
        if ResumeThread(thread.0) == u32::MAX {
            let e = os_failure("ResumeThread");
            TerminateProcess(process.0, 1);
            return Err(e);
        }
        Ok((process, pi.dwProcessId))
    }
}

/// Starts a program of an app session in the console session, in its job,
/// in `cwd` when one is given.
pub fn launch_in_console(
    argv: &[String],
    cwd: Option<&str>,
    job: &Owned,
) -> Result<(Owned, u32), String> {
    let (_, token) = console_token()?;
    start_as_console_user(
        &token,
        None,
        &crate::spawn::command_line(argv),
        CREATE_NEW_CONSOLE,
        Some(job),
        cwd,
    )
}

/// Serves the windows of `job`'s processes, starting the helper when none
/// runs in the current console session. The helper's lines for the session
/// arrive on `events`.
pub fn watch(job: &Owned, events: mpsc::Sender<ConsoleEvent>) -> Result<Watch, String> {
    let (helper_process, pid) = ensure_helper()?;
    let mut inner = state().lock().unwrap();
    let token = inner
        .running
        .as_ref()
        .filter(|r| r.pid == pid)
        .ok_or("the capture helper ended before the session started")?
        .token
        .clone();
    let mut duplicate: HANDLE = std::ptr::null_mut();
    // SAFETY: two live process handles and a live job handle; the duplicate
    // lives in the helper, which closes it on `unwatch`.
    if unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            job.0,
            helper_process.0,
            &mut duplicate,
            JOB_OBJECT_QUERY,
            FALSE,
            0,
        )
    } == 0
    {
        return Err(os_failure(
            "DuplicateHandle of the job into the capture helper",
        ));
    }
    let session = NEXT_SESSION.fetch_add(1, Ordering::Relaxed);
    inner.sessions.insert(
        session,
        Session {
            pid,
            events,
            token,
            folder: None,
            pending: PendingDrops::default(),
        },
    );
    let result = inner.send(
        pid,
        &ToHelper::Watch {
            session,
            job: duplicate as u64,
        },
    );
    drop(inner);
    let watch = Watch { session };
    result?;
    Ok(watch)
}

/// The running helper in the console session, started when there is none
/// or when the console session changed. Returns a handle to its process.
///
/// One caller at a time: console sessions start on threads of their own,
/// and two opened together after a guest restart would otherwise each start
/// a helper, the second replacing the first and every watch on it. The
/// second waits for the first's helper and uses it.
fn ensure_helper() -> Result<(Owned, u32), String> {
    static STARTING: Mutex<()> = Mutex::new(());
    let _one_at_a_time = STARTING.lock().unwrap_or_else(|e| e.into_inner());
    let (session, token) = console_token()?;
    {
        let mut inner = state().lock().unwrap();
        if let Some(running) = &inner.running {
            // SAFETY: our own child's handle.
            let alive = unsafe { WaitForSingleObject(running.process.0, 0) } != 0;
            if alive && running.session == session {
                return Ok((duplicate_process(running.process.0)?, running.pid));
            }
            inner.running = None;
            inner.windows.clear();
        }
    }
    let before = lingering();
    start_helper(session, token).map_err(|e| match before {
        Some(note) => format!("{e} ({note})"),
        None => e,
    })
}

fn duplicate_process(process: HANDLE) -> Result<Owned, String> {
    let mut copy: HANDLE = std::ptr::null_mut();
    // SAFETY: a live process handle of ours.
    if unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            process,
            GetCurrentProcess(),
            &mut copy,
            0,
            FALSE,
            DUPLICATE_SAME_ACCESS,
        )
    } == 0
    {
        return Err(os_failure("DuplicateHandle of the capture helper"));
    }
    Ok(Owned(copy))
}

fn create_pipe(path: &str, access: u32) -> Result<File, String> {
    // SAFETY: the descriptor is freed after the pipe exists; the pipe handle
    // is owned by the File.
    unsafe {
        let mut descriptor = std::ptr::null_mut();
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide(PIPE_SECURITY).as_ptr(),
            SDDL_REVISION_1,
            &mut descriptor,
            std::ptr::null_mut(),
        ) == 0
        {
            return Err(os_failure("capture helper pipe security descriptor"));
        }
        let sa = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let raw = CreateNamedPipeW(
            wide(path).as_ptr(),
            access | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_REJECT_REMOTE_CLIENTS,
            1,
            64 * 1024,
            64 * 1024,
            0,
            &sa,
        );
        let error = std::io::Error::last_os_error();
        LocalFree(descriptor);
        if raw == INVALID_HANDLE_VALUE {
            return Err(format!("cannot create {path}: {error}"));
        }
        Ok(File::from_raw_handle(raw as _))
    }
}

/// Waits for the helper to connect to `pipe`, and checks that it is the
/// helper. A helper that dies first is noticed by the caller's timeout, which
/// opens the pipe itself to end this wait.
fn connect(pipe: &File, expected: u32) -> Result<(), String> {
    let raw = pipe.as_raw_handle() as HANDLE;
    // SAFETY: a live synchronous pipe server handle.
    unsafe {
        let connected = ConnectNamedPipe(raw, std::ptr::null_mut()) != 0;
        let code = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        crate::clipboard::helper::pipe_connected(connected, code)?;
        let mut pid = 0;
        if GetNamedPipeClientProcessId(raw, &mut pid) == 0 {
            return Err(os_failure("GetNamedPipeClientProcessId"));
        }
        if pid != expected {
            return Err(format!("capture helper pipe: unexpected client PID {pid}"));
        }
    }
    Ok(())
}

fn start_helper(session: u32, token: Owned) -> Result<(Owned, u32), String> {
    let n = NEXT_HELPER.fetch_add(1, Ordering::Relaxed);
    let base = format!(r"\\.\pipe\vmlab-agent-appwin-{}-{n}", std::process::id());
    let request_path = format!("{base}-requests");
    let reply_path = format!("{base}-replies");
    let requests = create_pipe(&request_path, PIPE_ACCESS_OUTBOUND)?;
    let replies = create_pipe(&reply_path, PIPE_ACCESS_INBOUND)?;
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot locate the agent's executable: {e}"))?;
    let application: Vec<u16> = exe.as_os_str().encode_wide().chain(Some(0)).collect();
    let command_line = crate::spawn::command_line(&[
        exe.to_string_lossy().into_owned(),
        "--app-helper".into(),
        request_path.clone(),
    ]);
    let (process, pid) = start_as_console_user(
        &token,
        Some(&application),
        &command_line,
        CREATE_NO_WINDOW,
        None,
        None,
    )
    .map_err(|e| format!("capture helper in console session {session}: {e}"))?;
    log(&format!("PID {pid} started in console session {session}"));
    state().lock().unwrap().step.clear();
    let (connected_tx, connected_rx) = mpsc::channel();
    thread::spawn(move || {
        let result = connect(&requests, pid)
            .and_then(|()| connect(&replies, pid))
            .map(|()| (requests, replies));
        let _ = connected_tx.send(result);
    });
    let (requests, replies) = match connected_rx.recv_timeout(READY) {
        Ok(Ok(pipes)) => pipes,
        Ok(Err(e)) => {
            let how = end_failed_start(process, pid, String::new());
            return Err(format!("{e}: {how}"));
        }
        Err(_) => {
            let how = end_failed_start(process, pid, String::new());
            // End the waiting connect: open both pipes as a client, which the
            // PID check then refuses.
            for path in [&request_path, &reply_path] {
                // SAFETY: a local pipe path; the handle is closed at once.
                unsafe {
                    let h = CreateFileW(
                        wide(path).as_ptr(),
                        0,
                        0,
                        std::ptr::null(),
                        OPEN_EXISTING,
                        0,
                        std::ptr::null_mut(),
                    );
                    if h != INVALID_HANDLE_VALUE {
                        windows_sys::Win32::Foundation::CloseHandle(h);
                    }
                }
            }
            return Err(format!(
                "the capture helper (PID {pid}) did not connect within {} s: {how}",
                READY.as_secs()
            ));
        }
    };
    let (ready_tx, ready_rx) = mpsc::channel();
    let handle = duplicate_process(process.0)?;
    {
        let mut inner = state().lock().unwrap();
        inner.ready = Some(ready_tx);
        inner.running = Some(Running {
            process,
            pid,
            session,
            token: Arc::new(token),
            requests,
        });
    }
    thread::spawn(move || read_lines(replies, pid));
    match ready_rx.recv_timeout(READY) {
        Ok(Ok(_)) => Ok((handle, pid)),
        Ok(Err(e)) => Err(format!("capture helper: {e}")),
        Err(_) => {
            let step = stop_helper(pid);
            let how = end_failed_start(handle, pid, step);
            Err(format!(
                "the capture helper (PID {pid}) did not say ready within {} s: {how}",
                READY.as_secs()
            ))
        }
    }
}

/// Forgets the helper `pid` when it is the running one, and gives the last
/// step of its start it said.
fn stop_helper(pid: u32) -> String {
    let mut inner = state().lock().unwrap();
    inner.ready = None;
    if inner.running.as_ref().is_some_and(|r| r.pid == pid) {
        // Dropping it calls TerminateProcess; the caller waits for the end.
        inner.running = None;
    }
    std::mem::take(&mut inner.step)
}

/// The helper's lines, routed to their session.
fn read_lines(replies: File, pid: u32) {
    let mut reader = BufReader::new(replies);
    let mut line = String::new();
    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let Some(msg) = FromHelper::parse(&line) else {
            continue;
        };
        let mut inner = state().lock().unwrap();
        // Drain any replies already written by a helper that was replaced.
        // Window ids can be reused by the next helper.
        if let FromHelper::Dropped { id, .. } = msg {
            for session in inner.sessions.values_mut().filter(|s| s.pid == pid) {
                if session.pending.answered(id) {
                    session.reply(&msg);
                    break;
                }
            }
            continue;
        }
        if inner.running.as_ref().is_none_or(|r| r.pid != pid) {
            continue;
        }
        match &msg {
            FromHelper::Ready {
                slots,
                adapter,
                build,
            } => {
                log(&format!(
                    "PID {pid} ready: {slots} slots, adapter {adapter}, Windows build {build}"
                ));
                if let Some(ready) = inner.ready.take() {
                    let _ = ready.send(Ok(msg.clone()));
                }
            }
            FromHelper::Step(step) => {
                log(&format!("PID {pid} step: {step}"));
                inner.step = step.clone();
            }
            FromHelper::Failed(why) => {
                log(&format!("PID {pid} failed: {why}"));
                if let Some(ready) = inner.ready.take() {
                    let _ = ready.send(Err(why.clone()));
                }
                for session in inner.sessions.values_mut().filter(|s| s.pid == pid) {
                    session.cancel_drops(why);
                    session.reply(&msg);
                }
            }
            FromHelper::Log(text) => {
                log(&format!("PID {pid}: {text}"));
                for session in inner.sessions.values().filter(|s| s.pid == pid) {
                    session.reply(&msg);
                }
            }
            FromHelper::Focused { id, .. } => {
                if let Some(session) = inner.windows.get(id).and_then(|s| inner.sessions.get(s)) {
                    session.reply(&msg);
                }
            }
            _ => {
                let id = msg.session().expect("a line of a session");
                if !inner.sessions.contains_key(&id) {
                    continue;
                }
                match &msg {
                    FromHelper::Opened(o) => {
                        inner.windows.insert(o.id, id);
                    }
                    FromHelper::Closed { id, .. } => {
                        inner.windows.remove(id);
                    }
                    _ => {}
                }
                if let Some(session) = inner.sessions.get_mut(&id) {
                    if let FromHelper::DropFolder { path, .. } = &msg {
                        session.folder = Some(path.clone());
                    }
                    session.reply(&msg);
                }
            }
        }
    }
    // The helper ended: every session hears it once.
    log(&format!("PID {pid}: its pipe closed"));
    let mut inner = state().lock().unwrap();
    let reason = format!("the capture helper (PID {pid}) ended (the user may have logged off)");
    if inner.running.as_ref().is_some_and(|r| r.pid == pid) {
        inner.running = None;
        if let Some(ready) = inner.ready.take() {
            let _ = ready.send(Err("the capture helper ended before it was ready".into()));
        }
        inner.windows.clear();
    }
    inner.sessions.retain(|_, session| {
        if session.pid != pid {
            return true;
        }
        session.cancel_drops(&reason);
        session.reply(&FromHelper::Failed(reason.clone()));
        false
    });
}
