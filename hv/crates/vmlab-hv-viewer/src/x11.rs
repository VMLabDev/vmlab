//! Draws without Vulkan. The viewer puts the picture together in memory that it shares
//! with the X server (MIT-SHM), and the server copies the changed areas into the window.
//!
//! In WSL without a graphics card Vulkan runs on the processor and is the slowest part
//! of the way to the screen. Here nothing is drawn twice: a picture that fits the window
//! is copied, and only the areas that are not the same as before.
//!
//! The connection to the X server is one of its own, beside that of winit. Expose events
//! go to both, so this one knows which area the server lost, and a cursor that moves
//! costs its own area only.

use crate::{
    Cursor, Frame, Surface, clip,
    input::viewport,
    menu::Picture,
    render::{image_size, whole},
};
use anyhow::{Context, Result, ensure};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use vmlab_hv_display::{Rect, SurfaceKind};
use winit::window::Window;
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        shm::{self, ConnectionExt as _},
        xproto::{
            ChangeWindowAttributesAux, ConnectionExt as _, CreateGCAux, EventMask, ImageFormat,
            ImageOrder,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

/// The side of the squares that are compared.
const TILE: u32 = 64;

/// Pixels of B, G, R and A or X, without a gap between the rows.
struct Image {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// Where an image is in the window.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Place {
    left: f64,
    top: f64,
    width: f64,
    height: f64,
}

impl Place {
    /// The pixels of the window whose centre is in it.
    fn area(&self, window: (u32, u32)) -> Option<Rect> {
        let edge = |at: f64, limit| (at - 0.5).ceil().clamp(0., f64::from(limit)) as u32;
        let (x, y) = (edge(self.left, window.0), edge(self.top, window.1));
        let right = edge(self.left + self.width, window.0);
        let bottom = edge(self.top + self.height, window.1);
        (right > x && bottom > y).then(|| Rect {
            x,
            y,
            width: right - x,
            height: bottom - y,
        })
    }
}

/// The place of the guest in the window. A guest that is not scaled starts at a whole
/// pixel, so that its text stays sharp.
fn guest_place(window: (u32, u32), guest: (u32, u32)) -> Place {
    let (mut left, mut top, width, height) = viewport(window, guest);
    if (width, height) == (f64::from(guest.0), f64::from(guest.1)) {
        (left, top) = (left.round(), top.round());
    }
    Place {
        left,
        top,
        width,
        height,
    }
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let right = (a.x + a.width).min(b.x + b.width);
    let bottom = (a.y + a.height).min(b.y + b.height);
    (right > x && bottom > y).then(|| Rect {
        x,
        y,
        width: right - x,
        height: bottom - y,
    })
}

/// Takes `area` of `new` over into `old`, and gives the squares in which they differed.
/// A guest often names more than it changed, and after a picture that was left out it is
/// all of it.
fn take_changes(old: &mut Image, new: &[u8], stride: u32, area: Rect) -> Vec<Rect> {
    let mut changed: Vec<Rect> = Vec::new();
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    let mut y = area.y;
    while y < bottom {
        let height = (TILE - y % TILE).min(bottom - y);
        let mut run: Option<Rect> = None;
        let mut x = area.x;
        while x < right {
            let width = (TILE - x % TILE).min(right - x);
            let mut differs = false;
            for row in y..y + height {
                let length = width as usize * 4;
                let to = (row as usize * old.width as usize + x as usize) * 4;
                let from = row as usize * stride as usize + x as usize * 4;
                let (to, from) = (&mut old.pixels[to..to + length], &new[from..from + length]);
                if to != from {
                    to.copy_from_slice(from);
                    differs = true;
                }
            }
            if differs {
                match &mut run {
                    Some(run) => run.width += width,
                    None => {
                        run = Some(Rect {
                            x,
                            y,
                            width,
                            height,
                        });
                    }
                }
            } else {
                changed.extend(run.take());
            }
            x += width;
        }
        changed.extend(run);
        y += height;
    }
    changed
}

/// One step of the way from a pixel of the window into an image: the two pixels around
/// the point, and how much of 256 the second one has.
fn step(at: u32, start: f64, scale: f64, size: u32) -> (usize, usize, u32) {
    let point = ((f64::from(at) + 0.5 - start) / scale - 0.5).clamp(0., f64::from(size - 1));
    let first = point as usize;
    let part = ((point - first as f64) * 256.) as u32;
    (first, (first + 1).min(size as usize - 1), part)
}

/// Draws an image into `area` of the window, whose rows have `stride` bytes. The colours
/// of an image that is not opaque are multiplied by its alpha already.
fn draw(
    to: &mut [u8],
    stride: usize,
    window: (u32, u32),
    area: Rect,
    image: &Image,
    place: Place,
    opaque: bool,
) {
    let Some(area) = place
        .area(window)
        .and_then(|visible| intersect(visible, area))
    else {
        return;
    };
    let length = area.width as usize * 4;
    let is_exact = place.width == f64::from(image.width)
        && place.height == f64::from(image.height)
        && place.left.fract() == 0.
        && place.top.fract() == 0.;
    let row_bytes = image.width as usize * 4;
    let mix = |to: &mut [u8; 4], from: [u8; 4]| {
        if opaque {
            *to = from;
            return;
        }
        let rest = 255 - u32::from(from[3]);
        for (to, from) in to.iter_mut().zip(from) {
            *to = (u32::from(from) + (u32::from(*to) * rest + 127) / 255).min(255) as u8;
        }
    };
    let columns: Vec<_> = match is_exact {
        true => Vec::new(),
        false => {
            let scale = place.width / f64::from(image.width);
            (area.x..area.x + area.width)
                .map(|x| step(x, place.left, scale, image.width))
                .collect()
        }
    };
    for y in area.y..area.y + area.height {
        let start = y as usize * stride + area.x as usize * 4;
        let row = &mut to[start..start + length];
        if is_exact {
            let from = (i64::from(y) - place.top as i64) as usize * row_bytes
                + (i64::from(area.x) - place.left as i64) as usize * 4;
            let from = &image.pixels[from..from + length];
            if opaque {
                row.copy_from_slice(from);
            } else {
                for (to, from) in row.as_chunks_mut().0.iter_mut().zip(from.as_chunks().0) {
                    mix(to, *from);
                }
            }
            continue;
        }
        let scale = place.height / f64::from(image.height);
        let (upper, lower, down) = step(y, place.top, scale, image.height);
        let upper = &image.pixels[upper * row_bytes..][..row_bytes];
        let lower = &image.pixels[lower * row_bytes..][..row_bytes];
        for (to, &(left, right, across)) in row.as_chunks_mut().0.iter_mut().zip(&columns) {
            let part = |line: &[u8], byte: usize| {
                u32::from(line[left * 4 + byte]) * (256 - across)
                    + u32::from(line[right * 4 + byte]) * across
            };
            mix(
                to,
                std::array::from_fn(|byte| {
                    let sum = part(upper, byte) * (256 - down) + part(lower, byte) * down;
                    ((sum + (1 << 15)) >> 16) as u8
                }),
            );
        }
    }
}

/// The picture of the window, without the X server.
#[derive(Default)]
struct Composer {
    window: (u32, u32),
    guest: Option<Image>,
    cursor: Option<(Image, Place)>,
    /// What `cursor` was made from.
    cursor_state: (u64, i32, i32, bool),
    overlay: Option<Picture>,
    /// The areas of the window that are not drawn yet.
    dirty: Vec<Rect>,
}

impl Composer {
    fn mark(&mut self, area: Rect) {
        self.dirty.extend(clip(area, self.window.0, self.window.1));
    }

    fn mark_all(&mut self) {
        self.dirty.clear();
        self.mark(whole(self.window));
    }

    fn resize(&mut self, window: (u32, u32)) {
        if self.window != window {
            self.window = window;
            self.cursor = None;
            self.cursor_state = Default::default();
            self.mark_all();
        }
    }

    fn reset(&mut self) {
        self.guest = None;
        self.cursor = None;
        self.cursor_state = Default::default();
        self.mark_all();
    }

    fn frame(&mut self, surface: &Surface, damage: &[Rect]) {
        let size = (surface.width, surface.height);
        if self
            .guest
            .as_ref()
            .is_none_or(|guest| (guest.width, guest.height) != size)
        {
            self.reset();
            self.guest = Some(Image {
                width: size.0,
                height: size.1,
                pixels: vec![0; image_size(size)],
            });
        }
        let Some(guest) = &mut self.guest else {
            return;
        };
        let place = guest_place(self.window, size);
        let scale = place.width / f64::from(size.0);
        // The pixels around a scaled one are in it too.
        let margin = if scale == 1. { 0. } else { scale };
        let mut dirty = Vec::new();
        for area in damage {
            for area in take_changes(guest, &surface.pixels, surface.stride, *area) {
                let start = |at: u32, start: f64| start + f64::from(at) * scale - margin;
                let around = Place {
                    left: start(area.x, place.left),
                    top: start(area.y, place.top),
                    width: f64::from(area.width) * scale + 2. * margin,
                    height: f64::from(area.height) * scale + 2. * margin,
                };
                dirty.extend(around.area(self.window));
            }
        }
        self.dirty.append(&mut dirty);
    }

    fn cursor(&mut self, cursor: &Cursor) {
        let state = (cursor.generation, cursor.x, cursor.y, cursor.visible);
        if self.cursor_state == state {
            return;
        }
        let old = self.cursor.take();
        if let Some(area) = old.as_ref().and_then(|(_, place)| place.area(self.window)) {
            self.mark(area);
        }
        // Without a guest there is no place for it. The state stays open.
        let Some(guest) = &self.guest else {
            return;
        };
        let is_same = self.cursor_state.0 == state.0;
        self.cursor_state = state;
        if !cursor.visible || !cursor.has_shape() {
            return;
        }
        let size = (guest.width, guest.height);
        let place = guest_place(self.window, size);
        let scale = place.width / f64::from(size.0);
        let place = Place {
            left: place.left + (f64::from(cursor.x) - f64::from(cursor.hot_x)) * scale,
            top: place.top + (f64::from(cursor.y) - f64::from(cursor.hot_y)) * scale,
            width: f64::from(cursor.width) * scale,
            height: f64::from(cursor.height) * scale,
        };
        let image = match old {
            Some((image, _)) if is_same => image,
            _ => Image {
                width: cursor.width,
                height: cursor.height,
                pixels: cursor.argb.clone(),
            },
        };
        if let Some(area) = place.area(self.window) {
            self.mark(area);
        }
        self.cursor = Some((image, place));
    }

    fn set_overlay(&mut self, overlay: Option<Picture>) {
        for picture in [self.overlay.take(), overlay.clone()].iter().flatten() {
            self.mark(Rect {
                x: picture.x,
                y: picture.y,
                width: picture.width,
                height: picture.height,
            });
        }
        self.overlay = overlay;
    }

    /// Draws one area into a picture of the whole window.
    fn paint(&self, to: &mut [u8], area: Rect) {
        let stride = self.window.0 as usize * 4;
        let guest = self.guest.as_ref().map(|guest| {
            let place = guest_place(self.window, (guest.width, guest.height));
            (guest, place)
        });
        let covered = guest
            .and_then(|(_, place)| place.area(self.window))
            .and_then(|place| intersect(place, area));
        if covered != Some(area) {
            for y in area.y..area.y + area.height {
                let start = y as usize * stride + area.x as usize * 4;
                to[start..start + area.width as usize * 4].fill(0);
            }
        }
        if let Some((guest, place)) = guest {
            draw(to, stride, self.window, area, guest, place, true);
        }
        if let Some((cursor, place)) = &self.cursor {
            draw(to, stride, self.window, area, cursor, *place, false);
        }
        if let Some(picture) = &self.overlay {
            // The menu is small, and there for a moment.
            let image = Image {
                width: picture.width,
                height: picture.height,
                pixels: picture.pixels.clone(),
            };
            let place = Place {
                left: f64::from(picture.x),
                top: f64::from(picture.y),
                width: f64::from(picture.width),
                height: f64::from(picture.height),
            };
            draw(to, stride, self.window, area, &image, place, false);
        }
    }
}

/// Memory that the X server has too.
struct Shared {
    segment: shm::Seg,
    start: std::ptr::NonNull<libc::c_void>,
    size: usize,
}

impl Shared {
    fn new(connection: &RustConnection, size: usize) -> Result<Self> {
        // SAFETY: the name is a C string, and the result is checked before it is owned.
        let file = unsafe {
            let file = libc::memfd_create(c"vmlab-viewer".as_ptr(), libc::MFD_CLOEXEC);
            ensure!(file >= 0, std::io::Error::last_os_error());
            OwnedFd::from_raw_fd(file)
        };
        // SAFETY: the file is new and owned here. The mapping has its size and is
        // removed only when this value is dropped.
        let start = unsafe {
            ensure!(
                libc::ftruncate(file.as_raw_fd(), size as libc::off_t) == 0,
                std::io::Error::last_os_error()
            );
            let start = libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            );
            ensure!(start != libc::MAP_FAILED, std::io::Error::last_os_error());
            std::ptr::NonNull::new(start).context("no memory")?
        };
        let shared = Self {
            segment: connection.generate_id()?,
            start,
            size,
        };
        connection
            .shm_attach_fd(shared.segment, file, true)?
            .check()?;
        Ok(shared)
    }

    fn pixels(&mut self) -> &mut [u8] {
        // SAFETY: the mapping has this size and lives as long as self. The X server only
        // reads it, and `present` waits until it has done so.
        unsafe { std::slice::from_raw_parts_mut(self.start.as_ptr().cast(), self.size) }
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        // SAFETY: this is the mapping that `new` made, and no slice of it is left.
        unsafe {
            libc::munmap(self.start.as_ptr(), self.size);
        }
    }
}

