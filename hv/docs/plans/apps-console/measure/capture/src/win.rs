//! The Windows half: the IVSHMEM device, the mover window and the capture loop.

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ptr::{read_volatile, write_volatile};
use std::sync::atomic::{Ordering, fence};
use std::time::Duration;

use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_GET_DEVICE_INTERFACE_LIST_PRESENT, CM_Get_Device_Interface_List_SizeW,
    CM_Get_Device_Interface_ListW, CR_SUCCESS,
};
use windows::Win32::Foundation::{
    CloseHandle, FILETIME, GENERIC_READ, GENERIC_WRITE, HANDLE, HMODULE, HWND, LPARAM, LRESULT,
    WPARAM,
};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_FLAG_DO_NOT_WAIT,
    D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ADAPTER_DESC, DXGI_ERROR_WAS_STILL_DRAWING, IDXGIDevice,
};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CDS_FULLSCREEN, ChangeDisplaySettingsExW,
    CreateCompatibleDC, CreateDIBSection, DEVMODEW, DIB_RGB_COLORS, DM_PELSHEIGHT, DM_PELSWIDTH,
    GetDC, SRCCOPY, SelectObject,
};
use windows::Win32::Media::timeBeginPeriod;
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Performance::{QueryPerformanceCounter, QueryPerformanceFrequency};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use windows::Win32::UI::HiDpi::{
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowW,
    IDC_ARROW, LoadCursorW, MSG, PM_REMOVE, PeekMessageW, RegisterClassW, SW_SHOW, ShowWindow,
    TranslateMessage, WNDCLASSW, WS_EX_APPWINDOW, WS_POPUP, WS_VISIBLE,
};
use windows::core::{GUID, Interface, PCWSTR, w};

use crate::layout::*;
use crate::stats::Samples;

type Result<T> = std::result::Result<T, String>;

fn err(what: &str) -> impl Fn(windows::core::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

const MOVER_CLASS: PCWSTR = w!("VmlabSpikeMover");

pub fn run(args: &[String]) -> Result<()> {
    // SAFETY: called once at start, before any window exists.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        timeBeginPeriod(1);
    }
    match args.first().map(String::as_str) {
        Some("mover") => mover(&args[1..]),
        Some("capture") => capture(&args[1..]),
        Some("probe") => probe(),
        _ => Err("usage: capture mover|capture|probe [options] (see the source)".into()),
    }
}

fn option<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .map(String::as_str)
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn number(args: &[String], name: &str, default: u64) -> Result<u64> {
    option(args, name).map_or(Ok(default), |v| {
        v.parse().map_err(|_| format!("{name}: not a number: {v}"))
    })
}

struct Clock {
    frequency: i64,
}

impl Clock {
    fn new() -> Self {
        let mut frequency = 0;
        // SAFETY: a valid out pointer.
        unsafe { QueryPerformanceFrequency(&mut frequency) }.expect("QPC frequency");
        Self { frequency }
    }

    fn now(&self) -> i64 {
        let mut counter = 0;
        // SAFETY: a valid out pointer.
        unsafe { QueryPerformanceCounter(&mut counter) }.expect("QPC");
        counter
    }

    /// A span of QPC ticks in nanoseconds.
    fn ns(&self, ticks: i64) -> f64 {
        ticks as f64 * 1e9 / self.frequency as f64
    }

    fn us(&self, ticks: i64) -> f64 {
        self.ns(ticks) / 1000.0
    }
}

// ----------------------------------------------------------------------------
// The mover.

unsafe extern "system" fn mover_proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // SAFETY: the arguments are the ones Windows passed.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

