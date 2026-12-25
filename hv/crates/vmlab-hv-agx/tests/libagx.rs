//! The harness of GD16 for GZ17b (`hv/docs/plans/phase-asahi/GS1-GPU.md`,
//! GF26): Mesa's own kernels, the 29 of `libagx`, each against a reference
//! of ours on the host CPU, written from what the kernel is for.
//!
//! The corpus `tests/corpus/libagx.jsonl.gz` is made by
//! `hv/scripts/agx-oracle.sh` (`agx-oracle/libagx.c` and `libagx.py`): one
//! line for each of the 62 variants that Mesa's build precompiles for the M1
//! (`libagx_g13g[]` of `libagx_shaders.c`), with the header of the variant
//! (offsets, workgroup size, bytes of local memory, the constants it maps as
//! uniforms), its code and Mesa's disassembly, and the packed structure of
//! the kernel's arguments from `libagx_shaders.h`. A launch uploads that
//! structure and maps it as uniforms from `u0` (`agx_usc_words_precomp`),
//! and the variant's constants at their base uniform.
//!
//! For every variant: D, every instruction's line equals Mesa's; T, the code
//! translates as a kernel of its workgroup size, or is refused by a name in
//! [`REFUSED`]. For each kernel of [`REFERENCES`]: E, the translation runs
//! on the executor over whole groups, with the global size of the launch in
//! its push constants, against a memory whose pages are found through the
//! address table of GD4, and every word of every page the launch maps
//! equals what the reference leaves in a copy of the same memory.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Read;
use std::sync::OnceLock;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, DeviceMemory, Grid};
use vmlab_hv_agx::isa::Instr;
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{
    Bindings, Class, KEPT_PAGES, KERNEL_PUSH_BYTES, PAGE, Stage, TABLE_SECOND, TABLE_TOP, translate,
};

/// The variants and kernels of mesa-26.3.1 (fec8830e) for the G13G.
const VARIANTS: usize = 62;
const KERNELS: usize = 29;
/// The kernels whose variants the translation or the decoder refuses, and
/// the words of the refusal. None is refused by GR10.
const REFUSED: &[(&str, &str)] = &[
    // The helper of GX6: its doorbells and stack maps are not decoded.
    ("helper", "no instruction of the table matches"),
];
/// The variants that translate.
const TRANSLATED: usize = 61;
/// A word nothing wrote.
const UNWRITTEN: u32 = 0xdead_beef;
/// Where the translation's memory keeps the address table, the zero bytes
/// and the pages.
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const PAGES: u64 = 0x4000_0000;
/// The uniform file of a launch: 512 halves.
const UNIFORM_HALVES: usize = 512;

fn corpus() -> &'static [Value] {
    static CORPUS: OnceLock<Vec<Value>> = OnceLock::new();
    CORPUS.get_or_init(|| {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus/libagx.jsonl.gz");
        let mut text = String::new();
        flate2::read::GzDecoder::new(std::fs::File::open(path).expect(path))
            .read_to_string(&mut text)
            .expect("the corpus");
        text.lines()
            .map(|l| serde_json::from_str(l).expect("a JSON line"))
            .collect()
    })
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn num(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or_else(|| panic!("{k}"))
}

/// The name of a variant: the kernel, and the index of its variant.
fn label(p: &Value) -> String {
    match p["variant"].as_u64() {
        Some(v) => format!("{}_{v}", p["name"].as_str().unwrap()),
        None => p["name"].as_str().unwrap().to_string(),
    }
}

fn program_of(p: &Value) -> Program {
    let code = hex(p["code"].as_str().unwrap());
    let preamble = p["has_preamble"]
        .as_bool()
        .unwrap()
        .then(|| num(p, "preamble_offset") as usize);
    decode_program(&code, preamble, num(p, "main_offset") as usize)
        .unwrap_or_else(|e| panic!("{}: {e}", label(p)))
}

fn check_disasm(program: &[Instr], mesa: &str, what: &str) {
    let ours: Vec<String> = program.iter().map(|i| i.disasm(i.offset)).collect();
    let theirs: Vec<&str> = mesa.lines().collect();
    assert_eq!(
        ours.len(),
        theirs.len(),
        "{what}: ours\n{}\nMesa's\n{mesa}",
        ours.join("\n")
    );
    for (o, t) in ours.iter().zip(&theirs) {
        assert_eq!(o.trim_end(), t.trim_end(), "{what}");
    }
}

fn local_of(p: &Value) -> [u32; 3] {
    let l: Vec<u32> = p["local"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u32)
        .collect();
    [l[0], l[1], l[2]]
}

/// The bindings of a variant's launch: its local size and memory, and for
/// `decompress` the compressed image's texture descriptor in state slot 0
/// and the uncompressed image's PBE descriptor in slot 1, which its
/// preamble loads from the launch's `images` (GZ17c).
fn bindings_of(p: &Value) -> Bindings {
    let mut bindings = Bindings {
        local_size: local_of(p),
        local_bytes: num(p, "local_bytes") as u32,
        ..Bindings::default()
    };
    if p["name"] == "decompress" {
        bindings.textures = vec![(0, Class::Uint)];
        bindings.images = vec![(1, Class::Uint)];
    }
    bindings
}

fn translate_of(p: &Value) -> Result<vmlab_hv_agx::translate::Translation, String> {
    translate(&program_of(p), Stage::Kernel, &bindings_of(p)).map_err(|e| e.to_string())
}

/// Guest memory by GPU address, a word for each four bytes of a mapped page.
#[derive(Clone, Default, PartialEq)]
struct Gpu(BTreeMap<u64, u32>);

impl Gpu {
    /// Map the pages under `[va, va + len)`, their words unwritten.
    fn map(&mut self, va: u64, len: u64) {
        let first = va & !(PAGE - 1);
        let end = (va + len).div_ceil(PAGE) * PAGE;
        for a in (first..end).step_by(4) {
            self.0.entry(a).or_insert(UNWRITTEN);
        }
    }
    fn r32(&self, a: u64) -> u32 {
        assert!(a.is_multiple_of(4), "{a:#x}");
        *self.0.get(&a).unwrap_or_else(|| panic!("unmapped {a:#x}"))
    }
    fn w32(&mut self, a: u64, v: u32) {
        assert!(a.is_multiple_of(4), "{a:#x}");
        *self
            .0
            .get_mut(&a)
            .unwrap_or_else(|| panic!("unmapped {a:#x}")) = v;
    }
    fn r64(&self, a: u64) -> u64 {
        u64::from(self.r32(a)) | u64::from(self.r32(a + 4)) << 32
    }
    fn w64(&mut self, a: u64, v: u64) {
        self.w32(a, v as u32);
        self.w32(a + 4, (v >> 32) as u32);
    }
    fn r8(&self, a: u64) -> u8 {
        (self.r32(a & !3) >> (8 * (a & 3))) as u8
    }
    fn w8(&mut self, a: u64, v: u8) {
        let shift = 8 * (a & 3);
        let old = self.r32(a & !3) & !(0xff << shift);
        self.w32(a & !3, old | u32::from(v) << shift);
    }
    /// Map `words` at `va` and write them.
    fn put(&mut self, va: u64, words: &[u32]) {
        self.map(va, 4 * words.len() as u64);
        for (i, w) in words.iter().enumerate() {
            self.w32(va + 4 * i as u64, *w);
        }
    }
}

/// The texel of a generated image at a coordinate.
type Texels = fn([u32; 3]) -> [u32; 4];

/// The memory of the translation: the address table of GD4 at `TABLE`, the
/// zero bytes at `ZERO`, and the pages of [`Gpu`] in the reverse of their
/// order from `PAGES`.
struct Paged {
    table: Vec<u64>,
    pages: HashMap<u64, u64>,
    words: HashMap<u64, u32>,
    /// The texture a kernel reads, by its binding: a texel for each
    /// coordinate, generated (GZ17c).
    texture: Option<(u32, Texels)>,
    /// The image a kernel writes, by its binding, and the texels written.
    image: Option<u32>,
    written: BTreeMap<[u32; 3], [u32; 4]>,
    /// The stores of texels, a texel written twice counted twice.
    stores: usize,
}

impl Paged {
    fn new(gpu: &Gpu) -> Paged {
        let mut table = vec![0u64; TABLE_TOP as usize];
        let mut seconds: Vec<u64> = Vec::new();
        let mut pages = HashMap::new();
        let mut gpu_pages: Vec<u64> = gpu.0.keys().map(|a| a & !(PAGE - 1)).collect();
        gpu_pages.dedup();
        let n = gpu_pages.len() as u64;
        for (k, va) in gpu_pages.iter().enumerate() {
            let device = PAGES + (n - 1 - k as u64) * PAGE;
            pages.insert(*va, device);
            let top = (va >> 25) as usize & (TABLE_TOP as usize - 1);
            if table[top] == 0 {
                table[top] = TABLE + 8 * (TABLE_TOP + seconds.len() as u64 * TABLE_SECOND);
                seconds.push(top as u64);
            }
            let s = seconds.iter().position(|t| *t == top as u64).unwrap();
            let len = TABLE_TOP as usize + (s + 1) * TABLE_SECOND as usize;
            if table.len() < len {
                table.resize(len, 0);
            }
            let entry = TABLE_TOP as usize
                + s * TABLE_SECOND as usize
                + ((va >> 14) & (TABLE_SECOND - 1)) as usize;
            table[entry] = device;
        }
        let words = gpu
            .0
            .iter()
            .map(|(a, v)| (pages[&(a & !(PAGE - 1))] + (a & (PAGE - 1)), *v))
            .collect();
        Paged {
            table,
            pages,
            words,
            texture: None,
            image: None,
            written: BTreeMap::new(),
            stores: 0,
        }
    }

    /// The memory read back by GPU address.
    fn gpu(&self, like: &Gpu) -> Gpu {
        Gpu(like
            .0
            .keys()
            .map(|a| {
                (
                    *a,
                    self.words[&(self.pages[&(a & !(PAGE - 1))] + (a & (PAGE - 1)))],
                )
            })
            .collect())
    }
}

