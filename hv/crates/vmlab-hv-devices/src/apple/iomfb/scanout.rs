//! The DCP's frame (phase asahi, card Z26, I6 step 5, I7 and I13 of
//! `DESIGN.md`): the swap request of 13.5 as the model reads it, the
//! scene it leaves on the display (a background colour and up to four
//! surfaces), and the composition of that scene into one XRGB8888 frame,
//! the surfaces read through `disp0_dart`.
//!
//! Sources: W5 at `asahi-7.3.4-2`, `drivers/gpu/drm/apple/iomfb_template.h`
//! (the layouts of `dcp_swap`, `dcp_surface` with its padding of 13.2 and
//! later, `dcp_swap_submit_req` with its second array of five surfaces,
//! `dcp_swap_start_req` and `_resp`, `dc_swap_complete_resp`),
//! `iomfb_plane.h` (`dcp_rect`, `dcp_surface`, `dcp_plane_info`,
//! `dcp_compression_info`, the DCP fourccs), `iomfb.h`
//! (`IOMFB_SET_BACKGROUND`), `iomfb_template.c` (`iomfb_flush`: which
//! surfaces a swap names, the mask, the background and `clear`) and
//! `plane.c` (`drm_format_to_dcp`, `drm_to_dcp_rect`, the premultiplied
//! bottom plane of the formats without alpha). Read for facts under D3,
//! nothing copied. The offsets below are computed from those layouts,
//! which are packed.
//!
//! The model shows a surface as a display pipe would: the source
//! rectangle of the surface scaled to the destination rectangle with the
//! nearest pixel, over the background and the surfaces below it, with the
//! surface's alpha, premultiplied or not as the request says. Formats
//! other than the three of a desktop without a GPU (I7) show nothing, with
//! one warning.
//!
//! A surface whose first plane names a tiled address format, the GPU's
//! tiled layout (3) or the interchange layout (5) of `dcp_addr_fmt` in
//! `iomfb_plane.h`, is read in the GPU-tiled layout of the GPU model, the
//! layout that model writes the window server's render targets of layout
//! 3 (`Interchange`) in (card #2892, GPU YC6, stop G22, the operator's
//! Q3 = O1, mark TR): the GPU model and this model agree on a layout of
//! their own, which holds only while nothing else reads those bytes. The
//! surface's metadata is not read: the GPU model marks every tile
//! uncompressed. The plane's layout fields (`dcp_plane_info`, after the
//! 8-byte `comp_types` of each of three planes and `has_comp`) are from
//! the same header; the twiddled format (2) shows nothing, with one
//! warning.

use std::sync::Arc;

use crate::apple::agx::miptree::{Element, Miptree, Shape, Tiling, interchange};
use crate::apple::agx::queue::JOB_DEADLINE_NS;
use crate::apple::agx::texture::PLANE_TILE;
use crate::apple::agx::xr;
use crate::apple::iomfb::DmaRead;

/// The surfaces of one swap (`SWAP_SURFACES`).
pub const SURFACES: usize = 4;

/// The size of `dcp_swap_start_req` and of `dcp_swap_start_resp` of 13.5.
pub const START_SIZE: usize = 24;

/// Where one version of the interface has what the model reads and writes
/// (card #3267). A surface itself has one layout in every version.
#[derive(Clone, Copy, Debug)]
pub struct Layout {
    /// The size of `dcp_swap_submit_req`.
    pub submit: usize,
    // `dcp_swap`, at the start of the request.
    pub swap_id: usize,
    pub src_rect: usize,
    pub dst_rect: usize,
    pub swap_enabled: usize,
    /// `None` where no boot has shown it yet: the colour is then 0.
    pub bg_color: Option<usize>,
    /// How a request says that the GPU still draws a surface of its swap.
    pub fence: Fence,
    /// The surfaces, `SURF_SIZE` bytes each.
    pub surf: usize,
    pub surf_iova: usize,
    /// `None` where no boot has shown it yet: a swap then clears nothing.
    pub clear: Option<usize>,
    pub surf_null: usize,
    /// Where `dcp_swap_start_resp` has its `ret`: what is before it goes back
    /// as it came, but for the swap ID.
    pub start_ret: usize,
    /// How long the name of a client is, which the calls that end one carry in
    /// and out, with their return after it.
    pub client: usize,
    /// The size of what the callback of a completed swap carries.
    pub complete: usize,
}

/// What of a request says that the swap waits for its fence ([`waits`]).
#[derive(Clone, Copy, Debug)]
pub enum Fence {
    /// The places of the first of the request's times and of the time of its
    /// fence.
    Times([usize; 2]),
    /// The place of a mask with the bit of each surface that is drawn.
    Drawn(usize),
}

