//! A test per structure of GF11 (card GZ7, GP-b step 1): each of the 84
//! structures of the table is checked against its size and against what the
//! reader must do with it: every field inside the structure, each field's
//! bits read back as the value its modifier encodes, a bit that no field
//! covers refused, a fixed field refused at any other value, and an
//! enumerated field refused at a value with no name. The worked examples
//! after it are words as Mesa's GL driver emits them, written out by hand
//! from the genxml's bit positions, and the words that `target.rs` already
//! decodes on its own (GZ5, GZ6), read again through the table.

use super::cmdbuf::{self, Kind, Modifier, STRUCTS, Struct, by_name};
use super::target;

/// Set bits one by one, apart from the reader's own `set_bits`.
fn put(bytes: &mut [u8], start: u32, size: u32, raw: u64) {
    for n in 0..size {
        let at = (start + n) as usize;
        if (raw >> n) & 1 == 1 {
            bytes[at / 8] |= 1 << (at % 8);
        } else {
            bytes[at / 8] &= !(1 << (at % 8));
        }
    }
}

fn all_ones(size: u32) -> u64 {
    if size == 64 {
        u64::MAX
    } else {
        (1 << size) - 1
    }
}

/// The bytes every check starts from: the fixed fields at their values, an
/// enumerated field whose 0 has no name at its first value, the rest 0.
fn base(s: &'static Struct) -> Vec<u8> {
    let mut out = vec![0u8; s.size];
    for f in s.fields {
        if let Some(exact) = f.exact {
            put(&mut out, f.start, f.size, exact);
        } else if let Kind::Enum(e) = f.kind
            && e.name_of(0).is_none()
        {
            put(&mut out, f.start, f.size, e.values[0].1);
        }
    }
    out
}

fn overlaps(a: &cmdbuf::Field, b: &cmdbuf::Field) -> bool {
    a.start < b.start + b.size && b.start < a.start + a.size
}

/// The raw values a field is tried at.
fn tries(f: &cmdbuf::Field) -> Vec<u64> {
    match f.kind {
        Kind::Enum(e) => e
            .values
            .iter()
            .map(|(_, v)| *v)
            .filter(|v| *v <= all_ones(f.size))
            .collect(),
        _ => {
            let mut v = vec![
                0,
                1,
                all_ones(f.size),
                0x5a5a_5a5a_5a5a_5a5a & all_ones(f.size),
            ];
            v.dedup();
            v
        }
    }
}

fn check(name: &str, size: usize) {
    let s = by_name(name);
    assert_eq!(s.size, size, "the size of {name}");
    for (n, f) in s.fields.iter().enumerate() {
        assert!((1..=64).contains(&f.size), "{name}: {}", f.name);
        assert!(
            (f.start + f.size) as usize <= size * 8,
            "{name}: {} runs past the structure",
            f.name
        );
        assert!(
            s.fields[..n].iter().all(|g| g.name != f.name),
            "{name}: two fields named {}",
            f.name
        );
        if matches!(f.kind, Kind::Bool) {
            assert_eq!(f.size, 1, "{name}: the flag {} is one bit", f.name);
        }
    }
    let zero = base(s);
    let read = s.unpack(&zero).unwrap_or_else(|e| panic!("{name}: {e}"));
    // A short buffer is refused.
    assert!(s.unpack(&zero[..size - 1]).is_err(), "{name}: short");

    for f in s.fields {
        if f.exact.is_some() {
            continue;
        }
        for raw in tries(f) {
            let mut bytes = zero.clone();
            put(&mut bytes, f.start, f.size, raw);
            // A field that another overlaps can break that one's rules;
            // those are tried alone where the others allow.
            let Ok(u) = s.unpack(&bytes) else {
                assert!(
                    s.fields.iter().any(|g| !std::ptr::eq(g, f)
                        && overlaps(f, g)
                        && (g.exact.is_some() || matches!(g.kind, Kind::Enum(_)))),
                    "{name}: {} at {raw:#x} refused",
                    f.name
                );
                continue;
            };
            assert_eq!(
                u.get(f.name),
                f.decode(raw),
                "{name}: {} at {raw:#x}",
                f.name
            );
            // The modifier's two ways agree.
            let fits = match f.modifier {
                Modifier::Log2 => raw < 64,
                Modifier::Shr(n) => f.size + n <= 64 || raw >> (64 - n) == 0,
                _ => true,
            };
            if fits {
                assert_eq!(
                    f.encode(f.decode(raw)),
                    Some(raw),
                    "{name}: {} encodes {raw:#x} back",
                    f.name
                );
            }
            // The fields it does not overlap still read as before.
            for g in s.fields.iter().filter(|g| !overlaps(f, g)) {
                assert_eq!(u.get(g.name), read.get(g.name), "{name}: {} moved", g.name);
            }
        }
        if let Kind::Enum(e) = f.kind
            && let Some(bad) = (0..=all_ones(f.size).min(0xff)).find(|v| e.name_of(*v).is_none())
        {
            let mut bytes = zero.clone();
            put(&mut bytes, f.start, f.size, bad);
            assert!(s.unpack(&bytes).is_err(), "{name}: {} at {bad:#x}", f.name);
        }
    }
    for f in s.fields {
        if let Some(exact) = f.exact {
            let mut bytes = zero.clone();
            put(&mut bytes, f.start, f.size, exact ^ 1);
            let held = !cmdbuf::NOT_HELD.contains(&(name, f.name));
            assert_eq!(s.unpack(&bytes).is_err(), held, "{name}: fixed {}", f.name);
        }
    }
    for bit in 0..size as u32 * 8 {
        if s.fields
            .iter()
            .all(|f| bit < f.start || bit >= f.start + f.size)
        {
            let mut bytes = zero.clone();
            put(&mut bytes, bit, 1, 1);
            let unread = cmdbuf::UNREAD.contains(&(name, bit));
            assert_eq!(
                s.unpack(&bytes).is_err(),
                !unread,
                "{name}: bit {bit} has no field"
            );
        }
    }
}