impl DeviceMemory for Paged {
    fn read(&self, a: u64) -> Option<u32> {
        if (TABLE..TABLE + 8 * self.table.len() as u64).contains(&a) {
            let e = self.table[((a - TABLE) / 8) as usize];
            return Some(if a.is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            });
        }
        if (ZERO..ZERO + 8).contains(&a) {
            return Some(0);
        }
        self.words.get(&a).copied()
    }
    fn write(&mut self, a: u64, v: u32) -> bool {
        match self.words.get_mut(&a) {
            Some(w) => {
                *w = v;
                true
            }
            None => false,
        }
    }
    fn texel(&self, binding: u32, coord: [u32; 3]) -> Option<[u32; 4]> {
        let (b, texel) = self.texture?;
        (b == binding).then(|| texel(coord))
    }
    fn write_texel(&mut self, binding: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
        if self.image != Some(binding) {
            return false;
        }
        self.written.insert(coord, texel);
        self.stores += 1;
        true
    }
}

/// The bytes of a kernel's argument structure, each field named by
/// `libagx_shaders.h` and written at its offset there in its width.
fn args(p: &Value, values: &[(&str, u64)]) -> Vec<u8> {
    let fields = p["args"].as_array().unwrap();
    let mut b = vec![0u8; num(p, "args_size") as usize];
    for (name, v) in values {
        let f = fields
            .iter()
            .find(|f| f["name"] == *name)
            .unwrap_or_else(|| panic!("{}: no argument {name}", label(p)));
        let width = match f["type"].as_str().unwrap() {
            "uint64_t" => 8,
            "uint32_t" => 4,
            "uint16_t" => 2,
            "uint8_t" => 1,
            t => panic!("{}: argument {name} of type {t}", label(p)),
        };
        let at = num(f, "offset") as usize;
        b[at..at + width].copy_from_slice(&v.to_le_bytes()[..width]);
    }
    b
}

/// The uniform words of a launch: the arguments from `u0`, and the
/// variant's constants from its base uniform (`agx_usc_immediates`).
fn uniforms(p: &Value, args: &[u8]) -> Vec<u32> {
    let mut halves = vec![0u16; UNIFORM_HALVES];
    for (i, c) in args.chunks(2).enumerate() {
        halves[i] = u16::from(c[0]) | c.get(1).map_or(0, |h| u16::from(*h) << 8);
    }
    let code = hex(p["code"].as_str().unwrap());
    let base = num(p, "rodata_base_uniform") as usize;
    let at = num(p, "rodata_offset") as usize;
    for i in 0..num(p, "rodata_size") as usize {
        halves[base + i] = u16::from_le_bytes([code[at + 2 * i], code[at + 2 * i + 1]]);
    }
    halves
        .chunks(2)
        .map(|h| u32::from(h[0]) | u32::from(h[1]) << 16)
        .collect()
}

fn push(global: [u32; 3]) -> Vec<u32> {
    let mut p = vec![TABLE as u32, (TABLE >> 32) as u32, ZERO as u32, 0];
    for g in global {
        p.extend([g, 0]);
    }
    // No bound of the steps of a thread, and no status word (#1882); no
    // save area, and no resumption (#1912); no computed texture (GZ28v);
    // the part's first group is 0 (GZ28y).
    p.extend([u32::MAX, u32::MAX, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    p.extend([0; 6]);
    // No record of the rows written (card #3010).
    p.extend([0; 2]);
    assert_eq!(p.len() * 4, KERNEL_PUSH_BYTES as usize);
    p
}

/// Run the variant's translation for a launch of `global` threads with
/// `args` on a copy of `gpu`, and give the memory it leaves.
fn launch(p: &Value, args: &[u8], global: [u32; 3], gpu: &Gpu) -> Gpu {
    let name = label(p);
    let t = translate_of(p).unwrap_or_else(|e| panic!("{name}: {e}"));
    let local = local_of(p);
    let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));
    let mut paged = Paged::new(gpu);
    exec::dispatch(
        &t.spirv,
        &Grid {
            groups,
            local,
            limit: None,
        },
        &uniforms(p, args),
        &push(global),
        &mut paged,
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    paged.gpu(gpu)
}

/// The layouts of the structures of libpoly and libagx that the kernels
/// reach through pointers (`tests/corpus/libagx_layout.json`, from
/// `agx-oracle/libagx.c --layout`).
fn layout() -> Value {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/corpus/libagx_layout.json"
    );
    serde_json::from_str(&std::fs::read_to_string(path).expect(path)).expect("the layouts")
}

/// The offset of `field` in `structure`, or its size for `sizeof`.
fn off(layout: &Value, structure: &str, field: &str) -> u64 {
    layout[structure][field]
        .as_u64()
        .unwrap_or_else(|| panic!("no {structure}.{field}"))
}

/// The buffers of a launch: each at its own GPU address, a megabyte apart.
fn buf(k: u64) -> u64 {
    0x10_0000_0000 + k * 0x10_0000
}

/// Generated words, as the compute corpus's `input`.
fn input(i: u64) -> u32 {
    (i as u32).wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995
}

/// The words the reference changed from `start`, after every mapped word
/// of the translation's memory is checked against the reference's.
fn compare(name: &str, start: &Gpu, ours: &Gpu, want: &Gpu) -> usize {
    for (a, w) in &want.0 {
        assert_eq!(
            ours.0[a], *w,
            "{name}: the word at {a:#x}: the translation {:#x}, the reference {w:#x}",
            ours.0[a]
        );
    }
    let changed = want.0.iter().filter(|(a, w)| start.0[a] != **w).count();
    assert!(changed > 0, "{name}: the reference changed nothing");
    changed
}

/// One launch of a variant against its reference: the words it changed.
fn check(p: &Value, a: &[u8], global: [u32; 3], gpu: &Gpu, want: &Gpu) -> usize {
    let ours = launch(p, a, global, gpu);
    compare(&label(p), gpu, &ours, want)
}

/// The primitives of `n` vertices of `prim` (`enum mesa_prim`) as GL
/// decomposes them, and of patches of `per_patch` vertices.
fn prims(prim: u64, n: u32, per_patch: u32) -> u32 {
    match prim {
        0 => n,
        1 => n / 2,
        2 => {
            if n >= 2 {
                n
            } else {
                0
            }
        }
        3 => n.saturating_sub(1),
        4 => n / 3,
        5 | 6 => n.saturating_sub(2),
        10 => n / 4,
        11 => n.saturating_sub(3),
        12 => n / 6,
        13 => {
            if n >= 6 {
                1 + (n - 6) / 2
            } else {
                0
            }
        }
        14 => n / per_patch,
        _ => panic!("no reference for the primitive {prim}"),
    }
}

/// The vertices of one primitive of `prim` once decomposed
/// (`mesa_vertices_per_prim`).
fn per_prim(prim: u64) -> u32 {
    match prim {
        0 => 1,
        1..=3 => 2,
        4..=6 => 3,
        10 | 11 => 4,
        12 | 13 => 6,
        _ => panic!("no reference for the primitive {prim}"),
    }
}

/// The vertex of the strip, loop or list `prim` that vertex `vert` of its
/// decomposed primitive `i` of `count` is, with the first or the last
/// vertex provoking, as GL and Vulkan order them.
fn vertex_of(prim: u64, first_provokes: bool, i: u32, vert: u32, count: u32) -> u32 {
    match prim {
        0 | 1 | 4 | 10 | 12 => i * per_prim(prim) + vert,
        // (0, 1), (1, 2), ..., (n - 1, 0).
        2 => {
            if i == count - 1 && vert == 1 {
                0
            } else {
                i + vert
            }
        }
        3 | 11 => i + vert,
        // An odd triangle swaps its two vertices that do not provoke.
        5 => {
            let provoking = if first_provokes { 0 } else { 2 };
            if i.is_multiple_of(2) || vert == provoking {
                i + vert
            } else {
                i + (3 - provoking) - vert
            }
        }
        // The fan's centre is the last vertex of each triangle, rotated to
        // the front when the first provokes.
        6 => {
            let vert = if first_provokes { (vert + 1) % 3 } else { vert };
            if vert == 0 { 0 } else { i + vert }
        }
        // The six cases of a triangle strip with adjacency (Vulkan 20.1.11),
        // rotated by two for an odd primitive when the last provokes.
        13 => {
            let (first, last, even) = (i == 0, i == count - 1, i.is_multiple_of(2));
            let even_or_first = even || first;
            let vert = if !first_provokes && !even_or_first {
                (vert + 4) % 6
            } else {
                vert
            };
            let offset: i64 = match vert {
                0 => 0,
                1 if first => 1,
                1 if even => -2,
                1 => 3,
                2 if even_or_first => 2,
                2 => 4,
                3 if last => 5,
                3 => 6,
                4 if even_or_first => 4,
                4 => 2,
                _ if even_or_first => 3,
                _ => -2,
            };
            (i64::from(i) * 2 + offset) as u32
        }
        _ => panic!("no reference for the primitive {prim}"),
    }
}

/// `libagx_fill`: each thread writes the value at its place.
fn ref_fill(p: &Value) -> usize {
    let n = 100;
    let mut gpu = Gpu::default();
    gpu.map(buf(0), 4 * 128);
    let mut want = gpu.clone();
    for i in 0..n {
        want.w32(buf(0) + 4 * i, 0xc0ff_ee11);
    }
    let a = args(p, &[("address", buf(0)), ("value", 0xc0ff_ee11)]);
    check(p, &a, [n as u32, 1, 1], &gpu, &want)
}

/// `libagx_copy_uint4`: each thread copies the 16 bytes at its place.
fn ref_copy_uint4(p: &Value) -> usize {
    let n = 70u64;
    let mut gpu = Gpu::default();
    gpu.map(buf(0), 16 * 96);
    gpu.put(buf(1), &(0..4 * 96).map(input).collect::<Vec<_>>());
    let mut want = gpu.clone();
    for i in 0..4 * n {
        want.w32(buf(0) + 4 * i, input(i));
    }
    let a = args(p, &[("dest", buf(0)), ("src", buf(1))]);
    check(p, &a, [n as u32, 1, 1], &gpu, &want)
}