/// The layout of 13.5: `dcp_swap` with its times, the surfaces each with 47
/// bytes of padding, and the second array of five.
pub const L13_5: Layout = Layout {
    submit: 0x1884,
    swap_id: 0x50,
    src_rect: 0x64,
    dst_rect: 0xc4,
    swap_enabled: 0x104,
    bg_color: Some(0x10c),
    fence: Fence::Times([SWAP_TIME, SWAP_FENCE_TIME]),
    surf: 0x468,
    surf_iova: 0xd18,
    clear: Some(0x186e),
    surf_null: 0x1877,
    start_ret: 20,
    client: 16,
    complete: COMPLETE_SIZE,
};

/// The layout of 27.3.1 (card #3267), as the first swap of a guest has it
/// (mark TR). The bool and the times of a completed swap stay at the places of
/// 13.5 (mark D): no boot has shown whether this driver reads them there.
pub const L27_3_1: Layout = Layout {
    submit: 0x1e80,
    swap_id: 0xd8,
    src_rect: 0xec,
    dst_rect: 0x14c,
    swap_enabled: 0x18c,
    bg_color: None,
    fence: Fence::Drawn(SWAP_DRAWN),
    surf: 0x830,
    surf_iova: 0x10e0,
    clear: None,
    surf_null: 0x1e73,
    start_ret: 4,
    client: 8,
    complete: 0x730,
};
/// The size of the input of `D589`, `dc_swap_complete_resp` of 13.5.
pub const COMPLETE_SIZE: usize = 0x6d7;
/// Where the input of `D589` has its bool, after the swap ID (`unkbool`
/// of Linux's `dc_swap_complete_resp`, `unkBool` of m1n1's `fw/dcp/ipc.py`).
/// The model sets it (phase macos-m1, card #2821, stop D16): with 0 the
/// 13.5 kernel takes the page entries of the swap's surfaces out of
/// `dart-disp0` two seconds after the callback, while the display still
/// shows them, and with 1 it leaves them mapped (found by tries, mark TR).
/// Linux reads no field of the record but the swap ID.
pub const COMPLETE_SHOWN: usize = 4;
/// Where the input of `D589` has times of the AP's system counter, 64 bits
/// each (the trace of a real DCP, card #2997): one of up to a frame before
/// the callback, and two equal ones of the callback. No open text names
/// them. The model gives the refresh before the one that completes the swap
/// and the one that does (mark D).
pub const COMPLETE_FRAME: usize = 0x27;
pub const COMPLETE_TIMES: [usize; 2] = [0x37, 0x3f];

/// The input of the `D589` of swap `id` at `now` nanoseconds of a machine
/// whose frames take `frame` of them, the times in ticks of 24 MHz.
pub fn completion(layout: &Layout, id: u32, now: u64, frame: u64) -> Vec<u8> {
    let mut input = vec![0; layout.complete];
    input[..4].copy_from_slice(&id.to_le_bytes());
    input[COMPLETE_SHOWN] = 1;
    let ticks = |ns: u64| ((u128::from(ns) * 24 / 1000) as u64).to_le_bytes();
    input[COMPLETE_FRAME..][..8].copy_from_slice(&ticks(now.saturating_sub(frame)));
    for at in COMPLETE_TIMES {
        input[at..][..8].copy_from_slice(&ticks(now));
    }
    input
}

/// The first of the request's times, `ts1` in Linux, whose driver leaves it 0,
/// and the time at which the fence of the swap's surfaces was done, one of
/// `unk_10`, which no open text names. The 13.5 driver fills in the first of
/// each swap that has a fence, and leaves the second 0 while the GPU still
/// draws. Mark TR: of 12475 swaps of a 13.5 desktop (three traces, with and
/// without vsync) it is 0 in the 5702 that `A460` named later, and in no
/// other (card #3182).
pub const SWAP_TIME: usize = 0;
pub const SWAP_FENCE_TIME: usize = 0x30;

/// The word of a 27.3.1 request behind its mask of the surfaces that the swap
/// sets (`swap_completed` of Linux, whose driver sets it to that mask): the
/// surfaces that are drawn. Mark TR (card #3546): of 3745 swaps of a boot to
/// the setup screen, a surface that the swap sets was missing here in the 74
/// that `A520` named later, in the last one that the GPU did not finish, and
/// in no other. The two times of 13.5 are in the request too, but 5 of the 74
/// have a time of a fence: they also set the pointer, which was drawn.
pub const SWAP_DRAWN: usize = 0x190;

/// Whether the swap of `request` waits for its fence: an `A460` names it
/// when the GPU has drawn its surfaces, or an `A520` of 27.3.1.
pub fn waits(layout: &Layout, request: &[u8]) -> bool {
    let set = |at: usize| request[at..at + 8].iter().any(|byte| *byte != 0);
    match layout.fence {
        Fence::Times([swap, fence]) => set(swap) && !set(fence),
        Fence::Drawn(drawn) => {
            let surfaces = u32_at(request, layout.swap_enabled) & ((1 << SURFACES) - 1);
            surfaces & !u32_at(request, drawn) != 0
        }
    }
}

