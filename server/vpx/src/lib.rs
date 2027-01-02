//! VP9 in 4:4:4 for an area of a console that changes all the time (V6 of
//! `docs/plans/server-mode/t2-console.md`). It is libvpx, which is built with this crate.
//!
//! The decoder reads what a server sent. It gets the size of the area from its caller,
//! who has checked it ([`is_possible`]), and takes no picture of another size (V12).

use std::io;
use std::ptr::NonNull;

mod color;

pub use color::{to_pixels, to_planes};

/// The longest side of a picture, and the most pixels that it can have: those of a screen
/// with 4096x2304.
pub const MAX_SIDE: u32 = 4096;
pub const MAX_PIXELS: u32 = 4096 * 2304;

/// If a picture can have this size.
pub fn is_possible(width: u32, height: u32) -> bool {
    let sides = 1..=MAX_SIDE;
    sides.contains(&width) && sides.contains(&height) && width * height <= MAX_PIXELS
}

mod sys {
    #[repr(C)]
    pub struct Encoder([u8; 0]);
    #[repr(C)]
    pub struct Decoder([u8; 0]);

    // `src/shim.c`
    unsafe extern "C" {
        pub fn vmlab_vpx_encoder_new(
            width: u32,
            height: u32,
            threads: u32,
            kilobits: u32,
        ) -> *mut Encoder;
        pub fn vmlab_vpx_encoder_free(encoder: *mut Encoder);
        pub fn vmlab_vpx_encode(
            encoder: *mut Encoder,
            y: *const u8,
            u: *const u8,
            v: *const u8,
            size: *mut usize,
        ) -> *const u8;
        pub fn vmlab_vpx_decoder_new(width: u32, height: u32, threads: u32) -> *mut Decoder;
        pub fn vmlab_vpx_decoder_free(decoder: *mut Decoder);
        pub fn vmlab_vpx_decode(
            decoder: *mut Decoder,
            data: *const u8,
            size: usize,
            planes: *mut [*const u8; 3],
            stride: *mut usize,
        ) -> i32;
    }
}

fn check(width: u32, height: u32) -> io::Result<()> {
    match is_possible(width, height) {
        true => Ok(()),
        false => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no possible size for a video",
        )),
    }
}

/// Packs pictures of one size. Each one needs all those before it.
pub struct Encoder {
    raw: NonNull<sys::Encoder>,
    width: usize,
    /// The three planes of the next picture, one after the other without a gap.
    planes: Vec<u8>,
}

// SAFETY: libvpx has no state outside of its context, and only `&mut self` reaches it.
unsafe impl Send for Encoder {}

impl Encoder {
    /// `kilobits` is how much a second with 60 pictures may have.
    pub fn new(width: u32, height: u32, threads: u32, kilobits: u32) -> io::Result<Self> {
        check(width, height)?;
        // SAFETY: it takes only numbers, and the size is a possible one.
        let raw = unsafe { sys::vmlab_vpx_encoder_new(width, height, threads, kilobits) };
        let raw = NonNull::new(raw).ok_or_else(|| io::Error::other("libvpx has no encoder"))?;
        let plane = width as usize * height as usize;
        Ok(Self {
            raw,
            width: width as usize,
            planes: vec![0; plane * 3],
        })
    }

    /// The planes of the next picture in pieces of this many rows, from the top.
    pub fn pieces(&mut self, rows: usize) -> impl Iterator<Item = [&mut [u8]; 3]> {
        let (first, rest) = self.planes.split_at_mut(self.planes.len() / 3);
        let (second, third) = rest.split_at_mut(first.len());
        let len = self.width * rows;
        let planes = first.chunks_mut(len).zip(second.chunks_mut(len));
        planes
            .zip(third.chunks_mut(len))
            .map(|((one, two), three)| [one, two, three])
    }

    /// Packs the picture that is in the planes.
    pub fn encode(&mut self) -> io::Result<&[u8]> {
        let plane = self.planes.len() / 3;
        let (planes, mut size) = (self.planes.as_ptr(), 0);
        // SAFETY: each plane has the size that the encoder was made with, and libvpx only
        // reads them during this call.
        let data = unsafe {
            sys::vmlab_vpx_encode(
                self.raw.as_ptr(),
                planes,
                planes.add(plane),
                planes.add(plane * 2),
                &mut size,
            )
        };
        if data.is_null() {
            return Err(io::Error::other("libvpx did not pack a picture"));
        }
        // SAFETY: libvpx keeps these bytes until the next call, which needs `&mut self`.
        Ok(unsafe { std::slice::from_raw_parts(data, size) })
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: it came from `vmlab_vpx_encoder_new`, and nobody has it after this.
        unsafe { sys::vmlab_vpx_encoder_free(self.raw.as_ptr()) }
    }
}

/// Unpacks pictures of one size.
pub struct Decoder {
    raw: NonNull<sys::Decoder>,
    width: usize,
    height: usize,
    /// After an error libvpx is not asked again.
    has_failed: bool,
}

// SAFETY: as for the encoder.
unsafe impl Send for Decoder {}

/// An unpacked picture.
#[derive(Clone, Copy)]
pub struct Planes<'a> {
    planes: [&'a [u8]; 3],
    stride: usize,
    width: usize,
}

impl<'a> Planes<'a> {
    /// The three planes of one row.
    pub fn row(&self, y: usize) -> [&'a [u8]; 3] {
        let start = y * self.stride;
        self.planes.map(|plane| &plane[start..start + self.width])
    }
}

impl Decoder {
    pub fn new(width: u32, height: u32, threads: u32) -> io::Result<Self> {
        check(width, height)?;
        // SAFETY: it takes only numbers, and the size is a possible one.
        let raw = unsafe { sys::vmlab_vpx_decoder_new(width, height, threads) };
        let raw = NonNull::new(raw).ok_or_else(|| io::Error::other("libvpx has no decoder"))?;
        Ok(Self {
            raw,
            width: width as usize,
            height: height as usize,
            has_failed: false,
        })
    }

    /// Unpacks the next picture. After an error this decoder takes no other one.
    pub fn decode(&mut self, data: &[u8]) -> io::Result<Planes<'_>> {
        let (mut planes, mut stride) = ([std::ptr::null(); 3], 0);
        // SAFETY: the data is a slice, and the other two are written by this call only.
        let is_good = !self.has_failed
            && unsafe {
                let raw = self.raw.as_ptr();
                sys::vmlab_vpx_decode(raw, data.as_ptr(), data.len(), &mut planes, &mut stride)
            } == 0;
        if !is_good {
            self.has_failed = true;
            let why = "a video that is damaged or has another size";
            return Err(io::Error::new(io::ErrorKind::InvalidData, why));
        }
        let len = stride * (self.height - 1) + self.width;
        // SAFETY: the picture has this width and height and this stride in each plane,
        // which `shim.c` has checked, and stays until the next call, which needs `&mut self`.
        let planes = planes.map(|plane| unsafe { std::slice::from_raw_parts(plane, len) });
        Ok(Planes {
            planes,
            stride,
            width: self.width,
        })
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: it came from `vmlab_vpx_decoder_new`, and nobody has it after this.
        unsafe { sys::vmlab_vpx_decoder_free(self.raw.as_ptr()) }
    }
}

#[cfg(test)]
mod tests;
