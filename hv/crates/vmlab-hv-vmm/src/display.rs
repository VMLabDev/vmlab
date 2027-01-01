//! Standard VGA scanout and platform input adapters for the display server.

use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::sync::{Arc, Weak, atomic::Ordering};

use parking_lot::Mutex;
use vmlab_hv_display::{
    DisplayServer, Frame, FrameFlags, FrameSource, InputSink, Message, Pixels, Rect,
};

use crate::{error::VmmError, vm::VmShared};

#[derive(Clone)]
pub(crate) enum Video {
    Standard(Arc<Mutex<vmlab_hv_devices::display::StandardVga>>),
    Virtio(Arc<Mutex<vmlab_hv_devices::display::virtio_vga::VirtioVga>>),
    Cirrus(Arc<Mutex<vmlab_hv_devices::display::cirrus::CirrusVga>>),
    /// virtio-gpu without VGA: the display of the aarch64 `virt` machine.
    /// It has no legacy ports, aperture or linear framebuffer BAR.
    Gpu(Arc<Mutex<vmlab_hv_devices::display::virtio_gpu::VirtioGpu>>),
    /// The framebuffer of the raspi machines, which the guest sets through
    /// the mailbox (phase raspi RD7). It is in guest RAM: each poll reads
    /// it, and only the tiles that changed are damage.
    Raspi(Arc<Mutex<vmlab_hv_devices::bcm2835::framebuffer::Framebuffer>>),
    /// The boot framebuffer of the Apple M1 machine, which the boot stage
    /// names in the video record (phase asahi N23). It is in guest RAM, as
    /// the raspi framebuffer is, with a geometry that never changes.
    Apple(Arc<Mutex<vmlab_hv_devices::apple::bootfb::BootFramebuffer>>),
}

impl Video {
    pub(crate) fn scanout_active(&self) -> bool {
        match self {
            Self::Standard(device) => device.lock().scanout_active(),
            Self::Cirrus(device) => device.lock().scanout_active(),
            Self::Virtio(device) => device.lock().scanout_active(),
            Self::Gpu(device) => device.lock().scanout_active(),
            Self::Raspi(device) => device.lock().scanout_active(),
            Self::Apple(_) => true,
        }
    }
    pub(crate) fn accelerated(&self) -> bool {
        matches!(self, Self::Virtio(device) if device.lock().accelerated())
    }
    /// Whether to capture a frame now. `watched`: a client wants frames.
    pub(crate) fn poll_scanout(&self, watched: bool) -> bool {
        match self {
            Self::Standard(_) | Self::Cirrus(_) | Self::Raspi(_) => true,
            // A capture reads the whole picture, 8 MiB, through the cache
            // that the emulated CPUs need for their code (card #3008).
            Self::Apple(_) => watched,
            Self::Virtio(device) => device.lock().poll_scanout(),
            Self::Gpu(device) => device.lock().poll_scanout(),
        }
    }
    pub(crate) fn set_aperture_base(&self, base: Option<u64>) -> Result<(), VmmError> {
        if let Self::Virtio(device) = self {
            device
                .lock()
                .set_aperture_base(base)
                .map_err(|e| VmmError::Other(e.to_string()))?;
        }
        Ok(())
    }
    pub(crate) fn io_read(&self, port: u16, data: &mut [u8]) {
        match self {
            Self::Standard(device) => device.lock().io_read(port, data),
            Self::Cirrus(device) => device.lock().io_read(port, data),
            Self::Virtio(device) => device.lock().io_read(port, data),
            Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => {}
        }
    }
    pub(crate) fn io_write(&self, port: u16, data: &[u8]) {
        match self {
            Self::Standard(device) => device.lock().io_write(port, data),
            Self::Cirrus(device) => device.lock().io_write(port, data),
            Self::Virtio(device) => device.lock().io_write(port, data),
            Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => {}
        }
    }
    pub(crate) fn legacy_read(&self, offset: u64, data: &mut [u8]) {
        match self {
            Self::Standard(device) => device.lock().legacy_read(offset, data),
            Self::Cirrus(device) => device.lock().legacy_read(offset, data),
            Self::Virtio(device) => device.lock().legacy_read(offset, data),
            Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => {}
        }
    }
    pub(crate) fn legacy_write(&self, offset: u64, data: &[u8]) {
        match self {
            Self::Standard(device) => device.lock().legacy_write(offset, data),
            Self::Cirrus(device) => device.lock().legacy_write(offset, data),
            Self::Virtio(device) => device.lock().legacy_write(offset, data),
            Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => {}
        }
    }
    pub(crate) fn frame(&self) -> (u64, vmlab_hv_devices::display::Frame) {
        match self {
            Self::Standard(device) => (0, device.lock().frame()),
            Self::Cirrus(device) => (0, device.lock().frame()),
            Self::Virtio(device) => {
                let mut device = device.lock();
                (device.scanout_generation(), device.frame())
            }
            Self::Gpu(device) => {
                let device = device.lock();
                (device.scanout_generation(), device.frame())
            }
            Self::Raspi(device) => {
                let mut device = device.lock();
                (device.generation(), device.frame())
            }
            Self::Apple(device) => {
                let mut device = device.lock();
                (device.generation(), device.frame())
            }
        }
    }
    pub(crate) fn linear_framebuffer(&self) -> vmlab_hv_devices::GuestMemory {
        match self {
            Self::Standard(device) => device.lock().linear_framebuffer(),
            Self::Cirrus(device) => device.lock().linear_framebuffer(),
            Self::Virtio(device) => device.lock().linear_framebuffer(),
            // Never asked: `has_linear_framebuffer` is false.
            Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => {
                unreachable!("virtio-gpu and the RAM framebuffers have no linear framebuffer")
            }
        }
    }
    pub(crate) fn mark_framebuffer_dirty(&self) {
        match self {
            Self::Standard(device) => device.lock().mark_framebuffer_dirty(),
            Self::Cirrus(device) => device.lock().mark_framebuffer_dirty(),
            Self::Virtio(device) => device.lock().mark_framebuffer_dirty(),
            Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => {}
        }
    }
    pub(crate) fn framebuffer_size(&self) -> usize {
        match self {
            Self::Standard(_) => 16 << 20,
            Self::Cirrus(_) => vmlab_hv_devices::display::cirrus::VRAM_SIZE,
            Self::Virtio(_) => 8 << 20,
            Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => 0,
        }
    }
    pub(crate) fn pci_id(&self) -> u32 {
        match self {
            Self::Standard(device) => device.lock().pci_identity(),
            Self::Cirrus(device) => device.lock().pci_identity(),
            Self::Virtio(_) | Self::Gpu(_) => 0x10501af4,
            // Not a PCI function.
            Self::Raspi(_) | Self::Apple(_) => 0,
        }
    }
    pub(crate) fn framebuffer_bar(&self) -> usize {
        match self {
            Self::Standard(device) => device.lock().framebuffer_bar(),
            Self::Virtio(_) | Self::Cirrus(_) | Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => 0,
        }
    }
    /// Whether the device has a framebuffer BAR that a KVM machine maps
    /// into the guest directly.
    pub(crate) fn has_linear_framebuffer(&self) -> bool {
        !matches!(self, Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_))
    }
    pub(crate) fn unsupported_fifo(&self) -> Option<String> {
        match self {
            Self::Standard(device) => device.lock().unsupported_fifo(),
            Self::Virtio(_) | Self::Cirrus(_) | Self::Gpu(_) | Self::Raspi(_) | Self::Apple(_) => {
                None
            }
        }
    }
    pub(crate) fn cursor(&self) -> vmlab_hv_display::Cursor {
        if !self.scanout_active() {
            return Default::default();
        }
        let c = match self {
            Self::Virtio(device) => device.lock().cursor(),
            Self::Gpu(device) => device.lock().cursor(),
            Self::Standard(_) | Self::Cirrus(_) | Self::Raspi(_) | Self::Apple(_) => {
                return Default::default();
            }
        };
        vmlab_hv_display::Cursor {
            width: c.width,
            height: c.height,
            hot_x: c.hot_x,
            hot_y: c.hot_y,
            argb: c.pixels,
            x: c.x.min(i32::MAX as u32) as i32,
            y: c.y.min(i32::MAX as u32) as i32,
            visible: c.visible,
        }
    }
    pub(crate) fn request_size(&self, width: u32, height: u32) {
        match self {
            Self::Virtio(device) => {
                let _ = device.lock().request_size(width, height);
            }
            Self::Gpu(device) => {
                let _ = device.lock().request_size(width, height);
            }
            // The firmware cannot hand `bcm2708_fb` a new mode: the guest
            // sets its modes itself.
            Self::Standard(_) | Self::Cirrus(_) | Self::Raspi(_) | Self::Apple(_) => {}
        }
    }
}