/// The surfaces of a waiting `request` that the GPU still draws: those that
/// the swap sets and that the request does not name as drawn. The times of 13.5
/// say it of the whole swap.
pub fn undrawn(layout: &Layout, request: &[u8]) -> u32 {
    let set = u32_at(request, layout.swap_enabled) & ((1 << SURFACES) - 1);
    match layout.fence {
        Fence::Times(_) => set,
        Fence::Drawn(drawn) => set & !u32_at(request, drawn),
    }
}

/// The longest that a swap waits for its fence while the GPU finishes no job
/// (card #3573): the time that the GPU gives a job ([`JOB_DEADLINE_NS`]). The
/// swap can stand behind a row of jobs, so each one that ends begins this time
/// again. A guest that forgets the call comes here (mark D).
pub const FENCE_LIMIT_NS: u64 = JOB_DEADLINE_NS;
/// The longest that a swap waits in all, from the first tick that sees it,
/// however many jobs end meanwhile: a guest that goes on with small jobs holds
/// the display no longer, nor does a fence that is lost while others draw. Mark
/// D: three jobs at their deadline, and a quarter of the 120 s after which
/// macOS ends itself when its window server is silent.
pub const FENCE_TOTAL_NS: u64 = 3 * JOB_DEADLINE_NS;
// A surface, `dcp_surface` and 47 bytes of padding.
const SURF_SIZE: usize = 0x22c;
const SURF_PREMULTIPLIED: usize = 2;
const SURF_FORMAT: usize = 0xb;
const SURF_STRIDE: usize = 0x15;
const SURF_WIDTH: usize = 0x21;
const SURF_HEIGHT: usize = 0x25;
// The first `dcp_plane_info`, its `address_fmt`, and `has_planes` after
// the three planes of 0x50 bytes.
const SURF_PLANE0: usize = 0x59;
const PLANE_ADDRESS_FORMAT: usize = 0x29;
const PLANE_BASE: usize = 8;
const PLANE_SIZE: usize = 0x50;
const SURF_HAS_PLANES: usize = 0x149;

/// The address formats of a plane (`dcp_addr_fmt`).
pub const ADDRESS_LINEAR: u8 = 0;
pub const ADDRESS_GPU_TWIDDLED: u8 = 2;
pub const ADDRESS_GPU_TILED: u8 = 3;
pub const ADDRESS_INTERCHANGE: u8 = 5;

/// The bit of the mask that sets the background colour.
pub const SET_BACKGROUND: u32 = 1 << 31;

/// A DCP fourcc: its four characters, the first in the low byte.
pub const fn fourcc(code: &[u8; 4]) -> u32 {
    u32::from_le_bytes(*code)
}

/// The DCP's formats of a desktop without a GPU (I7): `XRGB8888` and
/// `ARGB8888` of DRM are bytes blue, green, red, alpha.
pub const FORMAT_BGRA: u32 = fourcc(b"ARGB");
/// `XBGR8888` and `ABGR8888`: red, green, blue, alpha.
pub const FORMAT_RGBA: u32 = fourcc(b"ABGR");
/// `XRGB2101010` and `ARGB2101010`: a 32-bit word of blue in bits 0 to
/// 9, green, red, and alpha in bits 30 and 31.
pub const FORMAT_L10R: u32 = fourcc(b"r01l");
/// `b3a8` (stop G162, card #2973): a plane of 32-bit words of ten bits of
/// blue, green and red in an extended range (`agx::xr`), and one of an
/// 8-bit alpha. The window server of 13.5 draws and shows it.
pub const FORMAT_PLANES: u32 = fourcc(b"8a3b");
/// `&b38`, the same two planes compressed (`30RGBLE_8A_BiPlanar` and its
/// `Lossless_` variant in the public lists of Core Video's codes). This is
/// the one that the window server's swaps name.
pub const FORMAT_PLANES_LOSSLESS: u32 = fourcc(b"83b&");

/// Whether `format` is one of the two of two planes.
pub fn is_planar(format: u32) -> bool {
    matches!(format, FORMAT_PLANES | FORMAT_PLANES_LOSSLESS)
}

/// A rectangle: a corner and a size, as `dcp_rect`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// One surface on the display.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Layer {
    /// Its first pixel, a bus address of `disp0_dart`.
    pub iova: u64,
    pub format: u32,
    pub stride: u32,
    pub width: u32,
    pub height: u32,
    pub src: Rect,
    pub dst: Rect,
    pub premultiplied: bool,
    /// The address format of the first plane ([`ADDRESS_LINEAR`] and the
    /// others), linear when the request names no planes.
    #[serde(default)]
    pub address_format: u8,
    /// Where the second plane starts, from `iova` ([`FORMAT_PLANES`]).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub second_plane: u32,
}