/// `libagx_fill_uint4`: a layer of `x` four-word texels a row `y`, each
/// layer `layer_stride_uint4` texels after the last.
fn ref_fill_uint4(p: &Value) -> usize {
    let (w, h, stride) = (40u64, 3u64, 50u64);
    let mut gpu = Gpu::default();
    gpu.map(buf(0), 16 * stride * (h + 1));
    let mut want = gpu.clone();
    let v = [0x1111_1111, 0x2222_2222, 0x3333_3333, 0x4444_4444];
    for y in 0..h {
        for x in 0..w {
            for c in 0..4 {
                want.w32(buf(0) + 16 * (x + y * stride) + 4 * c, v[c as usize]);
            }
        }
    }
    let a = args(
        p,
        &[
            ("address", buf(0)),
            ("layer_stride_uint4", stride),
            ("a", u64::from(v[0])),
            ("b", u64::from(v[1])),
            ("c", u64::from(v[2])),
            ("d", u64::from(v[3])),
        ],
    );
    check(p, &a, [w as u32, h as u32, 1], &gpu, &want)
}

/// `libagx_predicate_indirect`: draw `i` copies its four words (five for
/// an indexed draw) from `in` with a stride, or writes zeros past the
/// count of draws.
fn ref_predicate_indirect(p: &Value) -> usize {
    let words = if p["variant"] == 1 { 5 } else { 4 };
    let (draws, count, stride) = (40u64, 23u32, 7u64);
    let mut gpu = Gpu::default();
    gpu.map(buf(0), 4 * words * 64);
    gpu.put(buf(1), &(0..stride * 64).map(input).collect::<Vec<_>>());
    gpu.put(buf(2), &[count]);
    let mut want = gpu.clone();
    for d in 0..draws {
        for i in 0..words {
            let v = if d < u64::from(count) {
                input(d * stride + i)
            } else {
                0
            };
            want.w32(buf(0) + 4 * (d * words + i), v);
        }
    }
    let a = args(
        p,
        &[
            ("out", buf(0)),
            ("in", buf(1)),
            ("draw_count", buf(2)),
            ("stride_el", stride),
        ],
    );
    check(p, &a, [draws as u32, 1, 1], &gpu, &want)
}

/// `libagx_draw_without_adj`: the draw without its adjacent vertices, and
/// for an indexed draw the index buffer moved to its first vertex.
fn ref_draw_without_adj(p: &Value) -> usize {
    let l = layout();
    let vp = |f| off(&l, "poly_vertex_params", f);
    let mut changed = 0;
    // (primitive, vertices, index size)
    for (prim, count, index_size) in [(13u64, 17u32, 2u64), (11, 9, 4), (10, 22, 0)] {
        let (range, first) = (300u64, 11u32);
        let mut gpu = Gpu::default();
        gpu.put(buf(1), &[count, 5, first, 77]);
        gpu.map(buf(0), 16);
        gpu.map(buf(2), off(&l, "poly_vertex_params", "sizeof"));
        let mut want = gpu.clone();
        let remapped = match prim {
            13 => 3 * (count.saturating_sub(4) / 2),
            11 => 2 * count.saturating_sub(3),
            _ => count / 2,
        };
        for (i, v) in [remapped, 5, 0, 0].iter().enumerate() {
            want.w32(buf(0) + 4 * i as u64, *v);
        }
        if index_size != 0 {
            want.w64(
                buf(2) + vp("index_buffer"),
                buf(3) + u64::from(first) * index_size,
            );
            want.w32(
                buf(2) + vp("index_buffer_range_el"),
                (range - u64::from(first)) as u32,
            );
        }
        let a = args(
            p,
            &[
                ("out", buf(0)),
                ("in", buf(1)),
                ("vp", buf(2)),
                ("index_buffer", buf(3)),
                ("index_buffer_range_el", range),
                ("index_size_B", index_size),
                ("prim", prim),
            ],
        );
        changed += check(p, &a, [1, 1, 1], &gpu, &want);
    }
    changed
}

/// Add `v` to each counter of `ptrs` that is not null.
fn count_into(want: &mut Gpu, ptrs: &[u64], v: u32) {
    for a in ptrs.iter().filter(|a| **a != 0) {
        let old = want.r32(*a);
        want.w32(*a, old.wrapping_add(v));
    }
}

/// `libagx_increment_ia`: the counters of input assembly for a draw.
fn ref_increment_ia(p: &Value) -> usize {
    let mut changed = 0;
    for (prim, nulls) in [(4u64, 0u64), (5, 0b01010), (14, 0b10001), (1, 0)] {
        let mut gpu = Gpu::default();
        let counters: Vec<u64> = (0..5)
            .map(|k| if nulls >> k & 1 == 1 { 0 } else { buf(k) })
            .collect();
        for (k, c) in counters.iter().enumerate() {
            if *c != 0 {
                gpu.put(*c, &[input(k as u64) & 0xffff]);
            }
        }
        let draw = [31u32, 3, 0, 0];
        gpu.put(buf(5), &draw);
        let mut want = gpu.clone();
        count_into(&mut want, &[counters[0], counters[2]], draw[0] * draw[1]);
        count_into(
            &mut want,
            &[counters[1], counters[3], counters[4]],
            prims(prim, draw[0], 4) * draw[1],
        );
        let a = args(
            p,
            &[
                ("ia_vertices", counters[0]),
                ("ia_primitives", counters[1]),
                ("vs_invocations", counters[2]),
                ("c_prims", counters[3]),
                ("c_invs", counters[4]),
                ("draw", buf(5)),
                ("prim", prim),
                ("verts_per_patch", 4),
            ],
        );
        changed += check(p, &a, [1, 1, 1], &gpu, &want);
    }
    changed
}

/// `libagx_increment_ia_restart`: the same counters for an indexed draw
/// with primitive restart, counted by one group of 1,024 threads: the
/// vertices that are not the restart index, and the primitives of each run
/// between two restarts.
fn ref_increment_ia_restart(p: &Value, prim: u64, index_size: u64, count: u32) -> usize {
    let restart: u32 = if index_size == 2 { 0xffff } else { 0xffff_ffff };
    let start = 6u32;
    let range = start + count + 5;
    let indices: Vec<u32> = (0..range)
        .map(|i| {
            if input(u64::from(i)).is_multiple_of(13) {
                restart
            } else {
                input(u64::from(i) + 1000) & 0x7fff
            }
        })
        .collect();
    let mut gpu = Gpu::default();
    let words: Vec<u32> = if index_size == 4 {
        indices.clone()
    } else {
        indices
            .chunks(2)
            .map(|c| c[0] | c.get(1).copied().unwrap_or(0) << 16)
            .collect()
    };
    gpu.put(buf(6), &words);
    for k in 0..5 {
        gpu.put(buf(k), &[100 * k as u32]);
    }
    let draw = [count, 3, start, 0, 0];
    gpu.put(buf(5), &draw);
    let mut want = gpu.clone();
    let window = &indices[start as usize..(start + count) as usize];
    let kept = window.iter().filter(|i| **i != restart).count() as u32;
    count_into(&mut want, &[buf(0), buf(2)], kept * draw[1]);
    let mut total = 0;
    let mut run = 0;
    for i in window {
        if *i == restart {
            total += prims(prim, run, 1);
            run = 0;
        } else {
            run += 1;
        }
    }
    total += prims(prim, run, 1);
    count_into(&mut want, &[buf(1), buf(3), buf(4)], total * draw[1]);
    let a = args(
        p,
        &[
            ("ia_vertices", buf(0)),
            ("ia_primitives", buf(1)),
            ("vs_invocations", buf(2)),
            ("c_prims", buf(3)),
            ("c_invs", buf(4)),
            ("draw", buf(5)),
            ("index_buffer", buf(6)),
            ("index_buffer_range_el", u64::from(range)),
            ("restart_index", u64::from(restart)),
            ("index_size_B", index_size),
            ("prim", prim),
            ("verts_per_patch", 1),
        ],
    );
    check(p, &a, [1024, 1, 1], &gpu, &want)
}

/// The inclusive prefix sum of word `word` of each of `len` rows of
/// `stride` words at `base`, in place.
fn prefix_sum(want: &mut Gpu, base: u64, len: u64, stride: u64, word: u64) {
    let mut sum = 0u32;
    for i in 0..len {
        let a = base + 4 * (i * stride + word);
        sum = sum.wrapping_add(want.r32(a));
        want.w32(a, sum);
    }
}

/// `libagx_prefix_sum_geom`: group `g` sums word `g` of the rows of the
/// geometry count buffer, over more rows than one group has threads.
fn ref_prefix_sum_geom(p: &Value) -> usize {
    let l = layout();
    let g = |f| off(&l, "poly_geometry_params", f);
    let (len, stride) = (2500u64, 2u64);
    let mut gpu = Gpu::default();
    gpu.put(
        buf(1),
        &(0..len * stride)
            .map(|i| input(i) & 0xff)
            .collect::<Vec<_>>(),
    );
    gpu.map(buf(0), g("sizeof"));
    gpu.w64(buf(0) + g("count_buffer"), buf(1));
    gpu.w32(buf(0) + g("input_primitives"), len as u32);
    gpu.w32(buf(0) + g("count_buffer_stride"), 4 * stride as u32);
    let mut want = gpu.clone();
    for word in 0..stride {
        prefix_sum(&mut want, buf(1), len, stride, word);
    }
    let a = args(p, &[("p", buf(0))]);
    check(p, &a, [1024 * stride as u32, 1, 1], &gpu, &want)
}