macro_rules! structures {
    ($($test:ident: $name:literal, $size:literal;)*) => {
        $(
            #[test]
            fn $test() {
                check($name, $size);
            }
        )*

        /// Every structure of the table has its test above, and there are
        /// 84 (GF11).
        #[test]
        fn every_structure_of_the_table_has_a_test() {
            let tested = [$($name),*];
            assert_eq!(tested.len(), 84);
            assert_eq!(STRUCTS.len(), 84);
            for s in &STRUCTS {
                assert!(tested.contains(&s.name), "{} has no test", s.name);
            }
        }
    };
}

structures! {
    cf_binding_header: "CF binding header", 4;
    cf_binding: "CF binding", 4;
    sparse_block: "Sparse block", 4;
    pbe: "PBE", 24;
    texture: "Texture", 24;
    sampler: "Sampler", 8;
    border: "Border", 16;
    scissor: "Scissor", 16;
    depth_bias: "Depth bias", 12;
    counts: "Counts", 4;
    ppp_header: "PPP Header", 4;
    region_clip: "Region clip", 8;
    viewport_control: "Viewport control", 4;
    viewport: "Viewport", 24;
    fragment_face: "Fragment face", 4;
    fragment_face_2: "Fragment face 2", 4;
    fragment_stencil: "Fragment stencil", 4;
    fragment_control: "Fragment control", 4;
    fragment_occlusion_query: "Fragment occlusion query", 4;
    fragment_occlusion_query_2: "Fragment occlusion query 2", 4;
    w_clamp: "W Clamp", 4;
    cull: "Cull", 4;
    cull_2: "Cull 2", 4;
    varying_counts: "Varying Counts", 4;
    varying_2: "Varying 2", 8;
    output_select: "Output Select", 4;
    output_unknown: "Output Unknown", 4;
    output_size: "Output Size", 4;
    depth_bias_scissor: "Depth bias/Scissor", 4;
    fragment_shader_word_0: "Fragment Shader Word 0", 4;
    fragment_shader_word_1: "Fragment Shader Word 1", 4;
    fragment_shader_word_2: "Fragment Shader Word 2", 4;
    fragment_shader_word_3: "Fragment Shader Word 3", 4;
    usc_uniform: "USC Uniform", 8;
    usc_uniform_high: "USC Uniform High", 8;
    usc_texture: "USC Texture", 8;
    usc_sampler: "USC Sampler", 8;
    usc_shared: "USC Shared", 4;
    usc_shader: "USC Shader", 6;
    usc_registers: "USC Registers", 4;
    usc_no_preshader: "USC No Preshader", 2;
    usc_preshader: "USC Preshader", 8;
    usc_fragment_properties: "USC Fragment Properties", 4;
    ppp_state: "PPP State", 8;
    vdm_barrier: "VDM Barrier", 4;
    vdm_state: "VDM State", 4;
    vdm_state_restart_index: "VDM State Restart Index", 4;
    vdm_state_vertex_shader_word_0: "VDM State Vertex Shader Word 0", 4;
    vdm_state_vertex_shader_word_1: "VDM State Vertex Shader Word 1", 4;
    vdm_state_vertex_outputs: "VDM State Vertex Outputs", 4;
    vdm_state_tessellation: "VDM State Tessellation", 4;
    vdm_state_tessellation_scale: "VDM State Tessellation Scale", 4;
    vdm_state_vertex_unknown: "VDM State Vertex Unknown", 4;
    index_list: "Index List", 4;
    index_list_buffer_lo: "Index List: Buffer lo", 4;
    index_list_count: "Index List: Count", 4;
    index_list_instances: "Index List: Instances", 4;
    index_list_start: "Index List: Start", 4;
    index_list_buffer_size: "Index List: Buffer size", 4;
    index_list_indirect_buffer: "Index List: Indirect buffer", 8;
    vdm_stream_link: "VDM Stream Link", 8;
    vdm_tessellate: "VDM Tessellate", 4;
    vdm_tessellate_factor_buffer: "VDM Tessellate: Factor buffer", 4;
    vdm_tessellate_patch_count: "VDM Tessellate: Patch count", 4;
    vdm_tessellate_instance_count: "VDM Tessellate: Instance count", 4;
    vdm_tessellate_base_patch: "VDM Tessellate: Base patch", 4;
    vdm_tessellate_base_instance: "VDM Tessellate: Base instance", 4;
    vdm_tessellate_instance_stride: "VDM Tessellate: Instance stride", 4;
    vdm_tessellate_indirect: "VDM Tessellate: Indirect", 12;
    vdm_tessellate_factor_buffer_size: "VDM Tessellate: Factor buffer size", 4;
    vdm_stream_terminate: "VDM Stream Terminate", 32;
    cdm_launch_word_0: "CDM Launch Word 0", 4;
    cdm_launch_word_1: "CDM Launch Word 1", 4;
    cdm_unk_g14x: "CDM Unk G14X", 8;
    cdm_indirect: "CDM Indirect", 8;
    cdm_global_size: "CDM Global size", 12;
    cdm_local_size: "CDM Local size", 12;
    cdm_barrier: "CDM Barrier", 4;
    cdm_stream_link: "CDM Stream Link", 8;
    cdm_stream_terminate: "CDM Stream Terminate", 8;
    cdm_stream_return: "CDM Stream Return", 8;
    zls_control: "ZLS Control", 8;
    cr_isp_zls_pixels: "CR ISP ZLS Pixels", 4;
    cr_ppp_control: "CR PPP Control", 4;
}