fn is_zero(value: &u32) -> bool {
    *value == 0
}

/// What the display shows after the swaps so far.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Scene {
    /// The active size of the mode.
    pub width: u32,
    pub height: u32,
    /// `0xAARRGGBB`.
    pub background: u32,
    pub layers: [Option<Layer>; SURFACES],
    /// The colour matrix of the last `A422` (card Z30), applied to the
    /// blended frame. Only the copy on the display has it: the scene of
    /// the swaps keeps `None`, and IOMFB's state keeps the matrix.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub matrix: Option<Matrix>,
    /// What the display shows in place of a surface that is not finished
    /// (card #3573). A snapshot does not keep it: the surface itself is shown
    /// after a restore.
    #[serde(skip)]
    pub kept: [Option<Kept>; SURFACES],
}

/// The last finished picture of a surface, in the host's memory: the guest has
/// the surface back that it was in.
#[derive(Clone)]
pub struct Kept {
    /// The swap whose surface is not finished.
    pub swap: u32,
    layer: Layer,
    bytes: Arc<Bytes>,
}

impl std::fmt::Debug for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Kept(for swap {}, {:?})", self.swap, self.layer)
    }
}

impl PartialEq for Kept {
    fn eq(&self, other: &Self) -> bool {
        self.swap == other.swap && Arc::ptr_eq(&self.bytes, &other.bytes)
    }
}

impl Eq for Kept {}

/// A colour matrix as `iomfb_set_matrix_req` carries it (card Z30, I7):
/// nine coefficients in rows, each S31.32 in sign and magnitude, DRM's
/// `drm_color_ctm` that the driver copies in. The output's red is the
/// first row times the input's red, green and blue.
pub type Matrix = [u64; 9];

/// The size of `iomfb_set_matrix_req`.
pub const SET_MATRIX_SIZE: usize = 80;

/// The identity matrix, which the driver sends without a CTM.
pub const IDENTITY: Matrix = [1 << 32, 0, 0, 0, 1 << 32, 0, 0, 0, 1 << 32];

/// The matrix of an `iomfb_set_matrix_req`: its location, and its nine
/// coefficients unless `matrix_null` is set. `None` when the input is not
/// that size.
pub fn parse_matrix(input: &[u8]) -> Option<(u32, Option<Matrix>)> {
    if input.len() != SET_MATRIX_SIZE {
        return None;
    }
    let matrix = std::array::from_fn(|n| u64_at(input, 4 + n * 8));
    Some((u32_at(input, 0), (input[76] == 0).then_some(matrix)))
}

/// `iomfb_set_matrix_req` for `matrix` at `location`, as the driver writes
/// it: for the tests.
pub fn encode_matrix(location: u32, matrix: Option<&Matrix>) -> Vec<u8> {
    let mut out = vec![0; SET_MATRIX_SIZE];
    out[..4].copy_from_slice(&location.to_le_bytes());
    match matrix {
        Some(matrix) => {
            for (n, value) in matrix.iter().enumerate() {
                out[4 + n * 8..12 + n * 8].copy_from_slice(&value.to_le_bytes());
            }
        }
        None => out[76] = 1,
    }
    out
}

/// A coefficient in units of 1/65536: the sign bit and the magnitude's
/// 16 bits of fraction and 31 of integer, saturated.
fn coefficient(value: u64) -> i64 {
    let magnitude = ((value & !(1 << 63)) >> 16).min(i64::MAX as u64 >> 8) as i64;
    if value >> 63 != 0 {
        -magnitude
    } else {
        magnitude
    }
}

/// `pixels` (XRGB8888) through `matrix`, each channel clamped to 0..=255.
pub fn apply_matrix(matrix: &Matrix, pixels: &mut [u8]) {
    if *matrix == IDENTITY {
        return;
    }
    let m = matrix.map(coefficient);
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let input = [
            i64::from(pixel[2]),
            i64::from(pixel[1]),
            i64::from(pixel[0]),
        ];
        let out = |row: usize| {
            let sum = m[row * 3] * input[0] + m[row * 3 + 1] * input[1] + m[row * 3 + 2] * input[2];
            ((sum + 0x8000) >> 16).clamp(0, 255) as u8
        };
        let (r, g, b) = (out(0), out(1), out(2));
        pixel[0] = b;
        pixel[1] = g;
        pixel[2] = r;
    }
}

/// A swap request as the model reads it.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Swap {
    pub id: u32,
    /// Which surfaces the swap sets (bits 0 to 3) and whether it sets the
    /// background ([`SET_BACKGROUND`]).
    pub mask: u32,
    pub background: u32,
    /// Each surface that the swap names, `None` where its pointer is null.
    pub layers: [Option<Layer>; SURFACES],
    /// Every surface goes.
    pub clear: bool,
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap())
}