struct Source {
    shared: Weak<VmShared>,
    generation: Mutex<((u64, u64), u64)>,
    latest: Mutex<Option<Frame>>,
    placeholder: Arc<Vec<u8>>,
}

impl Source {
    fn queue_frame(&self, frame: &Frame, deferred: bool) {
        let mut cached = frame.clone();
        let mut latest = self.latest.lock();
        if !deferred {
            cached.damage.clear();
        } else if latest
            .as_ref()
            .is_some_and(|frame| !frame.damage.is_empty())
        {
            cached.damage = vec![cached.full()];
        }
        *latest = Some(cached);
    }
}

struct VirtualState {
    reader: vmlab_hv_devices::vdisplay::Reader,
    latest: Option<(u32, Frame)>,
    active: bool,
    generation: u64,
}

/// Selects a monitor without changing the clients' transport or capture paths.
struct VirtualSource {
    emulated: Arc<dyn FrameSource>,
    emulated_cursor: Arc<dyn Fn() -> vmlab_hv_display::Cursor + Send + Sync>,
    device: Arc<Mutex<vmlab_hv_devices::vdisplay::Device>>,
    state: Mutex<VirtualState>,
    server: std::sync::OnceLock<Weak<DisplayServer>>,
}

impl VirtualSource {
    fn new(
        emulated: Arc<dyn FrameSource>,
        emulated_cursor: Arc<dyn Fn() -> vmlab_hv_display::Cursor + Send + Sync>,
        device: Arc<Mutex<vmlab_hv_devices::vdisplay::Device>>,
    ) -> Self {
        let reader = vmlab_hv_devices::vdisplay::Reader::new(device.lock().region.clone());
        Self {
            emulated,
            emulated_cursor,
            device,
            state: Mutex::new(VirtualState {
                reader,
                latest: None,
                active: false,
                generation: 0,
            }),
            server: Default::default(),
        }
    }

    fn select(&self, now: std::time::Instant) -> io::Result<(Frame, vmlab_hv_display::Cursor)> {
        let mut state = self.state.lock();
        // Drain the ioeventfd as well as polling, so cursor-only updates and a
        // lost or coalesced doorbell follow the same bounded publication path.
        let _ = self.device.lock().doorbell.read();
        let active = state.reader.active(now);
        let seq = state.reader.sequence();
        if active && seq.is_some() {
            if state.latest.as_ref().map(|(seq, _)| *seq) != seq {
                if let Some(published) = state.reader.frame()? {
                    let generation = state.generation;
                    let damage = if state
                        .latest
                        .as_ref()
                        .is_some_and(|(seq, _)| published.seq != seq.wrapping_add(1))
                    {
                        vec![Rect {
                            x: 0,
                            y: 0,
                            width: published.width,
                            height: published.height,
                        }]
                    } else {
                        published.damage
                    };
                    state.latest = Some((
                        published.seq,
                        Frame {
                            flags: Default::default(),
                            generation,
                            width: published.width,
                            height: published.height,
                            stride: published.stride,
                            drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                            modifier: 0,
                            timestamp_ns: crate::chipset::host_monotonic_ns(),
                            damage,
                            pixels: Pixels::Shm(Arc::new(published.pixels)),
                        },
                    ));
                }
            } else if let Some((_, latest)) = &mut state.latest {
                latest.damage.clear();
            }
            if let Some((_, frame)) = &state.latest {
                let mut frame = frame.clone();
                if !state.active {
                    state.generation = state.generation.wrapping_add(1);
                    frame.damage = vec![frame.full()];
                }
                state.active = true;
                frame.generation = (1 << 63) | state.generation;
                let cursor = state.reader.cursor()?.unwrap_or_default();
                return Ok((frame, cursor));
            }
        }
        state.active = false;
        state.latest = None;
        drop(state);
        Ok((self.emulated.frame()?, (self.emulated_cursor)()))
    }
}

/// Feeds the window device's slots to the display server: each window's
/// frames on its own surface (apps console W3), copied out of the region
/// (W6). Polled with the display, and woken by the doorbell of the device.
pub(crate) struct WindowPump {
    device: Arc<Mutex<vmlab_hv_devices::vdisplay::Device>>,
    reader: vmlab_hv_devices::vdisplay_windows::WindowReader,
    /// Reads the cursor page, whose fields are version 1's (W5).
    cursor: vmlab_hv_devices::vdisplay::Reader,
    /// The cursor sequence last read, so the page is copied only on a change.
    cursor_seq: Option<u32>,
    /// The guest desktop last given to the server (U10).
    desktop: Option<vmlab_hv_display::Desktop>,
    warned: Option<std::time::Instant>,
}