fn word(value: u32) -> [u8; 4] {
    value.to_le_bytes()
}

/// The barrier Mesa puts first in a batch (`agx_batch_init_state`): the
/// USC cache invalidated.
#[test]
fn mesas_first_barrier_reads_back() {
    let bytes = word(1 << 29 | 1 << 3);
    let b = by_name("VDM Barrier").unpack(&bytes).unwrap();
    assert!(b.flag("USC cache inval"));
    assert!(!b.flag("Returns"));
}

/// The VDM state update of a changed vertex shader (`agx_encode_state`):
/// words 0 and 1, the outputs and the vertex control word.
#[test]
fn a_vertex_shader_state_update_reads_back() {
    let bytes = word(2 << 29 | 0b10_1110);
    let s = by_name("VDM State").unpack(&bytes).unwrap();
    for (flag, set) in [
        ("Restart index present", false),
        ("Vertex shader word 0 present", true),
        ("Vertex shader word 1 present", true),
        ("Vertex outputs present", true),
        ("Tessellation present", false),
        ("Vertex unknown present", true),
        ("Tessellation scale present", false),
    ] {
        assert_eq!(s.flag(flag), set, "{flag}");
    }
    // 64 uniform halves (1 group), 16 preshader registers (1), samplers
    // "4 compact" (1), no textures.
    let bytes = word(1 << 1 | 1 << 9 | 1 << 12);
    let w = by_name("VDM State Vertex Shader Word 0")
        .unpack(&bytes)
        .unwrap();
    assert_eq!(w.get("Uniform register count"), 64);
    assert_eq!(w.get("Preshader register count"), 16);
    assert_eq!(w.get("Sampler state register count"), 1);
    // A field of `groups` at 0 is its whole range: 8 groups of 64.
    assert_eq!(w.get("Texture state register count"), 32 * 8);
    // The pipeline's address in units of 64 bytes.
    let bytes = word(0x1234 << 6);
    let w = by_name("VDM State Vertex Shader Word 1")
        .unpack(&bytes)
        .unwrap();
    assert_eq!(w.get("Pipeline"), 0x1234 << 6);
}

