//! The harness of GD22 for kernels that sample a texture (asahi #1843, R2
//! of `hv/docs/plans/phase-asahi/GZ23-REPORT.md`): sampling kernels
//! compiled through the front of Mesa's Vulkan driver, and the driver's own
//! read-back kernel.
//!
//! The corpus is `tests/corpus/vk_kernel.jsonl`: the compute shaders of
//! `hv/scripts/agx-oracle/vkc/`, each made into a compute pipeline on
//! Mesa's Vulkan driver for the AGX at the pin of GW2, on Mesa's drm-shim,
//! and the kernel the driver compiles when a command buffer records
//! `vkCmdCopyImageToBuffer` (`copy_*`, `hk_cmd_meta.c`), by
//! `hv/scripts/agx-vk-kernel-oracle.sh`. The driver binds every texture and
//! sampler by descriptor (GF35), as in a fragment shader (`vk_sample.rs`):
//! the preamble copies each from the descriptor set into a state slot, and
//! a sampler whose border the driver emulates is an index into the sampler
//! heap. Its read-back kernel fetches each texel of a 2D array view of the
//! image (`txf`) and stores it into the buffer.
//!
//! For each program: D, every instruction's line equals Mesa's; R, the
//! descriptors that rung 1 of GD18 finds are as many as the GLSL samples
//! (its first comment line says how many; the read-back kernel samples
//! one); T, it translates as a kernel of its local size with a sampler
//! heap; V, `spirv-val` accepts the module for Vulkan 1.2 where the tool
//! is installed; E, the module, run by the executor as a dispatch over
//! guest memory that holds the descriptor set and the driver's root table
//! for each descriptor set of [`SETS`], asks the host's texture unit for
//! exactly the samples the GLSL (or the driver's copy) means and stores
//! what it makes of the answers where the GLSL (or the copy) stores it.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, DeviceMemory, Grid, Sample, SampleKind};
use vmlab_hv_agx::program::{Program, from_parts};
use vmlab_hv_agx::spirv::num;
use vmlab_hv_agx::translate::{
    Bindings, Class, DescriptorKind, HEAP_BINDING, HEAP_FIRST_HANDLE, KERNEL_PUSH_BYTES,
    SAMPLER_BINDING, Stage, TABLE_SECOND, TABLE_TOP, TEXTURE_BINDING, descriptors, translate,
};

/// The programs of the corpus at mesa-26.3.1 (fec8830e): the six sampling
/// kernels of `vkc/`, its two kernels that load and store storage images
/// (#1890), and the driver's read-back kernel for two format classes (a
/// copy of the same class reuses the driver's pipeline).
const KERNELS: usize = 6;
const STORAGE: usize = 2;
const COPIES: usize = 2;

fn corpus() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/vk_kernel.jsonl");
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

fn is_copy(p: &Value) -> bool {
    p["name"].as_str().unwrap().starts_with("copy_")
}

/// A kernel of storage images (#1890): its GLSL declares a `uimage2D`. It
/// samples nothing, and the renderer binds its images
/// (`vmlab-hv-devices`' `cdm_tests.rs` runs it as a launch).
fn is_storage(p: &Value) -> bool {
    p["glsl"].as_str().is_some_and(|g| g.contains("uimage2D"))
}

/// The bytes of a part, from the bytes of each line of Mesa's disassembly.
fn code(disasm: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for line in disasm.lines() {
        let mut words = line.split_whitespace();
        let offset = words.next().unwrap().trim_end_matches(':');
        assert_eq!(
            usize::from_str_radix(offset, 16).unwrap(),
            out.len(),
            "{line}"
        );
        let hex = words.next().unwrap();
        for i in (0..hex.len()).step_by(2) {
            out.push(u8::from_str_radix(&hex[i..i + 2], 16).unwrap());
        }
    }
    out
}

/// The text of a line after its offset and bytes.
fn text(line: &str) -> String {
    let mut words = line.split_whitespace();
    words.next();
    words.next();
    words.collect::<Vec<_>>().join(" ")
}

fn check_disasm(part: &[vmlab_hv_agx::isa::Instr], mesa: &str, what: &str) {
    let ours: Vec<String> = part.iter().map(|i| text(&i.disasm(i.offset))).collect();
    let theirs: Vec<String> = mesa.lines().map(text).collect();
    assert_eq!(ours, theirs, "{what}");
}