fn mover(args: &[String]) -> Result<()> {
    let width = number(args, "--width", 1920)? as i32;
    let height = number(args, "--height", 1080)? as i32;
    let seconds = number(args, "--seconds", 600)?;
    let stamp_row = number(args, "--stamp-row", 400)? as i32;
    let full = match option(args, "--pattern").unwrap_or("full") {
        "full" => true,
        "box" => false,
        other => return Err(format!("--pattern: full or box, not {other}")),
    };
    let clock = Clock::new();
    // `--display WxH`: the desktop mode while the mover runs (CDS_FULLSCREEN
    // puts the old one back when the process ends).
    let mut display = String::from("unchanged");
    if let Some(mode) = option(args, "--display") {
        let (w, h) = mode
            .split_once('x')
            .and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)))
            .ok_or(format!("--display: WxH, not {mode}"))?;
        let devmode = DEVMODEW {
            dmSize: size_of::<DEVMODEW>() as u16,
            dmFields: DM_PELSWIDTH | DM_PELSHEIGHT,
            dmPelsWidth: w,
            dmPelsHeight: h,
            ..Default::default()
        };
        // SAFETY: a valid mode for the primary display.
        let result = unsafe {
            ChangeDisplaySettingsExW(PCWSTR::null(), Some(&devmode), None, CDS_FULLSCREEN, None)
        };
        display = format!("{mode}: {}", result.0);
    }
    // SAFETY: plain Win32 window creation; every pointer outlives its use.
    unsafe {
        let instance = GetModuleHandleW(None).map_err(err("GetModuleHandleW"))?;
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(mover_proc),
            hInstance: instance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: MOVER_CLASS,
            ..Default::default()
        };
        RegisterClassW(&class);
        let hwnd = CreateWindowExW(
            WS_EX_APPWINDOW,
            MOVER_CLASS,
            w!("vmlab capture spike: mover"),
            WS_POPUP | WS_VISIBLE,
            0,
            0,
            width,
            height,
            None,
            None,
            Some(instance.into()),
            None,
        )
        .map_err(err("CreateWindowExW"))?;
        let _ = ShowWindow(hwnd, SW_SHOW);
        let window_dc = GetDC(Some(hwnd));
        let memory_dc = CreateCompatibleDC(Some(window_dc));
        let info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(memory_dc), &info, DIB_RGB_COLORS, &mut bits, None, 0)
            .map_err(err("CreateDIBSection"))?;
        SelectObject(memory_dc, bitmap.into());
        let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (width * height) as usize);
        for p in pixels.iter_mut() {
            *p = 0x0040_4040;
        }
        let period = clock.frequency / 60;
        let start = clock.now();
        let end = start + clock.frequency * seconds as i64;
        let mut next = start;
        let mut frame: i64 = 0;
        let box_size = 256;
        let mut last_box_x = 0;
        loop {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let now = clock.now();
            if now >= end {
                break;
            }
            if now < next {
                std::thread::sleep(Duration::from_micros(500));
                continue;
            }
            next += period;
            if next < now {
                next = now + period;
            }
            frame += 1;
            if full {
                let shift = (frame * 8) as u32;
                for y in 0..height as usize {
                    let row = &mut pixels[y * width as usize..(y + 1) * width as usize];
                    for (x, p) in row.iter_mut().enumerate() {
                        let v = (x as u32 + y as u32 + shift) & 0xff;
                        *p = (v << 16) | (((v * 3) & 0xff) << 8) | (255 - v);
                    }
                }
            } else {
                let box_x = ((frame * 6) % (width as i64 - box_size)) as usize;
                for y in stamp_row as usize..(stamp_row + box_size as i32) as usize {
                    let row = &mut pixels[y * width as usize..(y + 1) * width as usize];
                    for p in &mut row[last_box_x..last_box_x + box_size as usize] {
                        *p = 0x0040_4040;
                    }
                    for p in &mut row[box_x..box_x + box_size as usize] {
                        *p = 0x00e0_8020;
                    }
                }
                last_box_x = box_x;
            }
            // The stamp, last, right before the picture goes to the window.
            let stamp = clock.now() as u64;
            let row = &mut pixels[stamp_row as usize * width as usize..];
            for bit in 0..STAMP_BITS {
                row[bit] = if stamp >> bit & 1 == 1 {
                    0x00ff_ffff
                } else {
                    0
                };
            }
            for m in 0..STAMP_MARKER {
                row[STAMP_BITS + m] = if m % 2 == 0 { 0x00ff_ffff } else { 0 };
            }
            let _ = BitBlt(
                window_dc,
                0,
                0,
                width,
                height,
                Some(memory_dc),
                0,
                0,
                SRCCOPY,
            );
        }
        println!("{{\"mover_frames\":{frame},\"display\":{display:?}}}");
    }
    Ok(())
}

fn read_stamp(row: &[u8]) -> Option<i64> {
    let white = |x: usize| row[x * 4 + 1] > 128;
    for m in 0..STAMP_MARKER {
        if white(STAMP_BITS + m) != (m % 2 == 0) {
            return None;
        }
    }
    let mut value = 0u64;
    for bit in 0..STAMP_BITS {
        if white(bit) {
            value |= 1 << bit;
        }
    }
    Some(value as i64)
}

// ----------------------------------------------------------------------------
// The IVSHMEM device (guest/vdisplay-windows/ivshmem.h).

const IVSHMEM_INTERFACE: GUID = GUID::from_values(
    0xdf576976,
    0x569d,
    0x4672,
    [0x95, 0xa0, 0xf5, 0x7e, 0x4e, 0xa0, 0xb2, 0x10],
);
const IOCTL_SIZE: u32 = 0x0022_2004;
const IOCTL_MAP: u32 = 0x0022_2008;
const IOCTL_RING: u32 = 0x0022_2010;

#[repr(C)]
#[derive(Default)]
struct Mapping {
    peer_id: u16,
    size: u64,
    memory: usize,
    vectors: u16,
}

#[repr(C)]
struct Ring {
    peer_id: u16,
    vector: u16,
}

struct Device {
    handle: HANDLE,
    base: *mut u8,
    size: u64,
    path: String,
}

