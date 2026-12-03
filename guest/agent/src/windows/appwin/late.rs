//! System functions newer than Windows 7, bound when the helper first needs
//! them. The agent is one executable for every Windows guest from Windows 7
//! on (`build-agent.sh`: the `*-win7-windows-gnu` targets), and a binary that
//! imports a function its Windows lacks does not load at all, agent and every
//! feature with it. So the capture helper, which runs on Windows 11 and Server
//! 2022 only, reaches WinRT (combase), the WinRT D3D11 interop (d3d11) and the
//! per-monitor DPI calls (user32) through `GetProcAddress`, as `conpty.rs`
//! does ConPTY. The `winrt` crate is used for interface types only: their
//! methods are vtable calls, which import nothing.

use std::ffi::{CStr, c_void};
use std::sync::OnceLock;

use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use winrt::core::{GUID, HRESULT, HSTRING, Interface};

use crate::windows::port::wide;

/// The address of `name` in the system DLL `dll`, loaded once.
fn find(dll: &str, name: &CStr) -> Result<*const c_void, String> {
    // SAFETY: a system DLL by name from System32; the module stays loaded
    // for the life of the process.
    unsafe {
        let module = LoadLibraryExW(
            wide(dll).as_ptr(),
            std::ptr::null_mut(),
            LOAD_LIBRARY_SEARCH_SYSTEM32,
        );
        if module.is_null() {
            return Err(format!(
                "{dll}: {} (this Windows has no {dll})",
                std::io::Error::last_os_error()
            ));
        }
        match GetProcAddress(module, name.as_ptr() as *const u8) {
            Some(f) => Ok(f as *const c_void),
            None => Err(format!(
                "{dll} has no {} on this Windows",
                name.to_string_lossy()
            )),
        }
    }
}

/// One late-bound function, looked up on its first call.
struct Late {
    dll: &'static str,
    name: &'static CStr,
    cell: OnceLock<Result<usize, String>>,
}

impl Late {
    const fn new(dll: &'static str, name: &'static CStr) -> Self {
        Self {
            dll,
            name,
            cell: OnceLock::new(),
        }
    }

    fn get(&self) -> Result<usize, String> {
        self.cell
            .get_or_init(|| find(self.dll, self.name).map(|f| f as usize))
            .clone()
    }
}

static RO_INITIALIZE: Late = Late::new("combase.dll", c"RoInitialize");
static RO_GET_ACTIVATION_FACTORY: Late = Late::new("combase.dll", c"RoGetActivationFactory");
static D3D11_CREATE_DEVICE: Late = Late::new("d3d11.dll", c"D3D11CreateDevice");
static CREATE_WINRT_DEVICE: Late = Late::new("d3d11.dll", c"CreateDirect3D11DeviceFromDXGIDevice");
static GET_DPI_FOR_WINDOW: Late = Late::new("user32.dll", c"GetDpiForWindow");
static SET_DPI_AWARENESS_CONTEXT: Late = Late::new("user32.dll", c"SetProcessDpiAwarenessContext");
static OLE_INITIALIZE: Late = Late::new("ole32.dll", c"OleInitialize");
static OLE_UNINITIALIZE: Late = Late::new("ole32.dll", c"OleUninitialize");
static DO_DRAG_DROP: Late = Late::new("ole32.dll", c"DoDragDrop");
static IL_CREATE_FROM_PATH: Late = Late::new("shell32.dll", c"ILCreateFromPathW");
static IL_FREE: Late = Late::new("shell32.dll", c"ILFree");
static IL_FIND_LAST_ID: Late = Late::new("shell32.dll", c"ILFindLastID");
static SH_CREATE_DATA_OBJECT: Late = Late::new("shell32.dll", c"SHCreateDataObject");

fn hresult(what: &str, hr: HRESULT) -> Result<(), String> {
    hr.ok().map_err(|e| format!("{what}: {e}"))
}

/// `RoInitialize(RO_INIT_MULTITHREADED)`.
pub fn ro_initialize() -> Result<(), String> {
    let f = RO_INITIALIZE.get()?;
    // SAFETY: the documented signature of RoInitialize.
    let f: unsafe extern "system" fn(i32) -> HRESULT = unsafe { std::mem::transmute(f) };
    // SAFETY: plain call; 1 is RO_INIT_MULTITHREADED.
    hresult("RoInitialize", unsafe { f(1) })
}

