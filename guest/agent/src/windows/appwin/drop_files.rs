//! Files dropped on an app window (apps console AC10, U9). The host copied
//! the files into the session's drop folder through fileops; the helper now
//! drops them on the window as a drag from the shell does: an OLE drag
//! (`DoDragDrop`) of a shell data object of the files, with the cursor held on
//! the drop point. OLE delivers it to a window registered with
//! `RegisterDragDrop` through its `IDropTarget`, and to a window that called
//! `DragAcceptFiles` as `WM_DROPFILES`, so both kinds of program get the
//! files. `WM_DROPFILES` posted from outside would reach only the second
//! kind, and only with memory the target cannot read.
//!
//! The drag needs no button: the helper's own `IDropSource` says when to
//! drop. Every OLE and shell function is bound late (`late.rs`, K1 of the
//! AC5 result), so the agent's imports do not change.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::POINT;
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    GUITHREADINFO, GetCursorPos, GetGUIThreadInfo, PostMessageW, PostThreadMessageW, SetCursorPos,
    WM_MOUSEMOVE,
};
use winrt::core::GUID;

use super::late;
use crate::appwin::drops::{drop_folder, mouse_lparam};

/// An HRESULT at the ABI: the vtable entries below return it as it is.
type Hresult = i32;

const S_OK: Hresult = 0;
const E_NOINTERFACE: Hresult = 0x8000_4002_u32 as i32;
const DRAGDROP_S_DROP: Hresult = 0x0004_0100;
const DRAGDROP_S_CANCEL: Hresult = 0x0004_0101;
const DRAGDROP_S_USEDEFAULTCURSORS: Hresult = 0x0004_0102;
const DROPEFFECT_NONE: u32 = 0;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
const DROPEFFECT_LINK: u32 = 4;

const IID_IUNKNOWN: GUID = GUID::from_u128(0x00000000_0000_0000_c000_000000000046);
const IID_IDROPSOURCE: GUID = GUID::from_u128(0x00000121_0000_0000_c000_000000000046);
const IID_IDATAOBJECT: GUID = GUID::from_u128(0x0000010e_0000_0000_c000_000000000046);

/// How long the cursor rests on the drop point before the drop: the target
/// gets `DragEnter` and `DragOver` first, as with a hand.
const SETTLE: Duration = Duration::from_millis(150);
/// The drag is given up after this long with no drop.
const GIVE_UP: Duration = Duration::from_secs(5);
/// How often the cursor is nudged and a mouse move posted while the drag
/// runs, so that OLE's modal loop asks the source again ([`post_move`]).
const NUDGE: Duration = Duration::from_millis(20);

/// The answer of a drop: whether the window took the files, and how.
pub type Outcome = (bool, String);

/// Drops `paths` at `point` (physical pixels of the desktop) on a thread of
/// its own, which OLE needs as a single-threaded apartment. The outcome goes
/// to `done` with `id`.
pub fn start(id: u64, point: (i32, i32), paths: Vec<String>, done: mpsc::Sender<(u64, Outcome)>) {
    thread::spawn(move || {
        let outcome = drag(point, &paths).unwrap_or_else(|e| (false, e));
        let _ = done.send((id, outcome));
    });
}

fn drag(point: (i32, i32), paths: &[String]) -> Result<Outcome, String> {
    late::ole_initialize()?;
    let result = drag_initialized(point, paths);
    late::ole_uninitialize();
    result
}