impl Device {
    fn r32(&self, offset: u64) -> u32 {
        // SAFETY: offsets are checked against the region size by the callers.
        unsafe { read_volatile(self.base.add(offset as usize) as *const u32) }
    }
    fn r64(&self, offset: u64) -> u64 {
        // SAFETY: as r32.
        unsafe { read_volatile(self.base.add(offset as usize) as *const u64) }
    }
    fn w32(&self, offset: u64, value: u32) {
        // SAFETY: as r32.
        unsafe { write_volatile(self.base.add(offset as usize) as *mut u32, value) }
    }
    fn w64(&self, offset: u64, value: u64) {
        // SAFETY: as r32.
        unsafe { write_volatile(self.base.add(offset as usize) as *mut u64, value) }
    }

    fn ring(&self) -> bool {
        if self.handle.is_invalid() {
            return true;
        }
        let request = Ring {
            peer_id: 0,
            vector: 0,
        };
        // SAFETY: a valid handle and a valid input buffer.
        unsafe {
            DeviceIoControl(
                self.handle,
                IOCTL_RING,
                Some(&request as *const Ring as *const c_void),
                size_of::<Ring>() as u32,
                None,
                0,
                None,
                None,
            )
        }
        .is_ok()
    }
}

/// Every IVSHMEM interface path that is present.
fn interfaces() -> Result<Vec<Vec<u16>>> {
    let mut length = 0u32;
    // SAFETY: valid pointers; the list is double-NUL terminated.
    unsafe {
        if CM_Get_Device_Interface_List_SizeW(
            &mut length,
            &IVSHMEM_INTERFACE,
            PCWSTR::null(),
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        ) != CR_SUCCESS
        {
            return Err("CM_Get_Device_Interface_List_SizeW failed".into());
        }
        let mut buffer = vec![0u16; length as usize + 2];
        if CM_Get_Device_Interface_ListW(
            &IVSHMEM_INTERFACE,
            PCWSTR::null(),
            &mut buffer,
            CM_GET_DEVICE_INTERFACE_LIST_PRESENT,
        ) != CR_SUCCESS
        {
            return Err("CM_Get_Device_Interface_ListW failed".into());
        }
        Ok(buffer
            .split(|c| *c == 0)
            .filter(|s| !s.is_empty())
            .map(|s| {
                let mut path = s.to_vec();
                path.push(0);
                path
            })
            .collect())
    }
}