/// `glDrawArrays(GL_TRIANGLES, 0, 3)`: a direct index list with its count,
/// instances and start (`agx_vdm_draw`).
#[test]
fn a_direct_draw_of_three_vertices_reads_back() {
    let bytes = word(3 << 29 | 0b111 << 22 | 6 << 8);
    let l = by_name("Index List").unpack(&bytes).unwrap();
    assert_eq!(l.get("Primitive"), 6);
    assert_eq!(cmdbuf::PRIMITIVE.name_of(6), Some("Triangles"));
    assert!(l.flag("Index count present"));
    assert!(l.flag("Instance count present"));
    assert!(l.flag("Start present"));
    assert!(!l.flag("Index buffer present"));
    // A primitive with no name is refused.
    assert!(
        by_name("Index List")
            .unpack(&word(3 << 29 | 2 << 8))
            .is_err()
    );
    // An index buffer of 6 bytes rounded to 8, held in units of 4.
    let bytes = word(2);
    let s = by_name("Index List: Buffer size").unpack(&bytes).unwrap();
    assert_eq!(s.get("Size"), 8);
}

/// A PPP state update: the record's address in two parts and its size in
/// words (`agx_ppp_fini`).
#[test]
fn a_ppp_state_update_reads_back() {
    let mut bytes = word(0x01 | 5 << 8).to_vec();
    bytes.extend_from_slice(&word(0x2345_6780));
    let p = by_name("PPP State").unpack(&bytes).unwrap();
    assert_eq!(
        p.get("Pointer (hi)") << 32 | p.get("Pointer (lo)"),
        0x1_2345_6780
    );
    assert_eq!(p.get("Size (words)"), 5);
    // A block type other than its own is refused.
    let mut bad = bytes.clone();
    bad[3] = 1 << 5;
    assert!(by_name("PPP State").unpack(&bad).is_err());
}

/// A stream link with a return, to a 40-bit address.
#[test]
fn a_stream_link_reads_back() {
    let mut bytes = word(4 << 29 | 1 << 28 | 0x12).to_vec();
    bytes.extend_from_slice(&word(0x3456_7890));
    let l = by_name("VDM Stream Link").unpack(&bytes).unwrap();
    assert_eq!(
        l.get("Target hi") << 32 | l.get("Target lo"),
        0x12_3456_7890
    );
    assert!(l.flag("With return"));
}

/// A viewport of 100 by 70 pixels, as Gallium's viewport transform gives
/// it: translate and scale of half the size, and of half the depth range.
#[test]
fn a_viewport_reads_back() {
    let mut bytes = Vec::new();
    for v in [50.0f32, 50.0, 35.0, -35.0, 0.5, 0.5] {
        bytes.extend_from_slice(&v.to_le_bytes());
    }
    let v = by_name("Viewport").unpack(&bytes).unwrap();
    assert_eq!(v.float("Translate X"), 50.0);
    assert_eq!(v.float("Scale Y"), -35.0);
    assert_eq!(v.float("Scale Z"), 0.5);
    // A scissor of the same size.
    let mut bytes = word(100).to_vec();
    bytes.extend_from_slice(&word(70));
    bytes.extend_from_slice(&0.0f32.to_le_bytes());
    bytes.extend_from_slice(&1.0f32.to_le_bytes());
    let s = by_name("Scissor").unpack(&bytes).unwrap();
    assert_eq!((s.get("Min X"), s.get("Max X")), (0, 100));
    assert_eq!((s.get("Min Y"), s.get("Max Y")), (0, 70));
    assert_eq!(s.float("Max Z"), 1.0);
}

