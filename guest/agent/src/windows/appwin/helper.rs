//! The capture helper: the agent's own executable, started by the agent in
//! the console session with the logged-on user's token (DESIGN.md H1). It
//! maps the window device, lists the top-level windows of the desktop, serves
//! those of the processes in each app session's job (H5), captures each one
//! into a slot (H2, H3), stops publishing while the input desktop is not
//! `Default` (H6), and answers raise, focus, close and resize (B5, B6, U3,
//! W9). Menus, drop-down lists and tooltips of a session are served too, as
//! popups with a parent (P2).

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::c_void;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{
    CloseHandle, ERROR_FILE_NOT_FOUND, ERROR_PIPE_BUSY, FALSE, HANDLE, HWND, INVALID_HANDLE_VALUE,
    LPARAM, POINT, RECT, TRUE,
};
use windows_sys::Win32::Graphics::Dwm::{
    DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute,
};
use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
use windows_sys::Win32::Storage::FileSystem::{CreateFileW, OPEN_EXISTING};
use windows_sys::Win32::System::JobObjects::IsProcessInJob;
use windows_sys::Win32::System::StationsAndDesktops::{
    CloseDesktop, DESKTOP_READOBJECTS, GetUserObjectInformationW, OpenInputDesktop, UOI_NAME,
};
use windows_sys::Win32::System::Threading::{
    AttachThreadInput, CreateEventW, GetCurrentThreadId, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetDoubleClickTime, INPUT, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEEVENTF_VIRTUALDESK, SendInput,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, DispatchMessageW, EVENT_MAX, EVENT_MIN, EnumWindows, GA_ROOT, GW_OWNER,
    GWL_EXSTYLE, GWL_STYLE, GetAncestor, GetClientRect, GetCursorPos, GetForegroundWindow,
    GetSystemMetrics, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, HTCAPTION, HWND_TOP, IsIconic, IsWindow,
    IsWindowVisible, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, PostMessageW,
    QS_ALLINPUT, SM_CXPADDEDBORDER, SM_CXVIRTUALSCREEN, SM_CYCAPTION, SM_CYFRAME,
    SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SMTO_ABORTIFHUNG, SW_RESTORE,
    SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SendMessageTimeoutW, SetForegroundWindow, SetWindowPos,
    ShowWindow, SwitchToThisWindow, TranslateMessage, WINEVENT_OUTOFCONTEXT,
    WINEVENT_SKIPOWNPROCESS, WM_CLOSE, WM_NCHITTEST, WS_CAPTION, WS_EX_TOOLWINDOW,
    WS_EX_TRANSPARENT, WS_POPUP, WS_THICKFRAME, WindowFromPoint,
};

use super::capture::{Capture, Capturer, StartError};
use super::device::{self, Device};
use crate::appwin::drops::{DropQueue, drop_points};
use crate::appwin::lines::{Changed, FromHelper, Opened, ToHelper};
use crate::appwin::region::{
    Desktop, FOCUSED, Geometry, MINIMIZED, POPUP, Published, Refusal, SUSPENDED, VISIBLE, Window,
    Writer,
};
use crate::appwin::tracker::{Change, Seen, Tracker};
use crate::appwin::{CaptureRetry, capture_retry};
use crate::windows::port::wide;

/// The oldest build the helper serves: Windows Server 2022 is 20348, and
/// Windows 11 starts at 22000 (Q6, U6).
const OLDEST_BUILD: u32 = 20348;
/// How often the frame pools are polled while windows are served, and the
/// longest wait for a request while none is.
const FRAME_POLL: Duration = Duration::from_millis(1);
const IDLE: Duration = Duration::from_millis(50);
/// How often the window list is read with no window event in between.
const LIST_EVERY: Duration = Duration::from_millis(250);
/// The shortest time between two reads of the window list.
const LIST_AT_MOST: Duration = Duration::from_millis(30);
const CONNECT: Duration = Duration::from_secs(5);

/// Set by the WinEvent hook: some window opened, closed, moved or changed.
static WINDOWS_CHANGED: AtomicBool = AtomicBool::new(true);

pub fn helper_main(request_path: &str) -> ! {
    let code = match run(request_path) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("vmlab-agent capture helper: {e}");
            1
        }
    };
    std::process::exit(code);
}