impl WindowPump {
    pub(crate) fn new(device: Arc<Mutex<vmlab_hv_devices::vdisplay::Device>>) -> io::Result<Self> {
        let region = device.lock().region.clone();
        let reader = vmlab_hv_devices::vdisplay_windows::WindowReader::new(region.clone())?;
        let cursor = vmlab_hv_devices::vdisplay::Reader::new(region);
        Ok(Self {
            device,
            reader,
            cursor,
            cursor_seq: None,
            desktop: None,
            warned: None,
        })
    }

    pub(crate) fn run(&mut self, server: &DisplayServer) {
        use vmlab_hv_devices::vdisplay_windows::WindowEvent;
        let _ = self.device.lock().doorbell.read();
        let events = match self.reader.poll() {
            Ok(events) => events,
            Err(error) => return self.warn(format_args!("window display: {error}")),
        };
        self.cursor(server);
        // Read before the frames: a window on a second monitor is placed in
        // the desktop it was published under.
        let desktop = self.reader.desktop();
        if desktop != self.desktop {
            self.desktop = desktop;
            server.set_window_desktop(desktop);
        }
        for event in events {
            match event {
                WindowEvent::Gone(window) => server.window_gone(window),
                WindowEvent::Moved { window, x, y } => {
                    server.place_window(window, x, y);
                }
                WindowEvent::Frame(published) => {
                    let frame = Frame {
                        flags: Default::default(),
                        generation: 0,
                        width: published.width,
                        height: published.height,
                        stride: published.stride,
                        drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                        modifier: 0,
                        timestamp_ns: crate::chipset::host_monotonic_ns(),
                        damage: vec![published.damage],
                        pixels: Pixels::Shm(Arc::new(published.pixels)),
                    };
                    match server.publish_window(published.window, frame) {
                        Ok(()) => {
                            server.place_window(published.window, published.x, published.y);
                        }
                        Err(error) => self.warn(format_args!(
                            "window display: window {:#x}: {error}",
                            published.window
                        )),
                    }
                }
            }
        }
    }

    /// The helper's cursor shape and visibility, when its sequence moved.
    fn cursor(&mut self, server: &DisplayServer) {
        let seq = self
            .device
            .lock()
            .region
            .load_u32(vmlab_hv_devices::vdisplay::CURSOR_SEQ);
        if self.cursor_seq == Some(seq) {
            return;
        }
        match self.cursor.cursor() {
            Ok(Some(cursor)) => {
                self.cursor_seq = Some(seq);
                if let Err(error) = server.set_window_cursor(cursor) {
                    self.warn(format_args!("window display: cursor: {error}"));
                }
            }
            // A torn or invalid page is read again on the next tick.
            Ok(None) => {}
            Err(error) => self.warn(format_args!("window display: cursor: {error}")),
        }
    }

    /// At most once per five seconds: this runs every 16 ms.
    fn warn(&mut self, text: std::fmt::Arguments<'_>) {
        let now = std::time::Instant::now();
        if self.warned.is_none_or(|last| {
            now.saturating_duration_since(last) >= std::time::Duration::from_secs(5)
        }) {
            self.warned = Some(now);
            log::warn!("{text}");
        }
    }
}

impl FrameSource for VirtualSource {
    fn frame(&self) -> io::Result<Frame> {
        let (frame, cursor) = self.select(std::time::Instant::now())?;
        if let Some(server) = self.server.get().and_then(Weak::upgrade) {
            server.set_cursor(cursor)?;
        }
        Ok(frame)
    }
    fn readback(&self, frame: &Frame) -> io::Result<Vec<u8>> {
        self.emulated.readback(frame)
    }
}

impl FrameSource for Source {
    fn frame(&self) -> io::Result<Frame> {
        if let Some(frame) = self.latest.lock().as_mut() {
            let published = frame.clone();
            frame.damage.clear();
            return Ok(published);
        }
        let shared = self
            .shared
            .upgrade()
            .ok_or_else(|| io::Error::other("machine has exited"))?;
        // A machine without a video device (a Raspberry Pi until RC4)
        // shows the placeholder.
        let vga = shared.vga.lock().clone();
        if let Some(vga) = &vga
            && shared.vga_framebuffer_dirty()
        {
            vga.mark_framebuffer_dirty();
        }
        let Some(vga) = vga.filter(|vga| vga.scanout_active()) else {
            return Ok(Frame {
                flags: FrameFlags(FrameFlags::PLACEHOLDER),
                generation: shared.display_generation.load(Ordering::SeqCst),
                width: 640,
                height: 480,
                stride: 640 * 4,
                drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                modifier: 0,
                timestamp_ns: crate::chipset::host_monotonic_ns(),
                damage: Vec::new(),
                pixels: Pixels::Shm(self.placeholder.clone()),
            });
        };
        let (scanout_generation, frame) = vga.frame();
        let generation = {
            let mut state = self.generation.lock();
            let key = (
                shared.display_generation.load(Ordering::SeqCst),
                scanout_generation,
            );
            if state.0 != key {
                state.0 = key;
                state.1 = state.1.wrapping_add(1);
            }
            state.1
        };
        Ok(Frame {
            flags: Default::default(),
            generation,
            width: frame.mode.width,
            height: frame.mode.height,
            stride: frame.mode.stride,
            drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
            modifier: 0,
            timestamp_ns: crate::chipset::host_monotonic_ns(),
            damage: frame
                .damage
                .into_iter()
                .map(|r| Rect {
                    x: r.x,
                    y: r.y,
                    width: r.width,
                    height: r.height,
                })
                .collect(),
            pixels: Pixels::Shm(Arc::new(frame.pixels)),
        })
    }
    fn readback(&self, frame: &Frame) -> io::Result<Vec<u8>> {
        match &frame.pixels {
            Pixels::Shm(bytes) => Ok(bytes.as_ref().clone()),
            Pixels::Leased { readback, .. } => readback(),
            Pixels::Dmabuf { .. } => Err(io::Error::other("GPU frame has no readback provider")),
        }
    }
}

struct GpuSink {
    source: Arc<Source>,
    server: Weak<DisplayServer>,
}

impl vmlab_hv_devices::virtio::gpu::DisplaySink for GpuSink {
    fn needs_cpu(&self) -> bool {
        self.server
            .upgrade()
            .is_some_and(|server| server.needs_cpu())
    }