fn rect_at(bytes: &[u8], at: usize) -> Rect {
    Rect {
        x: u32_at(bytes, at),
        y: u32_at(bytes, at + 4),
        w: u32_at(bytes, at + 8),
        h: u32_at(bytes, at + 12),
    }
}

impl Swap {
    /// The swap of a `dcp_swap_submit_req` of `layout`, `None` when the
    /// input is not that size.
    pub fn parse(layout: &Layout, input: &[u8]) -> Option<Self> {
        if input.len() != layout.submit {
            return None;
        }
        let layers = std::array::from_fn(|l| {
            if input[layout.surf_null + l] != 0 {
                return None;
            }
            let surface = layout.surf + l * SURF_SIZE;
            Some(Layer {
                iova: u64_at(input, layout.surf_iova + l * 8),
                format: u32_at(input, surface + SURF_FORMAT),
                stride: u32_at(input, surface + SURF_STRIDE),
                width: u32_at(input, surface + SURF_WIDTH),
                height: u32_at(input, surface + SURF_HEIGHT),
                src: rect_at(input, layout.src_rect + l * 16),
                dst: rect_at(input, layout.dst_rect + l * 16),
                premultiplied: input[surface + SURF_PREMULTIPLIED] != 0,
                address_format: if u64_at(input, surface + SURF_HAS_PLANES) != 0 {
                    input[surface + SURF_PLANE0 + PLANE_ADDRESS_FORMAT]
                } else {
                    ADDRESS_LINEAR
                },
                second_plane: if is_planar(u32_at(input, surface + SURF_FORMAT)) {
                    u32_at(input, surface + SURF_PLANE0 + PLANE_SIZE + PLANE_BASE)
                } else {
                    0
                },
            })
        });
        Some(Self {
            id: u32_at(input, layout.swap_id),
            mask: u32_at(input, layout.swap_enabled),
            background: layout.bg_color.map_or(0, |at| u32_at(input, at)),
            layers,
            clear: layout.clear.is_some_and(|at| u32_at(input, at) != 0),
        })
    }

    /// The request of this swap, as the driver writes it: for the tests
    /// of the model, and of the driver's side.
    pub fn encode(&self, layout: &Layout) -> Vec<u8> {
        let mut out = vec![0; layout.submit];
        let put = |out: &mut [u8], at: usize, value: u32| {
            out[at..at + 4].copy_from_slice(&value.to_le_bytes());
        };
        put(&mut out, layout.swap_id, self.id);
        put(&mut out, layout.swap_enabled, self.mask);
        // `swap_completed` is set with `swap_enabled`.
        put(&mut out, layout.swap_enabled + 4, self.mask);
        if let Some(at) = layout.bg_color {
            put(&mut out, at, self.background);
        }
        if let Some(at) = layout.clear {
            put(&mut out, at, u32::from(self.clear));
        }
        for (l, layer) in self.layers.iter().enumerate() {
            let Some(layer) = layer else {
                out[layout.surf_null + l] = 1;
                continue;
            };
            let surface = layout.surf + l * SURF_SIZE;
            out[surface + SURF_PREMULTIPLIED] = u8::from(layer.premultiplied);
            put(&mut out, surface + SURF_FORMAT, layer.format);
            put(&mut out, surface + SURF_STRIDE, layer.stride);
            put(&mut out, surface + SURF_WIDTH, layer.width);
            put(&mut out, surface + SURF_HEIGHT, layer.height);
            if layer.address_format != ADDRESS_LINEAR {
                out[surface + SURF_HAS_PLANES] = 1;
                out[surface + SURF_PLANE0 + PLANE_ADDRESS_FORMAT] = layer.address_format;
            }
            if is_planar(layer.format) {
                let base = surface + SURF_PLANE0 + PLANE_SIZE + PLANE_BASE;
                put(&mut out, base, layer.second_plane);
            }
            out[layout.surf_iova + l * 8..layout.surf_iova + l * 8 + 8]
                .copy_from_slice(&layer.iova.to_le_bytes());
            for (base, rect) in [(layout.src_rect, layer.src), (layout.dst_rect, layer.dst)] {
                let at = base + l * 16;
                for (n, value) in [rect.x, rect.y, rect.w, rect.h].into_iter().enumerate() {
                    put(&mut out, at + n * 4, value);
                }
            }
        }
        out
    }
}