/// `libagx_prefix_sum_tess`: the prefix sum of the counts of the patches,
/// then one thread allocates the index buffer of their total from the heap
/// and writes the indexed draw, and the second variant counts the
/// primitives into the clipper statistics.
fn ref_prefix_sum_tess(p: &Value) -> usize {
    let l = layout();
    let t = |f| off(&l, "poly_tess_params", f);
    let h = |f| off(&l, "poly_heap", f);
    let stats = p["variant"] == 1;
    let mut changed = 0;
    for (patches, points, isolines) in [(1500u64, 0u32, 0u32), (37, 1, 0), (600, 0, 1)] {
        let mut gpu = Gpu::default();
        gpu.put(
            buf(1),
            &(0..patches).map(|i| input(i) % 40).collect::<Vec<_>>(),
        );
        gpu.map(buf(0), t("sizeof"));
        gpu.w64(buf(0) + t("counts"), buf(1));
        gpu.w32(buf(0) + t("nr_patches"), patches as u32);
        gpu.w64(buf(0) + t("heap"), buf(2));
        gpu.w64(buf(0) + t("out_draws"), buf(3));
        gpu.w32(buf(0) + t("points_mode"), points);
        gpu.w32(buf(0) + t("isolines"), isolines);
        gpu.map(buf(2), h("sizeof"));
        let (heap_base, bottom) = (buf(7), 0x1234u32);
        gpu.w64(buf(2) + h("base"), heap_base);
        gpu.w32(buf(2) + h("bottom"), bottom);
        gpu.w32(buf(2) + h("size"), 1 << 24);
        gpu.map(buf(3), 20);
        gpu.put(buf(4), &[5]);
        gpu.put(buf(5), &[9]);
        let mut want = gpu.clone();
        prefix_sum(&mut want, buf(1), patches, 1, 0);
        let total = want.r32(buf(1) + 4 * (patches - 1));
        let size = total * 4;
        let alloc = bottom.next_multiple_of(16);
        want.w32(buf(2) + h("bottom"), bottom + size + 16);
        want.w64(buf(0) + t("index_buffer"), heap_base + u64::from(alloc));
        for (i, v) in [total, 1, alloc / 4, 0, 0].iter().enumerate() {
            want.w32(buf(3) + 4 * i as u64, *v);
        }
        if stats {
            let prims = if points != 0 {
                total
            } else if isolines != 0 {
                total / 2
            } else {
                total / 3
            };
            count_into(&mut want, &[buf(4), buf(5)], prims);
        }
        let a = args(p, &[("p", buf(0)), ("c_prims", buf(4)), ("c_invs", buf(5))]);
        changed += check(p, &a, [1024, 1, 1], &gpu, &want);
    }
    changed
}

const QUERY_RESULT_64_BIT: u64 = 0x1;
const QUERY_RESULT_WITH_AVAILABILITY_BIT: u64 = 0x4;
const QUERY_RESULT_PARTIAL_BIT: u64 = 0x8;
/// `LIBAGX_QUERY_UNAVAILABLE`.
const UNAVAILABLE: u64 = u64::MAX;

/// Write result `idx` of a query at `dst`, in 64 or 32 bits by `flags`
/// (`vk_write_query`).
fn write_query(want: &mut Gpu, dst: u64, idx: u64, flags: u64, v: u64) {
    if flags & QUERY_RESULT_64_BIT != 0 {
        want.w64(dst + 8 * idx, v);
    } else {
        want.w32(dst + 4 * idx, v as u32);
    }
}

/// `libagx_copy_query`: `vkCmdCopyQueryPoolResults`. Query `first + i` is
/// available by its availability word, or, in a pool without one, when the
/// 64-bit result at its index is not the unavailable mark; its reports are
/// at its index, or at the slot `oq_index` names for an occlusion query.
/// The mark is read at `results[first + i]`, the query's index in 64-bit
/// words, not at its first report: `libagx_copy_query` of `query.cl` reads
/// it there for any number of reports and with `oq_index` (N2 of GZ17b,
/// checked in GZ17c).
fn ref_copy_query(p: &Value) -> usize {
    let mut changed = 0;
    let (n, first, reports) = (40u64, 3u64, 3u64);
    for (with_avail, with_oq, flags) in [
        (
            true,
            false,
            QUERY_RESULT_64_BIT | QUERY_RESULT_WITH_AVAILABILITY_BIT,
        ),
        (false, true, QUERY_RESULT_PARTIAL_BIT),
        (false, false, QUERY_RESULT_WITH_AVAILABILITY_BIT),
    ] {
        let queries = first + n + 8;
        let mut gpu = Gpu::default();
        let avail = |q: u64| u32::from(!input(q + 50).is_multiple_of(3));
        if with_avail {
            gpu.put(buf(0), &(0..queries).map(avail).collect::<Vec<_>>());
        }
        let results: Vec<u64> = (0..queries * reports)
            .map(|i| {
                if input(i + 7).is_multiple_of(4) {
                    UNAVAILABLE
                } else {
                    u64::from(input(i)) << 8 | u64::from(input(i + 1) & 0xff)
                }
            })
            .collect();
        let words: Vec<u32> = results
            .iter()
            .flat_map(|v| [*v as u32, (v >> 32) as u32])
            .collect();
        gpu.put(buf(1), &words);
        let oq: Vec<u16> = (0..queries)
            .map(|q| ((q * 7 + 5) % queries) as u16)
            .collect();
        if with_oq {
            let w: Vec<u32> = oq
                .chunks(2)
                .map(|c| u32::from(c[0]) | u32::from(*c.get(1).unwrap_or(&0)) << 16)
                .collect();
            gpu.put(buf(2), &w);
        }
        let stride = 8 * (reports + 2);
        gpu.map(buf(3), stride * n);
        let mut want = gpu.clone();
        for i in 0..n {
            let q = first + i;
            let dst = buf(3) + i * stride;
            let available = if with_avail {
                avail(q) != 0
            } else {
                results[q as usize] != UNAVAILABLE
            };
            let slot = if with_oq {
                u64::from(oq[q as usize])
            } else {
                q
            };
            if available || flags & QUERY_RESULT_PARTIAL_BIT != 0 {
                for r in 0..reports {
                    write_query(
                        &mut want,
                        dst,
                        r,
                        flags,
                        results[(slot * reports + r) as usize],
                    );
                }
            }
            if flags & QUERY_RESULT_WITH_AVAILABILITY_BIT != 0 {
                write_query(&mut want, dst, reports, flags, u64::from(available));
            }
        }
        let a = args(
            p,
            &[
                ("availability", if with_avail { buf(0) } else { 0 }),
                ("results", buf(1)),
                ("oq_index", if with_oq { buf(2) } else { 0 }),
                ("dst_addr", buf(3)),
                ("dst_stride", stride),
                ("first_query", first),
                ("flags", flags),
                ("reports_per_query", reports),
            ],
        );
        changed += check(p, &a, [n as u32, 1, 1], &gpu, &want);
    }
    changed
}

/// `libagx_reset_query`: `vkCmdResetQueryPool`, each query's availability
/// set, or in a pool without availability words its reports set to the
/// unavailable mark, and otherwise its reports zero.
fn ref_reset_query(p: &Value) -> usize {
    let mut changed = 0;
    let (n, first, reports) = (40u64, 5u64, 2u64);
    for (with_avail, with_oq, set) in [(true, false, 1u64), (false, true, 0), (false, false, 1)] {
        let queries = first + n + 8;
        let mut gpu = Gpu::default();
        if with_avail {
            gpu.put(
                buf(0),
                &(0..queries).map(|q| input(q) | 2).collect::<Vec<_>>(),
            );
        }
        gpu.put(
            buf(1),
            &(0..2 * queries * reports).map(input).collect::<Vec<_>>(),
        );
        let oq: Vec<u16> = (0..queries)
            .map(|q| ((q * 5 + 3) % queries) as u16)
            .collect();
        if with_oq {
            let w: Vec<u32> = oq
                .chunks(2)
                .map(|c| u32::from(c[0]) | u32::from(*c.get(1).unwrap_or(&0)) << 16)
                .collect();
            gpu.put(buf(2), &w);
        }
        let mut want = gpu.clone();
        for q in first..first + n {
            let mut value = 0;
            if with_avail {
                want.w32(buf(0) + 4 * q, set as u32);
            } else if set == 0 {
                value = UNAVAILABLE;
            }
            let slot = if with_oq {
                u64::from(oq[q as usize])
            } else {
                q
            };
            for r in 0..reports {
                want.w64(buf(1) + 8 * (slot * reports + r), value);
            }
        }
        let a = args(
            p,
            &[
                ("availability", if with_avail { buf(0) } else { 0 }),
                ("results", buf(1)),
                ("oq_index", if with_oq { buf(2) } else { 0 }),
                ("first_query", first),
                ("reports_per_query", reports),
                ("set_available", set),
            ],
        );
        changed += check(p, &a, [n as u32, 1, 1], &gpu, &want);
    }
    changed
}

/// `libagx_copy_query_gl`: a GL query's 64-bit value written as the type
/// the buffer asks for, as a boolean of 4 or 8 bytes where it asks for one,
/// saturated into 32 bits.
fn ref_copy_query_gl(p: &Value) -> usize {
    let mut changed = 0;
    let values = [
        0u64,
        5,
        0x1_0000_0000,
        0x8000_0001,
        0xffff_ffff_ffff_fff0,
        0x7fff_ffff,
    ];
    for value in values {
        for value_type in 0..4u64 {
            for bool_size in [0u64, 4, 8] {
                let mut gpu = Gpu::default();
                gpu.put(buf(0), &[value as u32, (value >> 32) as u32]);
                gpu.put(buf(1), &[0x5555_5555, 0x6666_6666]);
                let mut want = gpu.clone();
                let mut v = value;
                if bool_size == 4 {
                    v &= 0xffff_ffff;
                }
                if bool_size != 0 {
                    v = u64::from(v != 0);
                }
                match value_type {
                    0 => want.w32(
                        buf(1),
                        (v as i64).clamp(i32::MIN.into(), i32::MAX.into()) as u32,
                    ),
                    1 => want.w32(buf(1), v.min(u32::MAX.into()) as u32),
                    _ => want.w64(buf(1), v),
                }
                let a = args(
                    p,
                    &[
                        ("query", buf(0)),
                        ("dest", buf(1)),
                        ("value_type", value_type),
                        ("bool_size", bool_size),
                    ],
                );
                let ours = launch(p, &a, [1, 1, 1], &gpu);
                for (addr, w) in &want.0 {
                    assert_eq!(
                        ours.0[addr], *w,
                        "copy_query_gl: value {value:#x}, type {value_type}, bool {bool_size}: the word at {addr:#x}"
                    );
                }
                changed += want.0.iter().filter(|(a, w)| gpu.0[a] != **w).count();
            }
        }
    }
    changed
}

/// `libagx_copy_xfb_counters`: four threads, each copying a counter of
/// transform feedback, or zero where its source is null.
fn ref_copy_xfb_counters(p: &Value) -> usize {
    let l = layout();
    let x = |f| off(&l, "libagx_xfb_counter_copy", f);
    let mut gpu = Gpu::default();
    gpu.map(buf(0), x("sizeof"));
    for i in 0..4u64 {
        gpu.put(buf(1) + 64 * i, &[0xaaaa_0000 + i as u32]);
        gpu.w64(buf(0) + x("dest") + 8 * i, buf(1) + 64 * i);
        let src = if i == 2 { 0 } else { buf(2) + 64 * i };
        if src != 0 {
            gpu.put(src, &[input(i)]);
        }
        gpu.w64(buf(0) + x("src") + 8 * i, src);
    }
    let mut want = gpu.clone();
    for i in 0..4u64 {
        let v = if i == 2 { 0 } else { input(i) };
        want.w32(buf(1) + 64 * i, v);
    }
    let a = args(p, &[("push", buf(0))]);
    check(p, &a, [4, 1, 1], &gpu, &want)
}