/// Opens and maps one interface. The error says which step refused.
fn map(path: &[u16]) -> Result<Device> {
    let text = String::from_utf16_lossy(&path[..path.len() - 1]);
    // SAFETY: a NUL-terminated path; the out buffers are the sizes given.
    unsafe {
        let handle = CreateFileW(
            PCWSTR(path.as_ptr()),
            (GENERIC_READ | GENERIC_WRITE).0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
        .map_err(|e| format!("open {text}: {e}"))?;
        let mut size = 0u64;
        let mut returned = 0u32;
        if let Err(e) = DeviceIoControl(
            handle,
            IOCTL_SIZE,
            None,
            0,
            Some(&mut size as *mut u64 as *mut c_void),
            8,
            Some(&mut returned),
            None,
        ) {
            let _ = CloseHandle(handle);
            return Err(format!("size {text}: {e}"));
        }
        // Write-combined, as the monitor driver maps it.
        let config: u8 = 2;
        let mut mapping = Mapping::default();
        if let Err(e) = DeviceIoControl(
            handle,
            IOCTL_MAP,
            Some(&config as *const u8 as *const c_void),
            1,
            Some(&mut mapping as *mut Mapping as *mut c_void),
            size_of::<Mapping>() as u32,
            Some(&mut returned),
            None,
        ) {
            let _ = CloseHandle(handle);
            return Err(format!("map {text}: {e}"));
        }
        if mapping.memory == 0 || mapping.size != size {
            let _ = CloseHandle(handle);
            return Err(format!("map {text}: no memory, or a size that differs"));
        }
        Ok(Device {
            handle,
            base: mapping.memory as *mut u8,
            size,
            path: text,
        })
    }
}

fn header_version(device: &Device) -> Option<u32> {
    if device.size < HEADER_SIZE {
        return None;
    }
    // SAFETY: the region is at least one page.
    let magic = unsafe { std::slice::from_raw_parts(device.base, 8) };
    (magic == MAGIC).then(|| device.r32(H_VERSION))
}

/// Writes the version-2 header the host would write (L2), for the spike only.
fn write_standalone_header(device: &Device) {
    for offset in (0..HEADER_SIZE).step_by(8) {
        device.w64(offset, 0);
    }
    for offset in (MEASURE..TABLE + SLOT_SIZE).step_by(8) {
        device.w64(offset, 0);
    }
    device.w32(H_VERSION, VERSION);
    device.w32(H_HEADER_SIZE, HEADER_SIZE as u32);
    device.w64(H_REGION_SIZE, device.size);
    device.w32(H_MAX_WIDTH, MAX_WIDTH);
    device.w32(H_MAX_HEIGHT, MAX_HEIGHT);
    device.w32(H_MONITOR_BUFFERS, 0);
    device.w32(H_FEATURES, FEATURE_WINDOWS);
    device.w32(H_SLOT_COUNT, 1);
    device.w64(H_TABLE, TABLE);
    device.w64(H_HEAP, HEAP);
    device.w64(H_HEAP_SIZE, device.size - HEAP);
    device.w32(H_HOST_EPOCH, 1);
    fence(Ordering::SeqCst);
    // SAFETY: the region is at least one page.
    unsafe { std::ptr::copy_nonoverlapping(MAGIC.as_ptr(), device.base, 8) };
}

fn open_region(standalone: bool) -> Result<Device> {
    let mut refused = Vec::new();
    for path in interfaces()? {
        match map(&path) {
            Ok(device) => {
                let version = header_version(&device);
                let ok = match version {
                    Some(2) => device.r32(H_FEATURES) & FEATURE_WINDOWS != 0,
                    Some(1) => standalone && device.size >= 256 << 20,
                    _ => false,
                };
                if ok {
                    if version == Some(1) {
                        write_standalone_header(&device);
                    }
                    return Ok(device);
                }
                refused.push(format!("{}: header version {version:?}", device.path));
                // SAFETY: closing the owner handle releases the mapping.
                unsafe {
                    let _ = CloseHandle(device.handle);
                }
            }
            Err(e) => refused.push(e),
        }
    }
    Err(format!("no window region: {}", refused.join("; ")))
}

/// `--memory`: a region in the process's own memory, with the standalone
/// header, for a guest without a working IVSHMEM device. It measures the
/// guest side alone: capture, the staging copy, the row compare and the copy
/// into the buffers (here ordinary memory, not the write-combined BAR).
fn memory_region() -> Device {
    let size = 256u64 << 20;
    let memory: &'static mut [u64] = Vec::leak(vec![0u64; (size / 8) as usize]);
    let device = Device {
        handle: HANDLE::default(),
        base: memory.as_mut_ptr() as *mut u8,
        size,
        path: "process memory".into(),
    };
    write_standalone_header(&device);
    device
}

/// `capture probe`: every IVSHMEM interface, whether it maps, and a second map
/// of the same interface from the same process (F5).
fn probe() -> Result<()> {
    let paths = interfaces()?;
    println!("{{\"interfaces\":{},", paths.len());
    print!("\"devices\":[");
    for (i, path) in paths.iter().enumerate() {
        let first = map(path);
        let line = match &first {
            Ok(device) => {
                let second = match map(path) {
                    Ok(d) => {
                        // SAFETY: closing the second handle.
                        unsafe {
                            let _ = CloseHandle(d.handle);
                        }
                        "mapped".to_string()
                    }
                    Err(e) => e,
                };
                format!(
                    "{{\"size\":{},\"version\":{:?},\"second_map\":{:?}}}",
                    device.size,
                    header_version(device),
                    second
                )
            }
            Err(e) => format!("{{\"error\":{e:?}}}"),
        };
        print!("{}{line}", if i > 0 { "," } else { "" });
        if let Ok(device) = first {
            // SAFETY: closing the first handle.
            unsafe {
                let _ = CloseHandle(device.handle);
            }
        }
    }
    println!("]}}");
    Ok(())
}

// ----------------------------------------------------------------------------
// The capture.

fn d3d_device(kind: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let mut device = None;
    let mut context = None;
    // SAFETY: valid out pointers.
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .map_err(err("D3D11CreateDevice"))?;
    }
    Ok((device.ok_or("no device")?, context.ok_or("no context")?))
}

fn adapter_name(device: &ID3D11Device) -> String {
    let describe = || -> windows::core::Result<DXGI_ADAPTER_DESC> {
        let dxgi: IDXGIDevice = device.cast()?;
        // SAFETY: a live DXGI device.
        unsafe { dxgi.GetAdapter()?.GetDesc() }
    };
    match describe() {
        Ok(desc) => {
            let end = desc.Description.iter().position(|c| *c == 0).unwrap_or(128);
            String::from_utf16_lossy(&desc.Description[..end])
        }
        Err(e) => format!("unknown ({e})"),
    }
}

fn cpu_seconds() -> f64 {
    let (mut c, mut e, mut k, mut u) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: valid out pointers for the current process.
    unsafe {
        let _ = GetProcessTimes(GetCurrentProcess(), &mut c, &mut e, &mut k, &mut u);
    }
    let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64) as f64 / 1e7;
    t(k) + t(u)
}

struct Slot {
    stride: u32,
    buffers: Vec<u64>,
    /// Rows damaged by the frames that each buffer has not seen yet.
    owed: Vec<Option<(u32, u32)>>,
    front: usize,
    seq: u32,
}