fn drag_initialized(point: (i32, i32), paths: &[String]) -> Result<Outcome, String> {
    let data = DataObject::of(paths)?;
    let source = Source::new(POINT {
        x: point.0,
        y: point.1,
    });
    // The nudge keeps OLE's loop turning; it stops when the drag returns.
    // SAFETY: plain call.
    let drag_thread = unsafe { GetCurrentThreadId() };
    let running = Arc::new(AtomicBool::new(true));
    let nudge = {
        let running = Arc::clone(&running);
        thread::spawn(move || {
            let mut odd = false;
            while running.load(Ordering::Acquire) {
                odd = !odd;
                // SAFETY: plain call; it fails off the input desktop.
                unsafe { SetCursorPos(point.0 + i32::from(odd), point.1) };
                post_move(drag_thread);
                thread::sleep(NUDGE);
            }
        })
    };
    // SAFETY: plain call, before the drag starts.
    unsafe { SetCursorPos(point.0, point.1) };
    let mut effect = DROPEFFECT_NONE;
    let hr = late::do_drag_drop(
        data.0,
        &source as *const Source as *mut c_void,
        DROPEFFECT_COPY,
        &mut effect,
    );
    running.store(false, Ordering::Release);
    let _ = nudge.join();
    // SAFETY: as above: the cursor ends on the drop point.
    unsafe { SetCursorPos(point.0, point.1) };
    let effect_name = match effect {
        DROPEFFECT_COPY => "copy",
        DROPEFFECT_MOVE => "move",
        DROPEFFECT_LINK => "link",
        _ => "none",
    };
    Ok(match hr {
        DRAGDROP_S_DROP if effect != DROPEFFECT_NONE => (
            true,
            format!("{} file(s) dropped ({effect_name})", paths.len()),
        ),
        DRAGDROP_S_DROP => (
            false,
            "the window under the drop point took no files".into(),
        ),
        DRAGDROP_S_CANCEL => (
            false,
            format!(
                "the drop was given up after {} s (calls of the drag: {})",
                GIVE_UP.as_secs(),
                source.calls.load(Ordering::Relaxed)
            ),
        ),
        hr => (false, format!("DoDragDrop failed: {hr:#010x}")),
    })
}

/// Posts a mouse move to the drag's capture window, or to the drag thread
/// before it has one. OLE's loop asks the source only when it gets a mouse or
/// key message, and with no button down the system gives the hidden capture
/// window of a thread that is not in the foreground no mouse input while the
/// cursor is over the target's window: a moved cursor alone left
/// `DoDragDrop` waiting for ever (C13 of the checklist).
fn post_move(thread: u32) {
    // SAFETY: plain calls on a zeroed, sized struct and a point of ours.
    unsafe {
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<GUITHREADINFO>() as u32;
        let mut at = POINT { x: 0, y: 0 };
        GetCursorPos(&mut at);
        if GetGUIThreadInfo(thread, &mut info) != 0 && !info.hwndCapture.is_null() {
            ScreenToClient(info.hwndCapture, &mut at);
            PostMessageW(info.hwndCapture, WM_MOUSEMOVE, 0, mouse_lparam(at.x, at.y));
        } else {
            PostThreadMessageW(thread, WM_MOUSEMOVE, 0, mouse_lparam(at.x, at.y));
        }
    }
}

/// A shell data object of files in one folder (`CF_HDROP` and the shell's
/// own formats), released on drop.
struct DataObject(*mut c_void);

impl DataObject {
    fn of(paths: &[String]) -> Result<Self, String> {
        let folder = drop_folder(paths)?;
        let mut ids = Vec::with_capacity(paths.len() + 1);
        let made = (|| {
            ids.push(late::il_create_from_path(&folder)?);
            let mut children = Vec::with_capacity(paths.len());
            for path in paths {
                let id = late::il_create_from_path(path)?;
                ids.push(id);
                children.push(late::il_find_last_id(id)?);
            }
            late::sh_create_data_object(ids[0], &children, &IID_IDATAOBJECT)
        })();
        for id in ids {
            late::il_free(id);
        }
        made.map(Self)
    }
}

impl Drop for DataObject {
    fn drop(&mut self) {
        // SAFETY: a COM object we hold one reference to; Release is the
        // third entry of every vtable.
        unsafe {
            let vtbl = *(self.0 as *const *const usize);
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                std::mem::transmute(*vtbl.add(2));
            release(self.0);
        }
    }
}