/// A kernel's main part ends with its own `stop`, which the corpus keeps.
fn program(p: &Value) -> Program {
    let main = code(p["main"].as_str().unwrap());
    let pre = p["preamble"].as_str().map(code);
    from_parts(&main, pre.as_deref()).unwrap_or_else(|e| panic!("{}: {e}", p["name"]))
}

fn local(p: &Value) -> [u32; 3] {
    let l: Vec<u32> = p["local"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap() as u32)
        .collect();
    [l[0], l[1], l[2]]
}

/// `// textures <n> samplers <m>`, the first comment of the GLSL; the
/// read-back kernel samples one texture with no sampler.
fn expected(p: &Value) -> (usize, usize) {
    let Some(glsl) = p["glsl"].as_str() else {
        return (1, 0);
    };
    let line = glsl
        .lines()
        .find(|l| l.starts_with("// textures"))
        .expect("the counts");
    let w: Vec<&str> = line.split_whitespace().collect();
    (w[2].parse().unwrap(), w[4].parse().unwrap())
}

/// The component type of the textures: the read-back kernel samples a
/// view of the image's canonical format, an unsigned integer one
/// (`hk_cmd_meta.c`).
fn class(p: &Value) -> Class {
    if is_copy(p) {
        Class::Uint
    } else {
        Class::Float
    }
}

fn spirv_val(words: &[u32], name: &str) -> Option<Result<(), String>> {
    Command::new("spirv-val").arg("--version").output().ok()?;
    let path = std::env::temp_dir().join(format!(
        "vmlab-agx-vk-kernel-{}-{name}.spv",
        std::process::id()
    ));
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    std::fs::write(&path, bytes).ok()?;
    let out = Command::new("spirv-val")
        .args(["--target-env", "vulkan1.2"])
        .arg(&path)
        .output()
        .ok()?;
    let _ = std::fs::remove_file(&path);
    Some(if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    })
}

/// The samplers of the heap in T and E.
const HEAP: u32 = 16;

fn bindings(p: &Value, prog: &Program) -> Bindings {
    let found = descriptors(prog).unwrap_or_else(|e| panic!("{}: {e}", p["name"]));
    Bindings {
        textures: found
            .iter()
            .filter(|d| d.kind == DescriptorKind::Texture)
            .map(|t| (t.slot, class(p)))
            .collect(),
        local_size: local(p),
        heap_samplers: HEAP,
        ..Bindings::default()
    }
}

#[test]
fn kernels_that_sample_bind_by_descriptor_and_translate() {
    let corpus = corpus();
    assert_eq!(
        corpus.len(),
        KERNELS + STORAGE + COPIES,
        "the corpus has changed"
    );
    assert_eq!(corpus.iter().filter(|p| is_copy(p)).count(), COPIES);
    assert_eq!(corpus.iter().filter(|p| is_storage(p)).count(), STORAGE);
    let mut validated = 0;
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let prog = program(p);
        // D.
        if let (Some(pre), Some(mesa)) = (&prog.preamble, p["preamble"].as_str()) {
            check_disasm(pre, mesa, &format!("{name} preamble"));
        }
        check_disasm(&prog.main, p["main"].as_str().unwrap(), name);
        // R.
        let found = descriptors(&prog).unwrap_or_else(|e| panic!("{name}: {e}"));
        if is_storage(p) {
            // #1890: the preamble copies the texture descriptor of the
            // loaded image into slot 0 and the PBE descriptor of the stored
            // one into slot 1, at constant offsets of the set.
            let slots: Vec<(DescriptorKind, u32)> =
                found.iter().map(|d| (d.kind, d.slot)).collect();
            assert_eq!(
                slots,
                [(DescriptorKind::Texture, 0), (DescriptorKind::Texture, 1)],
                "{name}"
            );
            continue;
        }
        let tex = found
            .iter()
            .filter(|d| d.kind == DescriptorKind::Texture)
            .count();
        let smp = found
            .iter()
            .filter(|d| d.kind == DescriptorKind::Sampler)
            .count();
        let (n_tex, n_smp) = expected(p);
        assert_eq!(tex, n_tex, "{name}: textures {found:?}");
        assert!(smp <= n_smp, "{name}: samplers {found:?}");
        // T.
        let t = translate(&prog, Stage::Kernel, &bindings(p, &prog))
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(t.interface.descriptors, found, "{name}");
        assert_eq!(t.interface.textures.len(), n_tex, "{name}");
        assert_eq!(t.interface.push_bytes, KERNEL_PUSH_BYTES, "{name}");
        // V.
        if let Some(v) = spirv_val(&t.spirv, name) {
            v.unwrap_or_else(|e| panic!("{name}: spirv-val: {e}"));
            validated += 1;
        }
    }
    println!(
        "#1843 T: {} kernels translated, {validated} validated by spirv-val",
        corpus.len() - STORAGE
    );
}