impl Scene {
    /// The scene of a mode of `width` by `height` before any swap: black.
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            background: 0xff00_0000,
            layers: [None; SURFACES],
            matrix: None,
            kept: Default::default(),
        }
    }

    /// The scene after `swap`: each surface of its mask set or taken off,
    /// the background when its bit is set, every surface off with `clear`.
    pub fn apply(&mut self, swap: &Swap) {
        if swap.clear {
            self.layers = [None; SURFACES];
            self.kept = Default::default();
        }
        for (l, layer) in swap.layers.iter().enumerate() {
            if swap.mask & (1 << l) != 0 {
                self.layers[l] = *layer;
                self.kept[l] = None;
            }
        }
        if swap.mask & SET_BACKGROUND != 0 {
            self.background = swap.background;
        }
    }

    /// The scene after `swap`, whose surfaces in `undrawn` are not finished:
    /// what is on the display there stays, read through `read` now, while the
    /// guest still leaves it alone. Where nothing was, or it does not read,
    /// the unfinished surface is shown.
    pub fn apply_unfinished(&mut self, swap: &Swap, undrawn: u32, read: &DmaRead) {
        let kept: [Option<Kept>; SURFACES] = std::array::from_fn(|l| {
            if undrawn & (1 << l) == 0 || swap.layers[l].is_none() {
                return None;
            }
            if let Some(before) = &self.kept[l] {
                return Some(Kept {
                    swap: swap.id,
                    ..before.clone()
                });
            }
            let layer = self.layers[l]?;
            let bytes = fetch_layer(&layer, self.height as usize, read).ok()??;
            Some(Kept {
                swap: swap.id,
                layer,
                bytes: Arc::new(bytes),
            })
        });
        self.apply(swap);
        for (now, kept) in self.kept.iter_mut().zip(kept) {
            if kept.is_some() {
                *now = kept;
            }
        }
    }

    /// The surfaces of `swap` are finished after all: `true` when the display
    /// kept a picture in place of one.
    pub fn finish(&mut self, swap: u32) -> bool {
        let mut any = false;
        for kept in &mut self.kept {
            any |= kept.take_if(|kept| kept.swap == swap).is_some();
        }
        any
    }
}

/// The bytes of one pixel of `format`, as red, green, blue and alpha of
/// 8 bits; `None` for a format the model does not show.
fn rgba(format: u32, pixel: [u8; 4]) -> Option<[u8; 4]> {
    match format {
        FORMAT_BGRA => Some([pixel[2], pixel[1], pixel[0], pixel[3]]),
        FORMAT_RGBA => Some(pixel),
        FORMAT_L10R => {
            let word = u32::from_le_bytes(pixel);
            let channel = |shift: u32| (((word >> shift) & 0x3ff) >> 2) as u8;
            Some([
                channel(20),
                channel(10),
                channel(0),
                ((word >> 30) * 0x55) as u8,
            ])
        }
        _ => None,
    }
}

fn blend(dst: u8, src: u8, alpha: u8, premultiplied: bool) -> u8 {
    let (dst, src, alpha) = (u32::from(dst), u32::from(src), u32::from(alpha));
    let under = dst * (255 - alpha) / 255;
    if premultiplied {
        (src + under).min(255) as u8
    } else {
        ((src * alpha) / 255 + under).min(255) as u8
    }
}

/// Why a surface shows nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Unshown {
    /// The model does not show such a surface.
    Kind(String),
    /// Its bytes do not read: the guest maps no page there.
    Missing(String),
}

/// The bytes of one surface as the guest has them.
enum Bytes {
    /// The rows that the frame shows, each `src.w` pixels from `src.x` on,
    /// in the order of the frame.
    Rows(Vec<u8>),
    /// A surface in the tiled layout of the GPU model, whole.
    Tiled(Miptree, Vec<u8>),
    /// The two planes of [`FORMAT_PLANES`], whole.
    Planes { colour: Vec<u8>, alpha: Vec<u8> },
}

/// The surfaces of a scene as they were read, before the composition.
pub struct Fetched {
    surfaces: [Option<Result<Arc<Bytes>, Unshown>>; SURFACES],
}

impl Fetched {
    /// Whether a surface did not read.
    pub fn missing(&self) -> bool {
        self.surfaces
            .iter()
            .any(|surface| matches!(surface, Some(Err(Unshown::Missing(_)))))
    }
}

/// The part of a layer's source that lies within its surface.
fn source(layer: &Layer) -> (u32, u32) {
    (
        layer.src.w.min(layer.width.saturating_sub(layer.src.x)),
        layer.src.h.min(layer.height.saturating_sub(layer.src.y)),
    )
}

/// The rows of a mode of `height` that `layer` covers.
fn covered(layer: &Layer, height: usize) -> std::ops::Range<usize> {
    let end = u64::from(layer.dst.y) + u64::from(layer.dst.h);
    layer.dst.y as usize..end.min(height as u64) as usize
}

/// The row of the surface that row `y` of the frame shows.
fn source_row(layer: &Layer, src_h: u32, y: usize) -> u64 {
    u64::from(layer.src.y)
        + (y as u64 - u64::from(layer.dst.y)) * u64::from(src_h) / u64::from(layer.dst.h)
}