    fn update(&self, update: vmlab_hv_devices::virtio::gpu::ScanoutUpdate) {
        use vmlab_hv_devices::virtio::gpu::ScanoutPixels;
        let Some(server) = self.server.upgrade() else {
            return;
        };
        if matches!(&update.pixels, ScanoutPixels::Vga) {
            *self.source.latest.lock() = None;
            // The legacy VGA state may already be active after a restore.
            // Let its poll publish the real frame or the inactive placeholder.
            return;
        }
        let generation = update.generation.wrapping_add(
            self.source
                .shared
                .upgrade()
                .map_or(0, |shared| shared.display_generation.load(Ordering::SeqCst)),
        );
        let mut frame = Frame {
            flags: FrameFlags(FrameFlags::PLACEHOLDER),
            generation,
            width: 640,
            height: 480,
            stride: 640 * 4,
            drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
            modifier: 0,
            timestamp_ns: update.timestamp_ns,
            damage: Vec::new(),
            pixels: Pixels::Shm(self.source.placeholder.clone()),
        };
        match update.pixels {
            ScanoutPixels::Dma(dma) => {
                frame.flags = Default::default();
                frame.width = dma.width;
                frame.height = dma.height;
                frame.stride = dma.stride;
                frame.drm_fourcc = dma.fourcc;
                frame.modifier = dma.modifier;
                frame.damage = update
                    .damage
                    .into_iter()
                    .map(|r| Rect {
                        x: r.x,
                        y: r.y,
                        width: r.width,
                        height: r.height,
                    })
                    .collect();
                let readback = dma.clone();
                frame.pixels = Pixels::Leased {
                    buffers: dma.buffers,
                    buffer: dma.buffer,
                    acquire: dma.acquire,
                    lease: dma.lease,
                    cpu: dma.pixels,
                    readback: Arc::new(move || readback.readback()),
                };
            }
            ScanoutPixels::Shm(cpu) => {
                frame.flags = Default::default();
                frame.width = cpu.mode.width;
                frame.height = cpu.mode.height;
                frame.stride = cpu.mode.stride;
                frame.damage = cpu
                    .damage
                    .into_iter()
                    .map(|r| Rect {
                        x: r.x,
                        y: r.y,
                        width: r.width,
                        height: r.height,
                    })
                    .collect();
                frame.pixels = Pixels::Shm(cpu.pixels);
            }
            ScanoutPixels::Inactive | ScanoutPixels::Vga => {}
        }
        let virtual_display = self
            .source
            .shared
            .upgrade()
            .is_some_and(|shared| shared.virtual_display.lock().is_some());
        self.source.queue_frame(&frame, virtual_display);
        if virtual_display {
            return;
        }
        if let Err(error) = server.publish_frame(frame) {
            log::warn!("display flush: {error}");
        }
    }
}

/// The pointer state the clients asked for, and whether the tablet still
/// has to be told of it.
#[derive(Default)]
struct Pointer {
    event: vmlab_hv_devices::usb::PointerEvent,
    unsent: bool,
}

struct Input {
    shared: Weak<VmShared>,
    pointer: Mutex<Pointer>,
    pointer_warning: Mutex<Option<std::time::Instant>>,
}

impl Input {
    fn pointer_warning(&self, error: &vmlab_hv_devices::DeviceError) {
        let now = std::time::Instant::now();
        let mut last = self.pointer_warning.lock();
        if last.is_none_or(|last| now.duration_since(last) >= std::time::Duration::from_secs(5)) {
            log::warn!("display pointer: {error}");
            *last = Some(now);
        }
    }
}

fn pointer_message(pointer: &mut vmlab_hv_devices::usb::PointerEvent, message: Message) {
    pointer.wheel = 0;
    match message {
        Message::PointerAbs {
            x,
            y,
            width,
            height,
        } => {
            pointer.x =
                ((x as u64 * 32767) / width.saturating_sub(1).max(1) as u64).min(32767) as u16;
            pointer.y =
                ((y as u64 * 32767) / height.saturating_sub(1).max(1) as u64).min(32767) as u16;
        }
        Message::Buttons { mask } => {
            pointer.buttons = ((mask & 0x19) | ((mask & 2) << 1) | ((mask & 4) >> 1)) as u8
        }
        Message::Scroll { dy, .. } => pointer.wheel = -dy.clamp(-127, 127) as i8,
        _ => unreachable!(),
    }
}

/// The guest devices display input reaches, read once for each message.
struct InputDevices<'a> {
    xhci: Option<Arc<Mutex<vmlab_hv_devices::usb::XhciController>>>,
    /// The DWC2 of a Raspberry Pi of group B1, whose hub has the keyboard
    /// and the tablet (raspi RC12).
    dwc2: Option<Arc<Mutex<vmlab_hv_devices::usb::dwc2::Dwc2>>>,
    /// pc's tablet sits on the PIIX3 UHCI instead.
    uhci: Option<Arc<Mutex<vmlab_hv_devices::usb::UhciController>>>,
    ps2: Option<Arc<Mutex<vmlab_hv_devices::chipset::ps2::I8042>>>,
    exited: &'a dyn Fn() -> bool,
}

impl Input {
    /// Offer the pointer state to the tablet once. This never waits: keys and
    /// every client's reader share the one worker that calls it. A tablet
    /// whose report queue is full gets the state again with the next input
    /// message, so the position and the buttons catch up once the guest
    /// reads. The wheel steps and button changes in between are lost.
    fn report_pointer(&self, pointer: &mut Pointer, devices: &InputDevices) {
        pointer.unsent = false;
        if (devices.exited)() {
            return;
        }
        let result = match (&devices.xhci, &devices.uhci, &devices.dwc2) {
            (Some(xhci), _, _) => xhci.lock().inject_pointer(pointer.event),
            (None, Some(uhci), _) => uhci.lock().inject_pointer(pointer.event),
            (None, None, Some(dwc2)) => dwc2.lock().inject_pointer(pointer.event),
            (None, None, None) => return,
        };
        if let Err(error) = result {
            pointer.unsent = matches!(&error, vmlab_hv_devices::DeviceError::Io(error) if error.kind() == io::ErrorKind::WouldBlock);
            self.pointer_warning(&error);
        }
    }