// E. Guest memory: the descriptor set, the root table the driver's
// preamble reads its push constants from, and the buffer the kernel stores
// into, each a page of 16 KiB in one 32 MiB region, reached through the
// address table of GD4.

const PAGE: u64 = 1 << 14;
/// The GPU address of the descriptor set: high bits set, so a base read
/// as 32 bits misses.
const SET: u64 = 0x0000_0012_3456_0000;
const ROOT: u64 = SET + PAGE;
const OUT: u64 = SET + 2 * PAGE;
/// The device addresses of the address table, of its sixteen zero bytes and
/// of the first page.
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const DEVICE_PAGE: u64 = 0x5000_0000;
/// The word of the buffer that no store reached.
const UNWRITTEN: u32 = 0xdead_beef;

/// Guest memory as the executor's device sees it, and the texture unit,
/// which records every request and answers it by [`answer`].
struct Device {
    /// The words of each page, by its GPU address.
    pages: Vec<(u64, Vec<u32>)>,
    asked: RefCell<Vec<Sample>>,
}

impl Device {
    fn new(set: Vec<u8>, root: Vec<u8>) -> Device {
        let words = |b: Vec<u8>| {
            let mut w: Vec<u32> = b
                .chunks(4)
                .map(|c| {
                    let mut x = [0u8; 4];
                    x[..c.len()].copy_from_slice(c);
                    u32::from_le_bytes(x)
                })
                .collect();
            w.resize((PAGE / 4) as usize, 0);
            w
        };
        Device {
            pages: vec![
                (SET, words(set)),
                (ROOT, words(root)),
                (OUT, vec![UNWRITTEN; (PAGE / 4) as usize]),
            ],
            asked: RefCell::new(Vec::new()),
        }
    }

    /// The page and word of device address `a`.
    fn at(&self, a: u64) -> Option<(usize, usize)> {
        let k = usize::try_from(a.checked_sub(DEVICE_PAGE)? / PAGE).ok()?;
        let w = ((a - DEVICE_PAGE) % PAGE / 4) as usize;
        (k < self.pages.len()).then_some((k, w))
    }

    /// The word of the buffer at GPU address `a`.
    fn out(&self, a: u64) -> u32 {
        self.pages[2].1[((a - OUT) / 4) as usize]
    }
}

impl DeviceMemory for Device {
    fn read(&self, a: u64) -> Option<u32> {
        let second = TABLE + 8 * TABLE_TOP;
        if (TABLE..TABLE + 8 * (TABLE_TOP + TABLE_SECOND)).contains(&a) {
            let i = (a - TABLE) / 8;
            let e = if i == SET >> 25 {
                second
            } else if i >= TABLE_TOP {
                let page = i - TABLE_TOP;
                self.pages
                    .iter()
                    .position(|(va, _)| (va >> 14) & (TABLE_SECOND - 1) == page)
                    .map_or(0, |k| DEVICE_PAGE + k as u64 * PAGE)
            } else {
                0
            };
            return Some(if a.is_multiple_of(8) {
                e as u32
            } else {
                (e >> 32) as u32
            });
        }
        if (ZERO..ZERO + 16).contains(&a) {
            return Some(0);
        }
        let (k, w) = self.at(a)?;
        Some(self.pages[k].1[w])
    }

    fn write(&mut self, a: u64, v: u32) -> bool {
        match self.at(a) {
            Some((k, w)) => {
                self.pages[k].1[w] = v;
                true
            }
            None => false,
        }
    }

    fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
        self.asked.borrow_mut().push(q.clone());
        Some(answer(q))
    }
}

/// The answer of the texture unit: four values in eighths from a hash of
/// the request, exact in a half. A fetch's level 0 is the same whether
/// the module names it or not.
fn answer(q: &Sample) -> [u32; 4] {
    let q = normal(q);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in format!("{q:?}").bytes() {
        h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
    }
    [0, 1, 2, 3].map(|i| (((h >> (16 * i)) & 0xff) as f32 / 8.0 + i as f32).to_bits())
}

/// A request with a fetch's absent level made 0.
fn normal(q: &Sample) -> Sample {
    let mut q = q.clone();
    if q.kind == SampleKind::Fetch && q.level.is_none() {
        q.level = Some(0);
    }
    q
}

/// The descriptor set of the GLSL kernels, as the driver lays it out
/// (`vk_sample.rs`): four bindings of 64 bytes, the texture at 0, the
/// sampler at 24, the sampler's index in the heap at 32, its clamp-to-zero
/// twin at 34 (negative where the border is the chip's own), its LOD bias
/// as a half at 36 and the border colour at 44; the storage buffer of
/// binding 5 at 4352, its address and size.
#[derive(Clone, Copy, Debug)]
struct Set {
    clamp: i16,
    /// The first and last level in word 1 of every texture descriptor.
    levels: (u32, u32),
}

/// The sets of E: no emulated border, a border emulated with the heap's
/// sampler 5 (handle 33), and a handle past the heap of 16 on a texture of
/// one level.
const SETS: [Set; 3] = [
    Set {
        clamp: -1,
        levels: (0, 3),
    },
    Set {
        clamp: 33,
        levels: (0, 3),
    },
    Set {
        clamp: 68,
        levels: (2, 2),
    },
];

fn sampler_bias(binding: u32) -> (f32, u16) {
    match binding {
        0 => (1.0, 0x3c00),
        1 => (0.25, 0x3400),
        2 => (0.5, 0x3800),
        _ => (-0.5, 0xb800),
    }
}

fn border(binding: u32) -> [f32; 4] {
    match binding {
        0 => [0.5, 0.25, 1.0, 0.0],
        1 => [0.25, 0.75, 0.5, 1.0],
        2 => [1.0, 0.0, 0.25, 0.5],
        _ => [0.75, 0.5, 0.0, 0.25],
    }
}

const SSBO_AT: usize = 4352;

fn set_bytes(set: Set) -> Vec<u8> {
    let mut b = vec![0u8; SSBO_AT + 16];
    for binding in 0..4u32 {
        let at = 64 * binding as usize;
        let word1 = (set.levels.0 << 24) | (set.levels.1 << 28);
        b[at + 4..at + 8].copy_from_slice(&word1.to_le_bytes());
        b[at + 32..at + 34].copy_from_slice(&7u16.to_le_bytes());
        b[at + 34..at + 36].copy_from_slice(&set.clamp.to_le_bytes());
        b[at + 36..at + 38].copy_from_slice(&sampler_bias(binding).1.to_le_bytes());
        for (i, c) in border(binding).iter().enumerate() {
            b[at + 44 + 4 * i..at + 48 + 4 * i].copy_from_slice(&c.to_bits().to_le_bytes());
        }
    }
    b[SSBO_AT..SSBO_AT + 8].copy_from_slice(&OUT.to_le_bytes());
    b[SSBO_AT + 8..SSBO_AT + 12].copy_from_slice(&(PAGE as u32).to_le_bytes());
    b
}

/// The global size of a GLSL kernel's run: 16 by 16, as its index of the
/// buffer assumes.
const GLSL_GLOBAL: [u32; 3] = [16, 16, 1];

/// The coordinate the driver gives a fetch at a level the texture lacks
/// (its word list's u11: `bcsel` with 0xfff0 in the NIR of `kfetch`).
const FETCH_OUT: u32 = 0xfff0;

