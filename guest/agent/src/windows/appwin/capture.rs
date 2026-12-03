//! Windows.Graphics.Capture of one window at a time (DESIGN.md H2), on a WARP
//! D3D11 device on every guest: on a 2D guest WARP is the only device, and on
//! a win3d guest the system's copy between the adapters costs the guest less
//! than the win3d driver's readback (P0-REPORT.md K10, K11). Each frame is
//! copied to a staging texture, mapped, and handed to the row compare (H3).
//!
//! Windows.Graphics.Capture refuses popups (menus, drop-down lists,
//! tooltips): `CreateForWindow` fails with `E_INVALIDARG` on them, as the AC9
//! run met. A popup is on top of every other window by its nature, so its
//! picture is the screen at its bounds, which [`Capture::screen`] copies with
//! GDI (P2).
//! A newly shown top-level window can also return `E_INVALIDARG` until it
//! becomes capturable.

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows_sys::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CAPTUREBLT, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, HBITMAP, HDC, HGDIOBJ, ReleaseDC,
    SRCCOPY, SelectObject,
};

use winrt::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
    IDirect3D11CaptureFramePoolStatics2,
};
use winrt::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use winrt::Graphics::DirectX::DirectXPixelFormat;
use winrt::Graphics::SizeInt32;
use winrt::Win32::Foundation::HWND;
use winrt::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_STAGING, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use winrt::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use winrt::Win32::Graphics::Dxgi::IDXGIDevice;
use winrt::Win32::System::WinRT::Direct3D11::IDirect3DDxgiInterfaceAccess;
use winrt::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use winrt::core::{IInspectable, Interface};

use super::late;
use crate::appwin::region::Shadow;

type Result<T> = std::result::Result<T, String>;

pub enum StartError {
    WindowNotCapturable(String),
    Other(String),
}

impl From<String> for StartError {
    fn from(message: String) -> Self {
        Self::Other(message)
    }
}

fn err(what: &'static str) -> impl Fn(winrt::core::Error) -> String {
    move |e| format!("{what}: {e}")
}

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

/// The capture device, shared by every window of the helper. The frame pools
/// are polled: an event handler would be a COM object of the helper's own,
/// which the `winrt` crate makes agile through an import that Windows 7 lacks
/// (`late.rs`).
pub struct Capturer {
    d3d: ID3D11Device,
    context: ID3D11DeviceContext,
    device: IDirect3DDevice,
    interop: IGraphicsCaptureItemInterop,
    pools: IDirect3D11CaptureFramePoolStatics2,
    pub adapter: String,
}

impl Capturer {
    pub fn new(step: &mut dyn FnMut(&str)) -> Result<Self> {
        step("capture: RoInitialize");
        late::ro_initialize()?;
        step("capture: D3D11 WARP device");
        let (d3d, context) = late::d3d11_create_warp_device()?;
        // SAFETY: owned references that D3D11CreateDevice handed back.
        let (d3d, context) = unsafe {
            (
                ID3D11Device::from_raw(d3d),
                ID3D11DeviceContext::from_raw(context),
            )
        };
        let dxgi: IDXGIDevice = d3d.cast().map_err(err("IDXGIDevice"))?;
        // SAFETY: a live DXGI device.
        let adapter = match unsafe { dxgi.GetAdapter().and_then(|a| a.GetDesc()) } {
            Ok(desc) => {
                let end = desc.Description.iter().position(|c| *c == 0).unwrap_or(128);
                String::from_utf16_lossy(&desc.Description[..end])
            }
            Err(e) => format!("unknown adapter ({e})"),
        };
        step("capture: WinRT device of the DXGI device");
        let inspectable = late::create_winrt_device(dxgi.as_raw())?;
        // SAFETY: an owned IInspectable reference.
        let device: IDirect3DDevice = unsafe { IInspectable::from_raw(inspectable) }
            .cast()
            .map_err(err("IDirect3DDevice"))?;
        step("capture: GraphicsCaptureItem factory");
        let interop = late::activation_factory("Windows.Graphics.Capture.GraphicsCaptureItem")?;
        step("capture: Direct3D11CaptureFramePool factory");
        let pools =
            late::activation_factory("Windows.Graphics.Capture.Direct3D11CaptureFramePool")?;
        Ok(Self {
            d3d,
            context,
            device,
            interop,
            pools,
            adapter,
        })
    }

