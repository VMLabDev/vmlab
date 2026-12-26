//! The harness of GD16 for GZ14b (`hv/docs/plans/phase-asahi/GS1-GPU.md`,
//! `GZ14-REPORT.md` S2): compute kernels, the kernel half of the translator
//! (GP-f steps 1, 2 and 5) against Mesa's compiler at the pin of GW2 as a
//! running program. GZ15 adds a kernel for each atomic operation on global
//! and on local memory, each width of local memory, and barriers in one and
//! two axes, in a loop, after a store by address, and in a ragged launch;
//! the translation gets the bytes of local memory Mesa's compiler states
//! for the kernel (`local_bytes`), as the renderer reads them from the
//! `USC Shared` word.
//!
//! The corpus `tests/corpus/cs.jsonl` is made by `hv/scripts/agx-oracle.sh`
//! (`agx-oracle/cs.c`): each kernel of `agx-oracle/cs/` is GLSL, compiled to
//! SPIR-V by glslang, and that SPIR-V compiled by Mesa's AGX compiler. Each
//! writes a function of its thread's place into a buffer at a fixed GPU
//! address, at the thread's place in the global grid, and one reads a second
//! buffer.
//!
//! For each kernel: D, every instruction's line in Mesa's syntax equals Mesa's
//! disassembler's line; T, the AGX code translates as a kernel of its local
//! size; V, `spirv-val` accepts the translation for Vulkan 1.2, where the
//! tool is installed; E, the memory the two ways leave is the same word for word. The
//! first way runs the SPIR-V of the GLSL on the executor, the threads inside
//! the global size only, as the GPU runs a launch whose global size is not a
//! whole number of groups (GF21), against a memory where the GPU address is
//! the device address. The second way runs the translation over whole groups
//! with the global size in its push constants, against a memory where each
//! page of the buffers is somewhere else and found through the address table
//! of GD4, and reads the buffers back by GPU address.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, DeviceMemory, Grid};
use vmlab_hv_agx::isa::Instr;
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{
    Bindings, KERNEL_PUSH_BYTES, PAGE, Stage, TABLE_SECOND, TABLE_TOP, translate,
};

/// The kernels of the corpus of mesa-26.3.1 (fec8830e).
const KERNELS: usize = 48;
/// The kernels Mesa's compiler writes with instructions of a later card,
/// and the reason. GZ17 took the last one, `latomic_ticket`: an atomic whose
/// result every thread uses becomes one atomic for the subgroup and a scan
/// of it (`nir_opt_uniform_atomics`), the subgroup instructions of GD13.
const LATER: &[(&str, &str)] = &[];
/// The subgroup kernels of GZ17 (`agx-oracle/sg/`, `tests/corpus/sg.jsonl`).
const SUBGROUP_KERNELS: usize = 17;
/// The GPU addresses of the buffers the kernels write and read
/// (`agx-oracle/cs/*.comp`, `OUT` and `IN`).
const OUT: u64 = 0x10_0000_0000;
const IN: u64 = 0x20_0000_0000;
/// The pages of each buffer.
const BUFFER_PAGES: u64 = 4;
/// A word nothing wrote.
const UNWRITTEN: u32 = 0xdead_beef;
/// Where the translation's memory keeps the address table, the zero bytes
/// and the pages.
const TABLE: u64 = 0x1000_0000;
const ZERO: u64 = 0x2000_0000;
const PAGES: u64 = 0x4000_0000;

fn lines(file: &str) -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/corpus")
        .join(file);
    std::fs::read_to_string(&path)
        .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        .lines()
        .map(|l| serde_json::from_str(l).expect("a JSON line"))
        .collect()
}

fn hex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn words(s: &str) -> Vec<u32> {
    (0..s.len())
        .step_by(8)
        .map(|i| u32::from_str_radix(&s[i..i + 8], 16).unwrap())
        .collect()
}

fn num(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or_else(|| panic!("{k}"))
}

