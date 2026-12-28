//! Tests of the vertex half (GZ7b): `load`, `st_var` and the pre-shader,
//! on instructions as Mesa's compiler wrote them for the shaders of
//! `tests/corpus/tri.jsonl`, and on edits of their bits.

use super::*;
use crate::exec::{self, Effects, Env};
use crate::isa::{DecodeError, decode_one};
use crate::program::from_parts;
use crate::translate::{
    Bindings, ChannelKind, DRAW_STATUS_POINT, DRAW_STATUS_POINT_LIMIT, Halves, PUSH_DRAW_STATUS,
    STEPS_PUSH_BYTES, Stage, TexelFormat, translate,
};

/// `load r8_r9_r10_r11, du0, r0, lsl 2, i32, xyzw, a`, the vertex fetch of
/// the VS prolog for an attribute of four floats with a stride of 16.
const LOAD4: [u8; 8] = [0x05, 0x41, 0x00, 0x0e, 0x00, 0xc8, 0xf2, 0x00];
/// `st_var r8, 0` and `st_var r0, 4, last`.
const ST_VAR_R8_0: [u8; 4] = [0x11, 0x20, 0x80, 0x80];
const ST_VAR_R0_4_LAST: [u8; 4] = [0x91, 0x00, 0x84, 0x80];
/// `ldimm r0, 1065353216` (1.0) and `stop`.
const LDIMM_R0_ONE: [u8; 6] = [0x62, 0x01, 0x00, 0x00, 0x80, 0x3f];
const STOP: [u8; 2] = [0x88, 0x00];

fn set_bit(bytes: &mut [u8], bit: usize, on: bool) {
    if on {
        bytes[bit / 8] |= 1 << (bit % 8);
    } else {
        bytes[bit / 8] &= !(1 << (bit % 8));
    }
}

/// Guest memory of one page at GPU address `va`, at device address
/// `0x5000_0000`, and the address table of GD4 for it at `0x1000_0000`,
/// with the zero bytes at `0x2000_0000`.
struct Memory {
    table: Vec<u64>,
    page: Vec<u8>,
}

const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE_PAGE: u64 = 0x5000_0000;

impl Memory {
    fn new(page_va: u64, fill: impl Fn(usize) -> u32) -> Memory {
        let mut table = vec![0u64; TABLE_TOP as usize + TABLE_SECOND as usize];
        table[(page_va >> 25) as usize] = TABLE + 8 * TABLE_TOP;
        table[TABLE_TOP as usize + ((page_va >> 14) & (TABLE_SECOND - 1)) as usize] = DEVICE_PAGE;
        let page = (0..PAGE as usize / 4)
            .flat_map(|i| fill(i).to_le_bytes())
            .collect();
        Memory { table, page }
    }

    fn word(&self, a: u64) -> Option<u32> {
        if (TABLE..TABLE + 8 * self.table.len() as u64).contains(&a) {
            let e = self.table[((a - TABLE) / 8) as usize];
            return Some(if a.is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            });
        }
        if (ZERO..ZERO + 16).contains(&a) {
            return Some(0);
        }
        if (DEVICE_PAGE..DEVICE_PAGE + PAGE).contains(&a) {
            let o = (a - DEVICE_PAGE) as usize;
            return Some(u32::from_le_bytes(self.page[o..o + 4].try_into().unwrap()));
        }
        None
    }
}

fn none(_: u32, _: u32, _: u32, _: u32) -> [u32; 4] {
    [0; 4]
}

fn run(spirv: &[u32], uniforms: &[u32], memory: &Memory, vertex: u32) -> Result<Effects, String> {
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let read = |a: u64| memory.word(a);
    let env = Env {
        frag_coord: [0.0; 4],
        sample_id: 0,
        invocation: [0; 3],
        uniforms,
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [vertex, 0],
        push: &push,
        memory: &read,
        sample: &exec::no_samples,
    };
    exec::run(spirv, &env).map_err(|e| e.to_string())
}

fn bindings() -> Bindings {
    Bindings {
        uvs_point_size: Some(4),
        uvs_layer: None,
        uvs_clip: None,
        position: Default::default(),
        ..Bindings::default()
    }
}

/// `r0 = r5` (the vertex number), the load of `load`, then `st_var` of the
/// four registers it loaded as the position.
fn fetch_program(load: &[u8]) -> Vec<u8> {
    let mut code = Vec::new();
    // csel r0, u2, r5, 0, r5, ult: Mesa's clamp, with u2 the largest vertex.
    code.extend([0x12, 0x01, 0x84, 0xa1, 0x24, 0x00, 0xa1, 0x24]);
    code.extend(load);
    code.extend([0x38, 0x00]); // wait a
    for (reg, index) in [(8u8, 0u8), (9, 1), (10, 2), (11, 3)] {
        // st_var rN, index: the register at bits 10:14, the index at 16:21.
        code.extend([0x11, reg << 2, 0x80 | index, 0x80]);
    }
    code.extend(STOP);
    code
}

/// Uniform words: du0 the base `va`, u2 the clamp 15.
fn uniforms(va: u64) -> Vec<u32> {
    vec![va as u32, (va >> 32) as u32, 15, 0]
}

const VA: u64 = 0x12_3456_c000;

#[test]
fn mesas_load_decodes_to_its_fields_and_its_line() {
    let ins = decode_one(&LOAD4, 0).unwrap();
    assert_eq!(ins.op, Op::Load);
    assert_eq!(ins.len(), 8);
    let d = ins.dests[0];
    assert_eq!((d.kind, d.value, d.size, d.count), (Kind::Reg, 16, 32, 4));
    let base = ins.srcs[0];
    assert_eq!((base.kind, base.value, base.size), (Kind::Uniform, 0, 64));
    let index = ins.srcs[1];
    assert_eq!((index.kind, index.value, index.size), (Kind::Reg, 0, 32));
    assert_eq!(ins.modifier("shift"), Some(2));
    assert_eq!(ins.modifier("format"), Some(2));
    assert_eq!(ins.modifier("mask"), Some(15));
    assert_eq!(
        ins.disasm(0x8),
        "   8: 0541000e00c8f200       load     r8_r9_r10_r11, du0, r0, lsl 2, i32, xyzw, a"
    );
}