/// The activation factory of a WinRT class, as the interface `I`.
pub fn activation_factory<I: Interface>(class: &str) -> Result<I, String> {
    let f = RO_GET_ACTIVATION_FACTORY.get()?;
    // SAFETY: the documented signature of RoGetActivationFactory.
    let f: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(f) };
    let name = HSTRING::from(class);
    let mut raw = std::ptr::null_mut();
    // SAFETY: an HSTRING is one pointer at the ABI; the out pointer is
    // valid, and on success holds a reference to an `I`.
    unsafe {
        hresult(
            &format!("RoGetActivationFactory {class}"),
            f(std::mem::transmute_copy(&name), &I::IID, &mut raw),
        )?;
        Ok(I::from_raw(raw))
    }
}

/// `D3D11CreateDevice` for a WARP device with BGRA support: the device and
/// its immediate context, as raw COM pointers that the caller owns.
pub fn d3d11_create_warp_device() -> Result<(*mut c_void, *mut c_void), String> {
    const D3D_DRIVER_TYPE_WARP: i32 = 5;
    const D3D11_CREATE_DEVICE_BGRA_SUPPORT: u32 = 0x20;
    const D3D11_SDK_VERSION: u32 = 7;
    let f = D3D11_CREATE_DEVICE.get()?;
    type Create = unsafe extern "system" fn(
        *mut c_void,
        i32,
        *mut c_void,
        u32,
        *const i32,
        u32,
        u32,
        *mut *mut c_void,
        *mut i32,
        *mut *mut c_void,
    ) -> HRESULT;
    // SAFETY: the documented signature of D3D11CreateDevice.
    let f: Create = unsafe { std::mem::transmute(f) };
    let (mut device, mut context) = (std::ptr::null_mut(), std::ptr::null_mut());
    // SAFETY: valid out pointers; no adapter, no feature level list.
    hresult("D3D11CreateDevice (WARP)", unsafe {
        f(
            std::ptr::null_mut(),
            D3D_DRIVER_TYPE_WARP,
            std::ptr::null_mut(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            std::ptr::null(),
            0,
            D3D11_SDK_VERSION,
            &mut device,
            std::ptr::null_mut(),
            &mut context,
        )
    })?;
    if device.is_null() || context.is_null() {
        return Err("D3D11CreateDevice gave no device".into());
    }
    Ok((device, context))
}

/// `CreateDirect3D11DeviceFromDXGIDevice`: the WinRT device of a DXGI
/// device, as an owned raw `IInspectable`.
pub fn create_winrt_device(dxgi: *mut c_void) -> Result<*mut c_void, String> {
    let f = CREATE_WINRT_DEVICE.get()?;
    // SAFETY: the documented signature.
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HRESULT =
        unsafe { std::mem::transmute(f) };
    let mut out = std::ptr::null_mut();
    // SAFETY: a live DXGI device and a valid out pointer.
    hresult("CreateDirect3D11DeviceFromDXGIDevice", unsafe {
        f(dxgi, &mut out)
    })?;
    Ok(out)
}

/// `GetDpiForWindow`, or 96 where the Windows has none.
pub fn dpi_for_window(hwnd: HWND) -> u32 {
    let Ok(f) = GET_DPI_FOR_WINDOW.get() else {
        return 96;
    };
    // SAFETY: the documented signature.
    let f: unsafe extern "system" fn(HWND) -> u32 = unsafe { std::mem::transmute(f) };
    // SAFETY: a window handle; a closed one answers 0.
    unsafe { f(hwnd) }
}

/// `SetProcessDpiAwarenessContext(PER_MONITOR_AWARE_V2)`, so that window
/// bounds are physical pixels, as the capture's frames are.
pub fn per_monitor_dpi_awareness() {
    const PER_MONITOR_AWARE_V2: isize = -4;
    if let Ok(f) = SET_DPI_AWARENESS_CONTEXT.get() {
        // SAFETY: the documented signature.
        let f: unsafe extern "system" fn(isize) -> i32 = unsafe { std::mem::transmute(f) };
        // SAFETY: plain call.
        unsafe { f(PER_MONITOR_AWARE_V2) };
    }
}

/// `OleInitialize`: this thread becomes a single-threaded apartment with
/// OLE's drag and drop (AC10).
pub fn ole_initialize() -> Result<(), String> {
    let f = OLE_INITIALIZE.get()?;
    // SAFETY: the documented signature.
    let f: unsafe extern "system" fn(*mut c_void) -> HRESULT = unsafe { std::mem::transmute(f) };
    // SAFETY: plain call with the reserved null.
    hresult("OleInitialize", unsafe { f(std::ptr::null_mut()) })
}

/// `OleUninitialize`, after a successful [`ole_initialize`].
pub fn ole_uninitialize() {
    if let Ok(f) = OLE_UNINITIALIZE.get() {
        // SAFETY: the documented signature.
        let f: unsafe extern "system" fn() = unsafe { std::mem::transmute(f) };
        // SAFETY: plain call.
        unsafe { f() };
    }
}

/// `DoDragDrop`; its HRESULT as it is, because two success codes mean
/// different things (`DRAGDROP_S_DROP`, `DRAGDROP_S_CANCEL`).
pub fn do_drag_drop(data: *mut c_void, source: *mut c_void, allowed: u32, effect: &mut u32) -> i32 {
    let Ok(f) = DO_DRAG_DROP.get() else {
        return 0x8000_4005_u32 as i32;
    };
    // SAFETY: the documented signature.
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, u32, *mut u32) -> HRESULT =
        unsafe { std::mem::transmute(f) };
    // SAFETY: a live IDataObject and IDropSource, and a valid out pointer.
    unsafe { f(data, source, allowed, effect) }.0
}

