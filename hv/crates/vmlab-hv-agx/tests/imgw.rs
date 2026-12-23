//! The harness of `imgw` by dimension and format (GZ16 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-g): image kernels, the image
//! half of the kernel translator, against Mesa's compiler at the pin of GW2
//! as a running program.
//!
//! The corpus `tests/corpus/img.jsonl` is made by `hv/scripts/agx-oracle.sh`
//! from the GLSL of `agx-oracle/img/`, compiled to SPIR-V by glslang and that
//! SPIR-V by Mesa's AGX compiler, with each image bound as the GL driver binds
//! it: image `n` is the texture state slot `2n` for loads and `2n + 1`, its
//! PBE descriptor, for stores (`agx-oracle/cs.c`, `bind_images`).
//!
//! For each kernel: D, every instruction's line in Mesa's syntax equals Mesa's
//! disassembler's line; T, the AGX code translates as a kernel of its local
//! size, its images bound by the class of their GLSL format; V, `spirv-val`
//! accepts the translation for Vulkan 1.2, where the tool is installed; E,
//! the images the two ways leave are the same texel for texel, each texel
//! taken through its format (the conversion of the host's storage image)
//! before the comparison. The first way runs the SPIR-V of the GLSL on the
//! executor with image `n` at binding `n`; the second runs the translation
//! with the same image at the bindings of its two slots. An image the GLSL
//! both loads and stores is one of `Bindings::image_loads`, so the
//! translation's loads read the storage image it writes (GD14).

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::process::Command;

use serde_json::Value;
use vmlab_hv_agx::exec::{self, DeviceMemory, Grid};
use vmlab_hv_agx::isa::Instr;
use vmlab_hv_agx::program::{Program, decode_program};
use vmlab_hv_agx::translate::{
    Bindings, Class, KERNEL_PUSH_BYTES, PUSH_WRITTEN, Stage, TEXTURE_BINDING, WRITTEN_ENTRY_BYTES,
    WRITTEN_FLAGS, WRITTEN_HEIGHT, WRITTEN_LAYERS, WRITTEN_SHIFT, translate,
};

/// The kernels of the corpus of mesa-26.3.1 (fec8830e).
const KERNELS: usize = 23;

fn lines() -> Vec<Value> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/corpus/img.jsonl");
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