/// The tessellation scale is an IEEE half.
#[test]
fn a_half_reads_back() {
    let bytes = word(0x3c00);
    let s = by_name("VDM State Tessellation Scale")
        .unpack(&bytes)
        .unwrap();
    assert_eq!(s.float("Scale"), 1.0);
    assert_eq!(cmdbuf::half(0xc000), -2.0);
    assert_eq!(cmdbuf::half(0x0001), 2f32.powi(-24));
    // The sampler's levels of detail are in 1/64.
    let bytes = (64u64 << 10).to_le_bytes();
    let s = by_name("Sampler").unpack(&bytes).unwrap();
    assert_eq!(s.float("Maximum LOD"), 1.0);
}

/// The USC words that `target.rs` reads on its own (GZ5, GZ6) read the same
/// through the table.
#[test]
fn the_usc_words_of_target_rs_read_the_same_through_the_table() {
    let bytes = target::encode_uniform_word(4, 8, 0x1_0000_0040);
    let u = by_name("USC Uniform").unpack(&bytes).unwrap();
    let list = target::usc_list(&[&bytes[..], &[target::usc::NO_PRESHADER, 0]].concat()).unwrap();
    assert_eq!(u.get("Start (halfs)"), u64::from(list.uniforms[0].start));
    assert_eq!(u.get("Size (halfs)"), u64::from(list.uniforms[0].size));
    assert_eq!(u.get("Buffer"), list.uniforms[0].buffer);

    let bytes = target::encode_texture_word(3, 2, 0x2_0000_0008);
    let t = by_name("USC Texture").unpack(&bytes).unwrap();
    assert_eq!((t.get("Start"), t.get("Count")), (3, 2));
    assert_eq!(t.get("Buffer"), 0x2_0000_0008);
    // A uniform word with the size field 0 is 64 halves (`groups(1)`).
    let bytes = target::encode_uniform_word(0, 64, 0x40);
    let u = by_name("USC Uniform").unpack(&bytes).unwrap();
    assert_eq!(u.get("Size (halfs)"), 64);
}

/// A PBE that `target::encode_pbe` writes reads the same through the
/// table: a linear RGBA8 target of 100 by 70, and a GPU-tiled one.
#[test]
fn a_pbe_of_target_rs_reads_the_same_through_the_table() {
    use target::values::{R8G8B8A8, UNORM};
    let pbe = by_name("PBE");
    let linear = target::encode_pbe(
        R8G8B8A8,
        UNORM,
        [0, 1, 2, 3],
        100,
        70,
        0x1_2345_6780,
        target::Layout::Linear { stride: 512 },
    );
    let p = pbe.unpack(&linear).unwrap();
    assert_eq!(cmdbuf::LAYOUT.name_of(p.get("Layout")), Some("Linear"));
    assert_eq!(
        cmdbuf::CHANNELS.name_of(p.get("Channels")),
        Some("R8G8B8A8")
    );
    assert_eq!((p.get("Width"), p.get("Height")), (100, 70));
    assert_eq!(p.get("Buffer"), 0x1_2345_6780);
    // The stride of a linear PBE is written less 4 (GZ5).
    assert_eq!(p.get("Stride"), 512 - 4);
    let tiled = target::encode_pbe(
        R8G8B8A8,
        UNORM,
        [2, 1, 0, 3],
        8,
        8,
        0x4000,
        target::Layout::GpuTiled,
    );
    let p = pbe.unpack(&tiled).unwrap();
    assert_eq!(cmdbuf::LAYOUT.name_of(p.get("Layout")), Some("GPU"));
    assert_eq!((p.get("Levels"), p.get("Layers")), (1, 1));
    assert_eq!(p.get("Swizzle R"), 2);
}

/// `pack` writes what `unpack` reads, and refuses a value its field cannot
/// hold.
#[test]
fn pack_writes_what_unpack_reads() {
    let s = by_name("Index List");
    let bytes = s.pack(&[("Primitive", 6), ("Index count present", 1)]);
    assert_eq!(bytes, word(3 << 29 | 1 << 22 | 6 << 8));
    let s = by_name("Counts");
    let bytes = s.pack(&[("Uniform register count", 128)]);
    assert_eq!(s.unpack(&bytes).unwrap().get("Uniform register count"), 128);
    let f = s.field("Uniform register count");
    assert_eq!(f.encode(100), None);
    assert_eq!(f.encode(0), None);
    // The whole range is the encoding 0.
    assert_eq!(f.encode(512), Some(0));
    let f = by_name("Sampler").field("Maximum anisotropy");
    assert_eq!(f.encode(16), Some(4));
    assert_eq!(f.encode(3), None);
}