/// The uniform words of a run: the root table in `du0`, the set in `du2`,
/// and for `kfetch` the constants the driver put in its word list (the
/// level 1 of the GLSL in u10l, the out-of-range coordinate in u11).
fn uniforms(name: &str) -> Vec<u32> {
    let mut u = vec![0u32; 24];
    u[0] = ROOT as u32;
    u[1] = (ROOT >> 32) as u32;
    u[2] = SET as u32;
    u[3] = (SET >> 32) as u32;
    if name == "kfetch" {
        u[10] = 1;
        u[11] = FETCH_OUT;
    }
    u
}

fn push(global: [u32; 3]) -> Vec<u32> {
    let mut p = vec![TABLE as u32, (TABLE >> 32) as u32, ZERO as u32, 0];
    for g in global {
        p.extend([g, 0]);
    }
    // No bound of the steps of a thread, and no status word (#1882); no
    // save area, and no resumption (#1912).
    // GZ28v: no computed texture. GZ28y: the part's first group is 0.
    p.extend([u32::MAX, u32::MAX, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    p.extend([0; 6]);
    // No record of the rows written (card #3010).
    p.extend([0; 2]);
    assert_eq!(p.len() * 4, KERNEL_PUSH_BYTES as usize);
    p
}

/// What a GLSL kernel asks at invocation (x, y) with `set`, and the four
/// words it stores at its element of the buffer: as `vk_sample.rs`'s
/// reference, a sample whose sampler has an emulated border is asked with
/// the descriptor's sampler and with the heap's clamp-to-zero twin.
fn reference(name: &str, x: u32, y: u32, set: Set) -> (Vec<Sample>, [u32; 4]) {
    let (u, v) = ((x as f32 + 0.5) / 16.0, (y as f32 + 0.5) / 16.0);
    let heap = (set.clamp >= 0).then(|| {
        let entry = (set.clamp as u32).wrapping_sub(HEAP_FIRST_HANDLE);
        HEAP_BINDING + entry.min(HEAP - 1)
    });
    let f = |a: [u32; 4]| a.map(f32::from_bits);
    let bits = |c: [f32; 4]| c.map(f32::to_bits);
    let sample = |q: Sample, binding: u32, ss: u32, gather: bool| -> (Vec<Sample>, [f32; 4]) {
        let mut a = q.clone();
        a.sampler = Some(SAMPLER_BINDING + ss);
        let ra = f(answer(&a));
        match heap {
            None => (vec![a], ra),
            Some(h) => {
                let mut b = q;
                b.sampler = Some(h);
                let rb = f(answer(&b));
                let bc = border(binding);
                let c = if gather {
                    [0, 1, 2, 3].map(|i| if rb[i] == ra[i] { rb[i] } else { bc[2] })
                } else {
                    [0, 1, 2, 3].map(|i| bc[i] * (ra[i] - rb[i]) + rb[i])
                };
                (vec![a, b], c)
            }
        }
    };
    let explicit = || {
        let mut q = Sample::new(SampleKind::Explicit, TEXTURE_BINDING, num::DIM_2D, false);
        q.coord = vec![u, v];
        q
    };
    let (samples, colour) = match name {
        "kfetch" => {
            let mut q = Sample::new(SampleKind::Fetch, TEXTURE_BINDING, num::DIM_2D, false);
            let fx = if set.levels.0 == set.levels.1 {
                FETCH_OUT as i32
            } else {
                (x & 7) as i32
            };
            q.texel = vec![fx, (y & 7) as i32];
            q.level = Some(1);
            let r = f(answer(&q));
            (vec![q], r)
        }
        "kfetch_image" => {
            let mut q = Sample::new(SampleKind::Fetch, TEXTURE_BINDING, num::DIM_2D, false);
            q.texel = vec![x as i32, y as i32 + 1];
            q.level = Some(0);
            let r = f(answer(&q));
            (vec![q], r)
        }
        "klod" => {
            let mut q = explicit();
            q.lod = Some(1.5 + sampler_bias(1).0);
            sample(q, 1, 1, false)
        }
        "kgrad" => {
            let k = sampler_bias(0).0.exp2();
            let mut q = explicit();
            q.grad = Some((vec![0.25 * k, 0.0], vec![0.0, 0.125 * k]));
            sample(q, 0, 1, false)
        }
        "kseparate" => {
            let mut q = explicit();
            q.lod = Some(sampler_bias(3).0);
            sample(q, 3, 1, false)
        }
        "kgather" => {
            let mut q = Sample::new(SampleKind::Gather, TEXTURE_BINDING, num::DIM_2D, false);
            q.coord = vec![u, v];
            q.component = Some(2);
            sample(q, 1, 1, true)
        }
        other => panic!("no reference for {other}"),
    };
    (samples, bits(colour))
}

/// The requests as a sorted list of their normal forms, to compare two
/// runs whose invocations ask in another order.
fn sorted(samples: &[Sample]) -> Vec<String> {
    let mut v: Vec<String> = samples.iter().map(|q| format!("{:?}", normal(q))).collect();
    v.sort();
    v
}

/// Run `prog`'s translation as a dispatch of `groups` groups over `dev`.
fn run(p: &Value, prog: &Program, global: [u32; 3], uniforms: &[u32], dev: &mut Device) {
    let name = p["name"].as_str().unwrap();
    let t = translate(prog, Stage::Kernel, &bindings(p, prog))
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    let local = local(p);
    let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));
    exec::dispatch(
        &t.spirv,
        &Grid {
            groups,
            local,
            limit: None,
        },
        uniforms,
        &push(global),
        dev,
    )
    .unwrap_or_else(|e| panic!("{name}: E: {e}"));
}