#[test]
fn a_sign_extended_register_index_reads_below_the_base() {
    let mut bytes = LOAD4;
    set_bit(&mut bytes, 25, false);
    let ins = decode_one(&bytes, 0).unwrap();
    assert!(ins.srcs[1].sx);
    assert!(
        ins.disasm(0)
            .ends_with("load     r8_r9_r10_r11, du0, r0.sx, lsl 2, i32, xyzw, a")
    );
    // Vertex 0xffff_ffff, past no clamp: the index -1 is the element 16
    // bytes below the base, which is 64 bytes into the page.
    let memory = Memory::new(VA, |i| 0x4000 + i as u32);
    let program = from_parts(&fetch_program(&bytes), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    let base = VA + 64;
    let words = [base as u32, (base >> 32) as u32, u32::MAX, 0];
    let fx = run(&t.spirv, &words, &memory, u32::MAX).unwrap();
    assert_eq!(fx.position, Some([0x400c, 0x400d, 0x400e, 0x400f]));
    // The same index zero-extended is 64 GiB past the base: nothing maps.
    let program = from_parts(&fetch_program(&LOAD4), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    let fx = run(&t.spirv, &words, &memory, u32::MAX).unwrap();
    assert_eq!(fx.position, Some([0; 4]));
}

#[test]
fn a_memory_index_with_bits_the_encoding_does_not_take_is_refused() {
    // Bit 20, the low bit of a register index, which names halves.
    let mut bytes = LOAD4;
    set_bit(&mut bytes, 20, true);
    assert!(matches!(
        decode_one(&bytes, 0),
        Err(DecodeError::InvalidOperand {
            encoding: "memindex",
            ..
        })
    ));
}

#[test]
fn load_reads_each_vertex_through_the_address_table() {
    let memory = Memory::new(VA, |i| 0x1000 + i as u32);
    let program = from_parts(&fetch_program(&LOAD4), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    assert_eq!(t.interface.push_bytes, PUSH_BYTES);
    for v in [0u32, 1, 5, 15] {
        let fx = run(&t.spirv, &uniforms(VA), &memory, v).unwrap();
        // Vertex v is four words at v * 16 bytes.
        let want: [u32; 4] = std::array::from_fn(|c| 0x1000 + 4 * v + c as u32);
        assert_eq!(fx.position, Some(want), "vertex {v}");
    }
    // Past the clamp, Mesa's prolog reads vertex 0.
    let fx = run(&t.spirv, &uniforms(VA), &memory, 16).unwrap();
    assert_eq!(fx.position, Some([0x1000, 0x1001, 0x1002, 0x1003]));
}

#[test]
fn a_load_where_nothing_maps_reads_zero() {
    let memory = Memory::new(VA, |_| 0xffff_ffff);
    let program = from_parts(&fetch_program(&LOAD4), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    // The page after the mapped one, there also at an address that is not a
    // multiple of four, a VA in another 32 MiB, and a VA past 39 bits whose low
    // bits name the mapped page.
    for va in [VA + PAGE, VA + PAGE + 2, VA + (1 << 25), VA | 1 << 39] {
        let fx = run(&t.spirv, &uniforms(va), &memory, 0).unwrap();
        assert_eq!(fx.position, Some([0; 4]), "{va:#x}");
    }
}

#[test]
fn a_load_across_a_page_boundary_reads_both_pages() {
    // The element starts 8 bytes before the end of the page: two of its
    // words are in the next page, which maps nothing here, and read 0.
    let memory = Memory::new(VA, |i| 0x2000 + i as u32);
    let program = from_parts(&fetch_program(&LOAD4), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    let last = (PAGE / 4) as u32;
    let fx = run(&t.spirv, &uniforms(VA + PAGE - 8), &memory, 0).unwrap();
    assert_eq!(
        fx.position,
        Some([0x2000 + last - 2, 0x2000 + last - 1, 0, 0])
    );
    // And 6 bytes before it, in the middle of a word.
    let fx = run(&t.spirv, &uniforms(VA + PAGE - 6), &memory, 0).unwrap();
    let (a, b) = (0x2000 + last - 2, 0x2000 + last - 1);
    assert_eq!(fx.position, Some([a >> 16 | b << 16, b >> 16, 0, 0]));
}

#[test]
fn a_load_at_an_address_that_is_not_word_aligned_puts_the_words_together() {
    let memory = Memory::new(VA, |i| (i as u32).wrapping_mul(0x0101_0101));
    let program = from_parts(&fetch_program(&LOAD4), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    let fx = run(&t.spirv, &uniforms(VA + 2), &memory, 0).unwrap();
    let byte = |b: usize| ((b / 4) as u32).wrapping_mul(0x0101_0101).to_le_bytes()[b % 4];
    let want: [u32; 4] =
        std::array::from_fn(|c| u32::from_le_bytes(std::array::from_fn(|k| byte(2 + 4 * c + k))));
    assert_eq!(fx.position, Some(want));
}

#[test]
fn a_load_with_an_immediate_index_reads_that_element() {
    // The index field as an immediate 3, zero-extended: bits 20 and 21 are
    // the immediate's low bits, bit 24 the immediate case, bit 25 the
    // zero extension.
    let mut bytes = LOAD4;
    set_bit(&mut bytes, 20, true);
    set_bit(&mut bytes, 21, true);
    set_bit(&mut bytes, 24, true);
    let ins = decode_one(&bytes, 0).unwrap();
    assert_eq!((ins.srcs[1].kind, ins.srcs[1].value), (Kind::Imm, 3));
    assert!(
        ins.disasm(0)
            .ends_with("load     r8_r9_r10_r11, du0, 3, lsl 2, i32, xyzw, a")
    );
    let memory = Memory::new(VA, |i| 0x3000 + i as u32);
    let program = from_parts(&fetch_program(&bytes), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    let fx = run(&t.spirv, &uniforms(VA), &memory, 9).unwrap();
    assert_eq!(fx.position, Some([0x300c, 0x300d, 0x300e, 0x300f]));
}

#[test]
fn a_load_in_a_compute_program_is_refused() {
    // An end-of-tile (compute) program has no address table in its
    // dispatch: Mesa's load there is refused by name. A draw gives both its
    // shaders the table (GZ7c).
    let mut code = LOAD4.to_vec();
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let e = translate(&program, Stage::Compute, &bindings()).unwrap_err();
    assert_eq!(e.op, "load");
    assert!(e.why.contains("in a compute program"), "{e}");
    for stage in [Stage::Vertex, Stage::Fragment] {
        let t = translate(&program, stage, &bindings()).unwrap();
        assert_eq!(t.interface.push_bytes, PUSH_BYTES, "{stage:?}");
    }
}

#[test]
fn a_load_of_a_format_that_converts_is_refused_by_name() {
    // Format 3, f16: bits 7 and 8 of the format field "7:9 48".
    let mut bytes = LOAD4;
    set_bit(&mut bytes, 7, true);
    let program = from_parts(&fetch_program(&bytes), None).unwrap();
    let e = translate(&program, Stage::Vertex, &bindings()).unwrap_err();
    assert_eq!(e.op, "load");
    assert!(e.why.contains("f16"), "{e}");
}

/// GZ31j: `LOAD4` with the ISA format `format` in the field "7:9 48".
fn load4_of(format: u32) -> [u8; 8] {
    let mut bytes = LOAD4;
    for (k, bit) in [7usize, 8, 9, 48].into_iter().enumerate() {
        set_bit(&mut bytes, bit, format & (1 << k) != 0);
    }
    bytes
}

#[test]
fn a_load_of_a_normalised_format_converts_each_element() {
    // Formats 4 to 7. Vertex v's element is at v << 2 elements (`lsl 2`),
    // four components after it, one element each: bytes 4v to 4v + 3 for
    // the 8-bit formats, the halves of words 2v and 2v + 1 for the 16-bit
    // ones. The words hold the largest, the smallest and a middle value
    // of each channel, and of a snorm channel its most negative value,
    // which reads -1 as the value one above it does.
    let words: [u32; 8] = [
        0x8180_7fff,
        0x0001_00ff,
        0x7fff_ffff,
        0x8001_0000,
        0x8000_0001,
        0x0000_ffff,
        0x0000_0000,
        0x1234_8765,
    ];
    let memory = Memory::new(VA, |i| words[i % 8]);
    for (format, name, kind, bits) in [
        (4u32, "u8norm", ChannelKind::Unorm, 8u32),
        (5, "s8norm", ChannelKind::Snorm, 8),
        (6, "u16norm", ChannelKind::Unorm, 16),
        (7, "s16norm", ChannelKind::Snorm, 16),
    ] {
        let bytes = load4_of(format);
        let ins = decode_one(&bytes, 0).unwrap();
        assert!(
            ins.disasm(0).contains(&format!("lsl 2, {name}, xyzw")),
            "{}",
            ins.disasm(0)
        );
        let f = TexelFormat::isa_norm(name).unwrap();
        f.check().unwrap();
        assert_eq!(f.bytes, bits / 8, "{name}");
        let program = from_parts(&fetch_program(&bytes), None).unwrap();
        let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
        for v in 0..4u32 {
            let raw: [u32; 4] = std::array::from_fn(|c| {
                let at = (4 * v + c as u32) * bits / 8;
                let word = words[(at / 4) as usize % 8];
                (word >> (8 * (at % 4))) & ((1u64 << bits) - 1) as u32
            });
            // Vulkan's conversions, written out apart from the model.
            let want = raw.map(|r| {
                let x = match kind {
                    ChannelKind::Unorm => r as f32 / ((1u64 << bits) - 1) as f32,
                    _ => {
                        let s = ((r << (32 - bits)) as i32) >> (32 - bits);
                        (s as f32 / ((1u32 << (bits - 1)) - 1) as f32).max(-1.0)
                    }
                };
                x.to_bits()
            });
            let fx = run(&t.spirv, &uniforms(VA), &memory, v).unwrap();
            assert_eq!(fx.position, Some(want), "{name}, vertex {v}");
            for c in 0..4 {
                assert_eq!(
                    f.decode([raw[c], 0, 0, 0])[0],
                    want[c],
                    "{name}, vertex {v}, component {c}, the model"
                );
            }
        }
    }
}

/// The float of the IEEE half float `h`, written out apart from the model.
fn half_to_f32(h: u16) -> f32 {
    let sign = if h & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((h >> 10) & 0x1f);
    let mantissa = f32::from(h & 0x3ff);
    assert_ne!(exponent, 0x1f, "{h:#06x} is not finite");
    sign * match exponent {
        0 => mantissa * 2f32.powi(-24),
        e => (1.0 + mantissa / 1024.0) * 2f32.powi(e - 15),
    }
}

#[test]
fn a_load_of_a_normalised_format_into_16_bit_registers_converts_to_half_floats() {
    // N1 of #2099 (card GZ31n): `LOAD4` with bit 49, the 32-bit size of
    // the registers, clear is `load r8l_r8h_r9l_r9h`, the path of
    // `translate/vertex.rs` that converts each normalised element to a
    // half float. The `st_var` of r8 and r9 then carries the four halves,
    // the first component in r8's low half. The words are those of
    // `a_load_of_a_normalised_format_converts_each_element`.
    let words: [u32; 8] = [
        0x8180_7fff,
        0x0001_00ff,
        0x7fff_ffff,
        0x8001_0000,
        0x8000_0001,
        0x0000_ffff,
        0x0000_0000,
        0x1234_8765,
    ];
    let memory = Memory::new(VA, |i| words[i % 8]);
    for (format, name, kind, bits) in [
        (4u32, "u8norm", ChannelKind::Unorm, 8u32),
        (5, "s8norm", ChannelKind::Snorm, 8),
        (6, "u16norm", ChannelKind::Unorm, 16),
        (7, "s16norm", ChannelKind::Snorm, 16),
    ] {
        let mut bytes = load4_of(format);
        set_bit(&mut bytes, 49, false);
        let ins = decode_one(&bytes, 0).unwrap();
        let d = ins.dests[0];
        assert_eq!((d.kind, d.value, d.size, d.count), (Kind::Reg, 16, 16, 4));
        assert!(
            ins.disasm(0).contains(&format!(
                "load     r8l_r8h_r9l_r9h, du0, r0, lsl 2, {name}, xyzw"
            )),
            "{}",
            ins.disasm(0)
        );
        let program = from_parts(&fetch_program(&bytes), None).unwrap();
        let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
        let mut exact = 0;
        for v in 0..4u32 {
            let raw: [u32; 4] = std::array::from_fn(|c| {
                let at = (4 * v + c as u32) * bits / 8;
                let word = words[(at / 4) as usize % 8];
                (word >> (8 * (at % 4))) & ((1u64 << bits) - 1) as u32
            });
            let want = raw.map(|r| match kind {
                ChannelKind::Unorm => f64::from(r) / ((1u64 << bits) - 1) as f64,
                _ => {
                    let s = ((r << (32 - bits)) as i32) >> (32 - bits);
                    (f64::from(s) / f64::from((1u32 << (bits - 1)) - 1)).max(-1.0)
                }
            });
            let fx = run(&t.spirv, &uniforms(VA), &memory, v).unwrap();
            let p = fx.position.unwrap();
            let halves = [
                p[0] as u16,
                (p[0] >> 16) as u16,
                p[1] as u16,
                (p[1] >> 16) as u16,
            ];
            for c in 0..4 {
                let got = f64::from(half_to_f32(halves[c]));
                // Within half a step of a half float at the value: the
                // nearest half, whichever way a tie goes.
                let step = if want[c].abs() < 2f64.powi(-14) {
                    2f64.powi(-24)
                } else {
                    2f64.powi(want[c].abs().log2().floor() as i32 - 10)
                };
                assert!(
                    (got - want[c]).abs() <= step / 2.0,
                    "{name}, vertex {v}, component {c}: {:#06x} is {got}, not {}",
                    halves[c],
                    want[c]
                );
                if [1.0, -1.0, 0.0].contains(&want[c]) {
                    assert_eq!(got, want[c], "{name}, vertex {v}, component {c}");
                    exact += 1;
                }
            }
        }
        assert!(exact > 0, "{name}: the words give 1, -1 or 0");
    }
}

/// GZ28r: the words of three vertices, each of the format's three
/// channels exact in both packed float formats: `rg11b10f` (R and G of 6
/// mantissa bits, B of 5, all with an exponent bias of 15) and `rgb9e5`
/// (mantissas of 9 bits, scaled by 2 to the shared exponent minus 24).
const RG11B10F_WORDS: [(u32, [f32; 3]); 3] = [
    (0x3c0 | 0x380 << 11 | 0x200 << 22, [1.0, 0.5, 2.0]),
    (0x3e0 << 11 | 0x1d0 << 22, [0.0, 1.5, 0.75]),
    (0x440 | 0x3c0 << 11 | 0x208 << 22, [4.0, 1.0, 2.5]),
];
const RGB9E5_WORDS: [(u32, [f32; 3]); 3] = [
    (256 | 128 << 9 | 384 << 18 | 16 << 27, [1.0, 0.5, 1.5]),
    (
        511 << 9 | 1 << 18 | 15 << 27,
        [0.0, 511.0 / 512.0, 1.0 / 512.0],
    ),
    (256 | 384 << 9 | 64 << 18 | 18 << 27, [4.0, 6.0, 1.0]),
];

#[test]
fn a_load_of_a_packed_float_format_converts_its_three_channels() {
    // Formats 12 (rg11b10f) and 13 (rgb9e5) in the field "7:9 48"; the
    // fourth component, which neither format has, reads 1.0.
    for (format, words) in [(12u32, RG11B10F_WORDS), (13, RGB9E5_WORDS)] {
        let mut bytes = LOAD4;
        for (k, bit) in [7usize, 8, 9, 48].into_iter().enumerate() {
            set_bit(&mut bytes, bit, format & (1 << k) != 0);
        }
        let name = if format == 12 { "rg11b10f" } else { "rgb9e5" };
        let ins = decode_one(&bytes, 0).unwrap();
        assert!(
            ins.disasm(0).contains(&format!("lsl 2, {name}, xyzw")),
            "{}",
            ins.disasm(0)
        );
        let f = TexelFormat::isa_packed(name).unwrap();
        // Vertex v is the word at v * 16 bytes; the words after it are not
        // read.
        let memory = Memory::new(VA, |i| {
            if i % 4 == 0 {
                words[(i / 4) % 3].0
            } else {
                0xdead_beef
            }
        });
        let program = from_parts(&fetch_program(&bytes), None).unwrap();
        let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
        for v in 0..3u32 {
            let (word, want) = words[v as usize];
            let fx = run(&t.spirv, &uniforms(VA), &memory, v).unwrap();
            let want = [want[0], want[1], want[2], 1.0].map(f32::to_bits);
            assert_eq!(fx.position, Some(want), "{name}, vertex {v}");
            assert_eq!(f.decode([word, 0, 0, 0]), want, "{name}, the model");
        }
    }
}

/// GZ33a (E1 of GZ32p): a load of `rg11b10f` gives the bits of each
/// channel's float in integer operations, the same on every host: a NaN
/// keeps its payload, signalling or quiet, an infinity stays one, a
/// denormal is normalised, and the largest values of 11 and 10 bits are
/// exact. A decode through the host's `UnpackHalf2x16`, which Vulkan does
/// not fix on a NaN's bits, quieted the signalling NaNs on llvmpipe.
#[test]
fn a_load_of_rg11b10f_keeps_nans_infinities_denormals_and_the_largest_values() {
    let word = |r: u32, g: u32, b: u32| r | g << 11 | b << 22;
    let f = |v: f32| v.to_bits();
    let words: [(u32, [u32; 3]); 4] = [
        // A signalling NaN of 11 bits, a quiet one, a signalling one of 10.
        (
            word(0x7c1, 0x7e5, 0x3e1),
            [0x7f82_0000, 0x7fca_0000, 0x7f84_0000],
        ),
        // An infinity, the largest of 11 bits, the largest of 10.
        (
            word(0x7c0, 0x7bf, 0x3df),
            [f(f32::INFINITY), f(65024.0), f(64512.0)],
        ),
        // The least denormal of 11 bits and the largest of 11 and of 10.
        (
            word(0x001, 0x03f, 0x01f),
            [
                f(2f32.powi(-20)),
                f(63.0 * 2f32.powi(-20)),
                f(31.0 * 2f32.powi(-19)),
            ],
        ),
        // Zero, one, and an infinity of 10 bits.
        (word(0, 0x3c0, 0x3e0), [0, f(1.0), f(f32::INFINITY)]),
    ];
    let mut bytes = LOAD4;
    for (k, bit) in [7usize, 8, 9, 48].into_iter().enumerate() {
        set_bit(&mut bytes, bit, 12 & (1 << k) != 0);
    }
    let format = TexelFormat::isa_packed("rg11b10f").unwrap();
    let memory = Memory::new(VA, |i| {
        if i % 4 == 0 {
            words[(i / 4) % words.len()].0
        } else {
            0xdead_beef
        }
    });
    let program = from_parts(&fetch_program(&bytes), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    for (v, (w, want)) in words.iter().enumerate() {
        let want = [want[0], want[1], want[2], f(1.0)];
        assert_eq!(format.decode([*w, 0, 0, 0]), want, "{w:#x}: the model");
        let fx = run(&t.spirv, &uniforms(VA), &memory, v as u32).unwrap();
        assert_eq!(fx.position, Some(want), "{w:#x}: the module");
        assert_eq!(format.encode(want)[0], *w, "{w:#x}: the store's word");
    }
}

/// GZ33u (K5 of GZ33n): a load of `rgb9e5` in the module gives the model's
/// values, and the store's word of those values is the canonical word: the
/// least exponent that holds the largest channel. Among the words are the
/// least value (one at exponent 0, 2^-24), the largest (511 at exponent
/// 31, 65408), zero, and four words of the copy of
/// `b10g11r11_ufloat_pack32` into `e5b9g9r9_ufloat_pack32` on lavapipe,
/// with the word the copy wrote (`measure/gz33u/e5.py`): the same values,
/// other bits. dEQP compares the bits, so the copy fails, as on the chip
/// (Mesa's `asahi-agx2-fails.txt`).
#[test]
fn a_load_of_rgb9e5_gives_the_values_whose_store_is_the_canonical_word() {
    let word = |r: u32, g: u32, b: u32, e: u32| r | g << 9 | b << 18 | e << 27;
    let f = |v: f32| v.to_bits();
    let p = |e: i32| 2f32.powi(e);
    // The word, its values, and the word a store of them writes.
    let words: [(u32, [u32; 3], u32); 7] = [
        (word(1, 0, 0, 0), [f(p(-24)), 0, 0], word(1, 0, 0, 0)),
        (
            word(511, 511, 511, 31),
            [f(65408.0); 3],
            word(511, 511, 511, 31),
        ),
        (0, [0, 0, 0], 0),
        (
            0x4010_0a01,
            [f(p(-16)), f(5.0 * p(-16)), f(p(-14))],
            0x1402_8040,
        ),
        (
            0x51d4_728e,
            [f(142.0 * p(-14)), f(57.0 * p(-14)), f(117.0 * p(-14))],
            0x4ba8_e51c,
        ),
        (
            0x52d4_ba97,
            [f(151.0 * p(-14)), f(93.0 * p(-14)), f(181.0 * p(-14))],
            0x4da9_752e,
        ),
        (
            0x5294_aa95,
            [f(149.0 * p(-14)), f(85.0 * p(-14)), f(165.0 * p(-14))],
            0x4d29_552a,
        ),
    ];
    let mut bytes = LOAD4;
    for (k, bit) in [7usize, 8, 9, 48].into_iter().enumerate() {
        set_bit(&mut bytes, bit, 13 & (1 << k) != 0);
    }
    let ins = decode_one(&bytes, 0).unwrap();
    assert!(ins.disasm(0).contains("rgb9e5"), "{}", ins.disasm(0));
    let format = TexelFormat::isa_packed("rgb9e5").unwrap();
    let memory = Memory::new(VA, |i| {
        if i % 4 == 0 {
            words[(i / 4) % words.len()].0
        } else {
            0xdead_beef
        }
    });
    let program = from_parts(&fetch_program(&bytes), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    for (v, (w, want, stored)) in words.iter().enumerate() {
        let want = [want[0], want[1], want[2], f(1.0)];
        assert_eq!(format.decode([*w, 0, 0, 0]), want, "{w:#x}: the model");
        let fx = run(&t.spirv, &uniforms(VA), &memory, v as u32).unwrap();
        assert_eq!(fx.position, Some(want), "{w:#x}: the module");
        assert_eq!(format.encode(want)[0], *stored, "{w:#x}: the store's word");
    }
}

/// GZ31c: the words of three vertices in `rgb10a2`, R in the low bits:
/// all ones, all zeros, and channels of 1023, 512, 1 and alpha 1.
const RGB10A2_WORDS: [u32; 3] = [u32::MAX, 0, 1023 | 512 << 10 | 1 << 20 | 1 << 30];

#[test]
fn a_load_of_rgb10a2_converts_its_four_unorm_channels() {
    // Format 8 (rgb10a2) in the field "7:9 48": bit 48 alone.
    let mut bytes = LOAD4;
    for (k, bit) in [7usize, 8, 9, 48].into_iter().enumerate() {
        set_bit(&mut bytes, bit, 8 & (1 << k) != 0);
    }
    let ins = decode_one(&bytes, 0).unwrap();
    assert!(
        ins.disasm(0).contains("lsl 2, rgb10a2, xyzw"),
        "{}",
        ins.disasm(0)
    );
    let f = TexelFormat::isa_packed("rgb10a2").unwrap();
    f.check().unwrap();
    let wants = [
        [1.0f32, 1.0, 1.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
        [1.0, 512.0 / 1023.0, 1.0 / 1023.0, 1.0 / 3.0],
    ];
    let memory = Memory::new(VA, |i| {
        if i % 4 == 0 {
            RGB10A2_WORDS[(i / 4) % 3]
        } else {
            0xdead_beef
        }
    });
    let program = from_parts(&fetch_program(&bytes), None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    for v in 0..3u32 {
        let word = RGB10A2_WORDS[v as usize];
        let want = wants[v as usize].map(f32::to_bits);
        let fx = run(&t.spirv, &uniforms(VA), &memory, v).unwrap();
        assert_eq!(fx.position, Some(want), "vertex {v}");
        assert_eq!(f.decode([word, 0, 0, 0]), want, "vertex {v}, the model");
    }
}

#[test]
fn st_var_writes_the_position_and_the_point_size() {
    // r0 = 1.0, the position's w and the point size; x, y and z keep 0.
    let mut code = Vec::new();
    code.extend(LDIMM_R0_ONE);
    code.extend([0x11, 0x00, 0x83, 0x80]); // st_var r0, 3
    code.extend(ST_VAR_R0_4_LAST);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    assert_eq!(
        program.main[2].disasm(0xa),
        "   a: 91008480               st_var   r0, 4, last"
    );
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    assert!(t.interface.writes_position && t.interface.writes_point_size);
    assert_eq!(
        t.interface.push_bytes, 0,
        "no memory read, no push constants"
    );
    let memory = Memory::new(VA, |_| 0);
    let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
    let one = 1.0f32.to_bits();
    assert_eq!(fx.position, Some([0, 0, 0, one]));
    assert_eq!(fx.point_size, Some(one));
}

/// N3 of GZ33o (#2254): a draw's vertex shader that writes the point size
/// takes the status word's push constants and, where the word has an
/// address, raises [`DRAW_STATUS_POINT`] to the bits of a size past the
/// host's largest point at [`DRAW_STATUS_POINT_LIMIT`]; a size within it,
/// or a status of address 0, writes nothing. A background program's
/// vertex shader (no `count_steps`) does not check.
#[test]
fn a_point_size_past_the_hosts_largest_point_is_raised_in_the_status_word() {
    use std::cell::RefCell;
    use std::collections::HashMap;
    const STATUS: u64 = 0x6000_0000;
    let size = 600.0f32;
    let mut code = Vec::new();
    code.extend([0x62, 0x01]); // ldimm r0, 600.0
    code.extend(size.to_bits().to_le_bytes());
    code.extend(ST_VAR_R0_4_LAST);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let plain = translate(&program, Stage::Vertex, &bindings()).unwrap();
    assert!(plain.interface.writes_point_size);
    assert!(!plain.interface.checks_point_size);
    let checked = Bindings {
        count_steps: true,
        ..bindings()
    };
    let t = translate(&program, Stage::Vertex, &checked).unwrap();
    assert!(t.interface.checks_point_size);
    assert_eq!(t.interface.push_bytes, STEPS_PUSH_BYTES);
    assert!(!t.interface.counts_steps, "no loop");
    let memory = Memory::new(VA, |_| 0);
    let mut push = vec![0u32; STEPS_PUSH_BYTES as usize / 4];
    push[0] = TABLE as u32;
    push[2] = ZERO as u32;
    let run_with = |push: &[u32], limit: f32| -> (Effects, HashMap<u64, u32>) {
        let words = RefCell::new(HashMap::from([
            (STATUS + DRAW_STATUS_POINT, 0u32),
            (STATUS + DRAW_STATUS_POINT_LIMIT, limit.to_bits()),
        ]));
        let read = |a: u64| memory.word(a).or_else(|| words.borrow().get(&a).copied());
        let store = |a: u64, v: u32| {
            if a == STATUS + DRAW_STATUS_POINT {
                words.borrow_mut().insert(a, v);
                true
            } else {
                false
            }
        };
        let env = Env {
            frag_coord: [0.0; 4],
            sample_id: 0,
            invocation: [0; 3],
            uniforms: &[0],
            fetch: &none,
            read: &none,
            inputs: &exec::no_inputs,
            vertex: [0, 0],
            push,
            memory: &read,
            sample: &exec::no_samples,
        };
        let fx = exec::run_device(&t.spirv, &env, &store).unwrap();
        (fx, words.into_inner())
    };
    let at = (PUSH_DRAW_STATUS / 4) as usize;
    // No status address: the host does not check this draw.
    let (fx, words) = run_with(&push, 256.0);
    assert_eq!(fx.point_size, Some(size.to_bits()));
    assert_eq!(words[&(STATUS + DRAW_STATUS_POINT)], 0);
    push[at] = STATUS as u32;
    push[at + 1] = (STATUS >> 32) as u32;
    // Past llvmpipe's 256: raised to the size.
    let (fx, words) = run_with(&push, 256.0);
    assert_eq!(fx.point_size, Some(size.to_bits()));
    assert_eq!(words[&(STATUS + DRAW_STATUS_POINT)], size.to_bits());
    // Within a host limit of 8191.875 (RADV): nothing.
    let (_, words) = run_with(&push, 8191.875);
    assert_eq!(words[&(STATUS + DRAW_STATUS_POINT)], 0);
}

/// GZ26b2b: the layer and viewport word of Mesa's UVS (`enum uvs_group`:
/// after the point size) is `Layer` from its low half, and (GZ28d)
/// `ViewportIndex` from its high half. A program that never writes it
/// leaves both 0, and neither is an output without the binding.
#[test]
fn st_var_of_the_layer_word_writes_the_layer_and_the_viewport_from_its_halves() {
    // r0 = 0x0005_0003: layer 3, viewport 5; then the position's w.
    let mut code = Vec::new();
    code.extend([0x62, 0x01, 0x03, 0x00, 0x05, 0x00]); // ldimm r0, 0x50003
    code.extend([0x11, 0x00, 0x85, 0x80]); // st_var r0, 5
    code.extend(LDIMM_R0_ONE);
    code.extend([0x11, 0x00, 0x83, 0x80]); // st_var r0, 3
    code.extend(ST_VAR_R0_4_LAST);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    assert!(
        program.main[1].disasm(0x6).ends_with("st_var   r0, 5"),
        "{}",
        program.main[1].disasm(0x6)
    );
    let layered = Bindings {
        uvs_layer: Some(5),
        ..bindings()
    };
    let t = translate(&program, Stage::Vertex, &layered).unwrap();
    assert!(t.interface.layer && t.interface.writes_point_size);
    assert!(
        t.interface.varyings.is_empty(),
        "{:?}",
        t.interface.varyings
    );
    let memory = Memory::new(VA, |_| 0);
    let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
    assert_eq!(fx.layer, Some(3));
    assert_eq!(fx.viewport, Some(5));
    assert_eq!(fx.point_size, Some(1.0f32.to_bits()));
    // Without the binding, index 5 is a user varying and there is no layer.
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    assert!(!t.interface.layer);
    assert_eq!(t.interface.varyings, vec![5]);
    let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
    assert_eq!(fx.layer, None);
    assert_eq!(fx.viewport, None);
}

/// GZ28l (N3 of #1948): a viewport at or past the 16 of the guest's
/// drivers is viewport 0, and one below it is kept; the layer is kept
/// either way.
#[test]
fn a_viewport_at_or_past_sixteen_is_viewport_0() {
    let layered = Bindings {
        uvs_layer: Some(5),
        ..bindings()
    };
    let memory = Memory::new(VA, |_| 0);
    for (viewport, want) in [(15u16, 15u32), (16, 0), (17, 0), (0xffff, 0)] {
        let word = u32::from(viewport) << 16 | 2;
        let mut code = vec![0x62, 0x01];
        code.extend(word.to_le_bytes()); // ldimm r0, word
        code.extend([0x11, 0x00, 0x85, 0x80]); // st_var r0, 5
        code.extend(LDIMM_R0_ONE);
        code.extend([0x11, 0x00, 0x83, 0x80]); // st_var r0, 3
        code.extend(ST_VAR_R0_4_LAST);
        code.extend(STOP);
        let program = from_parts(&code, None).unwrap();
        let t = translate(&program, Stage::Vertex, &layered).unwrap();
        let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
        assert_eq!(fx.viewport, Some(want), "viewport {viewport}");
        assert_eq!(fx.layer, Some(2), "viewport {viewport}");
    }
}

/// GZ9b: an index other than the position and the point size is a user
/// varying, a scalar output at location `index / 4`, component `index % 4`;
/// one the program never writes is not an output, and one written only on
/// some paths starts at 0.
#[test]
fn st_var_of_a_user_varying_is_an_output_at_its_uvs_place() {
    let mut code = Vec::new();
    code.extend(LDIMM_R0_ONE);
    code.extend([0x11, 0x00, 0x89, 0x80]); // st_var r0, 9
    code.extend(ST_VAR_R0_4_LAST);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    assert!(
        program.main[1].disasm(0x6).ends_with("st_var   r0, 9"),
        "{}",
        program.main[1].disasm(0x6)
    );
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    assert_eq!(t.interface.varyings, vec![9]);
    let memory = Memory::new(VA, |_| 0);
    let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
    let one = 1.0f32.to_bits();
    assert_eq!(fx.varyings.get(&(2, 1)), Some(&one));
    assert_eq!(fx.varyings.len(), 1);
    // With no point size in the layout, index 4 is a user varying too.
    let t = translate(&program, Stage::Vertex, &Bindings::default()).unwrap();
    assert_eq!(t.interface.varyings, vec![4, 9]);
    assert!(!t.interface.writes_point_size);
    let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
    assert_eq!(fx.varyings.get(&(1, 0)), Some(&one));
}

/// G464 (card #3027): a word of the UVS that holds 16-bit varyings is one
/// output for each of its halves, after the words, the low half first. A
/// colour of halves drawn on a real M1 (`vary_same_half4` of
/// `hv/scripts/macos-m1-pictures`) was wrong with the word read as one float.
#[test]
fn st_var_of_a_word_of_two_16_bit_varyings_writes_an_output_for_each() {
    let mut code = Vec::new();
    code.extend(LDIMM_R0_ONE);
    code.extend([0x11, 0x00, 0x89, 0x80]); // st_var r0, 9
    code.extend(ST_VAR_R0_4_LAST);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let memory = Memory::new(VA, |_| 0);
    // The bits of 1.0 are the halves 0 and 0x3f80, which is 1.875.
    for (count, want) in [(2, vec![0.0f32, 1.875]), (1, vec![0.0])] {
        let b = Bindings {
            uvs_outputs: 10,
            uvs_halves: Some(Halves {
                first: 9,
                counts: [count, 0, 0],
            }),
            ..bindings()
        };
        let t = translate(&program, Stage::Vertex, &b).unwrap();
        assert_eq!(t.interface.varyings, (10..10 + count).collect::<Vec<_>>());
        let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
        for (k, value) in want.iter().enumerate() {
            let place = uvs_place(10 + k as u32);
            assert_eq!(fx.varyings.get(&place), Some(&value.to_bits()), "{k}");
        }
        assert_eq!(fx.varyings.len(), want.len());
    }
}

#[test]
fn st_var_outside_a_vertex_program_is_refused() {
    let mut code = Vec::new();
    code.extend(ST_VAR_R8_0);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    let e = translate(&program, Stage::Fragment, &bindings()).unwrap_err();
    assert!(e.why.contains("outside a vertex program"), "{e}");
}

#[test]
fn st_var_with_its_index_in_a_register_writes_the_output_of_that_index() {
    // GZ18b: ldimm r8, 2.0 and st_var r8, r5l: the UVS index is the vertex
    // number. The draw's UVS has 7 indices: the position (0 to 3), two
    // user varyings (4 and 5) and the point size (6).
    let code = [
        0x62, 0x21, 0x00, 0x00, 0x00, 0x40, // ldimm r8, 2.0
        0x11, 0x20, 0x0a, 0x80, // st_var r8, r5l
        0x88, 0x00,
    ];
    let program = from_parts(&code, None).unwrap();
    let bindings = Bindings {
        uvs_point_size: Some(6),
        uvs_outputs: 7,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Vertex, &bindings).unwrap();
    assert_eq!(t.interface.varyings, vec![4, 5]);
    assert!(t.interface.writes_position && t.interface.writes_point_size);
    let two = 2.0f32.to_bits();
    let one = 1.0f32.to_bits();
    let memory = Memory::new(VA, |_| 0);
    for vertex in [0u32, 3, 4, 5, 6, 9] {
        let fx = run(&t.spirv, &[0], &memory, vertex).unwrap();
        let mut position = [0u32; 4];
        if vertex < 4 {
            position[vertex as usize] = two;
        }
        assert_eq!(fx.position, Some(position), "vertex {vertex}");
        let size = if vertex == 6 { two } else { one };
        assert_eq!(fx.point_size, Some(size), "vertex {vertex}");
        for (index, place) in [(4u32, (1u32, 0u32)), (5, (1, 1))] {
            let want = if vertex == index { two } else { 0 };
            assert_eq!(
                fx.varyings.get(&place),
                Some(&want),
                "vertex {vertex}, UVS {index}"
            );
        }
    }
    // Without the draw's UVS size there is no output to choose from.
    let e = translate(&program, Stage::Vertex, &bindings_without_size()).unwrap_err();
    assert!(e.why.contains("no UVS size"), "{e}");
}

/// GZ31k: the user clip distances, the last group of Mesa's UVS (`enum
/// uvs_group`: after the point size), are the host's `ClipDistance`, one
/// element a plane; a plane the program does not write is 0, and none of
/// them is a user varying. Without the binding the indices are user
/// varyings and there is no `ClipDistance`.
#[test]
fn st_var_of_a_clip_distance_writes_its_plane_of_clip_distance() {
    // ldimm r0, -1.0; st_var r0, 6 (plane 1); the position's w; the point
    // size.
    let mut code = Vec::new();
    code.extend([0x62, 0x01, 0x00, 0x00, 0x80, 0xbf]); // ldimm r0, -1.0
    code.extend([0x11, 0x00, 0x86, 0x80]); // st_var r0, 6
    code.extend(LDIMM_R0_ONE);
    code.extend([0x11, 0x00, 0x83, 0x80]); // st_var r0, 3
    code.extend(ST_VAR_R0_4_LAST);
    code.extend(STOP);
    let program = from_parts(&code, None).unwrap();
    assert!(
        program.main[1].disasm(0x6).ends_with("st_var   r0, 6"),
        "{}",
        program.main[1].disasm(0x6)
    );
    let clipped = Bindings {
        uvs_clip: Some((5, 3)),
        ..bindings()
    };
    let t = translate(&program, Stage::Vertex, &clipped).unwrap();
    assert_eq!(t.interface.clip_distances, 3);
    assert!(
        t.interface.varyings.is_empty(),
        "{:?}",
        t.interface.varyings
    );
    let memory = Memory::new(VA, |_| 0);
    let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
    assert_eq!(fx.clip_distances, Some(vec![0, (-1.0f32).to_bits(), 0]));
    assert_eq!(fx.point_size, Some(1.0f32.to_bits()));
    // Without the binding, index 6 is a user varying.
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    assert_eq!(t.interface.clip_distances, 0);
    assert_eq!(t.interface.varyings, vec![6]);
    let fx = run(&t.spirv, &[0], &memory, 0).unwrap();
    assert_eq!(fx.clip_distances, None);
}

/// GZ31k: a `st_var` whose index is in a register writes the clip
/// distance of the plane at that index, and no user varying is made for
/// the clip distances' indices.
#[test]
fn st_var_with_its_index_in_a_register_writes_the_clip_distance_of_that_index() {
    // ldimm r8, 2.0 and st_var r8, r5l: the UVS index is the vertex number.
    // The UVS: the position (0 to 3), a user varying (4), the point size
    // (5) and two clip distances (6 and 7).
    let code = [
        0x62, 0x21, 0x00, 0x00, 0x00, 0x40, // ldimm r8, 2.0
        0x11, 0x20, 0x0a, 0x80, // st_var r8, r5l
        0x88, 0x00,
    ];
    let program = from_parts(&code, None).unwrap();
    let bindings = Bindings {
        uvs_point_size: Some(5),
        uvs_clip: Some((6, 2)),
        uvs_outputs: 8,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Vertex, &bindings).unwrap();
    assert_eq!(t.interface.varyings, vec![4]);
    assert_eq!(t.interface.clip_distances, 2);
    let two = 2.0f32.to_bits();
    let memory = Memory::new(VA, |_| 0);
    for vertex in [4u32, 5, 6, 7, 8] {
        let fx = run(&t.spirv, &[0], &memory, vertex).unwrap();
        let want: Vec<u32> = (6..8)
            .map(|index| if vertex == index { two } else { 0 })
            .collect();
        assert_eq!(fx.clip_distances, Some(want), "vertex {vertex}");
    }
}

#[test]
fn an_unsigned_saturating_subtraction_stops_at_zero() {
    // GZ18b: `isub $r5, ^r5, u37, sat` of the rasterization shader of
    // Mesa's geometry shader (its `sub_sat(id, n - 1)`), then st_var r5, 0.
    let code = [
        0xce, 0x15, 0xca, 0xaa, 0x18, 0x01, 0x00, 0x00, // isub $r5, ^r5, u37, sat
        0x11, 0x14, 0x80, 0x80, // st_var r5, 0
        0x88, 0x00,
    ];
    let program = from_parts(&code, None).unwrap();
    let line = decode_one(&code, 0).unwrap().disasm(0);
    assert!(line.contains("isub") && line.contains("sat"), "{line}");
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    let mut uniforms = vec![0u32; 38];
    uniforms[37] = 2;
    let memory = Memory::new(VA, |_| 0);
    for (vertex, want) in [(0u32, 0u32), (1, 0), (2, 0), (3, 1), (7, 5)] {
        let fx = run(&t.spirv, &uniforms, &memory, vertex).unwrap();
        assert_eq!(
            fx.position.map(|p| p[0]),
            Some(want),
            "vertex {vertex}: {line}"
        );
    }
}

fn bindings_without_size() -> Bindings {
    Bindings {
        uvs_point_size: Some(6),
        ..Bindings::default()
    }
}

#[test]
fn the_pre_shader_runs_ahead_of_the_main_program() {
    // The pre-shader of Mesa's scaled vertex shader: u9 = u7 * u8. The main
    // program writes u9 as the position's x.
    let preamble = [
        0x1a, 0x81, 0x8e, 0x01, 0x19, 0x00, // fmul r0, u7, u8
        0xc5, 0x00, 0x20, 0x3d, 0x01, 0x80, 0x30, 0x00, // mov u9, r0
        0x88, 0x00, // stop
    ];
    let main = [
        0x7e, 0x15, 0x92, 0x09, 0x80, 0x00, // mov r5, u9
        0x11, 0x14, 0x80, 0x80, // st_var r5, 0
        0x88, 0x00,
    ];
    let program = from_parts(&main, Some(&preamble)).unwrap();
    let pre = program.preamble.as_ref().unwrap();
    assert_eq!(pre[1].op, Op::UniformStore);
    assert_eq!(
        program.main[1].disasm(6),
        "   6: 11148080               st_var   r5, 0"
    );
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    // u7 = 2.0 (word 7), u8 = 0.75 (word 8), and u9 (word 9) a value the
    // pre-shader replaces.
    let mut words = vec![0u32; 10];
    words[7] = 2.0f32.to_bits();
    words[8] = 0.75f32.to_bits();
    words[9] = 99.0f32.to_bits();
    let memory = Memory::new(VA, |_| 0);
    let fx = run(&t.spirv, &words, &memory, 3).unwrap();
    assert_eq!(fx.position.map(|p| f32::from_bits(p[0])), Some(1.5));
}

#[test]
fn a_preamble_that_uses_r5_and_r6_leaves_the_numbers_to_the_main_program() {
    // GZ18b: the preamble of the rasterization shader of Mesa's geometry
    // shader computes its uniforms in r5 and r6 (here ldimm r5, 77 and
    // ldimm r6, 88). On the chip it runs once for the draw with registers
    // of its own, so the main program still starts with the vertex and
    // instance numbers there.
    let preamble = [
        0x62, 0x15, 0x4d, 0x00, 0x00, 0x00, // ldimm r5, 77
        0x62, 0x19, 0x58, 0x00, 0x00, 0x00, // ldimm r6, 88
        0x88, 0x00,
    ];
    let main = [
        0x11, 0x14, 0x80, 0x80, // st_var r5, 0
        0x11, 0x18, 0x81, 0x80, // st_var r6, 1
        0x88, 0x00,
    ];
    let program = from_parts(&main, Some(&preamble)).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    let memory = Memory::new(VA, |_| 0);
    let push = [0u32; 4];
    let read = |a: u64| memory.word(a);
    let env = Env {
        frag_coord: [0.0; 4],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &[0],
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [2, 5],
        push: &push,
        memory: &read,
        sample: &exec::no_samples,
    };
    let fx = exec::run(&t.spirv, &env).unwrap();
    assert_eq!(fx.position, Some([2, 5, 0, 0]));
}

#[test]
fn the_vertex_and_instance_numbers_are_r5_and_r6() {
    // st_var r5, 0 and st_var r6, 1: the numbers as the bits of x and y.
    let code = [
        0x11, 0x14, 0x80, 0x80, // st_var r5, 0
        0x11, 0x18, 0x81, 0x80, // st_var r6, 1
        0x88, 0x00,
    ];
    let program = from_parts(&code, None).unwrap();
    let t = translate(&program, Stage::Vertex, &bindings()).unwrap();
    let memory = Memory::new(VA, |_| 0);
    let push = [0u32; 4];
    let read = |a: u64| memory.word(a);
    let env = Env {
        frag_coord: [0.0; 4],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &[0],
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [41, 7],
        push: &push,
        memory: &read,
        sample: &exec::no_samples,
    };
    let fx = exec::run(&t.spirv, &env).unwrap();
    assert_eq!(fx.position, Some([41, 7, 0, 0]));
}

/// The words of `load r8_r9_r10_r11` at element `r0` of `du0` (16 bytes
/// an element), Mesa's device-wide sequence of memory barriers, and the
/// same load of the next element: the guard, the fence and the payload of
/// dEQP's `memory_model.message_passing` in a fragment shader.
fn guard_fence_payload(fence: bool) -> Vec<u8> {
    const SEQUENCE: [[u8; 2]; 7] = [
        [0xf5, 0x96],
        [0xf5, 0x33],
        [0xf5, 0x9a],
        [0xf5, 0x9e],
        [0xf5, 0x03],
        [0xf5, 0x99],
        [0xf5, 0x9d],
    ];
    let mut code = vec![0x62, 0x01, 0, 0, 0, 0]; // ldimm r0, 0
    code.extend(LOAD4);
    code.extend([0x38, 0x00]); // wait a
    if fence {
        code.extend(SEQUENCE.iter().flatten());
    }
    code.extend([0x62, 0x01, 1, 0, 0, 0]); // ldimm r0, 1
    code.extend(LOAD4);
    code.extend([0x38, 0x00]);
    code.extend(STOP);
    code
}

/// The `OpLoad`s of a module through a physical storage buffer pointer,
/// each as whether its memory operand is `Volatile`.
fn device_loads(words: &[u32]) -> Vec<bool> {
    let mut pointers = std::collections::HashSet::new();
    let mut loads = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let (n, opcode) = ((words[i] >> 16) as usize, words[i] as u16);
        // OpConvertUToPtr: result type, result, value.
        if opcode == 120 {
            pointers.insert(words[i + 2]);
        }
        if opcode == op::LOAD && pointers.contains(&words[i + 3]) {
            loads.push(n > 4 && words[i + 4] & 1 != 0);
        }
        i += n;
    }
    loads
}

/// GZ33t (K8 of GZ33n): a fragment shader with a memory barrier reads
/// memory by address with `Volatile` loads, as a kernel does (GZ13's F1).
/// RADV keeps a load that is not `Volatile` in a cache of the compute
/// unit, where another invocation's store after the guard is not seen; a
/// fragment shader without a memory barrier keeps its plain loads. On the
/// executor the payload's load runs after the fence: a store that another
/// invocation makes visible at the fence (here at its atomic on the zero
/// bytes) is what the payload reads, and the guard's load before it read
/// the word before.
#[test]
fn fragment_barrier_makes_loads_volatile_and_payload_reads_see_the_fenced_store() {
    use std::cell::{Cell, RefCell};
    let program = from_parts(&guard_fence_payload(true), None).unwrap();
    let t = translate(&program, Stage::Fragment, &Bindings::default()).unwrap();
    let loads = device_loads(&t.spirv);
    // Two words of the address table and the word a load reads, each
    // through a pointer made from an address: the guest's words are the
    // ones that are `Volatile`. Each of the two loads reads them at once and,
    // for the other addresses, in five words.
    assert_eq!(loads.iter().filter(|v| **v).count(), 12, "{loads:?}");
    let program = from_parts(&guard_fence_payload(false), None).unwrap();
    let plain = translate(&program, Stage::Fragment, &Bindings::default()).unwrap();
    assert!(device_loads(&plain.spirv).iter().all(|v| !v));

    // The guard is element 0 and the payload element 1; the payload word
    // changes when the fence's atomic reaches the zero bytes.
    let memory = Memory::new(VA, |i| i as u32);
    let fenced = Cell::new(false);
    let reads = RefCell::new(Vec::new());
    let read = |a: u64| {
        let v = if a == DEVICE_PAGE + 16 && fenced.get() {
            Some(0x5a)
        } else {
            memory.word(a)
        };
        if (DEVICE_PAGE..DEVICE_PAGE + PAGE).contains(&a) {
            reads.borrow_mut().push((a - DEVICE_PAGE, v));
        }
        v
    };
    let store = |a: u64, v: u32| {
        assert_eq!((a, v), (ZERO, 0), "the fence writes zero on the zero bytes");
        fenced.set(true);
        true
    };
    let push = [TABLE as u32, 0, ZERO as u32, 0];
    let env = Env {
        frag_coord: [0.5, 0.5, 0.0, 1.0],
        sample_id: 0,
        invocation: [0; 3],
        uniforms: &uniforms(VA),
        fetch: &none,
        read: &none,
        inputs: &exec::no_inputs,
        vertex: [0, 0],
        push: &push,
        memory: &read,
        sample: &exec::no_samples,
    };
    exec::run_device(&t.spirv, &env, &store).unwrap();
    assert!(fenced.get());
    let reads = reads.into_inner();
    let guard = reads.iter().position(|r| r.0 == 0).unwrap();
    // A load of four words reads each word with the next one: the
    // payload's first word is the last read of byte 16.
    let payload = reads.iter().rposition(|r| r.0 == 16).unwrap();
    assert!(guard < payload, "{reads:?}");
    assert_eq!(reads[guard].1, Some(0));
    assert_eq!(reads[payload].1, Some(0x5a), "{reads:?}");
}