fn union(a: Option<(u32, u32)>, b: Option<(u32, u32)>) -> Option<(u32, u32)> {
    match (a, b) {
        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
        (a, None) => a,
        (None, b) => b,
    }
}

impl Slot {
    /// Claims slot 0 for a window of this size, with new extents (L4).
    fn claim(device: &Device, width: u32, height: u32, count: usize, window: u64) -> Result<Self> {
        let stride = width * 4;
        let length = align_page(stride as u64 * height as u64);
        let heap = device.r64(H_HEAP);
        let heap_size = device.r64(H_HEAP_SIZE);
        if length * count as u64 > heap_size {
            return Err(format!(
                "{width}x{height} with {count} buffers does not fit the heap"
            ));
        }
        let buffers: Vec<u64> = (0..count as u64).map(|i| heap + i * length).collect();
        let table = device.r64(H_TABLE);
        device.w32(table + S_STATE, 0);
        fence(Ordering::SeqCst);
        device.w32(table + S_SEQ, 0);
        device.w64(table + S_WINDOW, window);
        device.w32(table + S_FRONT, 0);
        device.w32(table + S_WIDTH, width);
        device.w32(table + S_HEIGHT, height);
        device.w32(table + S_STRIDE, stride);
        device.w32(table + S_FORMAT, XRGB8888);
        device.w32(table + S_FLAGS, 1);
        device.w64(table + S_BUF0, buffers[0]);
        device.w64(table + S_BUF0 + 8, length);
        device.w64(table + S_BUF1, buffers[1]);
        device.w64(table + S_BUF1 + 8, length);
        device.w64(table + S_SPIKE_BUF2, buffers.get(2).copied().unwrap_or(0));
        fence(Ordering::SeqCst);
        device.w32(table + S_STATE, 1);
        device.w32(G_TABLE_SEQ, device.r32(G_TABLE_SEQ).wrapping_add(1));
        Ok(Self {
            stride,
            owed: vec![Some((0, height - 1)); count],
            buffers,
            front: 0,
            seq: 0,
        })
    }
}

fn staging_texture(d3d: &ID3D11Device, width: u32, height: u32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_STAGING,
        BindFlags: 0,
        CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
        MiscFlags: 0,
    };
    let mut texture = None;
    // SAFETY: a valid description and out pointer.
    unsafe { d3d.CreateTexture2D(&desc, None, Some(&mut texture)) }
        .map_err(err("CreateTexture2D"))?;
    texture.ok_or_else(|| "no staging texture".into())
}

/// A frame whose copy into a staging texture is issued and not yet read.
struct Pending {
    index: usize,
    /// QPC when the frame was taken from the pool, and when its copy was issued.
    t0: i64,
    issued: i64,
    host_at_t0: u64,
    wgc_qpc: i64,
}

/// The state of the capture loop that a frame's reading changes.
struct Run<'a> {
    device: &'a Device,
    clock: &'a Clock,
    compare: bool,
    from_shadow: bool,
    stamp_row: usize,
    count: usize,
    helper_epoch: u32,
    window_counter: u64,
    slot: Option<Slot>,
    shadow: Vec<u8>,
    gpu_copy: Samples,
    copy_to_map: Samples,
    row_compare: Samples,
    bar_copy: Samples,
    publish: Samples,
    total: Samples,
    app_to_publish: Samples,
    wgc_to_publish: Samples,
    published: u64,
    unchanged: u64,
    stamped: u64,
}