enum Memory {
    Shared(Shared),
    /// The X server cannot share memory with the viewer. The pixels go through the
    /// connection.
    Sent(Vec<u8>),
}

impl Memory {
    fn pixels(&mut self) -> &mut [u8] {
        match self {
            Self::Shared(shared) => shared.pixels(),
            Self::Sent(pixels) => pixels,
        }
    }
}

/// Whether the X server takes a file with memory. That needs a socket on this computer
/// and version 1.2 of the extension.
fn can_share(connection: &RustConnection) -> Result<bool> {
    let mut domain: libc::c_int = 0;
    let mut length = std::mem::size_of_val(&domain) as libc::socklen_t;
    // SAFETY: the pointers name a live integer and its size.
    let result = unsafe {
        libc::getsockopt(
            connection.stream().as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_DOMAIN,
            (&raw mut domain).cast(),
            &mut length,
        )
    };
    if result != 0
        || domain != libc::AF_UNIX
        || connection
            .extension_information(shm::X11_EXTENSION_NAME)?
            .is_none()
    {
        return Ok(false);
    }
    let version = connection.shm_query_version()?.reply()?;
    Ok((version.major_version, version.minor_version) >= (1, 2))
}

/// Whether there is an X server for a window.
pub(crate) fn is_there() -> Result<()> {
    x11rb::connect(None).context("no X11 display")?;
    Ok(())
}

