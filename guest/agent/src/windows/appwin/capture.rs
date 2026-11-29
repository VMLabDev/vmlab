//! Windows.Graphics.Capture of one window at a time (DESIGN.md H2), on a WARP
//! D3D11 device on every guest: on a 2D guest WARP is the only device, and on
//! a win3d guest the system's copy between the adapters costs the guest less
//! than the win3d driver's readback (P0-REPORT.md K10, K11). Each frame is
//! copied to a staging texture, mapped, and handed to the row compare (H3).

use std::ffi::c_void;

use winrt::Foundation::TypedEventHandler;
use winrt::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use winrt::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use winrt::Graphics::DirectX::DirectXPixelFormat;
use winrt::Graphics::SizeInt32;
use winrt::Win32::Foundation::{HMODULE, HWND};
use winrt::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP;
use winrt::Win32::Graphics::Direct3D11::{
    D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAP_READ,
    D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use winrt::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
use winrt::Win32::Graphics::Dxgi::IDXGIDevice;
use winrt::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use winrt::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use winrt::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize};
use winrt::core::{IInspectable, Interface};

use crate::appwin::region::Shadow;

type Result<T> = std::result::Result<T, String>;

fn err(what: &'static str) -> impl Fn(winrt::core::Error) -> String {
    move |e| format!("{what}: {e}")
}

const FORMAT: DirectXPixelFormat = DirectXPixelFormat::B8G8R8A8UIntNormalized;

/// The capture device, shared by every window of the helper.
pub struct Capturer {
    d3d: ID3D11Device,
    context: ID3D11DeviceContext,
    device: IDirect3DDevice,
    interop: IGraphicsCaptureItemInterop,
    pub adapter: String,
    /// A Win32 event, set whenever any window has a new frame.
    wake: usize,
}

impl Capturer {
    /// `wake` is an event handle that a frame of any window sets.
    pub fn new(wake: *mut c_void) -> Result<Self> {
        // SAFETY: COM and WinRT on this thread, for the life of the helper.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(err("RoInitialize"))?;
        let mut d3d = None;
        let mut context = None;
        // SAFETY: valid out pointers.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_WARP,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut d3d),
                None,
                Some(&mut context),
            )
        }
        .map_err(err("D3D11CreateDevice (WARP)"))?;
        let d3d: ID3D11Device = d3d.ok_or("D3D11CreateDevice gave no device")?;
        let context = context.ok_or("D3D11CreateDevice gave no context")?;
        let dxgi: IDXGIDevice = d3d.cast().map_err(err("IDXGIDevice"))?;
        // SAFETY: a live DXGI device.
        let adapter = match unsafe { dxgi.GetAdapter().and_then(|a| a.GetDesc()) } {
            Ok(desc) => {
                let end = desc.Description.iter().position(|c| *c == 0).unwrap_or(128);
                String::from_utf16_lossy(&desc.Description[..end])
            }
            Err(e) => format!("unknown adapter ({e})"),
        };
        // SAFETY: a live DXGI device.
        let device: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi) }
            .map_err(err("CreateDirect3D11DeviceFromDXGIDevice"))?
            .cast()
            .map_err(err("IDirect3DDevice"))?;
        let interop = winrt::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
            .map_err(err("IGraphicsCaptureItemInterop"))?;
        Ok(Self {
            d3d,
            context,
            device,
            interop,
            adapter,
            wake: wake as usize,
        })
    }

    /// Starts the capture of one window, with the cursor and the yellow
    /// border left out (W5).
    pub fn start(&self, hwnd: *mut c_void) -> Result<Capture> {
        // SAFETY: a window handle of this desktop; a closed one fails here.
        let item: GraphicsCaptureItem =
            unsafe { self.interop.CreateForWindow(HWND(hwnd)) }.map_err(err("CreateForWindow"))?;
        let size = item.Size().map_err(err("Size"))?;
        let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&self.device, FORMAT, 2, size)
            .map_err(err("CreateFreeThreaded"))?;
        let wake = self.wake;
        let token = pool
            .FrameArrived(&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
                move |_, _| {
                    // SAFETY: the event outlives every capture: the helper
                    // closes it only after the captures are dropped.
                    unsafe { windows_sys::Win32::System::Threading::SetEvent(wake as _) };
                    Ok(())
                },
            ))
            .map_err(err("FrameArrived"))?;
        let session = pool
            .CreateCaptureSession(&item)
            .map_err(err("CreateCaptureSession"))?;
        let cursor_off = session.SetIsCursorCaptureEnabled(false).is_ok();
        let _ = session.SetIsBorderRequired(false);
        session.StartCapture().map_err(err("StartCapture"))?;
        Ok(Capture {
            _item: item,
            pool,
            session,
            token,
            size,
            staging: None,
            shadow: Shadow::default(),
            cursor_off,
        })
    }
}

/// The capture of one window, and the row compare's copy of its last frame.
pub struct Capture {
    _item: GraphicsCaptureItem,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    token: i64,
    size: SizeInt32,
    staging: Option<(ID3D11Texture2D, u32, u32)>,
    pub shadow: Shadow,
    pub cursor_off: bool,
}

impl Drop for Capture {
    fn drop(&mut self) {
        let _ = self.pool.RemoveFrameArrived(self.token);
        let _ = self.session.Close();
        let _ = self.pool.Close();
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
    /// Takes the newest frame, if one came, into the shadow. Frames older
    /// than the newest are dropped. A new content size recreates the pool,
    /// and the next frame has the new size.
    pub fn latest(&mut self, capturer: &Capturer) -> Result<Option<Frame>> {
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
        let changed = self
            .shadow
            .update(width, height, |y| &source[y * pitch..]);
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