/// The surfaces of `scene`, read through `read` and not yet composed. This
/// is all that the display takes from the guest's memory, and it is short,
/// so that the guest gets its surfaces back soon (card #3178).
pub fn fetch(scene: &Scene, read: &DmaRead) -> Fetched {
    Fetched {
        surfaces: std::array::from_fn(|l| {
            if let Some(kept) = &scene.kept[l] {
                return Some(Ok(kept.bytes.clone()));
            }
            let layer = scene.layers[l].as_ref()?;
            let bytes = fetch_layer(layer, scene.height as usize, read).transpose()?;
            Some(bytes.map(Arc::new))
        }),
    }
}

/// `None` for a surface of no pixels.
fn fetch_layer(layer: &Layer, height: usize, read: &DmaRead) -> Result<Option<Bytes>, Unshown> {
    let planar = is_planar(layer.format);
    if !planar && rgba(layer.format, [0; 4]).is_none() {
        return Err(Unshown::Kind(format!(
            "the format {:?} is not shown",
            layer.format.to_le_bytes().map(char::from)
        )));
    }
    let (src_w, src_h) = source(layer);
    if src_w == 0 || src_h == 0 || layer.dst.w == 0 || layer.dst.h == 0 {
        return Ok(None);
    }
    if planar {
        return planes(layer, read).map(Some);
    }
    match layer.address_format {
        ADDRESS_LINEAR => rows(layer, height, read).map(Some),
        ADDRESS_GPU_TILED | ADDRESS_INTERCHANGE => tiled_surface(layer, read).map(Some),
        other => Err(Unshown::Kind(format!(
            "the address format {other} is not shown"
        ))),
    }
}

/// The rows of a linear surface that the frame shows.
fn rows(layer: &Layer, height: usize, read: &DmaRead) -> Result<Bytes, Unshown> {
    let (src_w, src_h) = source(layer);
    let covered = covered(layer, height);
    if u64::from(src_w) * covered.len() as u64 > MAX_PLANE_PIXELS {
        return Err(Unshown::Kind(format!("rows of {src_w} pixels")));
    }
    let row = src_w as usize * 4;
    let mut out = vec![0u8; row * covered.len()];
    let mut last = None;
    for (n, y) in covered.enumerate() {
        let sy = source_row(layer, src_h, y);
        if last == Some(sy) {
            out.copy_within((n - 1) * row..n * row, n * row);
            continue;
        }
        last = Some(sy);
        let at = layer.iova + sy * u64::from(layer.stride) + u64::from(layer.src.x) * 4;
        if !read(at, &mut out[n * row..(n + 1) * row]) {
            return Err(Unshown::Missing(format!(
                "bus address {at:#x} of disp0_dart reads nothing"
            )));
        }
    }
    Ok(Bytes::Rows(out))
}

/// A surface in the tiled layout of the GPU model, of 4-byte pixels: its
/// layout and its bytes, read whole through `read`.
fn tiled_surface(layer: &Layer, read: &DmaRead) -> Result<Bytes, Unshown> {
    let shape = Shape {
        tiling: Tiling::Gpu,
        element: Element::pixel(4),
        width: layer.width,
        height: layer.height,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: false,
        samples: 1,
    };
    // G240: the layout that the GPU model writes such a surface in.
    let shape = match layer.address_format {
        ADDRESS_INTERCHANGE => interchange(shape),
        _ => shape,
    };
    let tree = Miptree::new(shape).map_err(|e| {
        Unshown::Kind(format!(
            "a tiled surface of {} by {}: {e}",
            layer.width, layer.height
        ))
    })?;
    let mut bytes = vec![0u8; tree.size as usize];
    if !read(layer.iova, &mut bytes) {
        return Err(Unshown::Missing(format!(
            "the tiled surface at bus address {:#x} of disp0_dart, {} bytes, reads nothing",
            layer.iova, tree.size
        )));
    }
    Ok(Bytes::Tiled(tree, bytes))
}

/// The most pixels of a surface of two planes, and of the rows of a linear
/// one: the largest side of the GPU's images times the largest mode's
/// height, with room.
const MAX_PLANE_PIXELS: u64 = 16384 * 4096;

/// The pixels of a row of a surface of two planes. The GPU model writes both
/// as rows as wide as their tiles (`agx::target::Target::planes`), so an
/// interchange surface is read so.
fn plane_row(layer: &Layer) -> u64 {
    u64::from(layer.width).next_multiple_of(u64::from(PLANE_TILE))
}

/// The two planes of a surface ([`FORMAT_PLANES`]).
fn planes(layer: &Layer, read: &DmaRead) -> Result<Bytes, Unshown> {
    if layer.address_format != ADDRESS_INTERCHANGE {
        return Err(Unshown::Kind(format!(
            "two planes of the address format {}, which is not shown (G162)",
            layer.address_format
        )));
    }
    let pixels = plane_row(layer) * u64::from(layer.height);
    if pixels > MAX_PLANE_PIXELS {
        return Err(Unshown::Kind(format!(
            "{} by {} pixels",
            layer.width, layer.height
        )));
    }
    let plane = |at: u64, bytes: u64| {
        let mut out = vec![0u8; (pixels * bytes) as usize];
        read(at, &mut out).then_some(out).ok_or_else(|| {
            Unshown::Missing(format!(
                "the plane at bus address {at:#x} of disp0_dart reads nothing"
            ))
        })
    };
    Ok(Bytes::Planes {
        colour: plane(layer.iova, 4)?,
        alpha: plane(layer.iova + u64::from(layer.second_plane), 1)?,
    })
}