/// The helper's `IDropSource`: it drops once the cursor has rested on the
/// point for [`SETTLE`], whatever the buttons say, and gives up after
/// [`GIVE_UP`]. It lives on the drag thread's stack for the whole drag, and
/// OLE holds its references only inside `DoDragDrop`.
#[repr(C)]
struct Source {
    vtbl: *const SourceVtbl,
    refs: AtomicU32,
    calls: AtomicU32,
    point: POINT,
    started: Instant,
}

#[repr(C)]
struct SourceVtbl {
    query_interface:
        unsafe extern "system" fn(*mut Source, *const GUID, *mut *mut c_void) -> Hresult,
    add_ref: unsafe extern "system" fn(*mut Source) -> u32,
    release: unsafe extern "system" fn(*mut Source) -> u32,
    query_continue_drag: unsafe extern "system" fn(*mut Source, i32, u32) -> Hresult,
    give_feedback: unsafe extern "system" fn(*mut Source, u32) -> Hresult,
}

static SOURCE_VTBL: SourceVtbl = SourceVtbl {
    query_interface,
    add_ref,
    release,
    query_continue_drag,
    give_feedback,
};

impl Source {
    fn new(point: POINT) -> Self {
        Self {
            vtbl: &SOURCE_VTBL,
            refs: AtomicU32::new(1),
            calls: AtomicU32::new(0),
            point,
            started: Instant::now(),
        }
    }
}

unsafe extern "system" fn query_interface(
    this: *mut Source,
    iid: *const GUID,
    out: *mut *mut c_void,
) -> Hresult {
    // SAFETY: OLE passes a valid IID and out pointer.
    unsafe {
        let iid = &*iid;
        if *iid == IID_IUNKNOWN || *iid == IID_IDROPSOURCE {
            add_ref(this);
            *out = this as *mut c_void;
            S_OK
        } else {
            *out = std::ptr::null_mut();
            E_NOINTERFACE
        }
    }
}

unsafe extern "system" fn add_ref(this: *mut Source) -> u32 {
    // SAFETY: the source outlives the drag.
    unsafe { (*this).refs.fetch_add(1, Ordering::AcqRel) + 1 }
}

unsafe extern "system" fn release(this: *mut Source) -> u32 {
    // SAFETY: as above; the memory is the drag thread's, never freed here.
    unsafe {
        (*this)
            .refs
            .fetch_sub(1, Ordering::AcqRel)
            .saturating_sub(1)
    }
}

unsafe extern "system" fn query_continue_drag(
    this: *mut Source,
    escape: i32,
    _keys: u32,
) -> Hresult {
    // SAFETY: as above.
    let source = unsafe { &*this };
    let calls = source.calls.fetch_add(1, Ordering::Relaxed) + 1;
    let elapsed = source.started.elapsed();
    if escape != 0 || elapsed >= GIVE_UP {
        return DRAGDROP_S_CANCEL;
    }
    if calls >= 3 && elapsed >= SETTLE {
        // SAFETY: plain call: the drop happens where the point is.
        unsafe { SetCursorPos(source.point.x, source.point.y) };
        return DRAGDROP_S_DROP;
    }
    S_OK
}

unsafe extern "system" fn give_feedback(_this: *mut Source, _effect: u32) -> Hresult {
    DRAGDROP_S_USEDEFAULTCURSORS
}

/// Whether every path is a file directly inside `folder`, the session's drop
/// folder: the helper drops nothing else.
pub fn inside(folder: &str, paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("a drop names no file".into());
    }
    for path in paths {
        let file = std::path::Path::new(path);
        let parent_ok = file
            .parent()
            .is_some_and(|p| p.as_os_str().eq_ignore_ascii_case(folder));
        if !parent_ok || path.contains("..") {
            return Err(format!("{path} is not in the session's drop folder"));
        }
        if !file.is_file() {
            return Err(format!("{path} is not a file"));
        }
    }
    Ok(())
}