/// `libagx_increment_statistic`.
fn ref_increment_statistic(p: &Value) -> usize {
    let mut gpu = Gpu::default();
    gpu.put(buf(0), &[0xffff_fff0]);
    let mut want = gpu.clone();
    want.w32(buf(0), 0xffff_fff0u32.wrapping_add(0x25));
    let a = args(p, &[("statistic", buf(0)), ("delta", 0x25)]);
    check(p, &a, [1, 1, 1], &gpu, &want)
}

/// `libagx_increment_cs_invocations`: the threads of an indirect dispatch.
fn ref_increment_cs_invocations(p: &Value) -> usize {
    let mut gpu = Gpu::default();
    gpu.put(buf(0), &[7, 3, 5]);
    gpu.put(buf(1), &[1000]);
    let mut want = gpu.clone();
    want.w32(buf(1), 1000 + 64 * 7 * 3 * 5);
    let a = args(
        p,
        &[
            ("grid", buf(0)),
            ("statistic", buf(1)),
            ("local_size_threads", 64),
        ],
    );
    check(p, &a, [1, 1, 1], &gpu, &want)
}

/// `libagx_write_u32s`: thread `i` writes the value of write `i` at its
/// address.
fn ref_write_u32s(p: &Value) -> usize {
    let l = layout();
    let w = |f| off(&l, "libagx_imm_write", f);
    let n = 45u64;
    let mut gpu = Gpu::default();
    gpu.map(buf(0), w("sizeof") * n);
    gpu.map(buf(1), 4 * 4 * n);
    for i in 0..n {
        let at = buf(0) + i * w("sizeof");
        gpu.w64(at + w("address"), buf(1) + 4 * ((i * 37) % (4 * n)));
        gpu.w32(at + w("value"), input(i));
    }
    let mut want = gpu.clone();
    for i in 0..n {
        want.w32(buf(1) + 4 * ((i * 37) % (4 * n)), input(i));
    }
    let a = args(p, &[("p", buf(0))]);
    check(p, &a, [n as u32, 1, 1], &gpu, &want)
}

/// `libagx_copy_timestamp`: one 64-bit word.
fn ref_copy_timestamp(p: &Value) -> usize {
    let mut gpu = Gpu::default();
    gpu.put(buf(0), &[0, 0]);
    gpu.put(buf(1), &[0x89ab_cdef, 0x0123_4567]);
    let mut want = gpu.clone();
    want.w64(buf(0), 0x0123_4567_89ab_cdef);
    let a = args(p, &[("dest", buf(0)), ("src", buf(1))]);
    check(p, &a, [1, 1, 1], &gpu, &want)
}

/// `libagx_write_u32`: one word.
fn ref_write_u32(p: &Value) -> usize {
    let mut gpu = Gpu::default();
    gpu.map(buf(0), 64);
    let mut want = gpu.clone();
    want.w32(buf(0) + 8, 0x1234_5678);
    let a = args(p, &[("address", buf(0) + 8), ("value", 0x1234_5678)]);
    check(p, &a, [1, 1, 1], &gpu, &want)
}

/// The heap of libpoly: `poly_heap_alloc_offs` takes `size + align` bytes
/// from the bottom and gives the bottom aligned up; a size of zero takes
/// nothing and gives a null pointer (`poly_heap_alloc`).
fn heap_alloc(want: &mut Gpu, heap: u64, size: u32, align: u32) -> u64 {
    let l = layout();
    let h = |f| off(&l, "poly_heap", f);
    if size == 0 {
        return 0;
    }
    let bottom = want.r32(heap + h("bottom"));
    want.w32(heap + h("bottom"), bottom + size + align);
    want.r64(heap + h("base")) + u64::from(bottom.next_multiple_of(align))
}

/// A heap of libpoly at `at` over the buffer at `base`, far from full.
fn put_heap(gpu: &mut Gpu, at: u64, base: u64, bottom: u32) {
    let l = layout();
    let h = |f| off(&l, "poly_heap", f);
    gpu.map(at, h("sizeof"));
    gpu.w64(at + h("base"), base);
    gpu.w32(at + h("bottom"), bottom);
    gpu.w32(at + h("size"), 1 << 24);
}

/// A structure of `bytes` at `at`, filled with generated words so that a
/// write the reference does not make shows.
fn put_filled(gpu: &mut Gpu, at: u64, bytes: u64, seed: u64) {
    gpu.put(
        at,
        &(0..bytes / 4).map(|i| input(seed + i)).collect::<Vec<_>>(),
    );
}

/// `libagx_gs_setup_indirect`: the vertex and geometry parameters of an
/// indirect draw with a geometry shader: the grids, the primitives and the
/// draw of the rasterization by the shape of its output, the index buffer
/// moved to the first vertex, and the count, vertex and index buffers taken
/// from the heap.
fn ref_gs_setup_indirect(p: &Value) -> usize {
    let l = layout();
    let vp = |f| off(&l, "poly_vertex_params", f);
    let g = |f| off(&l, "poly_geometry_params", f);
    let d = |f| off(&l, "poly_indirect_draw", f);
    let mut changed = 0;
    // (primitive, shape, prefix summing, index size, outputs)
    for (prim, shape, prefix, index_size, outputs) in [
        (4u64, 0u32, 1u64, 2u64, 0b1011_0001u64),
        (5, 1, 0, 0, 0),
        (1, 3, 1, 4, 0x8000_0000_0000_0003),
        (0, 2, 0, 1, 1),
    ] {
        let (vertices, instances, first) = (47u32, 3u32, 9u32);
        let (range, max_indices, stride) = (500u64, 6u32, 12u32);
        let mut gpu = Gpu::default();
        gpu.put(buf(1), &[vertices, instances, first, 0]);
        put_filled(&mut gpu, buf(2), vp("sizeof"), 100);
        put_filled(&mut gpu, buf(3), g("sizeof"), 200);
        gpu.w32(buf(3) + g("count_buffer_stride"), stride);
        put_heap(&mut gpu, buf(4), buf(7), 0x44);
        let mut want = gpu.clone();
        want.w32(buf(2) + vp("verts_per_instance"), vertices);
        want.w32(buf(2) + vp("grid"), vertices);
        want.w32(buf(2) + vp("grid") + 4, instances);
        let per_instance = prims(prim, vertices, 1);
        let input_prims = per_instance * instances;
        want.w32(buf(3) + g("grid"), per_instance);
        want.w32(buf(3) + g("grid") + 4, instances);
        want.w32(buf(3) + g("input_primitives"), input_prims);
        let log2 = if per_instance <= 1 {
            0
        } else {
            32 - (per_instance - 1).leading_zeros()
        };
        want.w32(buf(3) + g("primitives_log2"), log2);
        let (index_count, draw_instances) = match shape {
            0 => (max_indices * input_prims, 1),
            1 | 2 => (max_indices, input_prims),
            _ => (max_indices * per_instance, instances),
        };
        want.w32(buf(3) + g("draw") + d("index_count"), index_count);
        want.w32(buf(3) + g("draw") + d("instance_count"), draw_instances);
        if index_size != 0 {
            want.w64(
                buf(2) + vp("index_buffer"),
                buf(5) + u64::from(first) * index_size,
            );
            want.w32(
                buf(2) + vp("index_buffer_range_el"),
                (range - u64::from(first)) as u32,
            );
        }
        let vertex_bytes = vertices * instances * outputs.count_ones() * 16;
        if prefix != 0 {
            let at = heap_alloc(&mut want, buf(4), input_prims * stride, 16);
            want.w64(buf(3) + g("count_buffer"), at);
        }
        let at = heap_alloc(&mut want, buf(4), vertex_bytes, 16);
        want.w64(buf(2) + vp("output_buffer"), at);
        want.w64(buf(2) + vp("outputs"), outputs);
        if shape == 0 {
            let at = heap_alloc(&mut want, buf(4), index_count * 4, 16);
            want.w32(
                buf(3) + g("draw") + d("first_index"),
                ((at - buf(7)) / 4) as u32,
            );
            want.w64(buf(3) + g("output_index_buffer"), at);
        }
        let a = args(
            p,
            &[
                ("index_buffer", buf(5)),
                ("draw", buf(1)),
                ("vp", buf(2)),
                ("p", buf(3)),
                ("heap", buf(4)),
                ("vs_outputs", outputs),
                ("index_size_B", index_size),
                ("index_buffer_range_el", range),
                ("prim", prim),
                ("is_prefix_summing", prefix),
                ("max_indices", u64::from(max_indices)),
                ("shape", u64::from(shape)),
            ],
        );
        changed += check(p, &a, [1, 1, 1], &gpu, &want);
    }
    changed
}