/// YC5 Q2 (operator, 2026-12-20), mark TR: bit 7 of `Cull 2`, which no
/// field of Mesa's `cmdbuf.xml` covers, is taken unread. Apple's driver set
/// it in the PPP record of our clear and triangle passes (G18, run s4). The
/// word is our own: the table's `Cull 2` with `Clamp W` and that bit set.
#[test]
fn bit_7_of_cull_2_is_taken_unread() {
    let s = by_name("Cull 2");
    let mut bytes = s.pack(&[("Clamp W", 1)]);
    put(&mut bytes, 7, 1, 1);
    let u = s.unpack(&bytes).unwrap();
    assert_eq!(u.get("Clamp W"), 1);
    for f in [
        "Draw clipped edges",
        "Needs Primitive ID",
        "Rasterizer discard",
    ] {
        assert_eq!(u.get(f), 0, "{f}");
    }
    // Its neighbours stay refused.
    for bit in [4, 6] {
        let mut bytes = s.pack(&[]);
        put(&mut bytes, bit, 1, 1);
        assert!(s.unpack(&bytes).is_err(), "Cull 2 bit {bit}");
    }
}

/// G31 (card #2918, GPU YC12, Q9 = O1), mark TR: bits 20 and 23 of
/// `Fragment control`, which no field of Mesa's `cmdbuf.xml` covers, are
/// taken unread. Seen in the PPP records of the window server's draws in
/// the YC10 run r3. The word is our own: the table's `Fragment control`
/// with `Scissor enable` and those bits set.
#[test]
fn bits_20_and_23_of_fragment_control_are_taken_unread() {
    let s = by_name("Fragment control");
    let plain = s.pack(&[("Scissor enable", 1)]);
    let mut bytes = plain.clone();
    put(&mut bytes, 20, 1, 1);
    put(&mut bytes, 23, 1, 1);
    let (u, p) = (s.unpack(&bytes).unwrap(), s.unpack(&plain).unwrap());
    for f in s.fields {
        assert_eq!(u.get(f.name), p.get(f.name), "{}", f.name);
    }
    // The bits beside them that no field covers stay refused.
    for bit in [22, 24] {
        let mut bytes = plain.clone();
        put(&mut bytes, bit, 1, 1);
        assert!(s.unpack(&bytes).is_err(), "Fragment control bit {bit}");
    }
}

/// The structure `name` with `values` and with `bits` set reads as it does
/// without them, and each of `refused`, bits beside them that no field
/// covers either, stays refused.
fn bits_are_unread(name: &str, values: &[(&str, u64)], bits: &[u32], refused: &[u32]) {
    let s = by_name(name);
    let plain = s.pack(values);
    let mut bytes = plain.clone();
    for bit in bits {
        put(&mut bytes, *bit, 1, 1);
    }
    let (u, p) = (s.unpack(&bytes).unwrap(), s.unpack(&plain).unwrap());
    for f in s.fields {
        assert_eq!(u.get(f.name), p.get(f.name), "{name}: {}", f.name);
    }
    for bit in refused {
        let mut bytes = plain.clone();
        put(&mut bytes, *bit, 1, 1);
        assert!(s.unpack(&bytes).is_err(), "{name} bit {bit}");
    }
}

/// G38 (card #2918, GPU YC12, the rule of Q9 = O1), mark TR: bits 28 to 30
/// of `Fragment face`, which no field of Mesa's `cmdbuf.xml` covers, are
/// taken unread. Seen in the PPP records of the window server's draws in
/// the YC10 run s2 and the YC12 run kyp2. The word is our own.
#[test]
fn bits_28_to_30_of_fragment_face_are_taken_unread() {
    let values = [("Stencil reference", 5), ("Depth function", 3)];
    bits_are_unread("Fragment face", &values, &[28, 29, 30], &[20, 27, 31]);
}

/// G42 (card #2918, GPU YC12, the rule of Q9 = O1), mark TR: bits 8 to 11
/// of `Fragment face 2`, which no field of Mesa's `cmdbuf.xml` covers, are
/// taken unread. Seen in the PPP records of the window server's draws in
/// the YC12 run kyp2. The word is our own.
#[test]
fn bits_8_to_11_of_fragment_face_2_are_taken_unread() {
    let values = [("Disable depth write", 1), ("Depth function", 7)];
    bits_are_unread("Fragment face 2", &values, &[8, 9, 10, 11], &[7, 12, 27]);
}