fn program_of(p: &Value) -> Program {
    let code = hex(p["code"].as_str().unwrap());
    let preamble = p["has_preamble"]
        .as_bool()
        .unwrap()
        .then(|| num(p, "preamble_offset") as usize);
    decode_program(&code, preamble, num(p, "main_offset") as usize)
        .unwrap_or_else(|e| panic!("{}: {e}", p["name"]))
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

/// The global size of a kernel, from the `// global: x y z` line of its GLSL.
fn global(glsl: &str) -> [u32; 3] {
    let line = glsl
        .lines()
        .find_map(|l| l.strip_prefix("// global: "))
        .expect("a global line");
    let v: Vec<u32> = line
        .split_whitespace()
        .map(|n| n.parse().unwrap())
        .collect();
    [v[0], v[1], v[2]]
}

/// What the kernels read from `IN`.
fn input(i: u64) -> u32 {
    (i as u32).wrapping_mul(0x9e37_79b9) ^ 0x5bd1_e995
}

/// The two buffers by GPU address: `OUT` unwritten, `IN` filled.
fn buffers() -> BTreeMap<u64, u32> {
    let mut m = BTreeMap::new();
    for i in 0..BUFFER_PAGES * PAGE / 4 {
        m.insert(OUT + 4 * i, UNWRITTEN);
        m.insert(IN + 4 * i, input(i));
    }
    m
}

/// The memory of the first way: the GPU address is the device address.
struct Flat(BTreeMap<u64, u32>);

impl DeviceMemory for Flat {
    fn read(&self, a: u64) -> Option<u32> {
        self.0.get(&a).copied()
    }
    fn write(&mut self, a: u64, v: u32) -> bool {
        match self.0.get_mut(&a) {
            Some(w) => {
                *w = v;
                true
            }
            None => false,
        }
    }
}

/// The memory of the second way: the address table of GD4 at `TABLE`, the
/// zero bytes at `ZERO`, and the pages of the buffers in the reverse of
/// their order from `PAGES`.
struct Paged {
    table: Vec<u64>,
    /// The device address of each page by its GPU address.
    pages: HashMap<u64, u64>,
    words: HashMap<u64, u32>,
}

impl Paged {
    fn new(buffers: &BTreeMap<u64, u32>) -> Paged {
        let mut table = vec![0u64; TABLE_TOP as usize];
        let mut seconds: Vec<u64> = Vec::new();
        let mut pages = HashMap::new();
        let mut gpu_pages: Vec<u64> = buffers.keys().map(|a| a & !(PAGE - 1)).collect();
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
        let mut words = HashMap::new();
        for (a, v) in buffers {
            let device = pages[&(a & !(PAGE - 1))] + (a & (PAGE - 1));
            words.insert(device, *v);
        }
        Paged {
            table,
            pages,
            words,
        }
    }

    /// The buffers read back by GPU address.
    fn buffers(&self, like: &BTreeMap<u64, u32>) -> BTreeMap<u64, u32> {
        like.keys()
            .map(|a| {
                let device = self.pages[&(a & !(PAGE - 1))] + (a & (PAGE - 1));
                (*a, self.words[&device])
            })
            .collect()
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
        if (ZERO..ZERO + 16).contains(&a) {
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

/// `spirv-val` on a module for Vulkan 1.2, whose core has the device
/// addresses of GD4; `None` where the tool is not installed.
fn spirv_val(words: &[u32], name: &str) -> Option<Result<(), String>> {
    Command::new("spirv-val").arg("--version").output().ok()?;
    let path = std::env::temp_dir().join(format!("vmlab-agx-cs-{}-{name}.spv", std::process::id()));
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

/// D, T, V and E for every kernel of `corpus`; gives the number of kernels
/// with a ragged grid and the instructions of Mesa reached, by mnemonic.
fn check_corpus(what: &str, corpus: &[Value]) -> (usize, BTreeMap<String, usize>) {
    let mut ragged = 0;
    let mut validated = 0;
    let mut ordered = 0;
    let mut table = Vec::new();
    let mut reached: BTreeMap<String, usize> = BTreeMap::new();
    let started = std::time::Instant::now();
    for p in corpus {
        let name = p["name"].as_str().unwrap();
        let glsl = p["glsl"].as_str().unwrap();
        for part in ["preamble_disasm", "main_disasm"] {
            for line in p[part].as_str().unwrap_or("").lines() {
                if let Some(m) = line.get(28..).and_then(|l| l.split_whitespace().next()) {
                    *reached.entry(m.to_string()).or_default() += 1;
                }
            }
        }
        if let Some((_, why)) = LATER.iter().find(|(n, _)| *n == name) {
            let code = hex(p["code"].as_str().unwrap());
            let decoded = decode_program(&code, None, num(p, "main_offset") as usize);
            assert!(decoded.is_err(), "{name}: decodes, but needs {why}");
            table.push(format!(
                "{name}: refused, it needs {why}: {}",
                decoded.unwrap_err()
            ));
            continue;
        }
        let begun = std::time::Instant::now();
        let program = program_of(p);
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);

        let local: Vec<u32> = p["local"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u32)
            .collect();
        let local = [local[0], local[1], local[2]];
        let global = global(glsl);
        let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));
        if (0..3).any(|c| !global[c].is_multiple_of(local[c])) {
            ragged += 1;
        }

        let reference = words(p["spirv"].as_str().unwrap());
        let mut flat = Flat(buffers());
        let ran = exec::dispatch(
            &reference,
            &Grid {
                groups,
                local,
                limit: Some(global),
            },
            &[],
            &[],
            &mut flat,
        )
        .unwrap_or_else(|e| panic!("{name}: the SPIR-V of the GLSL: {e}"));
        assert_eq!(ran, global.iter().map(|n| u64::from(*n)).product::<u64>());

        let bindings = Bindings {
            local_size: local,
            local_bytes: num(p, "local_bytes") as u32,
            ..Bindings::default()
        };
        let t =
            translate(&program, Stage::Kernel, &bindings).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(t.interface.push_bytes, KERNEL_PUSH_BYTES, "{name}");
        ordered += t.interface.order_barriers;
        if let Some(v) = spirv_val(&t.spirv, name) {
            v.unwrap_or_else(|e| panic!("{name}: spirv-val: {e}"));
            validated += 1;
        }
        let start = buffers();
        let mut paged = Paged::new(&start);
        let all = exec::dispatch(
            &t.spirv,
            &Grid {
                groups,
                local,
                limit: None,
            },
            &[],
            &push(global),
            &mut paged,
        )
        .unwrap_or_else(|e| panic!("{name}: the translation: {e}"));
        let threads: u64 = local.iter().map(|n| u64::from(*n)).product();
        assert_eq!(
            all,
            threads * groups.iter().map(|n| u64::from(*n)).product::<u64>()
        );

        let theirs = &flat.0;
        let ours = paged.buffers(&start);
        let written = theirs
            .range(OUT..IN)
            .filter(|(_, v)| **v != UNWRITTEN)
            .count();
        assert!(written > 0, "{name}: the GLSL wrote nothing");
        for (a, want) in theirs {
            assert_eq!(
                ours[a], *want,
                "{name}: the word at {a:#x}: the translation {:#x}, the GLSL {want:#x}",
                ours[a]
            );
        }
        table.push(format!(
            "{name}: local {local:?}, global {global:?}, {ran} of {all} invocations inside, {written} words, {} barriers of GD25, {:.1} s",
            t.interface.order_barriers,
            begun.elapsed().as_secs_f64()
        ));
    }
    println!("{}", table.join("\n"));
    println!(
        "{what}: {} kernels, {} refused for a later card, {validated} validated by spirv-val, {ordered} barriers of GD25, in {:.1} s",
        corpus.len(),
        LATER.len(),
        started.elapsed().as_secs_f64()
    );
    println!(
        "GU8: {} instructions of Mesa reached, by mnemonic: {reached:?}",
        reached.len()
    );
    (ragged, reached)
}

#[test]
fn kernels_compute_what_their_glsl_computes() {
    let corpus = lines("cs.jsonl");
    assert_eq!(corpus.len(), KERNELS, "the corpus of mesa-26.3.1");
    let (ragged, reached) = check_corpus("compute corpus", &corpus);
    assert!(ragged >= 8, "kernels with a ragged grid: {ragged}");
    for m in [
        "atomic",
        "latomic",
        "lload",
        "lstore",
        "barrier",
        "memory_barrier",
        "unknown_barrier_1",
        "unknown_barrier_2",
        "image_barrier_1",
    ] {
        assert!(reached.contains_key(m), "the corpus reaches no {m}");
    }
}

/// #1882: the bound of a thread's steps. dEQP's copy of
/// `non_resident_buffer_copy_src_alloc_none_16777216` (`commonPrograms` in
/// `vktSparseResourcesBufferSparseResidency.cpp`) is one thread in a loop
/// of 4,194,304 passes, one launch of one group that no split into parts
/// bounds, and it held the host's queue past amdgpu's 2 s. The corpus's
/// `loop` kernel stands for it: each thread of place x passes through its
/// loop `x & 15` times, at least once. Under a budget of no step every
/// thread leaves its loop at the end of its first pass and then writes
/// nothing, and a thread sets the status word; under a budget no thread
/// reaches, the kernel computes what its GLSL computes and sets nothing.
#[test]
fn the_one_thread_loop_of_non_resident_buffer_copy_src_stops_at_its_budget_of_steps() {
    const STATUS: u64 = 0x3000_0000;
    let corpus = lines("cs.jsonl");
    let p = corpus.iter().find(|p| p["name"] == "loop").unwrap();
    let program = program_of(p);
    let local = [16, 1, 1];
    let global = global(p["glsl"].as_str().unwrap());
    let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));
    let bindings = Bindings {
        local_size: local,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let mut flat = Flat(buffers());
    let grid = Grid {
        groups,
        local,
        limit: Some(global),
    };
    exec::dispatch(
        &words(p["spirv"].as_str().unwrap()),
        &grid,
        &[],
        &[],
        &mut flat,
    )
    .unwrap();
    for (budget, stops) in [(0u64, true), (u64::MAX, false)] {
        let start = buffers();
        let mut paged = Paged::new(&start);
        paged.words.insert(STATUS, 0);
        let mut constants = push(global);
        constants[10..14].copy_from_slice(&[
            budget as u32,
            (budget >> 32) as u32,
            STATUS as u32,
            (STATUS >> 32) as u32,
        ]);
        let grid = Grid {
            groups,
            local,
            limit: None,
        };
        exec::dispatch(&t.spirv, &grid, &[], &constants, &mut paged).unwrap();
        let ours = paged.buffers(&start);
        assert_eq!(paged.words[&STATUS], u32::from(stops), "budget {budget}");
        for x in 0..u64::from(global[0]) {
            let a = OUT + 4 * x;
            let want = flat.0[&a];
            if stops {
                assert_eq!(ours[&a], UNWRITTEN, "budget {budget}: thread {x}");
            } else {
                assert_eq!(ours[&a], want, "budget {budget}: thread {x}");
            }
        }
    }
}

/// Card #3221: the module that resumes the threads which the one with
/// `bindings` saved, whose records are the same `record` bytes. `name` names
/// the file for the validator, and no other test uses it.
fn way_back(program: &Program, bindings: &Bindings, record: u32, name: &str) -> Vec<u32> {
    let bindings = Bindings {
        resumes: true,
        ..bindings.clone()
    };
    let t = translate(program, Stage::Kernel, &bindings).unwrap();
    assert_eq!(t.interface.resume_bytes, record);
    if let Some(r) = spirv_val(&t.spirv, &format!("{name}-back")) {
        r.unwrap();
    }
    t.spirv
}

/// #1912: a thread past its budget of steps saves itself at the end of a
/// pass and goes on in the next submission. The corpus's `loop` kernel
/// (thread `x` makes `(x & 15) + 1` passes) runs on the executor as the
/// renderer runs it: submissions of the whole grid, each after the first
/// resuming the threads the one before it saved, until no thread saved.
/// Under a budget of no step each thread makes one pass a submission, so
/// thread 15 goes on over 16; under larger budgets fewer. Every thread
/// computes what its GLSL computes, and no thread is refused.
#[test]
fn a_one_thread_loop_past_its_budget_goes_on_in_the_next_submission() {
    const STATUS: u64 = 0x3000_0000;
    const SAVE: u64 = 0x3100_0000;
    let corpus = lines("cs.jsonl");
    let p = corpus.iter().find(|p| p["name"] == "loop").unwrap();
    let program = program_of(p);
    let local = [16, 1, 1];
    let global = global(p["glsl"].as_str().unwrap());
    let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));
    let bindings = Bindings {
        local_size: local,
        ..Bindings::default()
    };
    let t = translate(&program, Stage::Kernel, &bindings).unwrap();
    let record = t.interface.resume_bytes;
    assert!(record > 0, "the loop kernel saves its threads");
    if let Some(r) = spirv_val(&t.spirv, "resume") {
        r.unwrap();
    }
    let back = way_back(&program, &bindings, record, "resume");
    let mut flat = Flat(buffers());
    exec::dispatch(
        &words(p["spirv"].as_str().unwrap()),
        &Grid {
            groups,
            local,
            limit: Some(global),
        },
        &[],
        &[],
        &mut flat,
    )
    .unwrap();
    let threads = u64::from(global[0] * global[1] * global[2]);
    for (budget, most) in [(0u64, 16), (20, 6), (u64::MAX, 1)] {
        let start = buffers();
        let mut paged = Paged::new(&start);
        paged.words.insert(STATUS, 0);
        paged.words.insert(STATUS + 4, 0);
        for w in 0..threads * u64::from(record) / 4 {
            paged.words.insert(SAVE + 4 * w, 0);
        }
        let grid = Grid {
            groups,
            local,
            limit: None,
        };
        let mut submissions = 0;
        let mut resume = 0u32;
        loop {
            let mut constants = push(global);
            constants[10..18].copy_from_slice(&[
                budget as u32,
                (budget >> 32) as u32,
                STATUS as u32,
                (STATUS >> 32) as u32,
                SAVE as u32,
                (SAVE >> 32) as u32,
                resume,
                0,
            ]);
            let module = if resume == 0 { &t.spirv } else { &back };
            exec::dispatch(module, &grid, &[], &constants, &mut paged).unwrap();
            submissions += 1;
            assert_eq!(paged.words[&STATUS], 0, "budget {budget}: refused");
            if paged.words[&(STATUS + 4)] == 0 {
                break;
            }
            paged.words.insert(STATUS + 4, 0);
            resume = 1;
            assert!(submissions <= 32, "budget {budget}: no end");
        }
        assert_eq!(submissions, most, "budget {budget}: submissions");
        let ours = paged.buffers(&start);
        for x in 0..u64::from(global[0]) {
            let a = OUT + 4 * x;
            assert_eq!(ours[&a], flat.0[&a], "budget {budget}: thread {x}");
        }
        for w in 0..threads {
            assert_eq!(
                paged.words[&(SAVE + w * u64::from(record))],
                0,
                "budget {budget}: thread {w} left saved"
            );
        }
    }
}