/// `libagx_tess_setup_indirect`: the parameters of an indirect draw with
/// tessellation: the patches, their buffers taken from the heap in one
/// allocation, the index buffer moved to the first index, the grids and
/// workgroups of the vertex, control and tessellation stages, and the count
/// of control invocations where one is asked for.
fn ref_tess_setup_indirect(p: &Value) -> usize {
    let l = layout();
    let vp = |f| off(&l, "poly_vertex_params", f);
    let t = |f| off(&l, "poly_tess_params", f);
    let mut changed = 0;
    // (vertices, instances, patch sizes in and out, index size, outputs, statistic)
    for (count, instances, in_size, out_size, index_size, outputs, stat) in [
        (90u32, 2u32, 3u32, 4u32, 2u64, 0b111u64, true),
        (64, 1, 4, 4, 0, 0b1, false),
        (35, 3, 5, 1, 4, 0xf0f0, true),
    ] {
        let (range, first, stride_el) = (400u64, 13u32, 24u32);
        let mut gpu = Gpu::default();
        put_filled(&mut gpu, buf(0), t("sizeof"), 300);
        gpu.w64(buf(0) + t("heap"), buf(4));
        gpu.w32(buf(0) + t("input_patch_size"), in_size);
        gpu.w32(buf(0) + t("output_patch_size"), out_size);
        gpu.w32(buf(0) + t("tcs_stride_el"), stride_el);
        put_filled(&mut gpu, buf(1), 4 * 18, 400);
        put_filled(&mut gpu, buf(2), vp("sizeof"), 500);
        gpu.put(buf(3), &[count, instances, first, 0, 0]);
        put_heap(&mut gpu, buf(4), buf(7), 0x28);
        gpu.put(buf(6), &[17]);
        let mut want = gpu.clone();
        let patches = count / in_size;
        if stat {
            count_into(&mut want, &[buf(6)], patches);
        }
        let unrolled = patches * instances;
        let coord = unrolled * stride_el * 4;
        let counts = coord + unrolled * 4;
        let vb = counts + unrolled * 4;
        let total = vb + count * instances * outputs.count_ones() * 16;
        let blob = heap_alloc(&mut want, buf(4), total, 16);
        want.w64(buf(0) + t("tcs_buffer"), blob);
        want.w32(buf(0) + t("patches_per_instance"), patches);
        want.w64(buf(0) + t("coord_allocs"), blob + u64::from(coord));
        want.w32(buf(0) + t("nr_patches"), unrolled);
        want.w64(buf(2) + vp("output_buffer"), blob + u64::from(vb));
        want.w64(buf(2) + vp("outputs"), outputs);
        want.w64(buf(0) + t("counts"), blob + u64::from(counts));
        want.w32(buf(2) + vp("verts_per_instance"), count);
        if index_size != 0 {
            want.w64(
                buf(2) + vp("index_buffer"),
                buf(5) + u64::from(first) * index_size,
            );
            want.w32(
                buf(2) + vp("index_buffer_range_el"),
                (range - u64::from(first)) as u32,
            );
        }
        let grids = [
            count,
            instances,
            1,
            64,
            1,
            1,
            patches * out_size,
            instances,
            1,
            out_size,
            1,
            1,
            unrolled,
            1,
            1,
            64,
            1,
            1,
        ];
        for (i, v) in grids.iter().enumerate() {
            want.w32(buf(1) + 4 * i as u64, *v);
        }
        let a = args(
            p,
            &[
                ("p", buf(0)),
                ("grids", buf(1)),
                ("vp", buf(2)),
                ("indirect", buf(3)),
                ("in_index_buffer", buf(5)),
                ("in_index_buffer_range_el", range),
                ("in_index_size_B", index_size),
                ("vertex_outputs", outputs),
                ("tcs_statistic", if stat { buf(6) } else { 0 }),
            ],
        );
        changed += check(p, &a, [1, 1, 1], &gpu, &want);
    }
    changed
}

/// `libagx_copy_uchar`: each thread copies the byte at its place, between
/// buffers that are not word aligned.
fn ref_copy_uchar(p: &Value) -> usize {
    let n = 77u64;
    let (dst, src) = (buf(0) + 3, buf(1) + 1);
    let mut gpu = Gpu::default();
    gpu.map(buf(0), 128);
    gpu.put(buf(1), &(0..32).map(input).collect::<Vec<_>>());
    let mut want = gpu.clone();
    for i in 0..n {
        let b = gpu.r8(src + i);
        want.w8(dst + i, b);
    }
    let a = args(p, &[("dest", dst), ("src", src)]);
    check(p, &a, [n as u32, 1, 1], &gpu, &want)
}

/// `AGX_ZERO_PAGE_ADDRESS`.
const AGX_ZERO_PAGE: u64 = 1 << 32;

/// The VDM words of an indexed draw (`agx_vdm_draw`, the `Index List`
/// words of `cmdbuf.xml`): the header with its index buffer's high byte,
/// the primitive, the restart flag, the index size and the five words it
/// says follow, then the buffer's low word, the count, the instances, the
/// index bias and the buffer's size in words.
#[allow(clippy::too_many_arguments)]
fn vdm_indexed(
    topology: u32,
    restart: bool,
    size_log2: u32,
    ib: u64,
    range_b: u32,
    count: u32,
    instances: u32,
    bias: u32,
) -> [u32; 6] {
    let present = 0b1_1111 << 20;
    let header = (ib >> 32) as u32 & 0xff
        | topology << 8
        | u32::from(restart) << 16
        | size_log2 << 17
        | present
        | 3 << 29;
    [
        header,
        ib as u32,
        count,
        instances,
        bias,
        range_b.next_multiple_of(4) >> 2,
    ]
}

/// `libagx_draw_robust_index`: the VDM draw of an indexed indirect draw,
/// its index buffer kept where it holds every index the draw reads, the
/// zero page where the draw starts past it, and otherwise a copy from the
/// heap padded with zero indices (fewer than the 32 bytes that one
/// subgroup sets).
fn ref_draw_robust_index(p: &Value) -> usize {
    let s = p["variant"].as_u64().unwrap() as u32;
    let el = 1u32 << s;
    let mut changed = 0;
    // (first index, count, range in bytes). The copy starts at a word:
    // `libagx_memcpy_to_aligned` copies the bytes before the source's
    // first word one by one and then stores whole words at the destination
    // moved by as many bytes, which is not a multiple of four, and a word
    // stored there writes nothing in the translation (F7 of GZ17c).
    let cases = [
        (7u32, 50u32, 400u32),
        (200, 30, 150 << s),
        (4, 0, (60 << s) + 1),
    ];
    for (k, (first, count, range_b)) in cases.into_iter().enumerate() {
        let in_el = (range_b.saturating_sub(first << s)) >> s;
        let count = if k == 2 { in_el + 28 / el } else { count };
        let (instances, bias) = (3u32, 0x40u32);
        let (topology, restart) = (6u32, 0xffffu64 >> (16 - 8 * el.min(2)));
        let mut gpu = Gpu::default();
        gpu.map(buf(0), 64);
        put_heap(&mut gpu, buf(1), buf(7), 0x24);
        gpu.map(buf(7), 4096);
        gpu.put(buf(2), &[count, instances, first, bias, 2]);
        gpu.put(buf(5), &(0..160).map(input).collect::<Vec<_>>());
        let mut want = gpu.clone();
        let words = if (first << s) >= range_b {
            vdm_indexed(topology, true, s, AGX_ZERO_PAGE, 4, count, instances, bias)
        } else if ((first + count) << s) > range_b {
            let src = buf(5) + u64::from(first << s);
            let in_b = in_el << s;
            let out_el = count.min(in_el + 32);
            let out_b = out_el << s;
            let padded = heap_alloc(&mut want, buf(1), out_b, 16);
            for i in 0..u64::from(out_b) {
                let v = if i < u64::from(in_b) {
                    gpu.r8(src + i)
                } else {
                    0
                };
                want.w8(padded + i, v);
            }
            vdm_indexed(topology, true, s, padded, out_b, out_el, instances, bias)
        } else {
            let ib = buf(5) + u64::from(first << s);
            vdm_indexed(
                topology,
                true,
                s,
                ib,
                range_b - (first << s),
                count,
                instances,
                bias,
            )
        };
        for (i, w) in words.iter().enumerate() {
            want.w32(buf(0) + 4 * i as u64, *w);
        }
        let a = args(
            p,
            &[
                ("vdm", buf(0)),
                ("heap", buf(1)),
                ("cmd", buf(2)),
                ("in_buf_ptr", buf(5)),
                ("in_buf_range_B", u64::from(range_b)),
                ("restart", restart),
                ("topology", u64::from(topology)),
            ],
        );
        changed += check(p, &a, [32, 1, 1], &gpu, &want);
    }
    changed
}