fn open_pipe(path: &str, access: u32) -> std::io::Result<File> {
    let deadline = Instant::now() + CONNECT;
    loop {
        // SAFETY: opens the local pipe that the agent named.
        let raw = unsafe {
            CreateFileW(
                wide(path).as_ptr(),
                access,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                0,
                std::ptr::null_mut(),
            )
        };
        if raw != INVALID_HANDLE_VALUE {
            // SAFETY: a new handle that nothing else owns.
            return Ok(unsafe { File::from_raw_handle(raw as _) });
        }
        let e = std::io::Error::last_os_error();
        if !matches!(e.raw_os_error(), Some(c) if c == ERROR_FILE_NOT_FOUND as i32 || c == ERROR_PIPE_BUSY as i32)
            || Instant::now() >= deadline
        {
            return Err(e);
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn send(pipe: &mut File, line: &FromHelper) -> Result<(), String> {
    pipe.write_all(format!("{}\n", line.line()).as_bytes())
        .map_err(|e| format!("the agent's pipe: {e}"))
}

fn run(request_path: &str) -> Result<(), String> {
    use crate::clipboard::helper::{PIPE_READ, PIPE_WRITE};
    let requests =
        open_pipe(request_path, PIPE_READ).map_err(|e| format!("{request_path}: {e}"))?;
    let reply_path = request_path
        .strip_suffix("-requests")
        .ok_or("a request pipe path ends in -requests")?;
    let mut replies = open_pipe(&format!("{reply_path}-replies"), PIPE_WRITE)
        .map_err(|e| format!("{reply_path}-replies: {e}"))?;
    // Each step of the start is said before it begins, so a helper that
    // never says `ready` names the step it hangs in (the agent's timeout
    // error carries the last one).
    let mut step = |text: &str| {
        let _ = send(&mut replies, &FromHelper::Step(text.to_string()));
    };
    let started = Helper::new(&mut step);
    match started {
        Ok(helper) => helper.serve(requests, replies),
        Err(e) => {
            let _ = send(&mut replies, &FromHelper::Failed(e.clone()));
            Err(e)
        }
    }
}

/// A drop the host asked for: the point of the window's frame and the files.
type DropAsk = (u32, u32, Vec<String>);

/// One served window.
struct Served {
    hwnd: u64,
    session: u32,
    window: Window,
    capture: Capture,
    /// The window id of its parent, picked when it opened, 0 for none.
    parent: u64,
}

struct Helper {
    device: Device,
    writer: Writer,
    capturer: Capturer,
    wake: HANDLE,
    tracker: Tracker,
    /// The duplicated job handle of each app session.
    jobs: BTreeMap<u32, HANDLE>,
    served: BTreeMap<u64, Served>,
    /// Windows waiting for WGC to accept them, with their refusals so far.
    pending_capture: BTreeMap<u64, CaptureRetry>,
    /// Windows refused a slot, retried when another window closes.
    refused: BTreeSet<u64>,
    /// Windows of an app session already said to be not served.
    unserved: BTreeSet<u64>,
    suspended: bool,
    build: u32,
    /// The drop folder of each app session (AC10).
    drop_folders: BTreeMap<u32, String>,
    /// The drop that runs and the drops that wait for it: one at a time, as
    /// there is one cursor (C13).
    drop_queue: DropQueue<DropAsk>,
    drops_tx: mpsc::Sender<(u64, super::drop_files::Outcome)>,
    drops: mpsc::Receiver<(u64, super::drop_files::Outcome)>,
}

fn windows_build() -> u32 {
    crate::windows::sysinfo::reg_str("CurrentBuildNumber")
        .and_then(|b| b.trim().parse().ok())
        .unwrap_or(0)
}

impl Helper {
    fn new(step: &mut dyn FnMut(&str)) -> Result<Self, String> {
        // Window bounds in physical pixels, as the capture's frames are.
        step("DPI awareness");
        super::late::per_monitor_dpi_awareness();
        // The frame pools are polled every few milliseconds, which the
        // default timer resolution of 15.6 ms would stretch. The helper runs
        // only while app windows are open.
        // SAFETY: plain call; the period ends with the process.
        unsafe { windows_sys::Win32::Media::timeBeginPeriod(1) };
        step("Windows build");
        let build = windows_build();
        if build < OLDEST_BUILD {
            return Err(format!(
                "Windows build {build}: the apps console needs Windows 11 or Windows Server 2022"
            ));
        }
        let device = device::open(step)?;
        step(&format!("slot writer on {}", device.path));
        let writer = Writer::start(device.memory())?;
        // SAFETY: an unnamed auto-reset event.
        let wake = unsafe { CreateEventW(std::ptr::null(), FALSE, FALSE, std::ptr::null()) };
        if wake.is_null() {
            return Err(format!("CreateEventW: {}", std::io::Error::last_os_error()));
        }
        let capturer = Capturer::new(step)?;
        step("ready");
        let (drops_tx, drops) = mpsc::channel();
        Ok(Self {
            device,
            writer,
            capturer,
            wake,
            tracker: Tracker::default(),
            jobs: BTreeMap::new(),
            served: BTreeMap::new(),
            pending_capture: BTreeMap::new(),
            refused: BTreeSet::new(),
            unserved: BTreeSet::new(),
            suspended: false,
            build,
            drop_folders: BTreeMap::new(),
            drop_queue: DropQueue::default(),
            drops_tx,
            drops,
        })
    }

    fn serve(mut self, requests: File, mut replies: File) -> Result<(), String> {
        send(
            &mut replies,
            &FromHelper::Ready {
                slots: self.writer.layout().slots,
                adapter: self.capturer.adapter.clone(),
                build: self.build,
            },
        )?;
        let (tx, rx) = mpsc::channel();
        let wake = self.wake as usize;
        thread::spawn(move || {
            let mut reader = BufReader::new(requests);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        if let Some(request) = ToHelper::parse(&line) {
                            let _ = tx.send(Some(request));
                        }
                    }
                }
                // SAFETY: the event lives as long as the helper's process.
                unsafe { windows_sys::Win32::System::Threading::SetEvent(wake as HANDLE) };
            }
            let _ = tx.send(None);
            // SAFETY: as above.
            unsafe { windows_sys::Win32::System::Threading::SetEvent(wake as HANDLE) };
        });
        // SAFETY: an out-of-context hook on this thread, which pumps messages
        // below; it is removed before the thread ends.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_MIN,
                EVENT_MAX,
                std::ptr::null_mut(),
                Some(on_win_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            )
        };
        let result = self.serve_loop(&rx, &mut replies);
        if !hook.is_null() {
            // SAFETY: the hook made above.
            unsafe { UnhookWinEvent(hook) };
        }
        self.served.clear();
        for (_, job) in std::mem::take(&mut self.jobs) {
            // SAFETY: a handle the agent duplicated into this process.
            unsafe { CloseHandle(job) };
        }
        for (_, folder) in std::mem::take(&mut self.drop_folders) {
            remove_drop_folder(&folder);
        }
        self.writer.stop();
        result
    }

    fn serve_loop(
        &mut self,
        rx: &mpsc::Receiver<Option<ToHelper>>,
        replies: &mut File,
    ) -> Result<(), String> {
        let mut listed = Instant::now() - LIST_EVERY;
        loop {
            // SAFETY: one valid event handle; messages are pumped below.
            unsafe {
                MsgWaitForMultipleObjects(
                    1,
                    &self.wake,
                    FALSE,
                    if self.served.is_empty() {
                        IDLE
                    } else {
                        FRAME_POLL
                    }
                    .as_millis() as u32,
                    QS_ALLINPUT,
                )
            };
            pump_messages();
            loop {
                match rx.try_recv() {
                    Ok(Some(request)) => self.request(request, replies)?,
                    // The agent closed its pipe: the helper ends.
                    Ok(None) | Err(mpsc::TryRecvError::Disconnected) => return Ok(()),
                    Err(mpsc::TryRecvError::Empty) => break,
                }
            }
            while let Ok((id, (ok, detail))) = self.drops.try_recv() {
                send(replies, &FromHelper::Dropped { id, ok, detail })?;
                let next = self.drop_queue.finished();
                self.start_drops(next, replies)?;
            }
            self.writer.tick();
            if self.writer.host_epoch_moved() {
                for (id, refusal) in self.writer.reclaim() {
                    self.drop_window(id, refusal, replies)?;
                }
            }
            let now = Instant::now();
            let since = now.duration_since(listed);
            if since >= LIST_EVERY
                || (since >= LIST_AT_MOST && WINDOWS_CHANGED.swap(false, Ordering::AcqRel))
            {
                listed = now;
                self.check_desktop(replies)?;
                if !self.suspended {
                    let (list, notes) = self.list();
                    for note in notes {
                        send(replies, &FromHelper::Log(note))?;
                    }
                    let changes = self.tracker.update(list, now);
                    let pending: Vec<_> = self
                        .pending_capture
                        .iter()
                        .map(|(&hwnd, &retry)| (hwnd, retry))
                        .collect();
                    for change in changes {
                        self.apply(change, replies)?;
                    }
                    // The list runs on a timer even without WinEvents. Apply
                    // closes first so a vanished window is never retried.
                    for (hwnd, retry) in pending {
                        if self.pending_capture.get(&hwnd) == Some(&retry)
                            && let Some(session) = self.tracker.get(hwnd).and_then(|w| w.session)
                        {
                            self.apply(Change::Opened { hwnd, session }, replies)?;
                        }
                    }
                }
                self.place_all();
                self.place_desktop();
            }
            if !self.suspended {
                self.capture_all(replies)?;
            }
        }
    }

    fn request(&mut self, request: ToHelper, replies: &mut File) -> Result<(), String> {
        match request {
            ToHelper::Watch { session, job } => {
                if let Some(old) = self.jobs.insert(session, job as HANDLE) {
                    // SAFETY: the replaced duplicate is ours to close.
                    unsafe { CloseHandle(old) };
                }
                self.tracker.watch(session, Instant::now());
                WINDOWS_CHANGED.store(true, Ordering::Release);
                match make_drop_folder(session) {
                    Ok(path) => {
                        self.drop_folders.insert(session, path.clone());
                        send(replies, &FromHelper::DropFolder { session, path })?;
                    }
                    Err(e) => send(
                        replies,
                        &FromHelper::Log(format!("no drop folder for files from the host: {e}")),
                    )?,
                }
            }
            ToHelper::Unwatch { session } => {
                for change in self.tracker.unwatch(session) {
                    self.apply(change, replies)?;
                }
                if let Some(job) = self.jobs.remove(&session) {
                    // SAFETY: our duplicate of the session's job.
                    unsafe { CloseHandle(job) };
                }
                if let Some(folder) = self.drop_folders.remove(&session) {
                    remove_drop_folder(&folder);
                }
            }
            ToHelper::Drop { id, x, y, paths } => match self.drop_queue.arrive(id, (x, y, paths)) {
                Ok(first) => self.start_drops(Some(first), replies)?,
                Err(running) => send(
                    replies,
                    &FromHelper::Log(format!(
                        "drop on window {id:#x} waits for the drop on window {running:#x}"
                    )),
                )?,
            },
            ToHelper::Raise { id } => {
                if let Some(hwnd) = self.hwnd_of(id) {
                    // SAFETY: a window of this desktop; a closed one fails.
                    unsafe {
                        SetWindowPos(
                            hwnd,
                            HWND_TOP,
                            0,
                            0,
                            0,
                            0,
                            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
                        )
                    };
                }
            }
            ToHelper::Focus { id, seq } => {
                let (ok, how) = match self.hwnd_of(id) {
                    Some(hwnd) => focus(hwnd),
                    None => (false, "no such window".to_string()),
                };
                send(replies, &FromHelper::Focused { id, seq, ok, how })?;
            }
            ToHelper::Close { id } => {
                if let Some(hwnd) = self.hwnd_of(id) {
                    // SAFETY: posts to a window of this desktop.
                    unsafe { PostMessageW(hwnd, WM_CLOSE, 0, 0) };
                }
            }
            ToHelper::Resize { id, width, height } => {
                if let Some(hwnd) = self.hwnd_of(id) {
                    let layout = self.writer.layout();
                    if let Err(e) =
                        resize(hwnd, (width, height), (layout.max_width, layout.max_height))
                    {
                        send(
                            replies,
                            &FromHelper::Log(format!("resize of window {id:#x}: {e}")),
                        )?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Starts `next`, the drop the queue gave to run. One that can not start
    /// is answered at once and the one after it starts instead.
    fn start_drops(
        &mut self,
        mut next: Option<(u64, DropAsk)>,
        replies: &mut File,
    ) -> Result<(), String> {
        while let Some((id, (x, y, paths))) = next.take() {
            match self.drop_files(id, x, y, paths) {
                Ok(notes) => {
                    for note in notes {
                        send(replies, &FromHelper::Log(note))?;
                    }
                }
                Err(detail) => {
                    send(
                        replies,
                        &FromHelper::Dropped {
                            id,
                            ok: false,
                            detail,
                        },
                    )?;
                    next = self.drop_queue.finished();
                }
            }
        }
        Ok(())
    }

    /// AC10, U9: drops files of the window's session folder on the window at
    /// pixel `x`, `y` of its frame. The window comes to the front first, so
    /// that it is the window under the point; where a popup covers that
    /// point (Notepad's first-run tip), the drop lands on the nearest point
    /// of the window's client area that is the window's own. The answer
    /// comes when the drag thread ends; what `Ok` holds are lines to log.
    fn drop_files(
        &mut self,
        id: u64,
        x: u32,
        y: u32,
        paths: Vec<String>,
    ) -> Result<Vec<String>, String> {
        let (hwnd, session) = self
            .served
            .iter()
            .find(|(_, s)| s.window.id() == id)
            .map(|(&h, s)| (h, s.session))
            .ok_or("no such window")?;
        let folder = self
            .drop_folders
            .get(&session)
            .ok_or("the session has no drop folder")?;
        super::drop_files::inside(folder, &paths)?;
        let seen = self.tracker.get(hwnd).ok_or("no such window")?;
        let (width, height) = self.writer.size(&self.served[&hwnd].window);
        let point = (
            seen.x + x.min(width.saturating_sub(1)) as i32,
            seen.y + y.min(height.saturating_sub(1)) as i32,
        );
        let (focused, how) = focus(hwnd as HWND);
        let mut notes = Vec::new();
        if !focused {
            notes.push(format!(
                "drop on window {id:#x}: it did not come to the front ({how}); dropping anyway"
            ));
        }
        let asked = point;
        let point = own_point(hwnd as HWND, point);
        if point != asked {
            notes.push(format!(
                "drop on window {id:#x}: another window covers {asked:?}; dropping at {point:?}"
            ));
        }
        super::drop_files::start(id, point, paths, self.drops_tx.clone());
        Ok(notes)
    }

    fn hwnd_of(&self, id: u64) -> Option<HWND> {
        self.served
            .values()
            .find(|s| s.window.id() == id)
            .map(|s| s.hwnd as HWND)
    }

    /// Every top-level window of the desktop, with its session, and what is
    /// to be said of the windows that are not served.
    fn list(&mut self) -> (Vec<Seen>, Vec<String>) {
        let mut hwnds: Vec<HWND> = Vec::new();
        // SAFETY: the callback only pushes into the vector passed as lparam,
        // which outlives the call.
        unsafe { EnumWindows(Some(collect), &mut hwnds as *mut Vec<HWND> as LPARAM) };
        // SAFETY: plain query.
        let foreground = unsafe { GetForegroundWindow() };
        let mut sessions_of: BTreeMap<u32, Option<u32>> = BTreeMap::new();
        let mut notes = Vec::new();
        let list = hwnds
            .into_iter()
            .map(|hwnd| {
                let (mut seen, why) = describe(hwnd, foreground);
                seen.session = *sessions_of
                    .entry(seen.pid)
                    .or_insert_with(|| self.session_of(seen.pid));
                // A shown window of an app session that is not served is
                // said once, with the reason (H5, R5).
                if seen.session.is_some()
                    && !seen.eligible
                    && why.starts_with("visible true")
                    && !seen.title.is_empty()
                    && self.unserved.insert(seen.hwnd)
                {
                    notes.push(format!(
                        "window {:#x} of pid {} {:?} is not served: {why}",
                        seen.hwnd, seen.pid, seen.title
                    ));
                }
                seen
            })
            .collect();
        (list, notes)
    }

    /// The app session whose job holds the process.
    fn session_of(&self, pid: u32) -> Option<u32> {
        if self.jobs.is_empty() || pid == 0 {
            return None;
        }
        // SAFETY: a query handle, closed below.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
        if process.is_null() {
            return None;
        }
        let found = self.jobs.iter().find_map(|(&session, &job)| {
            let mut inside = FALSE;
            // SAFETY: two live handles and an out pointer.
            let ok = unsafe { IsProcessInJob(process, job, &mut inside) } != 0;
            (ok && inside != FALSE).then_some(session)
        });
        // SAFETY: opened above.
        unsafe { CloseHandle(process) };
        found
    }

    fn geometry(&self, seen: &Seen, parent: u64) -> Geometry {
        let mut flags = VISIBLE;
        if seen.popup && parent != 0 {
            flags |= POPUP;
        }
        if seen.focused {
            flags |= FOCUSED;
        }
        if seen.minimized {
            flags |= MINIMIZED;
        }
        if self.suspended {
            flags |= SUSPENDED;
        }
        Geometry {
            x: seen.x,
            y: seen.y,
            flags,
            parent,
            dpi: seen.dpi,
        }
    }

    fn apply(&mut self, change: Change, replies: &mut File) -> Result<(), String> {
        match change {
            Change::Opened { hwnd, session } => {
                let previous_retry = self.pending_capture.remove(&hwnd);
                if self.refused.contains(&hwnd) {
                    return Ok(());
                }
                let Some(seen) = self.tracker.get(hwnd).cloned() else {
                    return Ok(());
                };
                let max = self.writer.layout();
                let (w, h) = (
                    seen.width.clamp(1, max.max_width),
                    seen.height.clamp(1, max.max_height),
                );
                let parent = self
                    .tracker
                    .parent_of(&seen, |h| self.served.contains_key(&h))
                    .and_then(|h| self.served.get(&h))
                    .map_or(0, |s| s.window.id());
                let geometry = self.geometry(&seen, parent);
                let refuse = |reason: String| FromHelper::Refused {
                    session,
                    id: 0,
                    title: seen.title.clone(),
                    reason,
                };
                let window = match self.writer.claim(w, h, geometry) {
                    Ok(window) => window,
                    Err(refusal) => {
                        self.refused.insert(hwnd);
                        return send(replies, &refuse(refusal.reason().to_string()));
                    }
                };
                // Windows.Graphics.Capture refuses popups: theirs is the
                // screen at their bounds, where they are on top (P2).
                let started = if seen.popup {
                    Capture::screen(hwnd as *mut c_void).map_err(StartError::Other)
                } else {
                    self.capturer.start(hwnd as *mut c_void)
                };
                let capture = match started {
                    Ok(capture) => capture,
                    Err(e) => {
                        self.writer.free(window);
                        let message = match e {
                            StartError::WindowNotCapturable(message) => {
                                let now = Instant::now();
                                match capture_retry(previous_retry, now) {
                                    Some(retry) => {
                                        self.pending_capture.insert(hwnd, retry);
                                        return Ok(());
                                    }
                                    None => {
                                        let first = previous_retry.expect("retry expired").first;
                                        let seconds = now.duration_since(first).as_secs();
                                        format!(
                                            "the window stayed uncapturable for {seconds} s after the first refusal ({message})"
                                        )
                                    }
                                }
                            }
                            StartError::Other(message) => message,
                        };
                        self.refused.insert(hwnd);
                        return send(replies, &refuse(format!("capture: {message}")));
                    }
                };
                if !capture.cursor_off {
                    // W5: the host draws the pointer itself.
                    self.writer.free(window);
                    self.refused.insert(hwnd);
                    return send(
                        replies,
                        &refuse(format!(
                            "Windows build {} cannot leave the cursor out of a capture",
                            self.build
                        )),
                    );
                }
                let id = window.id();
                self.served.insert(
                    hwnd,
                    Served {
                        hwnd,
                        session,
                        window,
                        capture,
                        parent,
                    },
                );
                send(
                    replies,
                    &FromHelper::Opened(Opened {
                        session,
                        id,
                        pid: seen.pid,
                        title: seen.title,
                        width: w,
                        height: h,
                        parent,
                        resizable: seen.resizable && !seen.popup,
                        popup: seen.popup && parent != 0,
                        x: seen.x,
                        y: seen.y,
                        dpi: seen.dpi,
                    }),
                )?;
            }
            Change::Changed { hwnd, session } => {
                if let (Some(served), Some(seen)) = (self.served.get(&hwnd), self.tracker.get(hwnd))
                {
                    send(
                        replies,
                        &FromHelper::Changed(Changed {
                            session,
                            id: served.window.id(),
                            title: seen.title.clone(),
                            minimized: seen.minimized,
                            focused: seen.focused,
                            suspended: self.suspended,
                            x: seen.x,
                            y: seen.y,
                            dpi: seen.dpi,
                        }),
                    )?;
                }
            }
            Change::Closed { hwnd, session } => {
                self.pending_capture.remove(&hwnd);
                self.refused.remove(&hwnd);
                if let Some(served) = self.served.remove(&hwnd) {
                    let id = served.window.id();
                    drop(served.capture);
                    self.writer.free(served.window);
                    self.device.ring();
                    send(replies, &FromHelper::Closed { session, id })?;
                    // Room freed: refused windows may fit now.
                    for hwnd in std::mem::take(&mut self.refused) {
                        self.tracker.forget(hwnd);
                    }
                }
            }
            Change::NoWindow { session } => send(
                replies,
                &FromHelper::Refused {
                    session,
                    id: 0,
                    title: String::new(),
                    reason: format!(
                        "the program showed no window in {} s; a program that hands its work to a process outside the session (a single-instance program, a packaged app) shows nothing",
                        crate::appwin::tracker::NO_WINDOW_AFTER.as_secs()
                    ),
                },
            )?,
        }
        Ok(())
    }

    /// A window that lost its slot: it ends, and the agent hears why.
    fn drop_window(&mut self, id: u64, refusal: Refusal, replies: &mut File) -> Result<(), String> {
        let Some(hwnd) = self
            .served
            .iter()
            .find(|(_, s)| s.window.id() == id)
            .map(|(&h, _)| h)
        else {
            return Ok(());
        };
        let served = self.served.remove(&hwnd).expect("found above");
        if self.writer.window(id).is_some() {
            self.writer.free(served.window);
        }
        self.refused.insert(hwnd);
        send(
            replies,
            &FromHelper::Closed {
                session: served.session,
                id,
            },
        )?;
        send(
            replies,
            &FromHelper::Refused {
                session: served.session,
                id,
                title: self
                    .tracker
                    .get(hwnd)
                    .map(|s| s.title.clone())
                    .unwrap_or_default(),
                reason: refusal.reason().to_string(),
            },
        )
    }

    /// Positions and flags of every served window, from the last list.
    fn place_all(&mut self) {
        let geometries: Vec<(u64, Geometry)> = self
            .served
            .iter()
            .filter_map(|(hwnd, served)| {
                self.tracker
                    .get(*hwnd)
                    .map(|seen| (*hwnd, self.geometry(seen, served.parent)))
            })
            .collect();
        let mut moved = false;
        for (hwnd, geometry) in geometries {
            if let Some(served) = self.served.get(&hwnd) {
                moved |= self.writer.set_geometry(&served.window, geometry);
            }
        }
        if moved {
            self.device.ring();
        }
    }

    /// U10: the bounding rectangle of every monitor, in the physical pixels
    /// that the window positions are in (the helper is per-monitor aware).
    /// The host scales the absolute pointer to it, which is what the guest's
    /// absolute pointing device spans.
    fn place_desktop(&mut self) {
        // SAFETY: plain queries.
        let desktop = unsafe {
            Desktop {
                x: GetSystemMetrics(SM_XVIRTUALSCREEN),
                y: GetSystemMetrics(SM_YVIRTUALSCREEN),
                width: GetSystemMetrics(SM_CXVIRTUALSCREEN).max(0) as u32,
                height: GetSystemMetrics(SM_CYVIRTUALSCREEN).max(0) as u32,
            }
        };
        if desktop.width > 0 && desktop.height > 0 && self.writer.set_desktop(desktop) {
            self.device.ring();
        }
    }

    fn capture_all(&mut self, replies: &mut File) -> Result<(), String> {
        let mut published = false;
        let mut lost = Vec::new();
        for served in self.served.values_mut() {
            let frame = match served.capture.latest(&self.capturer) {
                Ok(Some(frame)) => frame,
                Ok(None) => continue,
                Err(e) => {
                    eprintln!("vmlab-agent capture helper: window {:#x}: {e}", served.hwnd);
                    continue;
                }
            };
            if self.writer.size(&served.window) != (frame.width, frame.height)
                && let Err(refusal) = self
                    .writer
                    .resize(&served.window, frame.width, frame.height)
            {
                lost.push((served.window.id(), refusal));
                continue;
            }
            match self.writer.publish(
                &served.window,
                served.capture.shadow.pixels(),
                frame.changed,
            ) {
                Ok(Published::Frame { .. }) => published = true,
                Ok(Published::Unchanged) => {}
                Err(refusal) => lost.push((served.window.id(), refusal)),
            }
        }
        if published {
            self.device.ring();
        }
        for (id, refusal) in lost {
            self.drop_window(id, refusal, replies)?;
        }
        Ok(())
    }

    /// H6: capture and input need the input desktop to be `Default`. On the
    /// lock screen and on a UAC prompt it is not, and every window is
    /// suspended until it is again.
    fn check_desktop(&mut self, replies: &mut File) -> Result<(), String> {
        let desktop = input_desktop();
        let suspended = desktop.as_deref() != Some("Default");
        if suspended == self.suspended {
            return Ok(());
        }
        self.suspended = suspended;
        send(
            replies,
            &FromHelper::Log(format!(
                "input desktop {}: windows {}",
                desktop
                    .as_deref()
                    .unwrap_or("not readable (a secure desktop)"),
                if suspended {
                    "suspended"
                } else {
                    "served again"
                }
            )),
        )?;
        let hwnds: Vec<(u64, u32)> = self.served.iter().map(|(&h, s)| (h, s.session)).collect();
        for (hwnd, session) in hwnds {
            self.apply(Change::Changed { hwnd, session }, replies)?;
        }
        self.place_all();
        Ok(())
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.served.clear();
        // SAFETY: the event made in `new`; every capture is dropped above.
        unsafe { CloseHandle(self.wake) };
    }
}

fn pump_messages() {
    // SAFETY: the standard loop over this thread's queue.
    unsafe {
        let mut msg: MSG = std::mem::zeroed();
        while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn on_win_event(
    _hook: HWINEVENTHOOK,
    _event: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _thread: u32,
    _time: u32,
) {
    // Events of a window itself (OBJID_WINDOW, CHILDID_SELF), not of the
    // caret, the cursor or a control inside a window.
    if !hwnd.is_null() && object == 0 && child == 0 {
        WINDOWS_CHANGED.store(true, Ordering::Release);
    }
}

unsafe extern "system" fn collect(hwnd: HWND, lparam: LPARAM) -> i32 {
    // SAFETY: lparam is the vector that `list` passed, alive for the call.
    let hwnds = unsafe { &mut *(lparam as *mut Vec<HWND>) };
    hwnds.push(hwnd);
    TRUE
}

/// One window as the tracker wants it.
fn describe(hwnd: HWND, foreground: HWND) -> (Seen, String) {
    // SAFETY: queries on a window handle; a closed one answers zeros.
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(hwnd, &mut pid);
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let exstyle = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED as u32,
            &mut cloaked as *mut u32 as *mut c_void,
            4,
        );
        let mut rect: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        ) != 0
        {
            GetWindowRect(hwnd, &mut rect);
        }
        let width = (rect.right - rect.left).max(0) as u32;
        let height = (rect.bottom - rect.top).max(0) as u32;
        let length = GetWindowTextLengthW(hwnd).max(0) as usize;
        let mut title = vec![0u16; length + 1];
        let got = GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32).max(0) as usize;
        let minimized = IsIconic(hwnd) != 0;
        let owner = GetWindow(hwnd, GW_OWNER);
        // A popup window or a tool window with no caption is a menu, a
        // tooltip or a drop-down list: served as a surface with a parent
        // (P2). A tool window with a caption (a palette) is not served.
        let captionless = style & WS_CAPTION != WS_CAPTION;
        let toolwindow = exstyle & WS_EX_TOOLWINDOW != 0;
        // A click-through popup (the drop shadow of a menu) shows nothing of
        // its own and takes no input: it is not served.
        let clickthrough = exstyle & WS_EX_TRANSPARENT != 0;
        let popup = captionless && (style & WS_POPUP != 0 || toolwindow);
        let visible = IsWindowVisible(hwnd) != 0;
        let sized = minimized || (width > 0 && height > 0);
        let why = format!(
            "visible {visible}, cloaked {cloaked:#x}, tool window {toolwindow}, popup {popup}, {width}x{height}"
        );
        let seen = Seen {
            hwnd: hwnd as u64,
            pid,
            session: None,
            title: String::from_utf16_lossy(&title[..got.min(length)]),
            x: rect.left,
            y: rect.top,
            width,
            height,
            owner: owner as u64,
            minimized,
            focused: hwnd == foreground,
            resizable: style & WS_THICKFRAME != 0,
            popup,
            dpi: super::late::dpi_for_window(hwnd),
            eligible: visible
                && cloaked == 0
                && (!toolwindow || popup)
                && !(popup && clickthrough)
                && sized,
        };
        (seen, why)
    }
}

/// A window's visible bounds on the desktop, as the tracker has them: its
/// extended frame bounds, else its window rectangle. `None` for a window
/// that is gone.
pub(super) fn bounds(hwnd: *mut c_void) -> Option<(i32, i32, u32, u32)> {
    // SAFETY: queries on a window handle; a closed one fails.
    unsafe {
        if IsWindow(hwnd as HWND) == 0 {
            return None;
        }
        let mut rect: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(
            hwnd as HWND,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut rect as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        ) != 0
            && GetWindowRect(hwnd as HWND, &mut rect) == 0
        {
            return None;
        }
        Some((
            rect.left,
            rect.top,
            (rect.right - rect.left).max(0) as u32,
            (rect.bottom - rect.top).max(0) as u32,
        ))
    }
}

/// Sizes a window to a host window of `want` pixels (W9): its visible bounds
/// become `want`, clamped to the work area of its monitor and to the
/// region's largest window, which `outer_size` decides (U7). A maximized or
/// minimized window, and one that cannot be resized, is left alone.
fn resize(hwnd: HWND, want: (u32, u32), max: (u32, u32)) -> Result<(), String> {
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{IsZoomed, SWP_NOZORDER};
    let size = |r: &RECT| {
        (
            (r.right - r.left).max(0) as u32,
            (r.bottom - r.top).max(0) as u32,
        )
    };
    // SAFETY: queries and one SetWindowPos on a window of this desktop; a
    // closed one fails.
    unsafe {
        if IsWindow(hwnd) == 0 {
            return Err("the window is gone".into());
        }
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        if style & WS_THICKFRAME == 0 || IsZoomed(hwnd) != 0 || IsIconic(hwnd) != 0 {
            return Ok(());
        }
        let mut outer: RECT = std::mem::zeroed();
        if GetWindowRect(hwnd, &mut outer) == 0 {
            return Err(format!(
                "GetWindowRect: {}",
                std::io::Error::last_os_error()
            ));
        }
        let mut frame: RECT = std::mem::zeroed();
        if DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            &mut frame as *mut RECT as *mut c_void,
            size_of::<RECT>() as u32,
        ) != 0
        {
            frame = outer;
        }
        let mut monitor: MONITORINFO = std::mem::zeroed();
        monitor.cbSize = size_of::<MONITORINFO>() as u32;
        if GetMonitorInfoW(
            MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST),
            &mut monitor,
        ) == 0
        {
            return Err("GetMonitorInfoW failed".into());
        }
        let (w, h) = crate::appwin::tracker::outer_size(
            want,
            size(&frame),
            size(&outer),
            size(&monitor.rcWork),
            max,
        );
        if SetWindowPos(
            hwnd,
            std::ptr::null_mut(),
            0,
            0,
            w as i32,
            h as i32,
            SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
        ) == 0
        {
            return Err(format!("SetWindowPos: {}", std::io::Error::last_os_error()));
        }
    }
    Ok(())
}