/// `ILCreateFromPathW`: the absolute item id of a path, freed with [`il_free`].
pub fn il_create_from_path(path: &str) -> Result<*mut c_void, String> {
    let f = IL_CREATE_FROM_PATH.get()?;
    // SAFETY: the documented signature.
    let f: unsafe extern "system" fn(*const u16) -> *mut c_void = unsafe { std::mem::transmute(f) };
    // SAFETY: a NUL-terminated wide string.
    let id = unsafe { f(wide(path).as_ptr()) };
    if id.is_null() {
        return Err(format!("{path}: the shell has no item for it"));
    }
    Ok(id)
}

pub fn il_free(id: *mut c_void) {
    if let Ok(f) = IL_FREE.get() {
        // SAFETY: the documented signature.
        let f: unsafe extern "system" fn(*mut c_void) = unsafe { std::mem::transmute(f) };
        // SAFETY: an id from `il_create_from_path`, freed once.
        unsafe { f(id) };
    }
}

/// `ILFindLastID`: the last, single-level id inside `id`, which it points
/// into (not to be freed apart from `id`).
pub fn il_find_last_id(id: *mut c_void) -> Result<*mut c_void, String> {
    let f = IL_FIND_LAST_ID.get()?;
    // SAFETY: the documented signature.
    let f: unsafe extern "system" fn(*mut c_void) -> *mut c_void =
        unsafe { std::mem::transmute(f) };
    // SAFETY: an id from `il_create_from_path`.
    let last = unsafe { f(id) };
    if last.is_null() {
        return Err("ILFindLastID found no id".into());
    }
    Ok(last)
}

/// `SHCreateDataObject` of the items `children` (single-level ids) in the
/// folder `folder` (an absolute id). Absolute ids with no folder give an
/// object with no format at all (C13). Returns the interface `iid` as an
/// owned raw pointer.
pub fn sh_create_data_object(
    folder: *mut c_void,
    children: &[*mut c_void],
    iid: &GUID,
) -> Result<*mut c_void, String> {
    let f = SH_CREATE_DATA_OBJECT.get()?;
    type Create = unsafe extern "system" fn(
        *const c_void,
        u32,
        *const *mut c_void,
        *mut c_void,
        *const GUID,
        *mut *mut c_void,
    ) -> HRESULT;
    // SAFETY: the documented signature.
    let f: Create = unsafe { std::mem::transmute(f) };
    let mut out = std::ptr::null_mut();
    // SAFETY: the ids live for the call; a valid IID and out pointer.
    hresult("SHCreateDataObject", unsafe {
        f(
            folder,
            children.len() as u32,
            children.as_ptr(),
            std::ptr::null_mut(),
            iid,
            &mut out,
        )
    })?;
    if out.is_null() {
        return Err("SHCreateDataObject gave no object".into());
    }
    Ok(out)
}