    /// Starts the capture of one window, with the cursor and the yellow
    /// border left out (W5).
    pub fn start(&self, hwnd: *mut c_void) -> std::result::Result<Capture, StartError> {
        // SAFETY: a window handle of this desktop; a closed one fails here.
        let item: GraphicsCaptureItem = unsafe { self.interop.CreateForWindow(HWND(hwnd)) }
            .map_err(|e| {
                let invalid_arg = e.code().0 == windows_sys::Win32::Foundation::E_INVALIDARG;
                let message = format!("CreateForWindow: {e}");
                if invalid_arg {
                    StartError::WindowNotCapturable(message)
                } else {
                    StartError::Other(message)
                }
            })?;
        let size = item.Size().map_err(err("Size"))?;
        let mut raw = std::ptr::null_mut();
        // SAFETY: the statics' own CreateFreeThreaded through its vtable,
        // as the crate's static method would call it after its own factory
        // lookup; on success `raw` holds an owned frame pool.
        let pool = unsafe {
            (Interface::vtable(&self.pools).CreateFreeThreaded)(
                Interface::as_raw(&self.pools),
                Interface::as_raw(&self.device),
                FORMAT,
                2,
                size,
                &mut raw,
            )
            .ok()
            .map_err(err("CreateFreeThreaded"))?;
            Direct3D11CaptureFramePool::from_raw(raw)
        };
        let session = pool
            .CreateCaptureSession(&item)
            .map_err(err("CreateCaptureSession"))?;
        let cursor_off = session.SetIsCursorCaptureEnabled(false).is_ok();
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture().map_err(err("StartCapture"))?;
        Ok(Capture {
            source: Source::Wgc(Wgc {
                _item: item,
                pool,
                session,
                size,
                staging: None,
            }),
            shadow: Shadow::default(),
            cursor_off,
        })
    }
}

/// The capture of one window, and the row compare's copy of its last frame.
pub struct Capture {
    source: Source,
    pub shadow: Shadow,
    pub cursor_off: bool,
}

enum Source {
    Wgc(Wgc),
    Screen(Screen),
}

struct Wgc {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    size: SizeInt32,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
}

impl Drop for Wgc {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

/// How often a popup's bounds are copied from the screen.
const SCREEN_EVERY: Duration = Duration::from_millis(16);

/// A popup's picture copied from the screen at its bounds, into a DIB
/// section of its size.
struct Screen {
    hwnd: *mut c_void,
    screen: HDC,
    memory: HDC,
    /// The DIB section, its pixels and its size, once a copy was made.
    bitmap: Option<(HBITMAP, HGDIOBJ, *mut u8, u32, u32)>,
    last: Option<Instant>,
}

impl Drop for Screen {
    fn drop(&mut self) {
        // SAFETY: the objects made in `Capture::screen` and `copy`.
        unsafe {
            if let Some((bitmap, old, ..)) = self.bitmap.take() {
                SelectObject(self.memory, old);
                DeleteObject(bitmap);
            }
            DeleteDC(self.memory);
            ReleaseDC(std::ptr::null_mut(), self.screen);
        }
    }
}

impl Screen {
    /// Copies the screen at the window's bounds into the shadow.
    fn copy(&mut self, shadow: &mut Shadow) -> Result<Option<Frame>> {
        let now = Instant::now();
        if self.last.is_some_and(|last| now < last + SCREEN_EVERY) {
            return Ok(None);
        }
        self.last = Some(now);
        let Some((x, y, width, height)) = super::helper::bounds(self.hwnd) else {
            return Ok(None);
        };
        if width == 0 || height == 0 {
            return Ok(None);
        }
        if self
            .bitmap
            .as_ref()
            .is_none_or(|(.., w, h)| (*w, *h) != (width, height))
        {
            // SAFETY: GDI objects of this process; the old bitmap goes back
            // into the memory DC before it is deleted.
            unsafe {
                if let Some((bitmap, old, ..)) = self.bitmap.take() {
                    SelectObject(self.memory, old);
                    DeleteObject(bitmap);
                }
                let mut info: BITMAPINFO = std::mem::zeroed();
                info.bmiHeader = BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    // Top-down rows.
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..std::mem::zeroed()
                };
                let mut bits = std::ptr::null_mut();
                let bitmap = CreateDIBSection(
                    self.memory,
                    &info,
                    DIB_RGB_COLORS,
                    &mut bits,
                    std::ptr::null_mut(),
                    0,
                );
                if bitmap.is_null() || bits.is_null() {
                    return Err(format!(
                        "CreateDIBSection {width}x{height}: {}",
                        std::io::Error::last_os_error()
                    ));
                }
                let old = SelectObject(self.memory, bitmap);
                self.bitmap = Some((bitmap, old, bits as *mut u8, width, height));
            }
        }
        let (_, _, bits, _, _) = *self.bitmap.as_ref().expect("made above");
        // SAFETY: both DCs are live and the DIB section has the size copied;
        // GdiFlush finishes the copy before the bits are read.
        let pixels = unsafe {
            if BitBlt(
                self.memory,
                0,
                0,
                width as i32,
                height as i32,
                self.screen,
                x,
                y,
                SRCCOPY | CAPTUREBLT,
            ) == 0
            {
                return Err(format!("BitBlt: {}", std::io::Error::last_os_error()));
            }
            GdiFlush();
            std::slice::from_raw_parts(bits, width as usize * height as usize * 4)
        };
        let row = width as usize * 4;
        let changed = shadow.update(width, height, |y| &pixels[y * row..]);
        Ok(Some(Frame {
            width,
            height,
            changed,
        }))
    }
}