pub(crate) struct Renderer {
    connection: RustConnection,
    window: u32,
    context: u32,
    can_share: bool,
    memory: Memory,
    composer: Composer,
    occluded: bool,
}

impl Renderer {
    pub fn new(window: &Window) -> Result<Self> {
        let window = match window.window_handle()?.as_raw() {
            RawWindowHandle::Xlib(handle) => handle.window as u32,
            RawWindowHandle::Xcb(handle) => handle.window.get(),
            _ => anyhow::bail!("the window is not one of X11"),
        };
        let (connection, _) = x11rb::connect(None).context("no X11 display")?;
        let setup = connection.setup();
        let visual = connection.get_window_attributes(window)?.reply()?.visual;
        let depth = connection.get_geometry(window)?.reply()?.depth;
        let is_known = setup.image_byte_order == ImageOrder::LSB_FIRST
            && depth == 24
            && setup
                .pixmap_formats
                .iter()
                .any(|format| format.depth == depth && format.bits_per_pixel == 32)
            && setup
                .roots
                .iter()
                .flat_map(|root| &root.allowed_depths)
                .flat_map(|depth| &depth.visuals)
                .any(|kind| {
                    kind.visual_id == visual
                        && (kind.red_mask, kind.green_mask, kind.blue_mask)
                            == (0xff_0000, 0xff00, 0xff)
                });
        ensure!(is_known, "the X11 display has no colours of 24 bit");
        connection.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::EXPOSURE),
        )?;
        let context = connection.generate_id()?;
        let settings = CreateGCAux::new().graphics_exposures(0);
        connection.create_gc(context, window, &settings)?.check()?;
        Ok(Self {
            can_share: can_share(&connection)?,
            connection,
            window,
            context,
            memory: Memory::Sent(Vec::new()),
            composer: Composer::default(),
            occluded: false,
        })
    }

    pub fn reset_display(&mut self) {
        self.composer.reset();
    }

    pub fn set_overlay(&mut self, picture: Option<Picture>) {
        self.composer.set_overlay(picture);
    }

    pub fn occluded(&mut self, occluded: bool) {
        self.occluded = occluded;
    }

    /// Memory for a window of this size. It only grows, so that a window that is pulled
    /// larger does not need new memory for each step.
    fn reserve(&mut self, size: usize) -> Result<()> {
        if self.memory.pixels().len() >= size {
            return Ok(());
        }
        let size = size.next_multiple_of(4 << 20);
        if let Memory::Shared(old) = &self.memory {
            self.connection.shm_detach(old.segment)?;
        }
        if self.can_share {
            match Shared::new(&self.connection, size) {
                Ok(shared) => {
                    self.memory = Memory::Shared(shared);
                    return Ok(());
                }
                Err(error) => {
                    self.can_share = false;
                    eprintln!("the X server does not take shared memory: {error:#}");
                }
            }
        }
        self.memory = Memory::Sent(vec![0; size]);
        Ok(())
    }

    /// Takes the areas that the server lost.
    fn events(&mut self) -> Result<()> {
        while let Some(event) = self.connection.poll_for_event()? {
            match event {
                Event::Expose(event) => self.composer.mark(Rect {
                    x: event.x.into(),
                    y: event.y.into(),
                    width: event.width.into(),
                    height: event.height.into(),
                }),
                Event::Error(error) => anyhow::bail!("the X server refused a request: {error:?}"),
                _ => {}
            }
        }
        Ok(())
    }

    fn put(&mut self, area: Rect) -> Result<()> {
        let (width, height) = self.composer.window;
        let (x, y) = (area.x as i16, area.y as i16);
        match &self.memory {
            Memory::Shared(shared) => {
                self.connection.shm_put_image(
                    self.window,
                    self.context,
                    width as u16,
                    height as u16,
                    area.x as u16,
                    area.y as u16,
                    area.width as u16,
                    area.height as u16,
                    x,
                    y,
                    24,
                    ImageFormat::Z_PIXMAP.into(),
                    false,
                    shared.segment,
                    0,
                )?;
            }
            Memory::Sent(pixels) => {
                let length = area.width as usize * 4;
                let most = self.connection.maximum_request_bytes().min(1 << 20) - 64;
                let rows = (most / length).max(1) as u32;
                for first in (0..area.height).step_by(rows as usize) {
                    let count = rows.min(area.height - first);
                    let mut data = Vec::with_capacity(count as usize * length);
                    for row in 0..count {
                        let start = ((area.y + first + row) as usize * width as usize
                            + area.x as usize)
                            * 4;
                        data.extend_from_slice(&pixels[start..start + length]);
                    }
                    self.connection.put_image(
                        ImageFormat::Z_PIXMAP,
                        self.window,
                        self.context,
                        area.width as u16,
                        count as u16,
                        x,
                        (area.y + first) as i16,
                        0,
                        24,
                        &data,
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Shows a frame, or without one what has changed besides the guest. The pixels of
    /// the frame are not needed any more when this returns.
    pub fn present(
        &mut self,
        window: &Window,
        surface: Option<&Surface>,
        frame: Option<&Frame>,
        cursor: &Cursor,
    ) -> Result<()> {
        if let (Some(surface), Some(_)) = (surface, frame) {
            ensure!(
                surface.kind == SurfaceKind::Shm,
                "a dma-buf cannot be shown without Vulkan"
            );
        }
        if frame.is_none() {
            // winit says that something was lost, and the answer to this comes after it.
            self.connection.sync()?;
        }
        let size = window.inner_size();
        // Positions in X11 have 16 bits with a sign.
        let limit = i16::MAX as u32;
        self.composer
            .resize((size.width.min(limit), size.height.min(limit)));
        self.events()?;
        if let (Some(surface), Some(frame)) = (surface, frame) {
            self.composer.frame(surface, &frame.damage);
        }
        self.composer.cursor(cursor);
        if self.occluded || self.composer.window.0 == 0 || self.composer.window.1 == 0 {
            self.composer.mark_all();
            return Ok(());
        }
        self.reserve(image_size(self.composer.window))?;
        let dirty = std::mem::take(&mut self.composer.dirty);
        for area in &dirty {
            self.composer.paint(self.memory.pixels(), *area);
        }
        for area in &dirty {
            self.put(*area)?;
        }
        if !dirty.is_empty() {
            // The server has read the memory when it answers. This also keeps the viewer
            // at the speed of the server.
            self.connection.sync()?;
        }
        self.events()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vmlab_hv_display::protocol::XRGB8888;

    fn rect(x: u32, y: u32, width: u32, height: u32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn surface(width: u32, height: u32, pixels: Vec<u8>) -> Surface {
        let file = std::fs::File::open("/dev/zero").unwrap();
        Surface {
            id: 1,
            width,
            height,
            fourcc: XRGB8888,
            stride: pixels.len() as u32 / height,
            modifier: 0,
            kind: SurfaceKind::Shm,
            buffers: vec![file],
            pixels,
            initialized: true,
        }
    }

    /// Draws what is open, and gives it.
    fn draw_all(composer: &mut Composer, to: &mut [u8]) -> Vec<Rect> {
        let dirty = std::mem::take(&mut composer.dirty);
        for area in &dirty {
            composer.paint(to, *area);
        }
        dirty
    }

    fn pixel(picture: &[u8], width: u32, x: u32, y: u32) -> [u8; 3] {
        let at = ((y * width + x) * 4) as usize;
        [picture[at], picture[at + 1], picture[at + 2]]
    }

    #[test]
    fn only_the_squares_that_changed_are_drawn() {
        let (width, height) = (300, 200);
        // Rows with a gap, as a guest may have them.
        let stride = width * 4 + 64;
        let mut guest = surface(width, height, vec![7; (stride * height) as usize]);
        let mut composer = Composer::default();
        composer.resize((width, height));
        composer.frame(&guest, &[rect(0, 0, width, height)]);
        let mut picture = vec![0; (width * height * 4) as usize];
        draw_all(&mut composer, &mut picture);
        assert!(picture.iter().all(|byte| *byte == 7));

        // The guest names all of it, and one pixel is another one.
        let at = (150 * stride + 130 * 4) as usize;
        guest.pixels[at..at + 4].fill(9);
        composer.frame(&guest, &[rect(0, 0, width, height)]);
        assert_eq!(
            draw_all(&mut composer, &mut picture),
            [rect(128, 128, 64, 64)]
        );
        assert_eq!(pixel(&picture, width, 130, 150), [9; 3]);
        assert_eq!(pixel(&picture, width, 131, 150), [7; 3]);

        composer.frame(&guest, &[rect(0, 0, width, height)]);
        assert!(draw_all(&mut composer, &mut picture).is_empty());

        // Neighbours are one area, and an area is not larger than what the guest named.
        guest.pixels.fill(3);
        composer.frame(&guest, &[rect(100, 10, 150, 20)]);
        assert_eq!(
            draw_all(&mut composer, &mut picture),
            [rect(100, 10, 150, 20)]
        );
        assert_eq!(pixel(&picture, width, 99, 15), [7; 3]);
        assert_eq!(pixel(&picture, width, 249, 29), [3; 3]);
    }

    #[test]
    fn a_guest_of_another_size_is_scaled_between_black_bars() {
        // Two pixels, black and white, in a window with twice their height.
        let guest = surface(2, 1, vec![0, 0, 0, 0, 255, 255, 255, 0]);
        let mut composer = Composer::default();
        composer.resize((8, 8));
        composer.frame(&guest, &[rect(0, 0, 2, 1)]);
        let mut picture = vec![99; 8 * 8 * 4];
        draw_all(&mut composer, &mut picture);
        for x in 0..8 {
            assert_eq!(pixel(&picture, 8, x, 1), [0; 3], "bar above");
            assert_eq!(pixel(&picture, 8, x, 6), [0; 3], "bar below");
        }
        let row: Vec<u8> = (0..8).map(|x| pixel(&picture, 8, x, 3)[0]).collect();
        assert_eq!((row[0], row[1], row[6], row[7]), (0, 0, 255, 255));
        assert!(row.is_sorted() && row[3] > 0 && row[4] < 255, "{row:?}");
    }

    #[test]
    fn each_part_of_a_scaled_picture_is_the_same_as_in_the_whole() {
        let pixels = |seed: u32| -> Vec<u8> {
            (0..100 * 80 * 4u32)
                .map(|at| (at.wrapping_mul(2_654_435_761 + seed * 2) >> 24) as u8)
                .collect()
        };
        for window in [(150, 150), (61, 47), (101, 81)] {
            let mut guest = surface(100, 80, pixels(0));
            let mut composer = Composer::default();
            composer.resize(window);
            composer.frame(&guest, &[rect(0, 0, 100, 80)]);
            let mut picture = vec![0; image_size(window)];
            draw_all(&mut composer, &mut picture);
            let new = pixels(5);
            for y in 20..70 {
                let at = y * 400 + 30 * 4..y * 400 + 90 * 4;
                guest.pixels[at.clone()].copy_from_slice(&new[at]);
            }
            composer.frame(&guest, &[rect(30, 20, 60, 50)]);
            draw_all(&mut composer, &mut picture);
            let mut again = vec![0; image_size(window)];
            composer.mark_all();
            draw_all(&mut composer, &mut again);
            assert!(picture == again, "{window:?}");
        }
    }

    #[test]
    fn a_cursor_that_moves_costs_its_own_area() {
        let guest = surface(200, 100, vec![50; 200 * 100 * 4]);
        let mut composer = Composer::default();
        composer.resize((200, 100));
        let mut picture = vec![0; 200 * 100 * 4];
        // Half white. It is shown as soon as there is a guest.
        let mut cursor = Cursor {
            width: 4,
            height: 4,
            hot_x: 1,
            hot_y: 1,
            argb: [128; 4 * 4 * 4].to_vec(),
            x: 0,
            y: 10,
            visible: true,
            generation: 1,
        };
        composer.cursor(&cursor);
        composer.frame(&guest, &[rect(0, 0, 200, 100)]);
        composer.cursor(&cursor);
        draw_all(&mut composer, &mut picture);
        // Its first column is beside the window.
        assert_eq!(pixel(&picture, 200, 0, 9), [128 + 25; 3]);
        assert_eq!(pixel(&picture, 200, 3, 9), [50; 3]);

        (cursor.x, cursor.y) = (61, 31);
        composer.cursor(&cursor);
        assert_eq!(
            draw_all(&mut composer, &mut picture),
            [rect(0, 9, 3, 4), rect(60, 30, 4, 4)]
        );
        assert_eq!(pixel(&picture, 200, 0, 9), [50; 3]);
        assert_eq!(pixel(&picture, 200, 63, 33), [128 + 25; 3]);
        composer.cursor(&cursor);
        assert!(composer.dirty.is_empty());

        // The guest changes below it.
        let guest = surface(200, 100, vec![80; 200 * 100 * 4]);
        composer.frame(&guest, &[rect(60, 30, 1, 1)]);
        composer.cursor(&cursor);
        draw_all(&mut composer, &mut picture);
        assert_eq!(pixel(&picture, 200, 60, 30), [128 + 40; 3]);

        cursor.visible = false;
        composer.cursor(&cursor);
        draw_all(&mut composer, &mut picture);
        assert_eq!(pixel(&picture, 200, 63, 33), [50; 3]);
    }

    #[test]
    fn the_menu_is_over_all_and_leaves_nothing() {
        let guest = surface(100, 100, vec![50; 100 * 100 * 4]);
        let mut composer = Composer::default();
        composer.resize((100, 100));
        composer.frame(&guest, &[rect(0, 0, 100, 100)]);
        let mut picture = vec![0; 100 * 100 * 4];
        draw_all(&mut composer, &mut picture);
        composer.set_overlay(Some(Picture {
            x: 95,
            y: 20,
            width: 10,
            height: 2,
            pixels: vec![255; 10 * 2 * 4],
        }));
        assert_eq!(draw_all(&mut composer, &mut picture), [rect(95, 20, 5, 2)]);
        assert_eq!(pixel(&picture, 100, 99, 21), [255; 3]);
        composer.set_overlay(None);
        draw_all(&mut composer, &mut picture);
        assert!(picture.iter().all(|byte| *byte == 50));
        composer.reset();
        draw_all(&mut composer, &mut picture);
        assert!(picture.iter().all(|byte| *byte == 0));
    }
}