/// AC10: a new, empty folder of the console user's for the files the host
/// drops on one app session's windows: `Downloads\vmlab-drops\<session>-<time>`
/// in the user's profile.
fn make_drop_folder(session: u32) -> Result<String, String> {
    let profile = profile_dir().ok_or("the user's profile directory is unknown")?;
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let path = format!(r"{profile}\Downloads\vmlab-drops\{session}-{seconds}");
    std::fs::create_dir_all(&path).map_err(|e| format!("{path}: {e}"))?;
    Ok(path)
}

/// At the end of a session: its drop folder goes when nothing was dropped,
/// and `vmlab-drops` when it is empty then. A folder with files stays.
pub(super) fn remove_drop_folder(folder: &str) {
    let path = std::path::Path::new(folder);
    if std::fs::remove_dir(path).is_ok()
        && let Some(parent) = path.parent()
    {
        let _ = std::fs::remove_dir(parent);
    }
}

/// The helper's own user's profile directory.
fn profile_dir() -> Option<String> {
    use windows_sys::Win32::Security::TOKEN_QUERY;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows_sys::Win32::UI::Shell::GetUserProfileDirectoryW;
    // SAFETY: the process token, closed below; a size query, then a fetch
    // into a buffer of that size.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return None;
        }
        let mut len: u32 = 0;
        GetUserProfileDirectoryW(token, std::ptr::null_mut(), &mut len);
        let mut buf = vec![0u16; len.max(1) as usize];
        let ok = len != 0 && GetUserProfileDirectoryW(token, buf.as_mut_ptr(), &mut len) != 0;
        CloseHandle(token);
        let s = String::from_utf16_lossy(&buf)
            .trim_end_matches('\0')
            .to_string();
        (ok && !s.is_empty()).then_some(s)
    }
}