#[test]
fn kernels_that_sample_ask_for_what_their_glsl_means() {
    let corpus = corpus();
    let mut points = 0;
    let mut heaped = 0;
    let mut failures = Vec::new();
    for p in corpus.iter().filter(|p| !is_copy(p) && !is_storage(p)) {
        let name = p["name"].as_str().unwrap();
        let prog = program(p);
        for set in SETS {
            let mut dev = Device::new(set_bytes(set), vec![0u8; 64]);
            run(p, &prog, GLSL_GLOBAL, &uniforms(name), &mut dev);
            let mut want = Vec::new();
            for y in 0..GLSL_GLOBAL[1] {
                for x in 0..GLSL_GLOBAL[0] {
                    let (samples, colour) = reference(name, x, y, set);
                    want.extend(samples);
                    let at = OUT + 16 * u64::from(y * 16 + x);
                    let got = [0, 1, 2, 3].map(|c| dev.out(at + 4 * c));
                    if got != colour {
                        failures.push(format!(
                            "{name} at ({x}, {y}) {set:?}: stored {got:08x?}, want {colour:08x?}"
                        ));
                    } else {
                        points += 1;
                    }
                }
            }
            let asked = dev.asked.borrow().clone();
            if sorted(&asked) != sorted(&want) {
                failures.push(format!(
                    "{name} {set:?}: asked {} requests, want {}; first asked {:?}, first wanted {:?}",
                    asked.len(),
                    want.len(),
                    asked.first(),
                    want.first()
                ));
            }
            if asked
                .iter()
                .any(|q| q.sampler.is_some_and(|s| s >= HEAP_BINDING))
            {
                heaped += 1;
            }
        }
    }
    let shown: Vec<&String> = failures.iter().take(12).collect();
    assert!(
        failures.is_empty(),
        "{} failures:\n{shown:#?}",
        failures.len()
    );
    let n = (GLSL_GLOBAL[0] * GLSL_GLOBAL[1]) as usize;
    assert_eq!(points, KERNELS * SETS.len() * n);
    assert!(heaped > 0, "no run reached the sampler heap");
    println!("#1843 E: {KERNELS} kernels, {points} invocations checked");
}

// The read-back kernel. Its push constants (`vk_meta_push_data`), at the
// places of the root table its preamble loads them from: the buffer's
// address at 488, the row and the layer extent in bytes at 496, the source
// offset in texels (x, y and the layer) at 504, the grid (width and height)
// at 536; the base of the dispatch (in groups) at 80, 0 here. Its sampled
// image, the driver's push descriptor, is at 48 in its set (zero here: the
// executor's texture unit answers by the request alone).

const ROOT_BUFFER: usize = 488;
const ROOT_EXTENTS: usize = 496;
const ROOT_OFFSET: usize = 504;
const ROOT_GRID: usize = 536;

/// A copy of E: the region of `vkCmdCopyImageToBuffer`.
struct Region {
    offset: [u32; 3],
    grid: [u32; 2],
    row: u32,
    layer: u32,
    /// The buffer's offset from the start of its page.
    buffer: u64,
}