    fn deliver(&self, message: Message, devices: &InputDevices) {
        match message {
            Message::Key { qcode, down } => {
                {
                    // A click the tablet refused goes in ahead of the key
                    // when there is room now.
                    let mut pointer = self.pointer.lock();
                    if pointer.unsent {
                        pointer.event.wheel = 0;
                        self.report_pointer(&mut pointer, devices);
                    }
                }
                if let Some(xhci) = &devices.xhci {
                    let mut xhci = xhci.lock();
                    if xhci.has_keyboard() {
                        if let Err(e) = xhci.inject_key(&qcode, down) {
                            eprintln!("display key: {e}");
                        }
                        return;
                    }
                }
                if let Some(dwc2) = &devices.dwc2 {
                    if let Err(e) = dwc2.lock().inject_key(&qcode, down) {
                        log::warn!("display key: {e}");
                    }
                    return;
                }
                if let Some(ps2) = &devices.ps2
                    && let Err(e) = ps2.lock().inject_key(&qcode, down)
                {
                    log::warn!("display key: {e}");
                }
            }
            message @ (Message::PointerAbs { .. }
            | Message::Buttons { .. }
            | Message::Scroll { .. }) => {
                let mut pointer = self.pointer.lock();
                pointer_message(&mut pointer.event, message);
                self.report_pointer(&mut pointer, devices);
            }
            _ => {}
        }
    }
}

impl InputSink for Input {
    fn input(&self, message: Message) {
        let Some(shared) = self.shared.upgrade() else {
            return;
        };
        if let Message::RequestSize { width, height } = message {
            if let Some(device) = shared.virtual_display.lock().as_ref() {
                device.lock().region.request_size(width, height);
            }
            if let Some(vga) = shared.vga.lock().as_ref() {
                vga.request_size(width, height);
            }
            return;
        }
        let chipset = shared.chipset.lock().clone();
        let devices = InputDevices {
            xhci: shared.xhci.lock().clone(),
            dwc2: shared.dwc2.lock().clone(),
            uhci: chipset
                .as_ref()
                .and_then(|chipset| chipset.uhci.lock().clone()),
            ps2: chipset.as_ref().map(|chipset| chipset.ps2.clone()),
            exited: &|| shared.exited(),
        };
        self.deliver(message, &devices);
    }
}

pub(crate) fn serve(shared: &Arc<VmShared>, native: &Path, rfb: &Path) -> Result<(), VmmError> {
    // A Raspberry Pi serves its sockets without a video device too: its
    // input is the VL805's keyboard and tablet, and the screen is the
    // placeholder until the framebuffer of the mailbox comes (RC4).
    if shared.vga.lock().is_none() && !shared.is_raspi() {
        return Ok(());
    }
    if native == rfb {
        return Err(VmmError::Control(
            "native and RFB sockets must be different".into(),
        ));
    }
    if native.exists() || rfb.exists() {
        return Err(VmmError::Control(
            "display.sock or vnc.sock already exists".into(),
        ));
    }
    let native_listener = bind_owner_only(native)
        .map_err(|e| VmmError::Control(format!("binding {}: {e}", native.display())))?;
    let rfb_listener = match bind_owner_only(rfb) {
        Ok(listener) => listener,
        Err(error) => {
            drop(native_listener);
            std::fs::remove_file(native).map_err(|cleanup| {
                VmmError::Control(format!(
                    "binding {}: {error}; removing newly bound {}: {cleanup}",
                    rfb.display(),
                    native.display()
                ))
            })?;
            return Err(VmmError::Control(format!(
                "binding {}: {error}",
                rfb.display()
            )));
        }
    };
    let source = Arc::new(Source {
        shared: Arc::downgrade(shared),
        generation: Mutex::new(((0, 0), 0)),
        latest: Mutex::new(None),
        placeholder: Arc::new(placeholder_pixels()),
    });
    let virtual_source = shared.virtual_display.lock().clone().map(|device| {
        let weak = Arc::downgrade(shared);
        Arc::new(VirtualSource::new(
            source.clone(),
            Arc::new(move || {
                weak.upgrade()
                    .and_then(|shared| shared.vga.lock().clone())
                    .map_or_else(Default::default, |vga| vga.cursor())
            }),
            device,
        ))
    });
    let selected: Arc<dyn FrameSource> = virtual_source.as_ref().map_or_else(
        || source.clone() as Arc<dyn FrameSource>,
        |source| source.clone(),
    );
    let server = Arc::new(
        DisplayServer::new(
            selected,
            Arc::new(Input {
                shared: Arc::downgrade(shared),
                pointer: Mutex::new(Pointer::default()),
                pointer_warning: Mutex::new(None),
            }),
        )
        .map_err(|e| VmmError::Other(format!("creating display server: {e}")))?,
    );
    if let Some(sound) = shared.sound.lock().clone() {
        server.set_sound(sound.tap);
        if let Some(microphone) = sound.microphone {
            server.set_microphone(microphone);
        }
    }
    if let Some(source) = virtual_source {
        let _ = source.server.set(Arc::downgrade(&server));
    }
    if let Some(device) = shared.window_display.lock().clone() {
        *shared.window_pump.lock() = Some(
            WindowPump::new(device)
                .map_err(|e| VmmError::Other(format!("reading the window display: {e}")))?,
        );
    }
    let sink = Arc::new(GpuSink {
        source,
        server: Arc::downgrade(&server),
    });
    match shared.vga.lock().as_ref() {
        Some(Video::Virtio(device)) => device.lock().set_display_sink(sink),
        Some(Video::Gpu(device)) => device.lock().set_display_sink(sink),
        _ => {}
    }
    for (listener, rfb, name) in [
        (native_listener, false, "display-native"),
        (rfb_listener, true, "display-rfb"),
    ] {
        let server = server.clone();
        let weak = Arc::downgrade(shared);
        std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                // SAFETY: geteuid has no preconditions.
                let own = unsafe { libc::geteuid() };
                // Neither protocol authenticates, so the socket is the only
                // gate: its mode, and this check for a connection made
                // before the mode was set.
                let admit = |stream: &UnixStream| match peer_uid(stream) {
                    Ok(uid) if uid_may_connect(uid, own) => true,
                    Ok(uid) => {
                        log::warn!("{name}: refused a connection from uid {uid}");
                        false
                    }
                    Err(error) => {
                        log::warn!("{name}: refused a connection, no peer credentials: {error}");
                        false
                    }
                };
                // The loop outlives an accept that fails for a while (no
                // descriptor, an aborted connection): one such error must
                // not take the screen of the machine away.
                let (result, workers) = server.serve_while(&listener, rfb, name, admit, || {
                    weak.upgrade().is_some_and(|shared| !shared.exited())
                });
                if let Err(error) = result {
                    log::error!("{name}: {error}");
                }
                server.shutdown();
                for worker in workers {
                    let _ = worker.join();
                }
            })
            .map_err(|e| VmmError::Other(format!("spawning {name}: {e}")))?;
    }
    *shared.display.lock() = Some(server);
    Ok(())
}