/// The name of the input desktop, `None` when it cannot be opened (the
/// secure desktop of a UAC prompt or of the logon screen).
fn input_desktop() -> Option<String> {
    // SAFETY: a desktop handle closed below; the buffer has the size given.
    unsafe {
        let desktop = OpenInputDesktop(0, FALSE, DESKTOP_READOBJECTS);
        if desktop.is_null() {
            return None;
        }
        let mut name = [0u16; 64];
        let mut needed = 0u32;
        let ok = GetUserObjectInformationW(
            desktop,
            UOI_NAME,
            name.as_mut_ptr() as *mut c_void,
            (name.len() * 2) as u32,
            &mut needed,
        ) != 0;
        CloseDesktop(desktop);
        if !ok {
            return None;
        }
        let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        Some(String::from_utf16_lossy(&name[..end]))
    }
}

/// Gives a window of another process the foreground (B6, U3). Windows lets
/// a background process take the foreground only in some states, so the ways
/// are tried in order, each checked with `GetForegroundWindow`: a plain
/// `SetForegroundWindow`; the same with the foreground thread's input
/// attached; `SwitchToThisWindow`, the call of the task switcher; and a
/// click on the window's caption. On the AC5 guest, with real input a moment
/// before, the first or the second worked every time (DESIGN.md, the AC5
/// result).
///
/// With no real input since the first logon of a fresh profile, Windows
/// refuses the first three (F6: the shell's `Search` window of SearchHost
/// holds the foreground). An injected empty mouse input, Shift, Alt or Escape
/// before `SetForegroundWindow` did not change that on the F6 guest; an
/// injected left click on the window did, as a real click does. So the last
/// way is that click (`click_caption`), where only the caption can take it.
/// It types no key: on the AC5 guest a key the helper sent left the Start
/// menu open. The foreground lock stays on for the rest of the system.
/// Returns whether the window has the foreground and the way that got it
/// there, or every way tried.
fn focus(hwnd: HWND) -> (bool, String) {
    let has = || {
        // SAFETY: plain query.
        unsafe { GetForegroundWindow() == hwnd }
    };
    // SAFETY: calls on a window handle of this desktop; a closed one fails.
    unsafe {
        if IsWindow(hwnd) == 0 {
            return (false, "the window is gone".into());
        }
        if has() {
            return (true, "already".into());
        }
        if IsIconic(hwnd) != 0 {
            ShowWindow(hwnd, SW_RESTORE);
        }
    }
    let error = || std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
    let ways: [(&str, &dyn Fn() -> String); 4] = [
        ("direct", &|| {
            // SAFETY: as above.
            let ok = unsafe { SetForegroundWindow(hwnd) };
            format!("SetForegroundWindow {ok} error {}", error())
        }),
        ("attach", &|| {
            // SAFETY: as above; the input is detached again at once.
            unsafe {
                let theirs = GetWindowThreadProcessId(GetForegroundWindow(), std::ptr::null_mut());
                let ours = GetCurrentThreadId();
                if theirs == 0 || theirs == ours {
                    return format!("no foreground thread to attach to ({theirs})");
                }
                if AttachThreadInput(ours, theirs, TRUE) == 0 {
                    return format!("AttachThreadInput error {}", error());
                }
                BringWindowToTop(hwnd);
                let ok = SetForegroundWindow(hwnd);
                AttachThreadInput(ours, theirs, FALSE);
                format!("SetForegroundWindow {ok}")
            }
        }),
        ("switch", &|| {
            // SAFETY: as above.
            unsafe { SwitchToThisWindow(hwnd, TRUE) };
            "SwitchToThisWindow".into()
        }),
        ("click", &|| click_caption(hwnd)),
    ];
    // SAFETY: plain query.
    let before = describe_foreground(unsafe { GetForegroundWindow() });
    let mut tried = Vec::new();
    for (name, way) in ways {
        let said = way();
        // The foreground moves when the target's thread takes the
        // activation, which can come a moment after the call.
        for wait in 0..5u64 {
            if has() {
                return (
                    true,
                    if wait == 0 {
                        name.into()
                    } else {
                        format!("{name} after {} ms", wait * 10)
                    },
                );
            }
            thread::sleep(Duration::from_millis(10));
        }
        tried.push(format!("{name} ({said})"));
    }
    (
        false,
        format!("none of: {}; the foreground was {before}", tried.join("; ")),
    )
}

