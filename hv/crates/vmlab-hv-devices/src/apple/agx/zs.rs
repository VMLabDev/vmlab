//! The depth and stencil of a render pass (card GZ9, `GS1-GPU.md` GP-b
//! step 3): what the fragment job's parameters and the PPP state of a draw
//! say, as values for the renderer.
//!
//! - [`Buffers`]: the depth and stencil buffers of a fragment job (GF10),
//!   from its `ZLS Control` word (`zls_ctrl`), its load and store addresses
//!   and the background object's values (`isp_bgobjdepth`,
//!   `isp_bgobjvals`), which are the clear depth and stencil.
//! - [`State`]: the depth and stencil state of a draw, from the PPP parts
//!   `Fragment control`, `Fragment face` and `Fragment stencil` of each
//!   face, as host dynamic state (depth compare and write, stencil ops,
//!   masks and reference, two-sided stencil, the scissor and depth bias
//!   enables).
//! - [`read_scissor`] and [`read_depth_bias`]: an entry of the job's
//!   scissor and depth bias arrays (`isp_scissor_base`, `isp_dbias_base`),
//!   which a draw names by index.
//! - [`meta_tree`], [`load_meta`]: the metadata of a compressed buffer
//!   (GZ9c). The model loads and stores a compressed buffer in the form of
//!   GD6 (`GZ10-REPORT.md`, F3): its values in the buffer's GPU tiling, each
//!   16 by 16 tile marked uncompressed, which is what a tile so marked
//!   holds. A load accepts a tile whose metadata is that mode or zero, the
//!   metadata of a fresh buffer, and decodes a solid tile, the clear of
//!   Mesa's driver (GZ31l).
//!
//! The fields are those of Mesa's `genxml/cmdbuf.xml` through our table.
//! How they are filled is Mesa's GL driver (`agx_pipe.c`, `agx_state.c`,
//! read for facts under D3). The renderer that issues the draws with this
//! state is GZ7's.

use super::cmdbuf::{Unpacked, by_name};
use super::image::Decompressed;
use super::miptree::{self, Element, Miptree, Shape};
use super::queue::ZsWords;
use super::target::{Target, View};
use super::vdm::{Part, PppState, Read};

/// A comparison of the depth or the stencil test (`ZS Func`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compare {
    Never,
    Less,
    Equal,
    LessOrEqual,
    Greater,
    NotEqual,
    GreaterOrEqual,
    Always,
}

impl Compare {
    fn of(v: u64) -> Compare {
        match v & 7 {
            0 => Compare::Never,
            1 => Compare::Less,
            2 => Compare::Equal,
            3 => Compare::LessOrEqual,
            4 => Compare::Greater,
            5 => Compare::NotEqual,
            6 => Compare::GreaterOrEqual,
            _ => Compare::Always,
        }
    }
}

/// What the stencil test does to the value (`Stencil Op`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StencilOp {
    Keep,
    Zero,
    Replace,
    IncrementClamp,
    DecrementClamp,
    Invert,
    IncrementWrap,
    DecrementWrap,
}

impl StencilOp {
    fn of(v: u64) -> StencilOp {
        match v & 7 {
            0 => StencilOp::Keep,
            1 => StencilOp::Zero,
            2 => StencilOp::Replace,
            3 => StencilOp::IncrementClamp,
            4 => StencilOp::DecrementClamp,
            5 => StencilOp::Invert,
            6 => StencilOp::IncrementWrap,
            _ => StencilOp::DecrementWrap,
        }
    }
}

/// The stencil test of one face.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StencilFace {
    pub compare: Compare,
    pub fail: StencilOp,
    pub depth_fail: StencilOp,
    pub pass: StencilOp,
    pub read_mask: u8,
    pub write_mask: u8,
    pub reference: u8,
}

/// The depth and stencil state of a draw.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct State {
    pub depth_compare: Compare,
    pub depth_write: bool,
    /// The front and back faces' stencil tests, when the test is on.
    pub stencil: Option<(StencilFace, StencilFace)>,
    pub scissor: bool,
    pub depth_bias: bool,
}

fn face(face: &Unpacked, stencil: Option<&Unpacked>) -> Option<StencilFace> {
    let s = stencil?;
    Some(StencilFace {
        compare: Compare::of(s.get("Compare")),
        fail: StencilOp::of(s.get("Stencil fail")),
        depth_fail: StencilOp::of(s.get("Depth fail")),
        pass: StencilOp::of(s.get("Depth pass")),
        read_mask: s.get("Read mask") as u8,
        write_mask: s.get("Write mask") as u8,
        reference: face.get("Stencil reference") as u8,
    })
}

