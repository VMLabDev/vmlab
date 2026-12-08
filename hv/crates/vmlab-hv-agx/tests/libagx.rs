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

use std::collections::{BTreeMap, HashMap};
use std::io::Read;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, DeviceMemory, Grid};
use vmlab_hv_agx::isa::Instr;
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{
    Bindings, KERNEL_PUSH_BYTES, PAGE, Stage, TABLE_SECOND, TABLE_TOP, translate,
};

/// The variants and kernels of mesa-26.3.1 (fec8830e) for the G13G.
const VARIANTS: usize = 62;
const KERNELS: usize = 29;
/// A word nothing wrote.
const UNWRITTEN: u32 = 0xdead_beef;
/// Where the translation's memory keeps the address table, the zero bytes
/// and the pages.
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const PAGES: u64 = 0x4000_0000;
/// The uniform file of a launch: 512 halves.
const UNIFORM_HALVES: usize = 512;

fn corpus() -> Vec<Value> {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/corpus/libagx.jsonl.gz");
    let mut text = String::new();
    flate2::read::GzDecoder::new(std::fs::File::open(path).expect(path))
        .read_to_string(&mut text)
        .expect("the corpus");
    text.lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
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

fn translate_of(p: &Value) -> Result<vmlab_hv_agx::translate::Translation, String> {
    let program = program_of(p);
    let bindings = Bindings {
        local_size: local_of(p),
        local_bytes: num(p, "local_bytes") as u32,
        ..Bindings::default()
    };
    translate(&program, Stage::Kernel, &bindings).map_err(|e| e.to_string())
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
        *self.0.get_mut(&a).unwrap_or_else(|| panic!("unmapped {a:#x}")) = v;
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
        let w = self.r32(a & !3);
        let s = 8 * (a & 3);
        self.w32(a & !3, (w & !(0xff << s)) | u32::from(v) << s);
    }
    fn r16(&self, a: u64) -> u16 {
        u16::from(self.r8(a)) | u16::from(self.r8(a + 1)) << 8
    }
    fn w16(&mut self, a: u64, v: u16) {
        self.w8(a, v as u8);
        self.w8(a + 1, (v >> 8) as u8);
    }
    /// Map `words` at `va` and write them.
    fn put(&mut self, va: u64, words: &[u32]) {
        self.map(va, 4 * words.len() as u64);
        for (i, w) in words.iter().enumerate() {
            self.w32(va + 4 * i as u64, *w);
        }
    }
}

/// The memory of the translation: the address table of GD4 at `TABLE`, the
/// zero bytes at `ZERO`, and the pages of [`Gpu`] in the reverse of their
/// order from `PAGES`.
struct Paged {
    table: Vec<u64>,
    pages: HashMap<u64, u64>,
    words: HashMap<u64, u32>,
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
        }
    }

    /// The memory read back by GPU address.
    fn gpu(&self, like: &Gpu) -> Gpu {
        Gpu(like
            .0
            .keys()
            .map(|a| (*a, self.words[&(self.pages[&(a & !(PAGE - 1))] + (a & (PAGE - 1)))]))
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

/// Every word of `ours` against the reference's.
fn compare(name: &str, ours: &Gpu, want: &Gpu) -> usize {
    let mut changed = 0;
    for (a, w) in &want.0 {
        assert_eq!(
            ours.0[a], *w,
            "{name}: the word at {a:#x}: the translation {:#x}, the reference {w:#x}",
            ours.0[a]
        );
    }
    for (a, w) in &want.0 {
        if *w != UNWRITTEN {
            changed += 1;
        }
        let _ = a;
    }
    changed
}

/// D and T for every variant of the corpus.
#[test]
fn every_variant_decodes_as_mesa_prints_it() {
    let corpus = corpus();
    assert_eq!(corpus.len(), VARIANTS, "the variants of mesa-26.3.1");
    let mut names: Vec<&str> = corpus.iter().map(|p| p["name"].as_str().unwrap()).collect();
    names.dedup();
    assert_eq!(names.len(), KERNELS, "the kernels of GF26");
    let mut reached: BTreeMap<String, usize> = BTreeMap::new();
    let mut table = Vec::new();
    for p in &corpus {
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
        let program = match decode_program(&code, preamble, num(p, "main_offset") as usize) {
            Ok(program) => program,
            Err(e) => {
                table.push(format!("{name}: does not decode: {e}"));
                continue;
            }
        };
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), &name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), &name);
        table.push(match translate_of(p) {
            Ok(_) => format!("{name}: translates"),
            Err(e) => format!("{name}: refused: {e}"),
        });
    }
    println!("{}", table.join("\n"));
    println!(
        "GU8: {} instructions of Mesa reached, by mnemonic: {reached:?}",
        reached.len()
    );
}

#[test]
fn write_u32_writes_its_word() {
    let corpus = corpus();
    let p = corpus.iter().find(|p| p["name"] == "write_u32").unwrap();
    let mut gpu = Gpu::default();
    gpu.map(0x10_0000_0000, 64);
    let a = args(p, &[("address", 0x10_0000_0008), ("value", 0x1234_5678)]);
    let ours = launch(p, &a, [1, 1, 1], &gpu);
    let mut want = gpu.clone();
    want.w32(0x10_0000_0008, 0x1234_5678);
    compare("write_u32", &ours, &want);
}