/// A frame that reached the row compare.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    /// The rows that differ from the last frame, `None` for none.
    pub changed: Option<(u32, u32)>,
}

impl Capture {
    /// The capture of a popup: the screen at its bounds (P2). The cursor is
    /// never in a GDI copy of the screen.
    pub fn screen(hwnd: *mut c_void) -> Result<Capture> {
        // SAFETY: the screen's DC and a memory DC of it, released on drop.
        let (screen, memory) = unsafe {
            let screen = GetDC(std::ptr::null_mut());
            if screen.is_null() {
                return Err("GetDC of the screen failed".into());
            }
            let memory = CreateCompatibleDC(screen);
            if memory.is_null() {
                ReleaseDC(std::ptr::null_mut(), screen);
                return Err("CreateCompatibleDC failed".into());
            }
            (screen, memory)
        };
        Ok(Capture {
            source: Source::Screen(Screen {
                hwnd,
                screen,
                memory,
                bitmap: None,
                last: None,
            }),
            shadow: Shadow::default(),
            cursor_off: true,
        })
    }

    /// Takes the newest frame, if one came, into the shadow. Frames older
    /// than the newest are dropped. A new content size recreates the pool,
    /// and the next frame has the new size.
    pub fn latest(&mut self, capturer: &Capturer) -> Result<Option<Frame>> {
        match &mut self.source {
            Source::Wgc(wgc) => wgc.latest(capturer, &mut self.shadow),
            Source::Screen(screen) => screen.copy(&mut self.shadow),
        }
    }
}

impl Wgc {
    fn latest(&mut self, capturer: &Capturer, shadow: &mut Shadow) -> Result<Option<Frame>> {
        let mut latest = None;
        while let Ok(frame) = self.pool.TryGetNextFrame() {
            latest = Some(frame);
        }
        let Some(frame) = latest else {
            return Ok(None);
        };
        let content = frame.ContentSize().map_err(err("ContentSize"))?;
        if content.Width != self.size.Width || content.Height != self.size.Height {
            let _ = frame.Close();
            self.size = content;
            self.pool
                .Recreate(&capturer.device, FORMAT, 2, content)
                .map_err(err("Recreate"))?;
            return Ok(None);
        }
        if content.Width <= 0 || content.Height <= 0 {
            let _ = frame.Close();
            return Ok(None);
        }
        let (width, height) = (content.Width as u32, content.Height as u32);
        let access: IDirect3DDxgiInterfaceAccess = frame
            .Surface()
            .map_err(err("Surface"))?
            .cast()
            .map_err(err("IDirect3DDxgiInterfaceAccess"))?;
        // SAFETY: a live surface of this device.
        let texture: ID3D11Texture2D =
            unsafe { access.GetInterface() }.map_err(err("GetInterface"))?;
        if self
            .staging
            .as_ref()
            .is_none_or(|(_, w, h)| (*w, *h) != (width, height))
        {
            self.staging = Some((staging(&capturer.d3d, width, height)?, width, height));
        }
        let (staged, _, _) = self.staging.as_ref().expect("made above");
        let context = &capturer.context;
        // SAFETY: both textures are live, of the same size and format.
        unsafe { context.CopyResource(staged, &texture) };
        drop(texture);
        let _ = frame.Close();
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: a live staging texture with CPU read access.
        unsafe { context.Map(staged, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }
            .map_err(err("Map"))?;
        let pitch = mapped.RowPitch as usize;
        // SAFETY: the mapping covers RowPitch * height bytes until the Unmap.
        let source = unsafe {
            std::slice::from_raw_parts(mapped.pData as *const u8, pitch * height as usize)
        };
        let changed = shadow.update(width, height, |y| &source[y * pitch..]);
        // SAFETY: mapped above.
        unsafe { context.Unmap(staged, 0) };
        Ok(Some(Frame {
            width,
            height,
            changed,
        }))
    }
}

fn staging(d3d: &ID3D11Device, width: u32, height: u32) -> Result<ID3D11Texture2D> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: width,
        Height: height,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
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
    texture.ok_or_else(|| "CreateTexture2D gave no texture".into())
}