/// The depth and stencil state of the PPP state current at a draw. Mesa's
/// GL driver writes the control word and the front face with every
/// fragment state; a draw without them is refused (GD8). The back face is
/// the front one unless the stencil is two-sided.
pub fn state(ppp: &PppState) -> Result<State, String> {
    let control = ppp
        .part(Part::FragmentControl)
        .ok_or("a draw with no fragment control word")?;
    let front = ppp
        .part(Part::FrontFace)
        .ok_or("a draw with no front face word")?;
    let stencil_on = control.flag("Stencil test enable");
    let two_sided = control.flag("Two-sided stencil");
    let stencil = if stencil_on {
        let fs = ppp.part(Part::FrontStencil);
        let front_s =
            face(&front, fs.as_ref()).ok_or("a stencil test with no front stencil word")?;
        let back_s = if two_sided {
            let back = ppp
                .part(Part::BackFace)
                .ok_or("two-sided stencil with no back face word")?;
            let bs = ppp.part(Part::BackStencil);
            face(&back, bs.as_ref()).ok_or("two-sided stencil with no back stencil word")?
        } else {
            front_s
        };
        Some((front_s, back_s))
    } else {
        None
    };
    Ok(State {
        depth_compare: Compare::of(front.get("Depth function")),
        depth_write: !front.flag("Disable depth write"),
        stencil,
        scissor: control.flag("Scissor enable"),
        depth_bias: control.flag("Depth bias enable"),
    })
}

/// An entry of the scissor array, in pixels, with the depth range.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scissor {
    pub min_x: u32,
    /// One past the last column.
    pub max_x: u32,
    pub min_y: u32,
    pub max_y: u32,
    pub min_z: f32,
    pub max_z: f32,
}

/// An entry of the depth bias array.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DepthBias {
    pub constant: f32,
    pub slope: f32,
    pub clamp: f32,
    /// The hardware's integer formula (`DRM_ASAHI_RENDER_DBIAS_IS_INT`,
    /// GZ25d): `constant` is an offset in depth units of 0 to 1, not a
    /// factor of the depth buffer's least representable value. The entry
    /// alone does not say; bit [`DBIAS_IS_INT`] of the render command's
    /// `isp_ctl` does (GZ25e, [`super::draw`]).
    pub integer: bool,
}

/// The bit of a fragment job's `isp_ctl` that makes the hardware read each
/// depth bias entry's constant as an offset in depth units (GZ25e): the
/// kernel copies the render command's `DRM_ASAHI_RENDER_DBIAS_IS_INT` to it
/// unchanged, "chosen to match hardware bit". Mesa's GL driver sets it for
/// a `Z16_UNORM` depth buffer (`agx_pipe.c`), its Vulkan driver for a draw
/// with a depth bias into a `D16_UNORM` attachment or with
/// `LEAST_REPRESENTABLE_VALUE_FORCE_UNORM_EXT` into any (`hk_cmd_draw.c`),
/// so the bit, and not the depth format, decides.
pub const DBIAS_IS_INT: u32 = 1 << 18;

/// The most entries of either array a draw may name: the width of the
/// index fields of `Depth bias/Scissor` (GR8).
pub const MAX_ENTRIES: u32 = 1 << 16;

fn entry(read: &mut Read, base: u64, index: u32, name: &'static str) -> Result<Vec<u8>, String> {
    if base == 0 {
        return Err(format!("a {name} index {index} with no array"));
    }
    if index >= MAX_ENTRIES {
        return Err(format!("{name} index {index}"));
    }
    let s = by_name(name);
    let va = base
        .checked_add(u64::from(index) * s.size as u64)
        .ok_or_else(|| format!("{name} {index} past the address space"))?;
    let mut bytes = vec![0u8; s.size];
    read(va, &mut bytes).map_err(|e| format!("{name} {index} at {va:#x}: {e}"))?;
    s.unpack(&bytes)
        .map_err(|e| format!("{name} {index}: {e}"))?;
    Ok(bytes)
}

/// Entry `index` of the scissor array at `base`. Mesa's GL driver writes an
/// empty scissor as a maximum below the minimum, which is kept: the host
/// scissor of it is empty.
pub fn read_scissor(read: &mut Read, base: u64, index: u32) -> Result<Scissor, String> {
    let bytes = entry(read, base, index, "Scissor")?;
    let s = by_name("Scissor").unpack(&bytes)?;
    Ok(Scissor {
        min_x: s.get("Min X") as u32,
        max_x: s.get("Max X") as u32,
        min_y: s.get("Min Y") as u32,
        max_y: s.get("Max Y") as u32,
        min_z: s.float("Min Z"),
        max_z: s.float("Max Z"),
    })
}

