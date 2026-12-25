//! The boot framebuffer of the Apple M1 machine (phase asahi N23, card Z17):
//! the region of RAM that the boot stage names in the video record of the
//! boot arguments (B4), which m1n1 draws its logo and console into and
//! hands to Linux as a `simple-framebuffer` node with the format
//! `x8r8g8b8` (`dt_set_fb` of m1n1's `src/kboot.c`). This is its scan-out:
//! a frame source for the native frame protocol, as `raspi:RD7` is for the
//! framebuffer of the VideoCore. The geometry is fixed by the boot stage,
//! so the device has no registers and no state of its own: the pixels are
//! guest RAM, which each frame reads, and only the tiles that changed since
//! the frame before are damage.
//!
//! Card Z26 hands the display over to the DCP in place (I13): with the
//! DCP's scene beside it ([`BootFramebuffer::with_dcp`]), the frame is the
//! boot framebuffer until the first swap, and from it on the scene that
//! the swaps left, composed from the surfaces read through `disp0_dart`
//! (`iomfb/scanout.rs`), in the size of the DCP's mode. While the surfaces
//! are read, the swap that replaces them does not complete
//! (`iomfb/screen.rs`), and when one does not read, the last picture stays
//! (card #3178).
//!
//! Sources: W2, m1n1 v1.9.9 (MIT), `src/kboot.c` (`dt_set_fb`, the formats
//! of the depths) and `src/fb.c` (what it draws), read for facts; nothing
//! copied.

use vm_memory::{Bytes, GuestAddress};

use crate::GuestMemory;
use crate::apple::iomfb::scanout::{self, Fetched, Scene};
use crate::apple::iomfb::{DmaRead, Scanout};
use crate::display::{Frame, Mode, PixelFormat};

/// The damage tile of the scan-out.
const TILE: (u32, u32) = (16, 16);

/// Where the framebuffer is and its geometry, as the video record has it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Geometry {
    pub base: u64,
    pub width: u32,
    pub height: u32,
    /// Bytes from one row to the next.
    pub stride: u32,
}

/// The scan-out of the boot framebuffer, 32 bits a pixel: blue, green,
/// red and an unused byte, which is the frame protocol's XRGB8888.
pub struct BootFramebuffer {
    memory: GuestMemory,
    geometry: Geometry,
    cached: Option<Frame>,
    /// A framebuffer outside RAM is logged once.
    warned: bool,
    /// The DCP's scene and the reader of `disp0_dart` (card Z26).
    dcp: Option<(Scanout, DmaRead)>,
    /// What the composition last warned of, logged once.
    composed_warning: Option<String>,
}

impl BootFramebuffer {
    pub fn new(memory: GuestMemory, geometry: Geometry) -> Self {
        Self {
            memory,
            geometry,
            cached: None,
            warned: false,
            dcp: None,
            composed_warning: None,
        }
    }

    /// The display of the DCP (card Z26): the boot framebuffer until the
    /// first swap, then `scanout`'s scene with its surfaces read through
    /// `read`.
    pub fn with_dcp(mut self, scanout: Scanout, read: DmaRead) -> Self {
        self.dcp = Some((scanout, read));
        self
    }

    fn scene(&self) -> Option<Scene> {
        self.dcp
            .as_ref()
            .and_then(|(scanout, _)| scanout.lock().clone())
    }

    pub fn geometry(&self) -> Geometry {
        self.geometry
    }

    /// The surface: 0 for the boot framebuffer, whose geometry is the
    /// boot stage's, and one for each size of the DCP's scene.
    pub fn generation(&self) -> u64 {
        self.scene().map_or(0, |scene| {
            (1 << 63) | (u64::from(scene.width) << 32) | u64::from(scene.height)
        })
    }