/// Bind a display socket that only its owner can connect to. A client of
/// either display protocol types keys and reads the screen without
/// authenticating, so the socket must not get the mode the umask leaves.
///
/// The mode is set after the bind, because the umask is the whole process's.
/// A connection made in between is refused by the peer check of the accept
/// loop ([`uid_may_connect`]).
fn bind_owner_only(path: &Path) -> io::Result<UnixListener> {
    let listener = UnixListener::bind(path)?;
    if let Err(error) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)) {
        drop(listener);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(listener)
}

/// The user at the other end of a display connection (`SO_PEERCRED`).
fn peer_uid(stream: &UnixStream) -> io::Result<libc::uid_t> {
    // SAFETY: an all-zero ucred is a valid value of the plain C struct.
    let mut credentials: libc::ucred = unsafe { std::mem::zeroed() };
    let mut length = std::mem::size_of_val(&credentials) as libc::socklen_t;
    // SAFETY: both pointers refer to correctly sized, writable objects, and
    // the descriptor is open for the life of `stream`.
    let status = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut credentials as *mut libc::ucred).cast(),
            &mut length,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(credentials.uid)
}

/// Whether a peer of user `peer` may use the display of a machine that runs
/// as user `own`: the same user, and root, which the file mode never stops.
fn uid_may_connect(peer: libc::uid_t, own: libc::uid_t) -> bool {
    peer == own || peer == 0
}