/// G60 (card #2943, GPU YC18, Q9 = O1 and question 19 of the operator),
/// mark TR: fourteen more bits of `Cull 2`, which no field of Mesa's
/// `cmdbuf.xml` covers, are taken unread by the reader. Seen in the PPP
/// records of the window server's draws of rectangles. The word is our own.
#[test]
fn the_bits_of_cull_2_beside_its_fields_are_taken_unread() {
    let values = [("Clamp W", 1), ("Needs Primitive ID", 1)];
    let bits = [3, 8, 10, 13, 14, 15, 18, 19, 20, 21, 25, 26, 27, 28];
    bits_are_unread("Cull 2", &values, &bits, &[2, 11, 16, 22, 24, 29]);
}

/// G381 (card #3002, GPU YC26, Q9 = O1 of the operator), mark TR: bit 0 of
/// `CDM Launch Word 1`, below its `Pipeline`, is taken unread. The word is
/// our own.
#[test]
fn bit_0_of_cdm_launch_word_1_is_taken_unread() {
    bits_are_unread("CDM Launch Word 1", &[("Pipeline", 0x1140)], &[0], &[2, 5]);
}

/// G444 (card #3018, GPU YC27, Q9 = O1 of the operator), mark TR: so is
/// bit 1.
#[test]
fn bit_1_of_cdm_launch_word_1_is_taken_unread() {
    bits_are_unread("CDM Launch Word 1", &[("Pipeline", 0x1140)], &[1], &[2, 5]);
}

/// G44 and G61 (card #2943, GPU YC18), mark TR: the object type and the
/// primitive of the window server's rectangles have a name. The values
/// beside them stay without one.
#[test]
fn the_rectangles_have_an_object_type_and_a_primitive() {
    assert_eq!(cmdbuf::OBJECT_TYPE.name_of(0x7), Some("Rectangle"));
    assert_eq!(cmdbuf::OBJECT_TYPE.name_of(0x6), None);
    assert_eq!(cmdbuf::PRIMITIVE.name_of(0xd), Some("Rectangles"));
    assert_eq!(cmdbuf::PRIMITIVE.name_of(0xc), None);
}

/// The bits taken unread, all of them: a new one is a decision.
#[test]
fn the_unread_bits_are_those_the_operator_took() {
    assert_eq!(
        cmdbuf::UNREAD,
        &[
            ("CDM Launch Word 1", 0),
            ("CDM Launch Word 1", 1),
            ("Cull 2", 3),
            ("Cull 2", 7),
            ("Cull 2", 8),
            ("Cull 2", 10),
            ("Cull 2", 13),
            ("Cull 2", 14),
            ("Cull 2", 15),
            ("Cull 2", 18),
            ("Cull 2", 19),
            ("Cull 2", 20),
            ("Cull 2", 21),
            ("Cull 2", 25),
            ("Cull 2", 26),
            ("Cull 2", 27),
            ("Cull 2", 28),
            ("Fragment control", 20),
            ("Fragment control", 23),
            ("Fragment face", 28),
            ("Fragment face", 29),
            ("Fragment face", 30),
            ("Fragment face 2", 8),
            ("Fragment face 2", 9),
            ("Fragment face 2", 10),
            ("Fragment face 2", 11),
            ("VDM State Vertex Unknown", 2),
        ]
    );
}

/// G35 (card #2918, GPU YC12, Q10 = O1), mark TR: `Fragment control` with
/// `Unk 1` 0, where Mesa's `cmdbuf.xml` fixes it at 1. Seen in the PPP
/// records of the window server's draws in the YC10 run q1. The word is our
/// own: the table's `Fragment control` with `Scissor enable`.
#[test]
fn fragment_control_with_unk_1_clear_is_accepted() {
    let s = by_name("Fragment control");
    let plain = s.pack(&[("Scissor enable", 1)]);
    assert_eq!(s.unpack(&plain).unwrap().get("Unk 1"), 1);
    let mut bytes = plain.clone();
    put(&mut bytes, 9, 1, 0);
    let (u, p) = (s.unpack(&bytes).unwrap(), s.unpack(&plain).unwrap());
    assert_eq!(u.get("Unk 1"), 0);
    for f in s.fields.iter().filter(|f| f.name != "Unk 1") {
        assert_eq!(u.get(f.name), p.get(f.name), "{}", f.name);
    }
    // The one fixed field that is not held.
    assert_eq!(cmdbuf::NOT_HELD, &[("Fragment control", "Unk 1")]);
}