/// Two planes as rows of red, green, blue and alpha of 8 bits. The colours
/// are clamped to the range of the display.
fn plane_pixels(layer: &Layer, colour: &[u8], alpha: &[u8]) -> Vec<u8> {
    let (row, width) = (plane_row(layer) as usize, layer.width as usize);
    let mut out = Vec::with_capacity(width * layer.height as usize * 4);
    for (words, alphas) in colour.chunks_exact(row * 4).zip(alpha.chunks_exact(row)) {
        for (word, a) in words.as_chunks::<4>().0.iter().zip(alphas).take(width) {
            let [r, g, b] = xr::rgb8(*word);
            out.extend_from_slice(&[r, g, b, *a]);
        }
    }
    out
}

/// The scene as XRGB8888, `width * height * 4` bytes, the surfaces read
/// through `read`. A surface that `read` cannot give shows nothing, and
/// `warn` is called once for it with the reason.
pub fn compose(scene: &Scene, read: &DmaRead, warn: &mut dyn FnMut(String)) -> Vec<u8> {
    paint(scene, &fetch(scene, read), warn)
}

/// The same from the surfaces that [`fetch`] read of `scene`.
pub fn paint(scene: &Scene, fetched: &Fetched, warn: &mut dyn FnMut(String)) -> Vec<u8> {
    let (width, height) = (scene.width as usize, scene.height as usize);
    let [b, g, r] = [
        scene.background as u8,
        (scene.background >> 8) as u8,
        (scene.background >> 16) as u8,
    ];
    let mut pixels = [b, g, r, 0].repeat(width * height);
    for (l, (layer, surface)) in scene.layers.iter().zip(&fetched.surfaces).enumerate() {
        let (Some(layer), Some(surface)) = (layer, surface) else {
            continue;
        };
        let layer = scene.kept[l].as_ref().map_or(layer, |kept| &kept.layer);
        let bytes = match surface {
            Ok(bytes) => &**bytes,
            Err(Unshown::Kind(why) | Unshown::Missing(why)) => {
                warn(format!("surface {l}: {why}"));
                continue;
            }
        };
        // The two planes are rows of `FORMAT_RGBA`.
        let planes = match bytes {
            Bytes::Planes { colour, alpha } => Some(plane_pixels(layer, colour, alpha)),
            _ => None,
        };
        let format = if planes.is_some() {
            FORMAT_RGBA
        } else {
            layer.format
        };
        // The source within the surface, the destination within the mode.
        let (src_w, src_h) = source(layer);
        let x_end = (u64::from(layer.dst.x) + u64::from(layer.dst.w)).min(width as u64) as usize;
        let mut row = vec![0u8; src_w as usize * 4];
        let mut row_y = None;
        for (n, y) in covered(layer, height).enumerate() {
            let sy = source_row(layer, src_h, y);
            if row_y != Some(sy) {
                let len = row.len();
                match (bytes, &planes) {
                    (Bytes::Tiled(tree, bytes), _) => {
                        for (n, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                            let at = tree.offset(0, 0, layer.src.x + n as u32, sy as u32) as usize;
                            px.copy_from_slice(&bytes[at..at + 4]);
                        }
                    }
                    (Bytes::Rows(rows), _) => row.copy_from_slice(&rows[n * len..(n + 1) * len]),
                    (Bytes::Planes { .. }, rows) => {
                        let rows = rows.as_deref().expect("the pixels of the planes");
                        let at = (sy as usize * layer.width as usize + layer.src.x as usize) * 4;
                        row.copy_from_slice(&rows[at..at + len]);
                    }
                }
                row_y = Some(sy);
            }
            let out = &mut pixels[y * width * 4..(y + 1) * width * 4];
            for x in layer.dst.x as usize..x_end {
                let sx =
                    (x as u64 - u64::from(layer.dst.x)) * u64::from(src_w) / u64::from(layer.dst.w);
                let i = sx as usize * 4;
                let [r, g, b, a] =
                    rgba(format, row[i..i + 4].try_into().unwrap()).unwrap_or_default();
                let o = x * 4;
                out[o] = blend(out[o], b, a, layer.premultiplied);
                out[o + 1] = blend(out[o + 1], g, a, layer.premultiplied);
                out[o + 2] = blend(out[o + 2], r, a, layer.premultiplied);
            }
        }
    }
    if let Some(matrix) = &scene.matrix {
        apply_matrix(matrix, &mut pixels);
    }
    pixels
}