/// When the helper last clicked a caption, so that a second click never
/// comes within the double-click time of the first: a double click on a
/// caption maximizes the window.
static LAST_CLICK: Mutex<Option<Instant>> = Mutex::new(None);

/// The first point of [`drop_points`] where the window under the cursor
/// would be `hwnd` itself, or `asked` when there is none (the drop then says
/// that no window took the files).
fn own_point(hwnd: HWND, asked: (i32, i32)) -> (i32, i32) {
    let mut client = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let mut origin = POINT { x: 0, y: 0 };
    // SAFETY: queries on a window of this desktop into locals.
    if unsafe { GetClientRect(hwnd, &mut client) == 0 || ClientToScreen(hwnd, &mut origin) == 0 } {
        return asked;
    }
    let area = (
        origin.x,
        origin.y,
        origin.x + client.right,
        origin.y + client.bottom,
    );
    drop_points(asked, area)
        .into_iter()
        .find(|&(x, y)| {
            // SAFETY: plain queries on windows of this desktop.
            unsafe {
                let on = WindowFromPoint(POINT { x, y });
                !on.is_null() && GetAncestor(on, GA_ROOT) == hwnd
            }
        })
        .unwrap_or(asked)
}

/// The points along a caption that [`click_caption`] tries, besides its
/// middle.
const CAPTION_SAMPLES: i32 = 16;