/// `libagx_unroll_restart`: an indexed draw with primitive restart unrolled
/// into a list of its decomposed primitives without restarts, in an index
/// buffer of the same size taken from the heap, with the draw that reads
/// it. The primitives of each run between two restarts are numbered from
/// the run's first index; an index past the buffer reads 0.
fn ref_unroll_restart(p: &Value) -> usize {
    let packed = p["variant"].as_u64().unwrap();
    let mode = if packed >= 7 { packed + 3 } else { packed };
    let mut changed = 0;
    // (index size log2, first-vertex provoking, count, indices in the
    // buffer, the restarts in the draw). Each run between two restarts is a
    // search of the whole group with its barriers, which bounds how many
    // the executor takes: three runs, one of them empty, and the last four
    // indices of the draw past the buffer.
    let first = 6u32;
    let mut cases = vec![(
        (packed % 3) as u32,
        packed.is_multiple_of(2),
        100u32,
        first + 96,
        vec![40u32, 41],
    )];
    if packed == 0 {
        // A run longer than the group, so that the search for the next
        // restart takes a second window of 1,024.
        cases.push((2, true, 1100, 1200, vec![1050]));
    }
    for (s, first_provokes, count, size_el, restarts) in cases {
        let el = 1u32 << s;
        let restart = (u64::from(u32::MAX) >> (32 - 8 * el)) as u32;
        let indices: Vec<u32> = (0..size_el)
            .map(|i| {
                if i >= first && restarts.contains(&(i - first)) {
                    restart
                } else {
                    input(u64::from(i) + 5000) & 0x7f
                }
            })
            .collect();
        let mut bytes: Vec<u8> = indices
            .iter()
            .flat_map(|v| v.to_le_bytes()[..el as usize].to_vec())
            .collect();
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        let mut gpu = Gpu::default();
        gpu.put(
            buf(1),
            &bytes
                .chunks(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect::<Vec<_>>(),
        );
        let draw = [count, 4, first, 0x33, 9];
        gpu.put(buf(2), &draw);
        gpu.map(buf(3), 32);
        put_heap(&mut gpu, buf(0), buf(7), 0x1c);
        let per = per_prim(mode);
        let max_verts = prims(mode, count, 1) * per;
        gpu.map(buf(7), u64::from(0x40 + max_verts * el));
        let mut want = gpu.clone();
        let l = layout();
        let h = |f| off(&l, "poly_heap", f);
        let bottom = want.r32(buf(0) + h("bottom"));
        let offs = bottom.next_multiple_of(16);
        want.w32(buf(0) + h("bottom"), bottom + max_verts * el + 16);
        let out = buf(7) + u64::from(offs);
        let range = size_el - first;
        let load = |id: u32| {
            if id >= range {
                0
            } else {
                indices[(first + id) as usize]
            }
        };
        let mut out_prims = 0;
        let mut needle = 0;
        while needle < count {
            let mut next = needle;
            while next < count && load(next) != restart {
                next += 1;
            }
            let sub = prims(mode, next - needle, 1);
            for i in 0..sub {
                for vtx in 0..per {
                    let id = vertex_of(mode, first_provokes, i, vtx, sub);
                    let y = load(needle.wrapping_add(id));
                    let x = u64::from((out_prims + i) * per + vtx);
                    for b in 0..u64::from(el) {
                        want.w8(out + x * u64::from(el) + b, (y >> (8 * b)) as u8);
                    }
                }
            }
            out_prims += sub;
            needle = next + 1;
        }
        for (i, v) in [out_prims * per, draw[1], offs / el, draw[3], draw[4]]
            .iter()
            .enumerate()
        {
            want.w32(buf(3) + 4 * i as u64, *v);
        }
        let a = args(
            p,
            &[
                ("heap", buf(0)),
                ("index_buffer", buf(1)),
                ("in_draw", buf(2)),
                ("out_draw", buf(3)),
                ("max_draws", 1),
                ("restart_index", u64::from(restart)),
                ("index_buffer_size_el", u64::from(size_el)),
                ("index_size_log2", u64::from(s)),
                ("flatshade_first", u64::from(first_provokes)),
            ],
        );
        changed += check(p, &a, [1024, 1, 1], &gpu, &want);
    }
    changed
}

/// The bits of `x` at the even places and those of `y` at the odd
/// (`nir_interleave`).
fn interleave(x: u32, y: u32) -> u32 {
    (0..16).fold(0, |v, i| {
        v | (x >> i & 1) << (2 * i) | (y >> i & 1) << (2 * i + 1)
    })
}

/// The metadata word of tile (x, y) of layer z of a compressed image of
/// `w` by `h` tiles: the coordinates interleaved over the bits of the
/// smaller side, the rest of the larger side's coordinate above them, and
/// the layers strided (`index_metadata` of `compression.cl`).
fn metadata_index(x: u32, y: u32, z: u32, w: u32, h: u32, layer_stride: u32) -> u32 {
    let major = if w > h { x } else { y };
    let minor = w.min(h);
    let bits = if minor <= 1 {
        0
    } else {
        32 - (minor - 1).leading_zeros()
    };
    let mask = (1 << bits) - 1;
    interleave(x & mask, y & mask) + ((major & !mask) << bits) + layer_stride * z
}

/// The pixel of a twiddled image at (x, y): its tile's place in raster
/// order of tiles `tw` by `th`, each row of tiles `aligned_w` pixels wide,
/// and Morton order inside the tile (`libagx_twiddle_coordinates`).
fn twiddled(x: u32, y: u32, tw: u32, th: u32, aligned_w: u32) -> u32 {
    let (ox, oy) = (x & (tw - 1), y & (th - 1));
    (y - oy) * aligned_w + (x - ox) * th + interleave(ox, oy)
}

/// `libagx_fast_clear`: one thread a 16 by 16 tile of samples of a
/// compressed image, which marks its metadata solid in both words and
/// writes eight copies of the colour, as wide as a sample of every sample
/// of a pixel, at the start of the tile in the body, the tile placed as a
/// twiddled image of the image's pixels places it. A multisampled image's
/// tile of samples is 8 by 8 pixels at four samples and 16 by 8 at two.
fn ref_fast_clear(p: &Value) -> usize {
    let v = p["variant"].as_u64().unwrap() as u32;
    let (bs_log2, samples_log2) = (v % 5, v / 5);
    let samples = 1u32 << samples_log2;
    let block = (1u32 << bs_log2) * samples;
    let stretch = |x: u32, y: u32| match samples {
        4 => (x / 2, y / 2),
        2 => (x, y / 2),
        _ => (x, y),
    };
    let colour = [input(1), input(2), input(3), input(4)];
    let solid = 0x0505_0505u32 ^ v;
    let mut changed = 0;
    // (tiles across, tiles down, layers, the tile of the twiddled layout)
    for (w, h, layers, tw, th) in [(4u32, 2u32, 2u32, 16u32, 16u32), (1, 4, 1, 32, 8)] {
        let meta_stride = 8u32;
        let aligned_w = stretch(16 * w, 16 * h).0.next_multiple_of(tw);
        let mut writes: Vec<(u64, u32)> = Vec::new();
        let mut layer_end = 0;
        for y in 0..h {
            for x in 0..w {
                let (px, py) = stretch(16 * x, 16 * y);
                let offs = twiddled(px, py, tw, th, aligned_w) * block / 16;
                layer_end = layer_end.max(offs + 8);
            }
        }
        let body_stride = layer_end + 3;
        for z in 0..layers {
            for y in 0..h {
                for x in 0..w {
                    let m = metadata_index(x, y, z, w, h, meta_stride);
                    let at = buf(0) + 8 * u64::from(m);
                    writes.push((at, solid));
                    writes.push((at + 4, solid));
                    let (px, py) = stretch(16 * x, 16 * y);
                    let offs = twiddled(px, py, tw, th, aligned_w) * block / 16 + z * body_stride;
                    let at = buf(1) + 16 * u64::from(offs);
                    if block == 1 {
                        writes.push((at, colour[0]));
                        writes.push((at + 4, colour[1]));
                    } else {
                        for i in 0..u64::from(8 * block / 16) {
                            for (c, word) in colour.iter().enumerate() {
                                writes.push((at + 16 * i + 4 * c as u64, *word));
                            }
                        }
                    }
                }
            }
        }
        let mut gpu = Gpu::default();
        gpu.map(buf(0), 8 * u64::from(meta_stride * layers));
        gpu.map(buf(1), 16 * u64::from(body_stride * layers));
        let mut want = gpu.clone();
        for (a, word) in writes {
            want.w32(a, word);
        }
        let a = args(
            p,
            &[
                ("meta", buf(0)),
                ("body", buf(1)),
                ("width_tl", u64::from(w)),
                ("height_tl", u64::from(h)),
                ("tile_w_el", u64::from(tw)),
                ("tile_h_el", u64::from(th)),
                ("meta_layer_stride_tl", u64::from(meta_stride)),
                ("body_layer_stride_uint4", u64::from(body_stride)),
                ("a", u64::from(colour[0])),
                ("b", u64::from(colour[1])),
                ("c", u64::from(colour[2])),
                ("d", u64::from(colour[3])),
                ("solid_mode", u64::from(solid)),
            ],
        );
        changed += check(p, &a, [w, h, layers], &gpu, &want);
    }
    changed
}

/// The texel of the compressed image of `decompress_run` at a coordinate.
fn compressed_texel(c: [u32; 3]) -> [u32; 4] {
    let n = u64::from(c[0] | c[1] << 10 | c[2] << 20);
    [0, 1, 2, 3].map(|k| input(4 * n + k))
}

/// The tiles to decompress, the memory before and after, and the run.
type DecompressRun = (Vec<[u32; 3]>, Gpu, Gpu, Paged);

/// `libagx_decompress` on a launch of 3 by 2 tiles and two layers, each
/// third tile uncompressed already: one group of 32 threads a 16 by 16
/// tile, each thread reading half a row of samples through the texture
/// descriptor of state slot 0 and writing them through the PBE descriptor
/// of slot 1, and thread 0 then marking the tile uncompressed. The texels
/// come from the device's image, the compression of the body being the
/// host's (GD6). Gives the tiles to decompress, the memory before and
/// after with every tile marked, and what the run left.
fn decompress_run(p: &Value) -> DecompressRun {
    let name = label(p);
    let (w, h, layers, stride) = (3u32, 2u32, 2u32, 8u32);
    let uncompressed = 0x0123_4567_89ab_cdefu64;
    let mut gpu = Gpu::default();
    put_filled(&mut gpu, buf(0), 48, 900);
    gpu.map(buf(1), 8 * u64::from(stride * layers));
    let mut want = gpu.clone();
    let mut tiles = Vec::new();
    for z in 0..layers {
        for y in 0..h {
            for x in 0..w {
                let at = buf(1) + 8 * u64::from(metadata_index(x, y, z, w, h, stride));
                if (x + y + z).is_multiple_of(3) {
                    gpu.w64(at, uncompressed);
                } else {
                    gpu.w64(at, 0x0c0c_0c0c_0c0c_0c0c);
                    tiles.push([x, y, z]);
                }
                want.w64(at, uncompressed);
            }
        }
    }
    let t = translate_of(p).unwrap_or_else(|e| panic!("{name}: {e}"));
    let texture = t
        .interface
        .textures
        .iter()
        .find(|i| i.slot == 0)
        .expect("ts0");
    let image = t
        .interface
        .images
        .iter()
        .find(|i| i.slot == 1)
        .expect("ts1");
    let a = args(
        p,
        &[
            ("images", buf(0)),
            ("metadata", buf(1)),
            ("tile_uncompressed", uncompressed),
            ("metadata_layer_stride_tl", u64::from(stride)),
            ("metadata_width_tl", u64::from(w)),
            ("metadata_height_tl", u64::from(h)),
        ],
    );
    let mut paged = Paged::new(&gpu);
    paged.texture = Some((texture.binding, compressed_texel));
    paged.image = Some(image.binding);
    exec::dispatch(
        &t.spirv,
        &Grid {
            groups: [w, h, layers],
            local: local_of(p),
            limit: None,
        },
        &uniforms(p, &a),
        &push([32 * w, h, layers]),
        &mut paged,
    )
    .unwrap_or_else(|e| panic!("{name}: {e}"));
    (tiles, gpu, want, paged)
}

/// The samples of a variant of `decompress`.
fn decompress_samples(p: &Value) -> u32 {
    1u32 << p["variant_args"]["log2_samples__3"].as_u64().unwrap()
}

/// `libagx_decompress` at one sample (F8 of GZ17c, GD25 of GZ17d): the
/// group of 32 threads is one SIMD group, whose threads all load the
/// tile's metadata before thread 0 marks it, so every thread writes its
/// half row: each texel of each tile to decompress is written once, as the
/// compressed image reads it, and every tile ends marked uncompressed.
/// The multisampled variants are left to GZ16e
/// ([`decompress_multisampled_writes_every_thread_and_marks_its_tiles`]).
fn ref_decompress(p: &Value) -> usize {
    let name = label(p);
    assert_eq!(decompress_samples(p), 1, "{name}: one sample");
    let t = translate_of(p).unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(
        t.interface.order_barriers, 1,
        "{name}: the barriers of GD25"
    );
    let (tiles, gpu, want, paged) = decompress_run(p);
    assert_eq!(paged.stores, 256 * tiles.len(), "{name}: the texel stores");
    let mut texels = BTreeSet::new();
    for [x, y, z] in &tiles {
        for j in 0..16 {
            for i in 0..16 {
                texels.insert([16 * x + i, 16 * y + j, *z]);
            }
        }
    }
    let written: BTreeSet<[u32; 3]> = paged.written.keys().copied().collect();
    assert_eq!(written, texels, "{name}: the texels written");
    for (c, texel) in &paged.written {
        assert_eq!(*texel, compressed_texel(*c), "{name}: the texel at {c:?}");
    }
    compare(&name, &gpu, &paged.gpu(&gpu), &want) + 4 * paged.written.len()
}

/// The multisampled variants of `decompress`, which Mesa writes as a 2D
/// image at a place it computes (`agx_nir_lower_texture_early`), so their
/// texels land where the store by address of GZ16e will put them, which
/// the device's image here does not model. With the order of GD25 every
/// thread of the group writes its half row, and every tile ends marked.
#[test]
fn decompress_multisampled_writes_every_thread_and_marks_its_tiles() {
    let corpus = corpus();
    let of: Vec<&Value> = corpus
        .iter()
        .filter(|p| p["name"] == "decompress" && decompress_samples(p) > 1)
        .collect();
    assert_eq!(of.len(), 2);
    for p in of {
        let name = label(p);
        let (tiles, gpu, want, paged) = decompress_run(p);
        assert_eq!(paged.stores, 256 * tiles.len(), "{name}: the texel stores");
        compare(&name, &gpu, &paged.gpu(&gpu), &want);
    }
}

type Reference = fn(&Value) -> usize;

/// Register GZ17b's reference checks as separate libtest cases.
macro_rules! reference_tests {
    ($(($name:ident, $reference:ident)),* $(,)?) => {
        const REFERENCES: &[&str] = &[
            "increment_ia_restart", "unroll_restart", $(stringify!($name)),*
        ];

        mod kernels_compute_what_their_references_compute {
            use super::*;

            $(
                #[test]
                fn $name() {
                    check_reference(stringify!($name), $reference, |_| true);
                }
            )*

            // Each draw dispatches an independent group of 1,024 threads.
            // Thread 0 walks the indices one by one to count primitives.
            #[test]
            fn increment_ia_restart_1030() {
                check_reference(
                    "increment_ia_restart",
                    |p| ref_increment_ia_restart(p, 4, 4, 1030),
                    |_| true,
                );
            }

            #[test]
            fn increment_ia_restart_300() {
                check_reference(
                    "increment_ia_restart",
                    |p| ref_increment_ia_restart(p, 5, 2, 300),
                    |_| true,
                );
            }

            #[test]
            fn increment_ia_restart_40() {
                check_reference(
                    "increment_ia_restart",
                    |p| ref_increment_ia_restart(p, 3, 4, 40),
                    |_| true,
                );
            }

            // Each variant dispatches a group of 1,024 invocations. Check
            // the first separately because it also dispatches the case that
            // searches a second window. Split the remaining variants by ID.
            #[test]
            fn unroll_restart_first() {
                check_unroll_restart(|id| id == 0);
            }

            #[test]
            fn unroll_restart_nonzero_even() {
                check_unroll_restart(|id| id != 0 && id.is_multiple_of(2));
            }

            // Leave two smaller batches for the two CI workers as they
            // finish the long indexed draw and the even variants.
            #[test]
            fn unroll_restart_odd_1_mod_4() {
                check_unroll_restart(|id| id % 4 == 1);
            }

            #[test]
            fn unroll_restart_odd_3_mod_4() {
                check_unroll_restart(|id| id % 4 == 3);
            }
        }
    };
}

reference_tests![
    (fill, ref_fill),
    (copy_uint4, ref_copy_uint4),
    (fill_uint4, ref_fill_uint4),
    (predicate_indirect, ref_predicate_indirect),
    (draw_without_adj, ref_draw_without_adj),
    (increment_ia, ref_increment_ia),
    (gs_setup_indirect, ref_gs_setup_indirect),
    (prefix_sum_geom, ref_prefix_sum_geom),
    (prefix_sum_tess, ref_prefix_sum_tess),
    (copy_query, ref_copy_query),
    (reset_query, ref_reset_query),
    (copy_query_gl, ref_copy_query_gl),
    (copy_xfb_counters, ref_copy_xfb_counters),
    (increment_statistic, ref_increment_statistic),
    (increment_cs_invocations, ref_increment_cs_invocations),
    (write_u32s, ref_write_u32s),
    (copy_timestamp, ref_copy_timestamp),
    (write_u32, ref_write_u32),
    (tess_setup_indirect, ref_tess_setup_indirect),
    (copy_uchar, ref_copy_uchar),
    (draw_robust_index, ref_draw_robust_index),
    (fast_clear, ref_fast_clear),
    (decompress, ref_decompress),
];

/// The variants of a kernel of [`REFERENCES`] left to a later card: the
/// multisampled `decompress`, for GZ16e.
fn later_variant(p: &Value) -> bool {
    p["name"] == "decompress" && decompress_samples(p) > 1
}

fn check_unroll_restart(select: impl Fn(u64) -> bool) {
    check_reference("unroll_restart", ref_unroll_restart, |p| {
        select(num(p, "variant"))
    });
}

fn check_reference(name: &str, reference: Reference, select: impl Fn(&Value) -> bool) {
    let mut variants = 0;
    for p in corpus()
        .iter()
        .filter(|p| p["name"] == name && !later_variant(p) && select(p))
    {
        let begun = std::time::Instant::now();
        let changed = reference(p);
        variants += 1;
        println!(
            "{}: {changed} words as the reference, {:.1} s",
            label(p),
            begun.elapsed().as_secs_f64()
        );
    }
    assert!(variants > 0, "no kernel {name} in the corpus");
}

/// D and T for every variant of the corpus, and GU8 for the kernels: the
/// instructions of Mesa they reach, by mnemonic.
#[test]
fn every_variant_decodes_as_mesa_prints_it() {
    let corpus = corpus();
    assert_eq!(corpus.len(), VARIANTS, "the variants of mesa-26.3.1");
    let mut names: Vec<&str> = corpus.iter().map(|p| p["name"].as_str().unwrap()).collect();
    names.dedup();
    assert_eq!(names.len(), KERNELS, "the kernels of GF26");
    let mut reached: BTreeMap<String, usize> = BTreeMap::new();
    let mut table = Vec::new();
    let mut translated = 0;
    let mut ordered = 0;
    for p in corpus {
        let name = label(p);
        for part in ["preamble_disasm", "main_disasm"] {
            for line in p[part].as_str().unwrap_or("").lines() {
                if let Some(m) = line.get(28..).and_then(|l| l.split_whitespace().next()) {
                    *reached.entry(m.to_string()).or_default() += 1;
                }
            }
        }
        let code = hex(p["code"].as_str().unwrap());
        let preamble = p["has_preamble"]
            .as_bool()
            .unwrap()
            .then(|| num(p, "preamble_offset") as usize);
        let refused = REFUSED.iter().find(|(n, _)| p["name"] == *n);
        let program = match decode_program(&code, preamble, num(p, "main_offset") as usize) {
            Ok(program) => program,
            Err(e) => {
                let e = e.to_string();
                assert!(
                    refused.is_some_and(|(_, why)| e.contains(why)),
                    "{name} does not decode: {e}"
                );
                table.push(format!("{name}: does not decode: {e}"));
                continue;
            }
        };
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), &name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), &name);
        match translate_of(p) {
            Ok(t) => {
                assert!(refused.is_none(), "{name} translates, but is in REFUSED");
                translated += 1;
                let n = t.interface.order_barriers;
                ordered += n;
                table.push(format!("{name}: translates, {n} barriers of GD25"));
            }
            Err(e) => {
                assert!(
                    refused.is_some_and(|(_, why)| e.contains(why)),
                    "{name} is refused: {e}"
                );
                table.push(format!("{name}: refused: {e}"));
            }
        }
    }
    assert_eq!(translated, TRANSLATED, "the variants that translate");
    for name in REFERENCES {
        assert!(
            !REFUSED.iter().any(|(n, _)| n == name),
            "{name} has a reference but is refused"
        );
    }
    for m in ["shuffle", "simd", "ballot", "barrier", "atomic", "latomic"] {
        assert!(reached.contains_key(m), "the kernels reach no {m}");
    }
    println!("{}", table.join("\n"));
    println!(
        "GU8: {} instructions of Mesa reached, by mnemonic: {reached:?}",
        reached.len()
    );
    println!("GD25: {ordered} barriers for the order of a SIMD group in {translated} variants");
}