fn placeholder_pixels() -> Vec<u8> {
    const TEXT: &[u8] = b"Display output is not active.";
    let mut pixels = [0x18, 0x18, 0x18, 0].repeat(640 * 480);
    let left = (640 - TEXT.len() * 16) / 2;
    let top = (480 - 32) / 2;
    for (i, &character) in TEXT.iter().enumerate() {
        for y in 0..16 {
            let row = vmlab_hv_devices::display::font::row(character, y);
            for x in 0..8 {
                if row & (0x80 >> x) != 0 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let offset =
                                ((top + y * 2 + dy) * 640 + left + i * 16 + x * 2 + dx) * 4;
                            pixels[offset..offset + 3].fill(0xb0);
                        }
                    }
                }
            }
        }
    }
    pixels
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Review F7 (docs/reviews/display.md). A plain bind leaves the socket
    /// `0777 & !umask`, which is 0600 only under a umask no test host has.
    /// The umask is not changed here: it belongs to the whole test process.
    #[test]
    fn display_sockets_are_owner_only() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["display.sock", "vnc.sock"] {
            let path = dir.path().join(name);
            let _listener = bind_owner_only(&path).unwrap();
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{name}");
        }
    }

    #[test]
    fn a_display_peer_of_another_user_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("display.sock");
        let listener = bind_owner_only(&path).unwrap();
        let _client = UnixStream::connect(&path).unwrap();
        let (accepted, _) = listener.accept().unwrap();
        // SAFETY: geteuid has no preconditions.
        let own = unsafe { libc::geteuid() };
        assert_eq!(peer_uid(&accepted).unwrap(), own);
        assert!(uid_may_connect(own, own));
        assert!(uid_may_connect(0, 1000));
        assert!(!uid_may_connect(1001, 1000));
        assert!(!uid_may_connect(1000, 0));
    }

    #[test]
    fn queued_emulated_damage_is_consumed_once() {
        let frame = Frame {
            flags: Default::default(),
            generation: 1,
            width: 4,
            height: 1,
            stride: 16,
            drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
            modifier: 0,
            timestamp_ns: 1,
            damage: vec![Rect {
                x: 0,
                y: 0,
                width: 1,
                height: 1,
            }],
            pixels: Pixels::Shm(Arc::new(vec![1; 16])),
        };
        let source = Source {
            shared: Weak::new(),
            generation: Mutex::new(((0, 0), 0)),
            latest: Mutex::new(None),
            placeholder: Arc::new(Vec::new()),
        };
        source.queue_frame(&frame, true);
        assert_eq!(source.frame().unwrap().damage.len(), 1);
        assert!(source.frame().unwrap().damage.is_empty());
        source.queue_frame(&frame, true);
        let mut second = frame.clone();
        second.damage[0].x = 3;
        source.queue_frame(&second, true);
        assert_eq!(source.frame().unwrap().damage, vec![frame.full()]);
    }

    #[test]
    fn virtual_display_publishes_stable_surfaces_cursor_and_fallback() {
        use std::fs::File;
        use std::os::unix::{fs::FileExt, net::UnixStream};
        use std::time::{Duration, Instant};
        use vmlab_hv_devices::vdisplay::{Device, FRAME_SEQ, XRGB8888};
        use vmlab_hv_display::{Capabilities, Client};
        use vmlab_hv_proto::machine::VirtualDisplay;

        struct Emulated;
        impl FrameSource for Emulated {
            fn frame(&self) -> io::Result<Frame> {
                Ok(Frame {
                    flags: Default::default(),
                    generation: 17,
                    width: 2,
                    height: 1,
                    stride: 8,
                    drm_fourcc: XRGB8888,
                    modifier: 0,
                    timestamp_ns: 0,
                    damage: vec![Rect {
                        x: 0,
                        y: 0,
                        width: 2,
                        height: 1,
                    }],
                    pixels: Pixels::Shm(Arc::new(vec![9; 8])),
                })
            }
            fn readback(&self, frame: &Frame) -> io::Result<Vec<u8>> {
                let Pixels::Shm(bytes) = &frame.pixels else {
                    unreachable!()
                };
                Ok(bytes.as_ref().clone())
            }
        }
        struct ModeInput(Arc<vmlab_hv_devices::vdisplay::Region>);
        impl InputSink for ModeInput {
            fn input(&self, message: Message) {
                if let Message::RequestSize { width, height } = message {
                    self.0.request_size(width, height);
                }
            }
        }
        let device = Arc::new(Mutex::new(
            Device::new(VirtualDisplay::default_memory_bytes()).unwrap(),
        ));
        let region = device.lock().region.clone();
        let guest = region.file().unwrap();
        let source = Arc::new(VirtualSource::new(
            Arc::new(Emulated),
            Arc::new(Default::default),
            device,
        ));
        let server = Arc::new(
            DisplayServer::new(source.clone(), Arc::new(ModeInput(region.clone()))).unwrap(),
        );
        source.server.set(Arc::downgrade(&server)).unwrap();
        let (a, b) = UnixStream::pair().unwrap();
        b.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let serving = server.clone();
        let worker = std::thread::spawn(move || serving.serve_native(a));
        let client =
            Client::from_stream(b, Capabilities(Capabilities::FRAMES | Capabilities::INPUT))
                .unwrap();
        assert!(matches!(
            client.receive().unwrap().message,
            Message::LedState { .. }
        ));
        let Message::SurfaceConfigure {
            surface_id: emulated_surface,
            ..
        } = client.receive().unwrap().message
        else {
            panic!("configure");
        };
        let Message::FrameReady {
            surface_id,
            buffer,
            seq,
            ..
        } = client.receive().unwrap().message
        else {
            panic!("frame");
        };
        client.release(surface_id, buffer, seq).unwrap();

        for (offset, value) in [
            (0x100, 1u32),
            (0x118, 2),
            (0x11c, 1),
            (0x120, 8),
            (0x124, XRGB8888),
            (0x204, (-3i32) as u32),
            (0x208, 42),
            (0x20c, 1),
            (0x210, 1),
            (0x214, 1),
            (0x218, 1),
        ] {
            guest.write_all_at(&value.to_le_bytes(), offset).unwrap();
        }
        guest.write_all_at(&[3, 4, 5, 255], 0x1000).unwrap();
        guest.write_all_at(&1u32.to_le_bytes(), 0x200).unwrap();
        let now = Instant::now();
        let mut shared_surface = 0;
        for frame_number in 1..=3u32 {
            let index = (frame_number - 1) % 3;
            guest
                .write_all_at(
                    &[frame_number as u8; 8],
                    VirtualDisplay::BUFFERS_OFFSET + index as u64 * VirtualDisplay::BUFFER_STRIDE,
                )
                .unwrap();
            guest.write_all_at(&index.to_le_bytes(), 0x114).unwrap();
            region.store_u32(FRAME_SEQ, frame_number);
            server.publish().unwrap();
            if frame_number == 1 {
                let packet = client.receive().unwrap();
                let Message::SurfaceConfigure { surface_id, .. } = packet.message else {
                    panic!("source switch must configure");
                };
                assert_ne!(surface_id, emulated_surface);
                shared_surface = surface_id;
                let Message::FrameReady {
                    surface_id,
                    buffer,
                    seq,
                    ..
                } = client.receive().unwrap().message
                else {
                    panic!("frame");
                };
                let mut pixels = [0; 8];
                File::from(packet.fds[buffer as usize].try_clone().unwrap())
                    .read_exact_at(&mut pixels, 0)
                    .unwrap();
                assert_eq!(pixels, [1; 8]);
                client.release(surface_id, buffer, seq).unwrap();
            } else {
                let Message::FrameReady {
                    surface_id,
                    buffer,
                    seq,
                    ..
                } = client.receive().unwrap().message
                else {
                    panic!("steady source reconfigured");
                };
                assert_eq!(surface_id, shared_surface);
                client.release(surface_id, buffer, seq).unwrap();
            }
        }
        let (frame, cursor) = source.select(now).unwrap();
        assert!(frame.damage.is_empty());
        assert_eq!(
            (cursor.x, cursor.y, cursor.visible, cursor.argb),
            (-3, 42, true, vec![3, 4, 5, 255])
        );
        client
            .send(&Message::RequestSize {
                width: 9000,
                height: 1200,
            })
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(2);
        while region.load_u32(0x3c) == 0 {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        assert_eq!((region.load_u32(0x34), region.load_u32(0x38)), (3840, 1200));
        for (offset, value) in [(0x128, 1), (0x130, 1), (0x134, 1), (FRAME_SEQ, 5)] {
            region.store_u32(offset, value);
        }
        let (skipped, _) = source.select(now).unwrap();
        assert_eq!(skipped.damage, vec![skipped.full()]);
        let (fallback, cursor) = source.select(now + Duration::from_secs(4)).unwrap();
        assert_eq!(fallback.generation, 17);
        assert!(!cursor.visible);
        server.publish_frame(fallback).unwrap();
        let Message::SurfaceConfigure { surface_id, .. } = client.receive().unwrap().message else {
            panic!("fallback configure");
        };
        assert_ne!(surface_id, shared_surface);
        guest.write_all_at(&9u64.to_le_bytes(), 0x108).unwrap();
        assert_ne!(
            source
                .select(now + Duration::from_secs(5))
                .unwrap()
                .0
                .generation,
            17
        );
        region.store_u32(0x100, 2);
        assert_eq!(
            source
                .select(now + Duration::from_secs(5))
                .unwrap()
                .0
                .generation,
            17
        );
        server.shutdown();
        drop(client);
        let _ = worker.join().unwrap();
    }

    #[test]
    fn vga_restore_defers_to_legacy_poll_without_a_false_placeholder() {
        use std::os::unix::net::UnixStream;
        use std::time::Duration;
        use vmlab_hv_devices::virtio::gpu::{DisplaySink, ScanoutPixels, ScanoutUpdate};
        use vmlab_hv_display::{Capabilities, Client};

        struct GuestFrame(Frame);
        impl FrameSource for GuestFrame {
            fn frame(&self) -> io::Result<Frame> {
                Ok(self.0.clone())
            }
            fn readback(&self, frame: &Frame) -> io::Result<Vec<u8>> {
                let Pixels::Shm(bytes) = &frame.pixels else {
                    return Err(io::Error::other("expected shared-memory pixels"));
                };
                Ok(bytes.as_ref().clone())
            }
        }
        struct NoInput;
        impl InputSink for NoInput {
            fn input(&self, _: Message) {}
        }
        let frame = Frame {
            flags: FrameFlags::default(),
            generation: 1,
            width: 1,
            height: 1,
            stride: 4,
            drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
            modifier: 0,
            timestamp_ns: 1,
            damage: Vec::new(),
            pixels: Pixels::Shm(Arc::new(vec![19, 37, 211, 0])),
        };
        let source = Arc::new(Source {
            shared: Weak::new(),
            generation: Mutex::new(((0, 0), 0)),
            latest: Mutex::new(Some(frame.clone())),
            placeholder: Arc::new(placeholder_pixels()),
        });
        let server =
            Arc::new(DisplayServer::new(Arc::new(GuestFrame(frame)), Arc::new(NoInput)).unwrap());
        let (a, b) = UnixStream::pair().unwrap();
        b.set_read_timeout(Some(Duration::from_millis(100)))
            .unwrap();
        let serving = server.clone();
        let worker = std::thread::spawn(move || serving.serve_native(a));
        let client = Client::from_stream(
            b,
            Capabilities(Capabilities::FRAMES | Capabilities::FRAME_FLAGS),
        )
        .unwrap();
        assert!(matches!(
            client.receive().unwrap().message,
            Message::SurfaceConfigure { .. }
        ));
        let Message::FrameReady {
            surface_id,
            buffer,
            seq,
            flags,
            ..
        } = client.receive().unwrap().message
        else {
            panic!("expected guest frame")
        };
        assert!(!flags.has(FrameFlags::PLACEHOLDER));
        client.release(surface_id, buffer, seq).unwrap();
        GpuSink {
            source: source.clone(),
            server: Arc::downgrade(&server),
        }
        .update(ScanoutUpdate {
            generation: 2,
            timestamp_ns: 2,
            damage: Vec::new(),
            pixels: ScanoutPixels::Vga,
        });
        let received = client.receive();
        server.shutdown();
        drop(client);
        let _ = worker.join().unwrap();
        assert!(source.latest.lock().is_none());
        let error = received.expect_err("VGA restore published a false placeholder");
        assert!(matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ));
    }

    /// Review F6 (docs/reviews/display.md). No guest polls the tablet, so its
    /// report queue fills, and the key that follows must still reach PS/2.
    /// The test has no clock: the machine-exit probe is the only way out of a
    /// wait on the tablet, so it is counted, and it ends a wait that a sink
    /// which never waits would not start.
    #[test]
    fn a_full_tablet_queue_does_not_block_keys() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::mpsc;
        use vmlab_hv_devices::chipset::ps2::I8042;
        use vmlab_hv_devices::usb::XhciController;
        use vmlab_hv_devices::{BusDevice, DeviceError, GuestMemory, IrqLine, MsiMessage, MsiSink};
        use vmlab_hv_display::{Capabilities, Client};

        /// More transition reports than the tablet queues (1024).
        const SCROLLS: usize = 1025;
        /// One probe for each pointer message, one more before the key, and
        /// room for a few more. A sink that waits on the tablet passes this.
        const PROBES: usize = SCROLLS + 64;

        struct NoIrq;
        impl IrqLine for NoIrq {
            fn set_level(&self, _: bool) {}
        }
        impl MsiSink for NoIrq {
            fn signal(&self, _: MsiMessage) {}
        }
        struct OneFrame;
        impl FrameSource for OneFrame {
            fn frame(&self) -> io::Result<Frame> {
                Ok(Frame {
                    flags: FrameFlags::default(),
                    generation: 1,
                    width: 1,
                    height: 1,
                    stride: 4,
                    drm_fourcc: vmlab_hv_display::protocol::XRGB8888,
                    modifier: 0,
                    timestamp_ns: 1,
                    damage: Vec::new(),
                    pixels: Pixels::Shm(Arc::new(vec![0; 4])),
                })
            }
            fn readback(&self, _: &Frame) -> io::Result<Vec<u8>> {
                Ok(vec![0; 4])
            }
        }
        struct Machine {
            input: Input,
            xhci: Arc<Mutex<XhciController>>,
            ps2: Arc<Mutex<I8042>>,
            probes: AtomicUsize,
            /// Whether the machine had "exited" when the key was delivered.
            key: Mutex<mpsc::Sender<bool>>,
        }
        impl InputSink for Machine {
            fn input(&self, message: Message) {
                let is_key = matches!(message, Message::Key { .. });
                let exited = || self.probes.fetch_add(1, Ordering::SeqCst) >= PROBES;
                self.input.deliver(
                    message,
                    &InputDevices {
                        xhci: Some(self.xhci.clone()),
                        dwc2: None,
                        uhci: None,
                        ps2: Some(self.ps2.clone()),
                        exited: &exited,
                    },
                );
                if is_key {
                    let waited = self.probes.load(Ordering::SeqCst) > PROBES;
                    self.key.lock().send(waited).unwrap();
                }
            }
        }

        let memory = GuestMemory::from_ranges(&[(vm_memory::GuestAddress(0), 0x1000)]).unwrap();
        let xhci = Arc::new(Mutex::new(XhciController::new(
            "xhci0",
            memory,
            Arc::new(NoIrq),
            None,
        )));
        let ps2 = Arc::new(Mutex::new(I8042::new(
            Arc::new(NoIrq),
            Arc::new(NoIrq),
            Arc::new(|_| {}),
        )));
        let (key, delivered) = mpsc::channel();
        let machine = Arc::new(Machine {
            input: Input {
                shared: Weak::new(),
                pointer: Mutex::new(Default::default()),
                pointer_warning: Mutex::new(None),
            },
            xhci: xhci.clone(),
            ps2: ps2.clone(),
            probes: AtomicUsize::new(0),
            key: Mutex::new(key),
        });
        let server = Arc::new(DisplayServer::new(Arc::new(OneFrame), machine.clone()).unwrap());
        let (a, b) = UnixStream::pair().unwrap();
        let serving = server.clone();
        let worker = std::thread::spawn(move || serving.serve_native(a));
        let client = Client::from_stream(b, Capabilities(Capabilities::INPUT)).unwrap();
        for _ in 0..SCROLLS {
            client.send(&Message::Scroll { dx: 0, dy: 1 }).unwrap();
        }
        client
            .send(&Message::Key {
                qcode: "a".into(),
                down: true,
            })
            .unwrap();
        let waited = delivered.recv().unwrap();
        server.shutdown();
        drop(client);
        let _ = worker.join().unwrap();

        // No guest read a report, so the queue is still full.
        let full = xhci
            .lock()
            .inject_pointer(vmlab_hv_devices::usb::PointerEvent {
                wheel: 1,
                ..Default::default()
            });
        assert!(
            matches!(&full, Err(DeviceError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock),
            "the tablet queue is not full: {full:?}"
        );
        assert!(
            !waited,
            "the key waited behind a pointer report until the machine exited"
        );
        let mut scancode = [0];
        ps2.lock().read(0, &mut scancode);
        assert_eq!(scancode, [0x1c], "PS/2 does not hold the make code of `a`");
    }

    #[test]
    fn native_buttons_and_scroll_match_usb_hid_conventions() {
        let mut pointer = vmlab_hv_devices::usb::PointerEvent::default();
        pointer_message(&mut pointer, Message::Buttons { mask: 2 });
        assert_eq!(pointer.buttons, 4);
        pointer_message(&mut pointer, Message::Buttons { mask: 4 });
        assert_eq!(pointer.buttons, 2);
        pointer_message(&mut pointer, Message::Scroll { dx: 0, dy: 1 });
        assert_eq!(pointer.wheel, -1);
        pointer_message(
            &mut pointer,
            Message::Scroll {
                dx: 0,
                dy: i32::MIN,
            },
        );
        assert_eq!(pointer.wheel, 127);
        pointer_message(
            &mut pointer,
            Message::PointerAbs {
                x: 400,
                y: 300,
                width: 801,
                height: 601,
            },
        );
        assert_eq!((pointer.x, pointer.y, pointer.wheel), (16383, 16383, 0));
    }
}