/// Clicks the middle of the window's caption with the left button and puts
/// the pointer back where it was, in one `SendInput`, which gives the window
/// the foreground as a real click does (F6). Where another window covers the
/// middle, another point along the caption. Only on a point that is the
/// window's own caption: not covered by another window (`WindowFromPoint`)
/// and answered with `HTCAPTION` (`WM_NCHITTEST`), so the click presses no
/// control, button or system menu. Returns what was done, for the caller's words.
fn click_caption(hwnd: HWND) -> String {
    let mut last = LAST_CLICK.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: plain query.
    let gap = Duration::from_millis(2 * u64::from(unsafe { GetDoubleClickTime() }));
    if last.is_some_and(|at| at.elapsed() < gap) {
        return "a click came less than twice the double-click time ago".into();
    }
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let mut back = POINT { x: 0, y: 0 };
    // SAFETY: queries on a window of this desktop into locals.
    let y = unsafe {
        if GetWindowRect(hwnd, &mut rect) == 0 || GetCursorPos(&mut back) == 0 {
            return format!(
                "no window rectangle or pointer: error {}",
                std::io::Error::last_os_error()
            );
        }
        let caption = GetSystemMetrics(SM_CYFRAME)
            + GetSystemMetrics(SM_CXPADDEDBORDER)
            + GetSystemMetrics(SM_CYCAPTION) / 2;
        rect.top + caption.min((rect.bottom - rect.top) / 2)
    };
    // The middle of the caption first, then points along it: the Start
    // menu of a fresh profile covers the middle of a window behind it (F6).
    let width = (rect.right - rect.left).max(1);
    let mut xs = vec![rect.left + width / 2];
    xs.extend((1..CAPTION_SAMPLES).map(|i| rect.left + width * i / CAPTION_SAMPLES));
    let mut refused = Vec::new();
    let Some(point) = xs.into_iter().map(|x| POINT { x, y }).find(|&point| {
        // SAFETY: queries on a window of this desktop; the message is sent
        // with a timeout and is not sent to a hung window.
        unsafe {
            let on = WindowFromPoint(point);
            if on.is_null() || GetAncestor(on, GA_ROOT) != hwnd {
                refused.push(format!("{} covered", point.x));
                return false;
            }
            let lparam = ((point.y as u16 as u32) << 16 | point.x as u16 as u32) as isize;
            let mut hit = 0usize;
            let answered = SendMessageTimeoutW(
                hwnd,
                WM_NCHITTEST,
                0,
                lparam,
                SMTO_ABORTIFHUNG,
                200,
                &mut hit,
            ) != 0;
            if !answered || hit != HTCAPTION as usize {
                refused.push(format!("{} hit {hit}", point.x));
                return false;
            }
            true
        }
    }) else {
        return format!(
            "no point of the caption at y {y} is the window's own: {}",
            refused.join(", ")
        );
    };
    // SAFETY: plain queries.
    let (vx, vy, vw, vh) = unsafe {
        (
            GetSystemMetrics(SM_XVIRTUALSCREEN),
            GetSystemMetrics(SM_YVIRTUALSCREEN),
            GetSystemMetrics(SM_CXVIRTUALSCREEN).max(2),
            GetSystemMetrics(SM_CYVIRTUALSCREEN).max(2),
        )
    };
    let input = |p: POINT, flags| {
        // SAFETY: an all-zero INPUT is a valid mouse record.
        let mut input: INPUT = unsafe { std::mem::zeroed() };
        input.r#type = INPUT_MOUSE;
        input.Anonymous.mi.dx = ((i64::from(p.x - vx) * 65535) / i64::from(vw - 1)) as i32;
        input.Anonymous.mi.dy = ((i64::from(p.y - vy) * 65535) / i64::from(vh - 1)) as i32;
        input.Anonymous.mi.dwFlags =
            flags | MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        input
    };
    let inputs = [
        input(point, 0),
        input(point, MOUSEEVENTF_LEFTDOWN),
        input(point, MOUSEEVENTF_LEFTUP),
        input(back, 0),
    ];
    *last = Some(Instant::now());
    // SAFETY: the records above, with their count and size.
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        )
    };
    if sent as usize != inputs.len() {
        return format!(
            "SendInput sent {sent} of {}: error {}",
            inputs.len(),
            std::io::Error::last_os_error()
        );
    }
    format!("clicked the caption at {},{}", point.x, point.y)
}

/// The foreground window in words, for a focus that failed.
fn describe_foreground(hwnd: HWND) -> String {
    if hwnd.is_null() {
        return "none".into();
    }
    let (seen, _) = describe(hwnd, hwnd);
    format!("{:#x} pid {} {:?}", seen.hwnd, seen.pid, seen.title)
}