fn program_of(p: &Value) -> Program {
    let code = hex(p["code"].as_str().unwrap());
    let preamble = p["has_preamble"]
        .as_bool()
        .unwrap()
        .then(|| p["preamble_offset"].as_u64().unwrap() as usize);
    decode_program(&code, preamble, p["main_offset"].as_u64().unwrap() as usize)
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

/// An image the GLSL declares.
#[derive(Clone, Debug)]
struct Decl {
    binding: u32,
    format: String,
    class: Class,
    loads: bool,
    stores: bool,
    /// A 1D array, whose layer is the GLSL's second coordinate and the
    /// third of the 2D array Mesa writes it as.
    array_1d: bool,
}

/// The images of the GLSL: `layout(<format>, binding = <n>) [readonly |
/// writeonly] uniform <type> <name>;`.
fn decls(glsl: &str) -> Vec<Decl> {
    glsl.lines()
        .filter(|l| l.contains("uniform") && l.contains("image"))
        .map(|l| {
            let inner = &l[l.find('(').unwrap() + 1..l.find(')').unwrap()];
            let mut parts = inner.split(',').map(str::trim);
            let format = parts.next().unwrap().to_string();
            let binding = parts
                .next()
                .and_then(|b| b.strip_prefix("binding = "))
                .unwrap()
                .parse()
                .unwrap();
            let ty = l.split_whitespace().rev().nth(1).unwrap();
            let class = match ty.as_bytes()[0] {
                b'u' => Class::Uint,
                b'i' if ty.starts_with("iimage") => Class::Sint,
                _ => Class::Float,
            };
            Decl {
                binding,
                format,
                class,
                array_1d: ty.ends_with("image1DArray"),
                loads: !l.contains("writeonly"),
                stores: !l.contains("readonly"),
            }
        })
        .collect()
}

/// The components of a format and the bits of each.
fn channels(format: &str) -> (usize, u32) {
    let n = if format.starts_with("rgba") {
        4
    } else if format.starts_with("rg") {
        2
    } else {
        1
    };
    let bits = if format.contains("32") {
        32
    } else if format.contains("16") {
        16
    } else {
        8
    };
    (n, bits)
}

/// A component's bits through the format: what the image holds, read back.
fn through(format: &str, class: Class, bits: u32) -> u32 {
    let (_, width) = channels(format);
    let f = f32::from_bits(bits);
    match (class, width) {
        (_, 32) => bits,
        (Class::Uint, w) => bits & ((1 << w) - 1),
        (Class::Sint, w) => (((bits << (32 - w)) as i32) >> (32 - w)) as u32,
        (Class::Float, 16) if format.ends_with('f') => f16_round(f),
        (Class::Float, w) if format.ends_with("snorm") => {
            let max = ((1u32 << (w - 1)) - 1) as f32;
            ((f.clamp(-1.0, 1.0) * max).round() / max)
                .max(-1.0)
                .to_bits()
        }
        (Class::Float, w) => {
            let max = ((1u32 << w) - 1) as f32;
            ((f.clamp(0.0, 1.0) * max).round() / max).to_bits()
        }
    }
}

/// `f` with its mantissa rounded to the 10 bits of a half float, to the
/// nearest and to even (the values of the kernels are normal and in range).
fn f16_round(f: f32) -> u32 {
    let b = f.to_bits();
    (b + 0x0fff + ((b >> 13) & 1)) & !0x1fff
}

/// What an image that nothing wrote holds at a coordinate.
fn pattern(image: u32, at: [u32; 3], class: Class) -> [u32; 4] {
    let n = (at[0] * 31 + at[1] * 7 + at[2] * 3 + image) % 97;
    match class {
        Class::Float => [0, 1, 2, 3].map(|c| (n as f32 * 0.25 + c as f32).to_bits()),
        _ => [0, 1, 2, 3].map(|c| n * 4 + c),
    }
}

/// Texels by image and coordinate.
type Texels = BTreeMap<(u32, [u32; 3]), [u32; 4]>;

/// The images of a run: each image's written texels by coordinate, and
/// the bindings that name each image.
struct Images {
    names: HashMap<u32, u32>,
    classes: HashMap<u32, Class>,
    written: RefCell<Texels>,
    /// The table of the record of the rows written, and the flags set (card
    /// #3010).
    record: BTreeMap<u64, u32>,
    flags: BTreeSet<u64>,
}

/// The record of the rows (`translate/written.rs`): its table, the flags of
/// the image at each entry, the rows of a flag as a power of two, and the
/// flags of a layer.
const RECORD: u64 = 0x5000_0000;
const FLAGS: u64 = 0x6000_0000;
const FLAGS_OF_AN_IMAGE: u64 = 0x10_0000;
const ROWS_SHIFT: u32 = 1;
const FLAGS_OF_A_LAYER: u32 = 100;

/// The table for `images` images of `height` rows and `layers` layers.
fn record(images: u64, height: u32, layers: u32) -> BTreeMap<u64, u32> {
    let mut out = BTreeMap::new();
    for n in 0..images {
        let entry = RECORD + n * WRITTEN_ENTRY_BYTES;
        out.insert(entry, (FLAGS + n * FLAGS_OF_AN_IMAGE) as u32);
        out.insert(entry + 4, 0);
        out.insert(entry + WRITTEN_HEIGHT, height);
        out.insert(entry + WRITTEN_LAYERS, layers);
        out.insert(entry + WRITTEN_SHIFT, ROWS_SHIFT);
        out.insert(entry + WRITTEN_FLAGS, FLAGS_OF_A_LAYER);
    }
    out
}

impl DeviceMemory for Images {
    fn read(&self, at: u64) -> Option<u32> {
        self.record.get(&at).copied()
    }
    fn write(&mut self, at: u64, value: u32) -> bool {
        assert_eq!(value, 1, "a flag of the rows written");
        self.flags.insert(at);
        at >= FLAGS
    }
    fn texel(&self, binding: u32, coord: [u32; 3]) -> Option<[u32; 4]> {
        let image = *self.names.get(&binding)?;
        Some(
            self.written
                .borrow()
                .get(&(image, coord))
                .copied()
                .unwrap_or_else(|| pattern(image, coord, self.classes[&image])),
        )
    }
    fn write_texel(&mut self, binding: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
        let Some(&image) = self.names.get(&binding) else {
            return false;
        };
        self.written.borrow_mut().insert((image, coord), texel);
        true
    }
}

fn spirv_val(words: &[u32], name: &str) -> Option<Result<(), String>> {
    Command::new("spirv-val").arg("--version").output().ok()?;
    let path =
        std::env::temp_dir().join(format!("vmlab-agx-img-{}-{name}.spv", std::process::id()));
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
    let mut p = vec![0; 4];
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

#[test]
fn image_kernels_write_what_their_glsl_writes() {
    let corpus = lines();
    assert_eq!(corpus.len(), KERNELS, "the corpus of mesa-26.3.1");
    let mut validated = 0;
    let mut dims = BTreeSet::new();
    let mut formats = BTreeSet::new();
    let mut table = Vec::new();
    for p in &corpus {
        let name = p["name"].as_str().unwrap();
        let glsl = p["glsl"].as_str().unwrap();
        let program = program_of(p);
        if let Some(pre) = &program.preamble {
            check_disasm(pre, p["preamble_disasm"].as_str().unwrap(), name);
        }
        check_disasm(&program.main, p["main_disasm"].as_str().unwrap(), name);
        for ins in &program.main {
            if ins.op == vmlab_hv_agx::isa::Op::Imgw {
                let dim = ins.modifier("dim").unwrap();
                dims.insert(vmlab_hv_agx::isa::enum_name(vmlab_hv_agx::isa::DIM, dim).unwrap());
            }
        }

        let decls = decls(glsl);
        assert!(!decls.is_empty(), "{name}: no image");
        let local: Vec<u32> = p["local"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_u64().unwrap() as u32)
            .collect();
        let local = [local[0], local[1], local[2]];
        let global = global(glsl);
        let groups = [0, 1, 2].map(|c| global[c].div_ceil(local[c]));

        // The first way: image n at binding n.
        let classes: HashMap<u32, Class> = decls.iter().map(|d| (d.binding, d.class)).collect();
        let mut theirs = Images {
            names: decls.iter().map(|d| (d.binding, d.binding)).collect(),
            classes: classes.clone(),
            written: RefCell::default(),
            record: BTreeMap::new(),
            flags: BTreeSet::new(),
        };
        let reference = words(p["spirv"].as_str().unwrap());
        let ran = exec::dispatch(
            &reference,
            &Grid {
                groups,
                local,
                limit: Some(global),
            },
            &[],
            &[],
            &mut theirs,
        )
        .unwrap_or_else(|e| panic!("{name}: the SPIR-V of the GLSL: {e}"));

        // The second way: image n at the bindings of slots 2n and 2n + 1.
        let mut bindings = Bindings {
            local_size: local,
            ..Bindings::default()
        };
        let mut names = HashMap::new();
        for d in &decls {
            let (load, store) = (2 * d.binding, 2 * d.binding + 1);
            names.insert(TEXTURE_BINDING + load, d.binding);
            names.insert(TEXTURE_BINDING + store, d.binding);
            if d.stores {
                bindings.images.push((store, d.class));
                formats.insert(d.format.clone());
            }
            if d.loads {
                bindings.textures.push((load, d.class));
            }
            if d.loads && d.stores {
                bindings.image_loads.push((load, store));
            }
        }
        let t =
            translate(&program, Stage::Kernel, &bindings).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(
            t.interface.images.len(),
            decls.iter().filter(|d| d.stores).count(),
            "{name}: the storage images"
        );
        if let Some(v) = spirv_val(&t.spirv, name) {
            v.unwrap_or_else(|e| panic!("{name}: spirv-val: {e}"));
            validated += 1;
        }
        let mut ours = Images {
            names,
            classes,
            written: RefCell::default(),
            record: BTreeMap::new(),
            flags: BTreeSet::new(),
        };
        // With no record, with one of images of all the rows and layers, and
        // with one of smaller images, whose other rows are not theirs.
        let grid = Grid {
            groups,
            local,
            limit: None,
        };
        let stored: Vec<u32> = decls
            .iter()
            .filter(|d| d.stores)
            .map(|d| d.binding)
            .collect();
        let slots: Vec<u32> = stored.iter().map(|b| 2 * b + 1).collect();
        assert_eq!(t.interface.recorded, slots, "{name}: the images recorded");
        for sides in [None, Some((1000, 1000)), Some((3, 2))] {
            ours.written.borrow_mut().clear();
            ours.flags.clear();
            let mut p = push(global);
            if let Some((height, layers)) = sides {
                p[PUSH_WRITTEN as usize / 4] = RECORD as u32;
                ours.record = record(slots.len() as u64, height, layers);
            }
            exec::dispatch(&t.spirv, &grid, &[], &p, &mut ours)
                .unwrap_or_else(|e| panic!("{name}: the translation: {e}"));
            let (height, layers) = sides.unwrap_or((0, 0));
            let want: BTreeSet<u64> = ours
                .written
                .borrow()
                .keys()
                .filter(|(_, [_, y, z])| *y < height && *z < layers)
                .map(|(image, [_, y, z])| {
                    let n = stored.iter().position(|b| b == image).unwrap() as u64;
                    let flag = z * FLAGS_OF_A_LAYER + (y >> ROWS_SHIFT);
                    FLAGS + n * FLAGS_OF_AN_IMAGE + 4 * u64::from(flag)
                })
                .collect();
            assert_eq!(ours.flags, want, "{name}: the rows recorded of {sides:?}");
            assert_eq!(want.is_empty(), sides.is_none(), "{name}");
        }

        let theirs: Texels = theirs
            .written
            .into_inner()
            .into_iter()
            .map(|((image, at), texel)| {
                let d = decls.iter().find(|d| d.binding == image).unwrap();
                let at = if d.array_1d { [at[0], 0, at[1]] } else { at };
                ((image, at), texel)
            })
            .collect();
        let ours = ours.written.into_inner();
        assert_eq!(
            theirs.len() as u64,
            ran,
            "{name}: one texel for each invocation"
        );
        assert_eq!(
            ours.keys().collect::<Vec<_>>(),
            theirs.keys().collect::<Vec<_>>(),
            "{name}: the texels written"
        );
        for (key, want) in &theirs {
            let d = decls.iter().find(|d| d.binding == key.0).unwrap();
            let (n, _) = channels(&d.format);
            for c in 0..n {
                let a = through(&d.format, d.class, ours[key][c]);
                let b = through(&d.format, d.class, want[c]);
                assert_eq!(
                    a, b,
                    "{name}: image {} at {:?}, component {c}: the translation {:#x}, the GLSL {:#x}",
                    key.0, key.1, ours[key][c], want[c]
                );
            }
        }
        table.push(format!(
            "{name}: local {local:?}, global {global:?}, {} texels",
            theirs.len()
        ));
    }
    println!("{}", table.join("\n"));
    println!(
        "GZ16 image corpus: {KERNELS} kernels, {validated} validated by spirv-val, dimensions {dims:?}, formats {formats:?}"
    );
    assert_eq!(
        dims.into_iter().collect::<Vec<_>>(),
        ["2d", "2d_array", "3d"],
        "the dimensions imgw takes"
    );
    assert_eq!(formats.len(), 13, "the image formats of GLES 3.1");
}