/// Card #3206: a thread that saves itself takes along only the registers it
/// still reads. Every kernel of the corpus that can save its threads runs
/// once in one submission and once under a budget of no step, where every
/// thread saves itself at the end of each pass through a loop: the memory
/// is the same word for word, and a record holds a few of the 128 words of
/// the registers. A record of all of them made the host's compiler spill
/// in the text recognition kernels of macOS, which then took three times
/// as long.
#[test]
fn a_kernel_that_saves_its_threads_at_every_pass_computes_the_same() {
    const STATUS: u64 = 0x3000_0000;
    const SAVE: u64 = 0x3100_0000;
    /// What the save area holds before the first submission: no thread
    /// takes a register from a word that none wrote.
    const POISON: u32 = 0xa5a5_a5a5;
    let mut saving = 0;
    for p in lines("cs.jsonl") {
        let name = p["name"].as_str().unwrap();
        let local = [0, 1, 2].map(|c| p["local"][c].as_u64().unwrap() as u32);
        let bindings = Bindings {
            local_size: local,
            local_bytes: num(&p, "local_bytes") as u32,
            ..Bindings::default()
        };
        let t = translate(&program_of(&p), Stage::Kernel, &bindings).unwrap();
        let record = t.interface.resume_bytes;
        if record == 0 {
            continue;
        }
        saving += 1;
        let back = way_back(&program_of(&p), &bindings, record, name);
        let global = global(p["glsl"].as_str().unwrap());
        let grid = Grid {
            groups: [0, 1, 2].map(|c| global[c].div_ceil(local[c])),
            local,
            limit: None,
        };
        let start = buffers();
        let mut whole = Paged::new(&start);
        exec::dispatch(&t.spirv, &grid, &[], &push(global), &mut whole).unwrap();

        let words = u64::from(record) / 4;
        let threads = global.iter().map(|&n| u64::from(n)).product::<u64>();
        let mut paged = Paged::new(&start);
        paged.words.insert(STATUS, 0);
        for w in 0..threads * words {
            let state = w.is_multiple_of(words);
            let v = if state { 0 } else { POISON };
            paged.words.insert(SAVE + 4 * w, v);
        }
        let mut submissions = 0u32;
        loop {
            paged.words.insert(STATUS + 4, 0);
            let mut constants = push(global);
            let resume = u32::from(submissions > 0);
            constants[10..18].copy_from_slice(&[0, 0, STATUS as u32, 0, SAVE as u32, 0, resume, 0]);
            let module = if resume == 0 { &t.spirv } else { &back };
            exec::dispatch(module, &grid, &[], &constants, &mut paged).unwrap();
            submissions += 1;
            assert_eq!(paged.words[&STATUS], 0, "{name}: refused");
            if paged.words[&(STATUS + 4)] == 0 {
                break;
            }
            assert!(submissions < 10_000, "{name}: no end");
        }
        assert!(submissions > 1, "{name}: no thread saved itself");
        assert_eq!(paged.buffers(&start), whole.buffers(&start), "{name}");
        let kept = (2..130)
            .filter(|w| (0..threads).any(|x| paged.words[&(SAVE + 4 * (x * words + w))] != POISON))
            .count();
        println!("{name}: {submissions} submissions, {kept} words of registers in a record");
        assert!(kept <= 16, "{name}: {kept} words of registers saved");
    }
    assert!(saving > 0, "no kernel of the corpus saves its threads");
}