impl Run<'_> {
    /// A new window size: a new shadow and the slot claimed with new extents.
    fn claim(&mut self, width: u32, height: u32) -> Result<()> {
        self.shadow = vec![0; (width * 4 * height) as usize];
        self.window_counter += 1;
        self.slot = Some(Slot::claim(
            self.device,
            width,
            height,
            self.count,
            (self.helper_epoch as u64) << 32 | self.window_counter,
        )?);
        Ok(())
    }

    /// Maps the staging texture of `p` and publishes its frame (H3, L4).
    /// With `wait` false, returns false while the GPU has not done the copy.
    fn finish(
        &mut self,
        context: &ID3D11DeviceContext,
        staged: &ID3D11Texture2D,
        p: &Pending,
        (width, height): (u32, u32),
        wait: bool,
    ) -> Result<bool> {
        let clock = self.clock;
        let device = self.device;
        let tm = clock.now();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        let flags = if wait {
            0
        } else {
            D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32
        };
        // SAFETY: a live staging texture with CPU read access.
        match unsafe { context.Map(staged, 0, D3D11_MAP_READ, flags, Some(&mut mapped)) } {
            Ok(()) => {}
            Err(e) if !wait && e.code() == DXGI_ERROR_WAS_STILL_DRAWING => return Ok(false),
            Err(e) => return Err(format!("Map: {e}")),
        }
        let t1 = clock.now();
        let pitch = mapped.RowPitch as usize;
        let row_bytes = width as usize * 4;
        // SAFETY: the mapping covers RowPitch * height bytes until the Unmap.
        let source = unsafe {
            std::slice::from_raw_parts(mapped.pData as *const u8, pitch * height as usize)
        };
        let row = |y: usize| &source[y * pitch..y * pitch + row_bytes];
        let stamp = (self.stamp_row < height as usize
            && width as usize >= STAMP_BITS + STAMP_MARKER)
            .then(|| read_stamp(row(self.stamp_row)))
            .flatten();
        // H3: compare rows with the last frame while keeping a copy of it.
        let damage = if self.compare {
            let (mut first, mut last) = (None, 0u32);
            for y in 0..height as usize {
                let old = &mut self.shadow[y * row_bytes..(y + 1) * row_bytes];
                if old != row(y) {
                    old.copy_from_slice(row(y));
                    first.get_or_insert(y as u32);
                    last = y as u32;
                }
            }
            first.map(|f| (f, last))
        } else {
            Some((0, height - 1))
        };
        let t2 = clock.now();
        let Some(damage) = damage else {
            self.unchanged += 1;
            // SAFETY: mapped above.
            unsafe { context.Unmap(staged, 0) };
            return Ok(true);
        };
        let slot = self.slot.as_mut().ok_or("no slot")?;
        for owed in slot.owed.iter_mut() {
            *owed = union(*owed, Some(damage));
        }
        let back = (slot.front + 1) % self.count;
        let rows = slot.owed[back].take().unwrap();
        let base = slot.buffers[back];
        for y in rows.0..=rows.1 {
            let y = y as usize;
            let from = if self.from_shadow {
                &self.shadow[y * row_bytes..(y + 1) * row_bytes]
            } else {
                row(y)
            };
            // SAFETY: the extent holds stride * height bytes inside the region.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    from.as_ptr(),
                    device
                        .base
                        .add((base + y as u64 * slot.stride as u64) as usize),
                    row_bytes,
                );
            }
        }
        // SAFETY: mapped above.
        unsafe { context.Unmap(staged, 0) };
        let t3 = clock.now();
        // Publication (L4): fields, front buffer, a full fence, the sequence, the doorbell.
        let table = device.r64(H_TABLE);
        device.w32(table + S_DAMAGE, 0);
        device.w32(table + S_DAMAGE + 4, damage.0);
        device.w32(table + S_DAMAGE + 8, width);
        device.w32(table + S_DAMAGE + 12, damage.1 - damage.0 + 1);
        device.w32(table + S_FRONT, back as u32);
        slot.front = back;
        slot.seq = slot.seq.wrapping_add(1).max(1);
        let entry = ring_entry(slot.seq);
        let at = |qpc: i64| -> u64 {
            if p.host_at_t0 == 0 {
                0
            } else {
                (p.host_at_t0 as i64 - clock.ns(p.t0 - qpc) as i64).max(0) as u64
            }
        };
        device.w32(entry + R_SEQ, 0);
        fence(Ordering::SeqCst);
        device.w64(entry + R_APP_PRESENT, stamp.map_or(0, at));
        device.w64(entry + R_WGC_PRESENT, at(p.wgc_qpc));
        device.w32(entry + R_ROWS_COPIED, rows.1 - rows.0 + 1);
        device.w32(entry + R_ROWS_DAMAGED, damage.1 - damage.0 + 1);
        let t4 = clock.now();
        device.w64(entry + R_PUBLISH, at(t4));
        fence(Ordering::SeqCst);
        device.w32(entry + R_SEQ, slot.seq);
        fence(Ordering::SeqCst);
        device.w32(table + S_SEQ, slot.seq);
        fence(Ordering::SeqCst);
        device.ring();
        let t5 = clock.now();
        self.published += 1;
        // The CPU's own time: issuing the copy, then from the Map to the doorbell.
        let issue = clock.us(p.issued - p.t0);
        self.gpu_copy.push(issue + clock.us(t1 - tm));
        self.copy_to_map.push(clock.us(t1 - p.issued));
        self.row_compare.push(clock.us(t2 - t1));
        self.bar_copy.push(clock.us(t3 - t2));
        self.publish.push(clock.us(t5 - t3));
        self.total.push(issue + clock.us(t5 - tm));
        self.wgc_to_publish.push(clock.us(t4 - p.wgc_qpc));
        if let Some(stamp) = stamp {
            self.stamped += 1;
            self.app_to_publish.push(clock.us(t4 - stamp));
        }
        Ok(true)
    }
}