/// Entry `index` of the depth bias array at `base`.
pub fn read_depth_bias(read: &mut Read, base: u64, index: u32) -> Result<DepthBias, String> {
    let bytes = entry(read, base, index, "Depth bias")?;
    let s = by_name("Depth bias").unpack(&bytes)?;
    Ok(DepthBias {
        constant: s.float("Depth bias"),
        slope: s.float("Slope scale"),
        clamp: s.float("Clamp"),
        integer: false,
    })
}

/// The format of the depth buffer (`ZLS Format`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DepthFormat {
    Float32,
    Unorm16,
}

/// The layout of a depth or stencil buffer (`ZLS Tiling`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tiling {
    Gpu,
    Twiddled,
}

/// One of the two buffers: where the pass loads it from and stores it to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Buffer {
    /// The address the pass loads from, when it loads.
    pub load: Option<u64>,
    /// The address the pass stores to, when it stores.
    pub store: Option<u64>,
    pub load_tiling: Tiling,
    pub store_tiling: Tiling,
    pub compressed: bool,
    /// The metadata of a compressed buffer's load and store (GZ9c).
    pub meta_load: Option<u64>,
    pub meta_store: Option<u64>,
    /// The bytes from one layer to the next.
    pub layer_stride: u64,
    /// The bytes from one layer's metadata to the next of a compressed
    /// buffer (GZ32q), 0 for one that is not.
    pub meta_layer_stride: u64,
}

/// The depth and stencil buffers of a fragment job.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Buffers {
    pub depth_format: DepthFormat,
    pub depth: Option<Buffer>,
    pub stencil: Option<Buffer>,
    /// The depth of the background (the clear depth), in `[0, 1]`.
    pub clear_depth: f32,
    pub clear_stencil: u8,
}

fn tiling(v: u64) -> Tiling {
    if v == 0 {
        Tiling::Gpu
    } else {
        Tiling::Twiddled
    }
}

/// The bytes between layers of a ZLS stride word: Mesa writes the pages of
/// a layer, less one, from bit 14, with bit 0 set (`agx_pipe.c`).
fn layer_stride(word: u64) -> u64 {
    if word == 0 {
        0
    } else {
        ((word >> 14) + 1) * 16384
    }
}

/// The bytes between the metadata's layers of a ZLS metadata stride word
/// (GZ32q): Mesa writes the cache lines of a layer, less one, from bit 14
/// (`hk_cmd_draw.c`).
fn meta_layer_stride(word: u64) -> u64 {
    ((word >> 14) + 1) * 0x80
}

impl Buffers {
    /// The buffers the words of a fragment job name. A buffer is present
    /// when the pass loads or stores it; a load or store with no address is
    /// refused (GD8).
    pub fn of(w: &ZsWords) -> Result<Buffers, String> {
        let ctrl = w.zls_ctrl.to_le_bytes();
        let c = by_name("ZLS Control").unpack(&ctrl)?;
        // `unpack` refused a format with no name in `ZLS Format` (GD8).
        let depth_format = match c.get("Z Format") {
            0 => DepthFormat::Float32,
            2 => DepthFormat::Unorm16,
            f => return Err(format!("a depth buffer of format {f}")),
        };
        let buffer = |load_on: bool,
                      store_on: bool,
                      (load, store): (u64, u64),
                      (meta_load, meta_store): (u64, u64),
                      what: &str,
                      p: &str,
                      (stride, meta_stride): (u64, u64)|
         -> Result<Option<Buffer>, String> {
            if !load_on && !store_on {
                return Ok(None);
            }
            if (load_on && load == 0) || (store_on && store == 0) {
                return Err(format!(
                    "the {what} buffer is loaded or stored at address 0"
                ));
            }
            let compressed =
                c.flag(&format!("{p} Load Compress")) || c.flag(&format!("{p} Store Compress"));
            if compressed && ((load_on && meta_load == 0) || (store_on && meta_store == 0)) {
                return Err(format!(
                    "a compressed {what} buffer whose metadata is at address 0"
                ));
            }
            Ok(Some(Buffer {
                load: load_on.then_some(load),
                store: store_on.then_some(store),
                load_tiling: tiling(c.get(&format!("{p} Load Tiling"))),
                store_tiling: tiling(c.get(&format!("{p} Store Tiling"))),
                compressed,
                meta_load: (compressed && load_on).then_some(meta_load),
                meta_store: (compressed && store_on).then_some(meta_store),
                layer_stride: layer_stride(stride),
                meta_layer_stride: if compressed {
                    meta_layer_stride(meta_stride)
                } else {
                    0
                },
            }))
        };
        let depth = buffer(
            c.flag("Z Load"),
            c.flag("Z Store"),
            (w.z_load, w.z_store),
            (w.z_load_comp, w.z_store_comp),
            "depth",
            "Z",
            (w.z_stride, w.z_comp_stride),
        )?;
        let stencil = buffer(
            c.flag("S Load"),
            c.flag("S Store"),
            (w.s_load, w.s_store),
            (w.s_load_comp, w.s_store_comp),
            "stencil",
            "S",
            (w.s_stride, w.s_comp_stride),
        )?;
        let clear_depth = match depth_format {
            DepthFormat::Float32 => f32::from_bits(w.bg_depth),
            DepthFormat::Unorm16 => (w.bg_depth & 0xffff) as f32 / 65535.0,
        };
        Ok(Buffers {
            depth_format,
            depth,
            stencil,
            clear_depth,
            clear_stencil: w.bg_vals as u8,
        })
    }
}