const REGIONS: [Region; 2] = [
    // A whole 2D image of 40 by 24, packed.
    Region {
        offset: [0, 0, 0],
        grid: [40, 24],
        row: 0,
        layer: 0,
        buffer: 0,
    },
    // A part at an offset, of layer 1, with a longer row, past the start of
    // the buffer.
    Region {
        offset: [3, 5, 1],
        grid: [13, 7],
        row: 20,
        layer: 0,
        buffer: 256,
    },
];

fn copy_root(r: &Region, texel: u32) -> Vec<u8> {
    let mut b = vec![0u8; 1024];
    let mut put = |at: usize, w: u32| b[at..at + 4].copy_from_slice(&w.to_le_bytes());
    let row = r.row.max(r.grid[0]) * texel;
    let addr = OUT + r.buffer;
    put(ROOT_BUFFER, addr as u32);
    put(ROOT_BUFFER + 4, (addr >> 32) as u32);
    put(ROOT_EXTENTS, row);
    put(ROOT_EXTENTS + 4, row * r.grid[1] + r.layer);
    for (i, o) in r.offset.iter().enumerate() {
        put(ROOT_OFFSET + 4 * i, *o);
    }
    put(ROOT_GRID, r.grid[0]);
    put(ROOT_GRID + 4, r.grid[1]);
    b
}

#[test]
fn the_drivers_read_back_kernel_fetches_each_texel_into_the_buffer() {
    let corpus = corpus();
    let mut texels = 0;
    for p in corpus.iter().filter(|p| is_copy(p)) {
        let name = p["name"].as_str().unwrap();
        // The bytes of a texel: the store of rgba8 takes the low byte of
        // each component, that of rgba32f each whole word.
        let texel: u32 = if name == "copy_rgba8" { 4 } else { 16 };
        let prog = program(p);
        for r in &REGIONS {
            let mut dev = Device::new(vec![0u8; 64], copy_root(r, texel));
            let local = local(p);
            let global = [
                r.grid[0].next_multiple_of(local[0]),
                r.grid[1].next_multiple_of(local[1]),
                1,
            ];
            run(p, &prog, global, &uniforms(name), &mut dev);
            let row = r.row.max(r.grid[0]) * texel;
            let mut want: BTreeMap<u64, u32> = BTreeMap::new();
            let mut asked = Vec::new();
            for y in 0..r.grid[1] {
                for x in 0..r.grid[0] {
                    let mut q = Sample::new(SampleKind::Fetch, TEXTURE_BINDING, num::DIM_2D, true);
                    q.texel = vec![
                        (x + r.offset[0]) as i32,
                        (y + r.offset[1]) as i32,
                        r.offset[2] as i32,
                    ];
                    q.level = Some(0);
                    let a = answer(&q);
                    asked.push(q);
                    let at = OUT + r.buffer + u64::from(y * row + x * texel);
                    if texel == 4 {
                        let w = a
                            .iter()
                            .enumerate()
                            .fold(0u32, |w, (c, v)| w | ((v & 0xff) << (8 * c)));
                        want.insert(at, w);
                    } else {
                        for (c, v) in a.iter().enumerate() {
                            want.insert(at + 4 * c as u64, *v);
                        }
                    }
                    texels += 1;
                }
            }
            assert_eq!(
                sorted(&dev.asked.borrow()),
                sorted(&asked),
                "{name}: the requests"
            );
            // Every word of the buffer: the texels where the copy puts
            // them, and nothing else written.
            let mut wrong = Vec::new();
            for k in 0..PAGE / 4 {
                let a = OUT + 4 * k;
                let w = want.get(&a).copied().unwrap_or(UNWRITTEN);
                if dev.out(a) != w {
                    wrong.push(format!("{a:#x}: {:#010x}, want {w:#010x}", dev.out(a)));
                }
            }
            assert!(
                wrong.is_empty(),
                "{name} at {:?}: {} words wrong, first {:?}",
                r.offset,
                wrong.len(),
                &wrong[..wrong.len().min(6)]
            );
        }
    }
    println!("#1843 copy: {COPIES} read-back kernels, {texels} texels copied");
}