/// GZ17's proof (GP-f step 3, GD13): each ballot, shuffle mode and
/// subgroup operation on the generated inputs of `IN`, most under a mask
/// of those inputs that turns threads off, several in a ragged launch whose
/// last subgroup is short, one in a loop that threads leave at different
/// iterations, and the prefix sums of a group of 1,024 threads. The
/// reference is the GLSL's own SPIR-V on the executor, whose subgroup is
/// GD13's.
#[test]
fn subgroup_kernels_compute_what_their_glsl_computes() {
    let corpus = lines("sg.jsonl");
    assert_eq!(corpus.len(), SUBGROUP_KERNELS, "the corpus of mesa-26.3.1");
    let (ragged, reached) = check_corpus("subgroup corpus", &corpus);
    assert!(ragged >= 4, "kernels with a ragged grid: {ragged}");
    for m in ["ballot", "shuffle", "simd", "quad", "barrier"] {
        assert!(reached.contains_key(m), "the corpus reaches no {m}");
    }
    let lines: Vec<String> = corpus
        .iter()
        .flat_map(|p| {
            p["main_disasm"]
                .as_str()
                .unwrap_or("")
                .lines()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .collect();
    for sr in [
        "active_thread_index_in_simdgroup",
        "total_active_threads_in_simdgroup",
        "thread_index_in_simdgroup",
    ] {
        assert!(
            lines.iter().any(|l| l.contains(sr)),
            "the corpus reads no {sr}"
        );
    }
}