/// The layout of a compressed buffer of `bytes`-byte values over `width`
/// by `height`, one layer of one level, GPU-tiled: its metadata is that of
/// [`Miptree`] (`ail_initialize_compression`), whose first level the
/// job's metadata address names.
pub fn meta_tree(bytes: u32, width: u32, height: u32) -> Result<Miptree, String> {
    Miptree::new(Shape {
        tiling: miptree::Tiling::Gpu,
        element: Element::pixel(bytes),
        width,
        height,
        layers: 1,
        mipmapped: false,
        mipmapped_z: false,
        min_levels: 0,
        stride_levels: 0,
        linear_stride: 0,
        linear_layer_stride: 0,
        page_aligned_layers: false,
        compressed: true,
        samples: 1,
    })
}

/// The bytes of `tree`'s metadata.
pub fn meta_size(tree: &Miptree) -> usize {
    tree.metadata.as_ref().map_or(0, |m| m.size as usize)
}

/// GZ31l: the values of the compressed buffer `image` (the depth or the
/// stencil buffer as a target, [`super::draw::ZsPlan::image`]) whose
/// metadata is `meta`, into `packed`, which [`Target::load`] filled from
/// the buffer's memory `guest`. A tile marked uncompressed, or zero as
/// fresh metadata is, holds its values plainly. A tile marked solid holds
/// one value, eight copies of it at the start of the tile, as Mesa's
/// clear of a compressed image writes it (`libagx_fast_clear`), which
/// fills the tile: the metadata is that of a render target's, whose
/// solid tiles [`Target::load_meta`] decodes. GZ28l (F10, the rule of
/// GZ28j): a tile in any other mode is memory the buffer never wrote, as
/// the model writes only plain tiles, whose values Vulkan leaves undefined,
/// so it is read as a plain one and counted, and so is a solid tile whose
/// copies differ (GZ33j). A short metadata buffer is refused by name.
/// Gives the solid and the undefined tiles.
pub fn load_meta(
    image: &Target,
    meta: &[u8],
    guest: &[u8],
    packed: &mut [u8],
    what: &str,
) -> Result<Decompressed, String> {
    let bytes = image.format.bytes() as u32;
    if miptree::uncompressed_tile_word(bytes).is_none() {
        return Err(format!("a compressed {what} buffer of {bytes}-byte values"));
    }
    let image = Target {
        view: View {
            meta: Some(0),
            ..image.view
        },
        ..*image
    };
    let named = format!("render target {}", image.index);
    image
        .load_meta(guest, meta, packed)
        .map_err(|e| e.replacen(&named, &format!("the {what} buffer"), 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ppp(parts: &[(Part, Vec<u8>)]) -> PppState {
        let mut p = PppState::default();
        for (part, bytes) in parts {
            p.parts.insert(*part, bytes.clone());
        }
        p
    }

    fn control(values: &[(&str, u64)]) -> Vec<u8> {
        by_name("Fragment control").pack(values)
    }

    #[test]
    fn a_depth_test_with_no_stencil() {
        let p = ppp(&[
            (Part::FragmentControl, control(&[("Scissor enable", 1)])),
            (
                Part::FrontFace,
                by_name("Fragment face").pack(&[("Depth function", 1)]),
            ),
        ]);
        let s = state(&p).unwrap();
        assert_eq!(s.depth_compare, Compare::Less);
        assert!(s.depth_write);
        assert_eq!(s.stencil, None);
        assert!(s.scissor);
        assert!(!s.depth_bias);
    }

    #[test]
    fn depth_write_off_and_every_compare() {
        for (v, c) in [
            (0, Compare::Never),
            (2, Compare::Equal),
            (3, Compare::LessOrEqual),
            (4, Compare::Greater),
            (5, Compare::NotEqual),
            (6, Compare::GreaterOrEqual),
            (7, Compare::Always),
        ] {
            let p = ppp(&[
                (Part::FragmentControl, control(&[])),
                (
                    Part::FrontFace,
                    by_name("Fragment face")
                        .pack(&[("Depth function", v), ("Disable depth write", 1)]),
                ),
            ]);
            let s = state(&p).unwrap();
            assert_eq!(s.depth_compare, c);
            assert!(!s.depth_write);
        }
    }

    fn stencil(compare: u64, fail: u64, zfail: u64, pass: u64, rm: u64, wm: u64) -> Vec<u8> {
        by_name("Fragment stencil").pack(&[
            ("Compare", compare),
            ("Stencil fail", fail),
            ("Depth fail", zfail),
            ("Depth pass", pass),
            ("Read mask", rm),
            ("Write mask", wm),
        ])
    }

    #[test]
    fn one_sided_stencil_is_the_front_face_twice() {
        let p = ppp(&[
            (
                Part::FragmentControl,
                control(&[("Stencil test enable", 1)]),
            ),
            (
                Part::FrontFace,
                by_name("Fragment face")
                    .pack(&[("Depth function", 7), ("Stencil reference", 0x42)]),
            ),
            (Part::FrontStencil, stencil(2, 1, 3, 2, 0xf0, 0x0f)),
        ]);
        let (front, back) = state(&p).unwrap().stencil.unwrap();
        assert_eq!(front, back);
        assert_eq!(
            front,
            StencilFace {
                compare: Compare::Equal,
                fail: StencilOp::Zero,
                depth_fail: StencilOp::IncrementClamp,
                pass: StencilOp::Replace,
                read_mask: 0xf0,
                write_mask: 0x0f,
                reference: 0x42,
            }
        );
    }

    #[test]
    fn two_sided_stencil_reads_the_back_face() {
        let p = ppp(&[
            (
                Part::FragmentControl,
                control(&[("Stencil test enable", 1), ("Two-sided stencil", 1)]),
            ),
            (
                Part::FrontFace,
                by_name("Fragment face").pack(&[("Stencil reference", 1)]),
            ),
            (Part::FrontStencil, stencil(7, 0, 0, 2, 0xff, 0xff)),
            (
                Part::BackFace,
                by_name("Fragment face").pack(&[("Stencil reference", 2)]),
            ),
            (Part::BackStencil, stencil(1, 5, 6, 7, 0x3, 0x4)),
        ]);
        let (front, back) = state(&p).unwrap().stencil.unwrap();
        assert_eq!(front.reference, 1);
        assert_eq!(front.compare, Compare::Always);
        assert_eq!(back.reference, 2);
        assert_eq!(back.compare, Compare::Less);
        assert_eq!(
            (back.fail, back.depth_fail, back.pass),
            (
                StencilOp::Invert,
                StencilOp::IncrementWrap,
                StencilOp::DecrementWrap
            )
        );
        assert_eq!((back.read_mask, back.write_mask), (3, 4));
    }

    #[test]
    fn missing_words_are_refused() {
        assert!(state(&PppState::default()).is_err());
        let p = ppp(&[
            (
                Part::FragmentControl,
                control(&[("Stencil test enable", 1)]),
            ),
            (Part::FrontFace, by_name("Fragment face").pack(&[])),
        ]);
        assert!(state(&p).unwrap_err().contains("front stencil"));
        let p = ppp(&[
            (
                Part::FragmentControl,
                control(&[("Stencil test enable", 1), ("Two-sided stencil", 1)]),
            ),
            (Part::FrontFace, by_name("Fragment face").pack(&[])),
            (Part::FrontStencil, stencil(7, 0, 0, 0, 0, 0)),
        ]);
        assert!(state(&p).unwrap_err().contains("back face"));
    }

    const BASE: u64 = 0x2_0000;

    fn memory(entries: &[Vec<u8>]) -> impl FnMut(u64, &mut [u8]) -> Result<(), String> + use<> {
        let bytes: Vec<u8> = entries.concat();
        move |va: u64, buf: &mut [u8]| {
            let at = va.checked_sub(BASE).ok_or("below the array")? as usize;
            let src = bytes
                .get(at..at + buf.len())
                .ok_or_else(|| format!("{va:#x} does not map"))?;
            buf.copy_from_slice(src);
            Ok(())
        }
    }

    #[test]
    fn scissors_are_read_by_index() {
        let s = |x0: u64, x1: u64, y0: u64, y1: u64, z0: f32, z1: f32| {
            by_name("Scissor").pack(&[
                ("Min X", x0),
                ("Max X", x1),
                ("Min Y", y0),
                ("Max Y", y1),
                ("Min Z", u64::from(z0.to_bits())),
                ("Max Z", u64::from(z1.to_bits())),
            ])
        };
        let mut read = memory(&[s(0, 640, 0, 480, 0.0, 1.0), s(10, 20, 30, 40, 0.25, 0.75)]);
        assert_eq!(
            read_scissor(&mut read, BASE, 1).unwrap(),
            Scissor {
                min_x: 10,
                max_x: 20,
                min_y: 30,
                max_y: 40,
                min_z: 0.25,
                max_z: 0.75,
            }
        );
        assert_eq!(read_scissor(&mut read, BASE, 0).unwrap().max_x, 640);
        // Past the array: the read faults, and says which entry.
        let e = read_scissor(&mut read, BASE, 2).unwrap_err();
        assert!(e.contains("Scissor 2"), "{e}");
        assert!(read_scissor(&mut read, 0, 0).is_err());
        assert!(read_scissor(&mut read, BASE, MAX_ENTRIES).is_err());
    }

    #[test]
    fn depth_biases_are_read_by_index() {
        let d = |c: f32, s: f32, k: f32| {
            by_name("Depth bias").pack(&[
                ("Depth bias", u64::from(c.to_bits())),
                ("Slope scale", u64::from(s.to_bits())),
                ("Clamp", u64::from(k.to_bits())),
            ])
        };
        let mut read = memory(&[d(0.0, 0.0, 0.0), d(2.0, 1.5, -0.5)]);
        assert_eq!(
            read_depth_bias(&mut read, BASE, 1).unwrap(),
            DepthBias {
                constant: 2.0,
                slope: 1.5,
                clamp: -0.5,
                integer: false,
            }
        );
        assert!(read_depth_bias(&mut read, BASE, 7).is_err());
    }

    fn zls(values: &[(&str, u64)]) -> u64 {
        let b = by_name("ZLS Control").pack(values);
        u64::from_le_bytes(b.try_into().unwrap())
    }

    #[test]
    fn a_float_depth_buffer_loaded_and_stored_and_a_stencil_cleared_and_stored() {
        let w = ZsWords {
            zls_ctrl: zls(&[
                ("Z Load", 1),
                ("Z Store", 1),
                ("S Store", 1),
                ("Z Load Tiling", 1),
                ("Z Store Tiling", 1),
            ]),
            z_load: 0x1000_0000,
            z_store: 0x1000_0000,
            s_store: 0x2000_0000,
            z_stride: ((3 - 1) << 14) | 1,
            bg_depth: 0.5f32.to_bits(),
            bg_vals: 0x300 | 0x7f,
            ..ZsWords::default()
        };
        let b = Buffers::of(&w).unwrap();
        assert_eq!(b.depth_format, DepthFormat::Float32);
        let z = b.depth.unwrap();
        assert_eq!((z.load, z.store), (Some(0x1000_0000), Some(0x1000_0000)));
        assert_eq!(
            (z.load_tiling, z.store_tiling),
            (Tiling::Twiddled, Tiling::Twiddled)
        );
        assert_eq!(z.layer_stride, 3 * 16384);
        let s = b.stencil.unwrap();
        assert_eq!((s.load, s.store), (None, Some(0x2000_0000)));
        assert_eq!(s.store_tiling, Tiling::Gpu);
        assert_eq!(b.clear_depth, 0.5);
        assert_eq!(b.clear_stencil, 0x7f);
    }

    #[test]
    fn a_16_bit_depth_clears_to_its_integer_and_no_buffer_is_none() {
        let w = ZsWords {
            zls_ctrl: zls(&[("Z Format", 2), ("Z Store", 1)]),
            z_store: 0x1000,
            bg_depth: 0xffff,
            ..ZsWords::default()
        };
        let b = Buffers::of(&w).unwrap();
        assert_eq!(b.depth_format, DepthFormat::Unorm16);
        assert_eq!(b.clear_depth, 1.0);
        assert_eq!(b.stencil, None);
        let none = Buffers::of(&ZsWords::default()).unwrap();
        assert_eq!((none.depth, none.stencil), (None, None));
    }

    #[test]
    fn a_buffer_at_address_zero_is_refused() {
        let w = ZsWords {
            zls_ctrl: zls(&[("Z Load", 1)]),
            ..ZsWords::default()
        };
        assert!(Buffers::of(&w).unwrap_err().contains("depth"));
    }

    #[test]
    fn a_depth_format_with_no_name_is_refused() {
        for f in [1u64, 3] {
            let w = ZsWords {
                zls_ctrl: f << 25,
                ..ZsWords::default()
            };
            let e = Buffers::of(&w).unwrap_err();
            assert!(e.contains("Z Format"), "{e}");
        }
    }

    #[test]
    fn a_compressed_buffer_names_its_metadata_and_needs_it() {
        let w = ZsWords {
            zls_ctrl: zls(&[
                ("Z Load", 1),
                ("Z Store", 1),
                ("Z Load Compress", 1),
                ("Z Store Compress", 1),
            ]),
            z_load: 0x1000_0000,
            z_store: 0x1000_0000,
            z_load_comp: 0x1100_0000,
            z_store_comp: 0x1100_0000,
            ..ZsWords::default()
        };
        let z = Buffers::of(&w).unwrap().depth.unwrap();
        assert!(z.compressed);
        assert_eq!(
            (z.meta_load, z.meta_store),
            (Some(0x1100_0000), Some(0x1100_0000))
        );
        // GZ32q: the metadata of a layer is one cache line with a stride
        // word of 0, and Mesa's word of 5 lines is 5 lines.
        assert_eq!(z.meta_layer_stride, 0x80);
        let five = ZsWords {
            z_comp_stride: (5 - 1) << 14,
            ..w
        };
        let z = Buffers::of(&five).unwrap().depth.unwrap();
        assert_eq!(z.meta_layer_stride, 5 * 0x80);
        let none = ZsWords {
            z_store_comp: 0,
            ..w
        };
        let e = Buffers::of(&none).unwrap_err();
        assert!(e.contains("metadata"), "{e}");
        // An uncompressed buffer has no metadata whatever the words say.
        let plain = ZsWords {
            zls_ctrl: zls(&[("Z Store", 1)]),
            ..w
        };
        let z = Buffers::of(&plain).unwrap().depth.unwrap();
        assert_eq!((z.compressed, z.meta_store), (false, None));
        assert_eq!(z.meta_layer_stride, 0);
    }

    /// A buffer of `bytes`-byte values as [`super::super::draw::ZsPlan::image`]
    /// gives it, filled with a pattern, and the packed values
    /// [`Target::load`] makes of it.
    fn buffer(bytes: u32, width: u32, height: u32, samples: u32) -> (Target, Vec<u8>, Vec<u8>) {
        use super::super::target::{Format, Layout};
        let format = match bytes {
            1 => Format::R8Unorm,
            2 => Format::R8G8Unorm,
            _ => Format::R32Float,
        };
        let image = Target {
            index: 0,
            format,
            layout: Layout::GpuTiled,
            width,
            height,
            address: 0x10_0000,
            view: View {
                samples,
                ..View::PLAIN
            },
        };
        let guest: Vec<u8> = (0..image.span()).map(|i| (i * 7 + 3) as u8).collect();
        let mut packed = vec![0u8; image.packed_size()];
        image.load(&guest, &mut packed);
        (image, guest, packed)
    }

    #[test]
    fn metadata_marked_uncompressed_or_zero_is_plain_and_another_mode_undefined() {
        let tree = meta_tree(4, 128, 64).unwrap();
        let mut meta = vec![0u8; meta_size(&tree)];
        // 8 by 4 tiles of 16 by 16, a cache line at least.
        assert_eq!(meta.len(), 256);
        let (image, guest, loaded) = buffer(4, 128, 64, 1);
        let mut packed = loaded.clone();
        let none = load_meta(&image, &meta, &guest, &mut packed, "depth").unwrap();
        assert_eq!(none, Decompressed::default());
        assert_eq!(packed, loaded);
        tree.mark_uncompressed(&mut meta);
        assert!(
            meta.chunks(8)
                .all(|w| w == 0x7f7f_7f7f_7f7f_7f7fu64.to_le_bytes())
        );
        let plain = load_meta(&image, &meta, &guest, &mut packed, "depth").unwrap();
        assert_eq!(plain, Decompressed::default());
        assert_eq!(packed, loaded);
        // GZ28l (F10): a word neither plain nor solid is memory the buffer
        // never wrote, read as plain and counted.
        let at = tree.metadata_offset(0, 0, 5, 2).unwrap() as usize;
        meta[at] = 0x01;
        let other = tree.metadata_offset(0, 0, 1, 3).unwrap() as usize;
        meta[other..other + 8].copy_from_slice(b"ascii!!\0");
        let found = load_meta(&image, &meta, &guest, &mut packed, "depth").unwrap();
        assert_eq!((found.solid, found.undefined), (0, 2));
        assert_eq!(packed, loaded);
        let e = load_meta(&image, &meta[..16], &guest, &mut packed, "depth").unwrap_err();
        assert_eq!(e, "the depth buffer: the metadata is short");
        // A stencil buffer's values are a byte.
        let s = meta_tree(1, 32, 32).unwrap();
        let mut meta = vec![0u8; meta_size(&s)];
        s.mark_uncompressed(&mut meta);
        assert_eq!(&meta[..8], &0x1f1f_1f1f_1f1f_1f1fu64.to_le_bytes());
    }

    /// GZ31l: a solid tile of a compressed stencil buffer, Mesa's clear of
    /// one (`libagx_fast_clear`), holds its value eight times at the start
    /// of the tile, which the load gives every value of the tile; the
    /// other tiles keep the values of their memory. Copies that differ are
    /// memory the buffer never wrote, read as plain (GZ33j).
    #[test]
    fn a_solid_tile_of_a_compressed_stencil_buffer_is_its_value() {
        let (image, mut guest, loaded) = buffer(1, 40, 20, 1);
        let tree = meta_tree(1, 40, 20).unwrap();
        let mut meta = vec![0u8; meta_size(&tree)];
        tree.mark_uncompressed(&mut meta);
        // Tile (2, 1), the corner, cut by the edge to 8 by 4 values.
        let at = tree.metadata_offset(0, 0, 2, 1).unwrap() as usize;
        meta[at..at + 8].copy_from_slice(&miptree::solid_tile_word(1).unwrap().to_le_bytes());
        let first = image.offset(32, 16);
        guest[first..first + 8].fill(0x5a);
        let mut packed = loaded.clone();
        let found = load_meta(&image, &meta, &guest, &mut packed, "stencil").unwrap();
        assert_eq!((found.solid, found.undefined), (1, 0));
        for y in 0..20 {
            for x in 0..40 {
                let at = (y * 40 + x) as usize;
                let want = if x >= 32 && y >= 16 { 0x5a } else { loaded[at] };
                assert_eq!(packed[at], want, "({x}, {y})");
            }
        }
        // GZ33j (C7 of GZ33c): copies that differ are memory the buffer
        // never wrote, read as plain and counted.
        guest[first + 7] = 0x5b;
        let mut plain = vec![0u8; loaded.len()];
        image.load(&guest, &mut plain);
        let mut packed = plain.clone();
        let found = load_meta(&image, &meta, &guest, &mut packed, "stencil").unwrap();
        assert_eq!((found.solid, found.undefined), (0, 1));
        assert_eq!(packed, plain);
    }

    /// GZ31l: of a 4-sample buffer, the metadata is of the buffer in
    /// samples, a pixel 2 by 2 of them, so a solid tile is 8 by 8 pixels,
    /// each sample of each the tile's value; and a solid tile of a depth
    /// buffer is its depth.
    #[test]
    fn a_solid_tile_of_a_4_sample_stencil_or_a_depth_buffer_is_its_value() {
        let (image, mut guest, loaded) = buffer(1, 16, 16, 4);
        let tree = meta_tree(1, 32, 32).unwrap();
        let mut meta = vec![0u8; meta_size(&tree)];
        let at = tree.metadata_offset(0, 0, 1, 0).unwrap() as usize;
        meta[at..at + 8].copy_from_slice(&miptree::solid_tile_word(1).unwrap().to_le_bytes());
        // Eight pixels of four samples at the start of the tile.
        let first = image.offset(8, 0);
        guest[first..first + 32].fill(0x07);
        let mut packed = loaded.clone();
        let found = load_meta(&image, &meta, &guest, &mut packed, "stencil").unwrap();
        assert_eq!(found.solid, 1);
        for y in 0..16u32 {
            for x in 0..16u32 {
                let at = (y * 16 + x) as usize * 4;
                let solid = x >= 8 && y < 8;
                for s in 0..4 {
                    let want = if solid { 0x07 } else { loaded[at + s] };
                    assert_eq!(packed[at + s], want, "({x}, {y}) sample {s}");
                }
            }
        }
        let (image, mut guest, loaded) = buffer(4, 32, 32, 1);
        let tree = meta_tree(4, 32, 32).unwrap();
        let mut meta = vec![0u8; meta_size(&tree)];
        let at = tree.metadata_offset(0, 0, 0, 1).unwrap() as usize;
        meta[at..at + 8].copy_from_slice(&miptree::solid_tile_word(4).unwrap().to_le_bytes());
        let first = image.offset(0, 16);
        for k in 0..8 {
            guest[first + 4 * k..first + 4 * k + 4].copy_from_slice(&0.75f32.to_le_bytes());
        }
        let mut packed = loaded.clone();
        load_meta(&image, &meta, &guest, &mut packed, "depth").unwrap();
        for y in 0..32u32 {
            for x in 0..32u32 {
                let at = (y * 32 + x) as usize * 4;
                if y >= 16 && x < 16 {
                    assert_eq!(&packed[at..at + 4], &0.75f32.to_le_bytes(), "({x}, {y})");
                } else {
                    assert_eq!(&packed[at..at + 4], &loaded[at..at + 4], "({x}, {y})");
                }
            }
        }
    }
}