/// The `Private` variables of a module that have an initializer.
fn initialized_private_variables(words: &[u32]) -> usize {
    const OP_VARIABLE: u32 = 59;
    const PRIVATE: u32 = 6;
    let mut n = 0;
    let mut at = 5;
    while at < words.len() {
        let count = (words[at] >> 16) as usize;
        if words[at] & 0xffff == OP_VARIABLE && count == 5 && words[at + 3] == PRIVATE {
            n += 1;
        }
        at += count.max(1);
    }
    n
}

/// #1915: the accesses in loops of Mesa's triangle and quad tessellators
/// (53 in the corpus's triangle variant, 81 in the guest's) share
/// [`KEPT_PAGES`] places for the page each keeps.
/// With two 64-bit variables for each access, as #1882 made them, the
/// tessellation cases of dEQP failed on RADV (`invariance`, `winding`,
/// `common_edge`, GZ19b's H4 and H5), and passed again with the places
/// shared. Besides the places, a kernel with loops has the count of its
/// steps.
#[test]
fn the_tessellators_keep_their_pages_in_a_few_places() {
    let corpus = corpus();
    for name in ["tess_tri", "tess_quad", "tess_isoline"] {
        let p = corpus
            .iter()
            .find(|p| p["name"] == name && p["variant"] == 1)
            .unwrap();
        let t = translate_of(p).unwrap_or_else(|e| panic!("{name}_1: {e}"));
        let n = initialized_private_variables(&t.spirv);
        assert!(
            n <= 2 * KEPT_PAGES + 1,
            "{name}_1: {n} initialized Private variables, more than {} places and the steps",
            KEPT_PAGES
        );
    }
}