fn capture(args: &[String]) -> Result<()> {
    let seconds = number(args, "--seconds", 30)?;
    let count = number(args, "--buffers", 2)? as usize;
    if !(2..=3).contains(&count) {
        return Err("--buffers: 2 or 3".into());
    }
    let compare = !flag(args, "--no-compare");
    let pipeline = flag(args, "--pipeline");
    // `--from-shadow`: copy the rows into the buffer from the compare's copy
    // of the frame (cached memory), not from the mapped staging texture again.
    let from_shadow = compare && flag(args, "--from-shadow");
    let stamp_row = number(args, "--stamp-row", 400)? as usize;
    let kind = match option(args, "--adapter").unwrap_or("hardware") {
        "hardware" => D3D_DRIVER_TYPE_HARDWARE,
        "warp" => D3D_DRIVER_TYPE_WARP,
        other => return Err(format!("--adapter: hardware or warp, not {other}")),
    };
    let clock = Clock::new();
    let device = if flag(args, "--memory") {
        memory_region()
    } else {
        open_region(flag(args, "--standalone"))?
    };
    let helper_epoch = device.r32(G_HELPER_EPOCH).wrapping_add(1);
    device.w32(G_HELPER_EPOCH, helper_epoch);
    device.w32(G_ACTIVE, 1);

    // SAFETY: COM and WinRT calls on this thread; every interface is live.
    unsafe {
        RoInitialize(RO_INIT_MULTITHREADED).map_err(err("RoInitialize"))?;
    }
    let hwnd = match option(args, "--hwnd") {
        Some(hex) => HWND(
            usize::from_str_radix(hex.trim_start_matches("0x"), 16)
                .map_err(|_| format!("--hwnd: not hex: {hex}"))? as *mut c_void,
        ),
        None => {
            let class: Vec<u16> = option(args, "--class")
                .unwrap_or("VmlabSpikeMover")
                .encode_utf16()
                .chain([0])
                .collect();
            // SAFETY: a NUL-terminated class name.
            unsafe { FindWindowW(PCWSTR(class.as_ptr()), PCWSTR::null()) }
                .map_err(err("FindWindowW"))?
        }
    };
    let (d3d, context) = d3d_device(kind)?;
    let adapter = adapter_name(&d3d);
    let dxgi: IDXGIDevice = d3d.cast().map_err(err("IDXGIDevice"))?;
    // SAFETY: a live DXGI device.
    let winrt_device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
        .map_err(err("CreateDirect3D11DeviceFromDXGIDevice"))?
        .cast()
        .map_err(err("IDirect3DDevice"))?;
    let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
        .map_err(err("IGraphicsCaptureItemInterop"))?;
    // SAFETY: a window handle of this desktop.
    let item: GraphicsCaptureItem =
        unsafe { interop.CreateForWindow(hwnd) }.map_err(err("CreateForWindow"))?;
    let mut size = item.Size().map_err(err("Size"))?;
    let format = DirectXPixelFormat::B8G8R8A8UIntNormalized;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&winrt_device, format, 2, size)
        .map_err(err("CreateFreeThreaded"))?;
    let session = pool
        .CreateCaptureSession(&item)
        .map_err(err("CreateCaptureSession"))?;
    let cursor_off = session.SetIsCursorCaptureEnabled(false).is_ok();
    let border_off = session.SetIsBorderRequired(false).is_ok();
    session.StartCapture().map_err(err("StartCapture"))?;

    // `--pipeline` (O3a): two staging textures. A frame's copy is issued when
    // the frame arrives and mapped once the GPU has done it (Map with
    // D3D11_MAP_FLAG_DO_NOT_WAIT), so the copy of one frame runs while the
    // CPU reads the frame before it. Without it, the copy is mapped at once.
    let depth = if pipeline { 2 } else { 1 };
    let mut run = Run {
        device: &device,
        clock: &clock,
        compare,
        from_shadow,
        stamp_row,
        count,
        helper_epoch,
        window_counter: 0,
        slot: None,
        shadow: Vec::new(),
        gpu_copy: Samples::default(),
        copy_to_map: Samples::default(),
        row_compare: Samples::default(),
        bar_copy: Samples::default(),
        publish: Samples::default(),
        total: Samples::default(),
        app_to_publish: Samples::default(),
        wgc_to_publish: Samples::default(),
        published: 0,
        unchanged: 0,
        stamped: 0,
    };
    let mut staging: Vec<ID3D11Texture2D> = Vec::new();
    let mut staged_size = (0u32, 0u32);
    let mut pending: VecDeque<Pending> = VecDeque::new();
    let mut next = 0usize;
    let (mut arrived, mut skipped, mut resized, mut dropped) = (0u64, 0u64, 0u64, 0u64);
    let reader_alive = || device.r32(M_READER) == READER_ALIVE;
    let host_now = || device.r64(M_HOST_NOW);
    let mut heartbeat = 0u64;

    let cpu0 = cpu_seconds();
    let start = clock.now();
    let end = start + clock.frequency * seconds as i64;
    while clock.now() < end {
        heartbeat += 1;
        device.w64(G_HEARTBEAT, heartbeat);
        // The copies that the GPU has finished.
        while let Some(p) = pending.front() {
            if !run.finish(&context, &staging[p.index], p, staged_size, false)? {
                break;
            }
            pending.pop_front();
        }
        let mut latest = None;
        while let Ok(frame) = pool.TryGetNextFrame() {
            if latest.is_some() {
                skipped += 1;
            }
            latest = Some(frame);
        }
        let Some(frame) = latest else {
            let pause = if pending.is_empty() { 500 } else { 100 };
            std::thread::sleep(Duration::from_micros(pause));
            continue;
        };
        arrived += 1;
        let t0 = clock.now();
        let host_at_t0 = if reader_alive() { host_now() } else { 0 };
        // SystemRelativeTime is the QPC time of the frame, in 100 ns units.
        let wgc_qpc = frame
            .SystemRelativeTime()
            .map(|t| (t.Duration as i128 * clock.frequency as i128 / 10_000_000) as i64)
            .unwrap_or(t0);
        let content = frame.ContentSize().map_err(err("ContentSize"))?;
        if content.Width != size.Width || content.Height != size.Height {
            size = content;
            resized += 1;
            pool.Recreate(&winrt_device, format, 2, size)
                .map_err(err("Recreate"))?;
            continue;
        }
        let (width, height) = (size.Width as u32, size.Height as u32);
        if width == 0 || height == 0 || width > MAX_WIDTH || height > MAX_HEIGHT {
            continue;
        }
        let texture: ID3D11Texture2D = {
            let access: IDirect3DDxgiInterfaceAccess = frame
                .Surface()
                .map_err(err("Surface"))?
                .cast()
                .map_err(err("IDirect3DDxgiInterfaceAccess"))?;
            // SAFETY: a live surface of this device.
            unsafe { access.GetInterface() }.map_err(err("GetInterface"))?
        };
        if staged_size != (width, height) {
            dropped += pending.len() as u64;
            pending.clear();
            next = 0;
            staging = (0..depth)
                .map(|_| staging_texture(&d3d, width, height))
                .collect::<Result<_>>()?;
            staged_size = (width, height);
            run.claim(width, height)?;
        }
        if pending.len() == depth {
            let p = pending.pop_front().unwrap();
            run.finish(&context, &staging[p.index], &p, staged_size, true)?;
        }
        let index = next;
        next = (next + 1) % depth;
        // SAFETY: both textures are live and of the same size and format.
        unsafe {
            context.CopyResource(&staging[index], &texture);
            if pipeline {
                context.Flush();
            }
        }
        drop(texture);
        let _ = frame.Close();
        let issued = clock.now();
        pending.push_back(Pending {
            index,
            t0,
            issued,
            host_at_t0,
            wgc_qpc,
        });
        if !pipeline {
            let p = pending.pop_front().unwrap();
            run.finish(&context, &staging[p.index], &p, staged_size, true)?;
        }
    }
    let Run {
        gpu_copy,
        copy_to_map,
        row_compare,
        bar_copy,
        publish,
        total,
        app_to_publish,
        wgc_to_publish,
        published,
        unchanged,
        stamped,
        ..
    } = run;
    let wall = clock.ns(clock.now() - start) / 1e9;
    let cpu = cpu_seconds() - cpu0;
    let table = device.r64(H_TABLE);
    device.w32(table + S_STATE, 0);
    device.w32(G_TABLE_SEQ, device.r32(G_TABLE_SEQ).wrapping_add(1));
    device.w32(G_ACTIVE, 0);
    let _ = session.Close();
    let _ = pool.Close();
    let exe = std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::metadata(p).ok())
        .map_or(0, |m| m.len());
    let region = &device.path;
    let summary = format!(
        "{{\"region\":{region:?},\"adapter\":{adapter:?},\"width\":{},\"height\":{},\"buffers\":{count},\"compare\":{compare},\
\"pipeline\":{pipeline},\"from_shadow\":{from_shadow},\"cursor_off\":{cursor_off},\"border_off\":{border_off},\"seconds\":{wall:.3},\"arrived\":{arrived},\
\"published\":{published},\"unchanged\":{unchanged},\"skipped\":{skipped},\"resized\":{resized},\"dropped\":{dropped},\
\"stamped\":{stamped},\"fps\":{:.2},\"cpu_seconds\":{cpu:.3},\"cpu_cores\":{:.3},\"exe_bytes\":{exe},\
\"us\":{{\"gpu_copy_map\":{},\"copy_to_map\":{},\"row_compare\":{},\"bar_copy\":{},\"publish\":{},\"total\":{},\
\"app_to_publish\":{},\"wgc_to_publish\":{}}}}}",
        size.Width,
        size.Height,
        published as f64 / wall,
        cpu / wall,
        gpu_copy.json(),
        copy_to_map.json(),
        row_compare.json(),
        bar_copy.json(),
        publish.json(),
        total.json(),
        app_to_publish.json(),
        wgc_to_publish.json(),
    );
    println!("{summary}");
    if let Some(path) = option(args, "--out") {
        std::fs::write(path, summary + "\n").map_err(|e| format!("{path}: {e}"))?;
    }
    Ok(())
}