    /// The visible part as XRGB8888, with the tiles that changed since the
    /// last frame as its damage. A framebuffer that RAM does not hold
    /// shows black.
    pub fn frame(&mut self) -> Frame {
        let fetched = self.dcp.as_ref().and_then(|(scanout, read)| {
            let reading = scanout.read()?;
            let fetched = scanout::fetch(&reading.scene, read);
            Some((reading.scene.clone(), fetched))
        });
        if let Some((scene, fetched)) = fetched {
            return self.composed(&scene, &fetched);
        }
        let Geometry {
            base,
            width,
            height,
            stride,
        } = self.geometry;
        let mode = Mode {
            width,
            height,
            stride: width * 4,
            format: PixelFormat::Xrgb8888,
        };
        let row = width as usize * 4;
        let mut pixels = vec![0u8; row * height as usize];
        if stride as usize == row {
            if let Err(error) = self.memory.read_slice(&mut pixels, GuestAddress(base)) {
                self.warn(&error);
                pixels.fill(0);
            }
        } else {
            for (y, out) in pixels.chunks_mut(row).enumerate() {
                let at = base + y as u64 * u64::from(stride);
                if let Err(error) = self.memory.read_slice(out, GuestAddress(at)) {
                    self.warn(&error);
                    out.fill(0);
                }
            }
        }
        let frame = Frame::compare(mode, pixels, self.cached.as_ref(), TILE);
        self.cached = Some(frame.clone());
        frame
    }

    /// The DCP's scene as XRGB8888, with the tiles that changed as damage.
    /// With a surface that did not read, the last picture of that size
    /// stays (card #3178).
    fn composed(&mut self, scene: &Scene, fetched: &Fetched) -> Frame {
        let mut warning = None;
        let pixels = scanout::paint(scene, fetched, &mut |w| {
            warning.get_or_insert(w);
        });
        if warning.is_some() && warning != self.composed_warning {
            log::warn!("apple DCP display: {}", warning.as_deref().unwrap());
        }
        self.composed_warning = warning;
        let mode = Mode {
            width: scene.width,
            height: scene.height,
            stride: scene.width * 4,
            format: PixelFormat::Xrgb8888,
        };
        let last = self.cached.as_ref().filter(|last| last.mode == mode);
        let pixels = match last {
            Some(last) if fetched.missing() => last.pixels.clone(),
            _ => pixels,
        };
        let frame = Frame::compare(mode, pixels, self.cached.as_ref(), TILE);
        self.cached = Some(frame.clone());
        frame
    }

    fn warn(&mut self, error: &impl std::fmt::Display) {
        if !self.warned {
            self.warned = true;
            log::warn!(
                "apple boot framebuffer at {:#x} is not in RAM: {error}",
                self.geometry.base
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RAM: u64 = 0x8_0000_0000;

    fn framebuffer(stride: u32) -> BootFramebuffer {
        let memory = GuestMemory::from_ranges(&[(GuestAddress(RAM), 0x40_0000)]).unwrap();
        BootFramebuffer::new(
            memory,
            Geometry {
                base: RAM + 0x10_0000,
                width: 64,
                height: 32,
                stride,
            },
        )
    }

    #[test]
    fn the_pixels_are_ram_and_only_changed_tiles_are_damage() {
        let mut fb = framebuffer(64 * 4);
        let first = fb.frame();
        assert_eq!((first.mode.width, first.mode.height), (64, 32));
        assert_eq!(first.mode.format, PixelFormat::Xrgb8888);
        assert_eq!(first.damage.len(), 1, "the first frame is all damage");
        assert!(fb.frame().damage.is_empty());
        // One pixel at (40, 20), as m1n1 writes it: blue, green, red, X.
        let at = RAM + 0x10_0000 + 20 * 256 + 40 * 4;
        fb.memory
            .write_slice(&[0x11, 0x22, 0x33, 0], GuestAddress(at))
            .unwrap();
        let frame = fb.frame();
        assert_eq!(frame.damage.len(), 1);
        assert_eq!(
            (frame.damage[0].x, frame.damage[0].y, frame.damage[0].width),
            (32, 16, 16)
        );
        let i = (20 * 64 + 40) * 4;
        assert_eq!(&frame.pixels[i..i + 4], &[0x11, 0x22, 0x33, 0]);
    }

    #[test]
    fn a_stride_wider_than_a_row_is_skipped_and_a_buffer_outside_ram_is_black() {
        let mut fb = framebuffer(80 * 4);
        let at = RAM + 0x10_0000 + 3 * 320 + 2 * 4;
        fb.memory
            .write_slice(&[1, 2, 3, 0], GuestAddress(at))
            .unwrap();
        let frame = fb.frame();
        let i = (3 * 64 + 2) * 4;
        assert_eq!(&frame.pixels[i..i + 4], &[1, 2, 3, 0]);
        let mut outside = BootFramebuffer::new(
            fb.memory.clone(),
            Geometry {
                base: RAM + 0x3f_f000,
                width: 64,
                height: 32,
                stride: 256,
            },
        );
        assert!(outside.frame().pixels.iter().all(|&b| b == 0));
    }
}
