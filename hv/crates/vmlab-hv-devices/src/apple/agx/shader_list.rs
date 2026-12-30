//! The list of the pipelines that guests needed on this machine (card #3698).
//!
//! The host's driver keeps what it compiled in a cache on disk, but that cache
//! is of one GPU and one version of the driver, and of one version of our
//! translator, whose modules it holds. On an empty one the first start of macOS
//! 27.3.1 waits for minutes of builds and its Dock has blank tiles. So this list
//! holds what the *guest* gave for each pipeline: the bytes of its programs, the
//! inputs of the translator and the state of the pipeline. None of it depends on
//! the GPU, the driver or the translator. At the next start `vulkan_fill.rs`
//! builds from it whatever the driver's cache lacks.
//!
//! **An entry** is a file in the folder that [`LIST_ENV`] names, of mode 600.
//! Its name is the SHA-256 of its bytes. So a file that was cut or changed does
//! not have its name any more and is thrown away, two programs that differ in
//! one bit or only in their state are two entries, and two VMs that write the
//! same entry at once write the same file. An entry is written beside its name
//! and renamed, so no reader sees a part of one. A job's pipeline gets its entry
//! after the driver has built it, so one that ends the driver has none.
//!
//! **A mark** ([`List::mark`]) is a file beside the entries that says which entry
//! a VM reads or builds now. The VM holds a lock on it, which goes with the
//! process. An entry on which a VM died, by a fault of the driver or without
//! memory, thus has a mark that nobody locks, and the next VM throws both away
//! ([`List::open`]). Otherwise one such entry would end every VM at its start.
//!
//! **Threat and rule.** A guest chooses its programs, so an entry holds what an
//! untrusted guest wrote, and the VM that reads it may be another one. An entry
//! goes the way of a program that the guest gives now: it is decoded, translated
//! and checked again, and the host's driver sees only modules that our
//! translator made. What was built from an entry is thrown away. No draw and no
//! kernel ever runs it: a job takes only pipelines that were built from its own
//! programs. What is left of an entry is in the driver's cache, which finds it
//! by the whole module. An entry on which the driver dies ends one VM and is gone
//! then. The list never leaves the machine.

use std::collections::BTreeMap;
use std::fs::File as Opened;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use vmlab_hv_agx::program::Program;
use vmlab_hv_agx::translate::{
    self, Bindings, HEAP_BINDING, SAMPLER_TABLE_BINDING, Stage, TABLE_BINDING, Translation,
    UNIFORM_BINDING,
};

use super::background::{self, Code};
use super::eot::Loads;
use super::prepared::{Origin, Prepared, Reached, Taker};

/// The environment variable of vmlab-hv that names the folder of the list.
/// Without it there is no list.
pub const LIST_ENV: &str = "VMLAB_HV_AGX_SHADER_LIST";

/// The first line of an entry, with the version of its form.
const MAGIC: &str = "vmlab agx pipeline 1\n";
/// What the name of a mark starts with, before the name of its entry.
const MARK: &str = "work-";
/// The most bytes of an entry: two programs with their functions, in hex.
pub const MAX_ENTRY_BYTES: u64 = 2 << 20;
/// The most entries and the most bytes of the list. Past them the entries go
/// that no guest needed for the longest time. The desktop of macOS 27.3.1 with
/// the Finder and System Settings needs more than 2,048 (G3082, card #3755), of
/// 37 KiB on average. So the bytes are the limit that a list of such entries
/// reaches first, and the count bounds one of small files.
pub const MAX_ENTRIES: usize = 8192;
pub const MAX_LIST_BYTES: u64 = 256 << 20;
/// The most descriptors of one kind that an entry may ask for.
const MAX_DESCRIPTORS: u32 = 1 << 12;

/// Bytes as hex in the file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
struct Hex(Vec<u8>);

impl From<Hex> for String {
    fn from(bytes: Hex) -> String {
        use std::fmt::Write;
        let mut out = String::with_capacity(2 * bytes.0.len());
        for b in bytes.0 {
            let _ = write!(out, "{b:02x}");
        }
        out
    }
}

impl TryFrom<String> for Hex {
    type Error = String;

    fn try_from(text: String) -> Result<Hex, String> {
        let digit = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        let (pairs, rest) = text.as_bytes().as_chunks::<2>();
        if !rest.is_empty() {
            return Err("an odd count of hex digits".into());
        }
        let bytes: Option<Vec<u8>> = pairs
            .iter()
            .map(|[a, b]| Some(digit(*a)? << 4 | digit(*b)?))
            .collect();
        bytes.map(Hex).ok_or_else(|| "not hex".into())
    }
}

/// What a translation was made of: with the features of the host's device it
/// gives the same module again.
#[derive(Debug)]
pub struct Recipe {
    pub program: Arc<Prepared>,
    pub stage: Stage,
    pub bindings: Bindings,
}

impl PartialEq for Recipe {
    fn eq(&self, other: &Recipe) -> bool {
        self.stage == other.stage
            && self.bindings == other.bindings
            && **self.program == **other.program
    }
}

/// The descriptors of a shader or a kernel that its translation does not say
/// alone, as numbers.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slots {
    /// The bindings of the storage images, the sampled images and the samplers.
    pub images: Vec<u32>,
    pub textures: Vec<u32>,
    pub samplers: Vec<u32>,
    /// The sizes of the arrays: the sampler heap, and the tables of computed
    /// textures and samplers.
    pub heap: u32,
    pub table_images: u32,
    pub table_samplers: u32,
}

impl Slots {
    fn check(&self) -> Result<(), String> {
        let lists = [&self.images, &self.textures, &self.samplers];
        let counts = [self.heap, self.table_images, self.table_samplers];
        if lists.iter().any(|l| l.len() > MAX_DESCRIPTORS as usize)
            || counts.iter().any(|n| *n > MAX_DESCRIPTORS)
        {
            return Err(format!("more than {MAX_DESCRIPTORS} descriptors"));
        }
        // The bindings that every layout may have beside the ones named here.
        self.check_beside(&[
            UNIFORM_BINDING,
            HEAP_BINDING,
            TABLE_BINDING,
            SAMPLER_TABLE_BINDING,
        ])
    }

    /// Refuse a binding that is named twice, or that is one of `others`: a layout
    /// must not have two of one number.
    pub fn check_beside(&self, others: &[u32]) -> Result<(), String> {
        let named = self.images.iter().chain(&self.textures);
        let mut all: Vec<u32> = named.chain(&self.samplers).chain(others).copied().collect();
        all.sort_unstable();
        match all.windows(2).any(|w| w[0] == w[1]) {
            true => Err("a binding named twice".into()),
            false => Ok(()),
        }
    }
}

/// [`Reached`], for the file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    /// By the number of the half.
    uniforms: Vec<(u16, u16)>,
    loads: Loads,
    reads: Vec<(u64, Hex)>,
}

/// A program of the guest with what its translation takes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Guest {
    main: Hex,
    preamble: Option<Hex>,
    /// The functions that it calls, by their places from the main part.
    functions: Vec<(i64, Hex)>,
    /// Where the main part was, from the USC base, and the functions there that
    /// its calls through a register may reach.
    shader: u32,
    chosen: Vec<u32>,
    taker: Option<Taker>,
    reached: Option<Run>,
    stage: Stage,
    bindings: Bindings,
    pub slots: Slots,
}

impl Guest {
    /// What gives the translation of `recipe` again; `None` for a program that
    /// has no bytes.
    pub fn of(recipe: &Recipe, slots: Slots) -> Option<Guest> {
        let Origin {
            code,
            shader,
            chosen,
            taker,
            reached,
        } = recipe.program.origin()?;
        let hex = |b: &Vec<u8>| Hex(b.clone());
        Some(Guest {
            main: hex(&code.main),
            preamble: code.preamble.as_ref().map(hex),
            functions: code.functions.iter().map(|(at, b)| (*at, hex(b))).collect(),
            shader: *shader,
            chosen: chosen.clone(),
            taker: *taker,
            reached: reached.as_ref().map(|r| Run {
                // In one order, so that one run has one name.
                uniforms: r
                    .uniforms
                    .iter()
                    .map(|(at, value)| (*at, *value))
                    .collect::<BTreeMap<_, _>>()
                    .into_iter()
                    .collect(),
                loads: r.loads,
                reads: r.reads.iter().map(|(at, b)| (*at, hex(b))).collect(),
            }),
            stage: recipe.stage,
            bindings: recipe.bindings.clone(),
            slots,
        })
    }

    pub fn stage(&self) -> Stage {
        self.stage
    }

    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    /// Decode and translate the program again, for a device that has `host`.
    pub fn translate(&self, host: HostHalves) -> Result<Translation, String> {
        self.translate_program(host).map(|(_, _, made)| made)
    }

    /// [`Guest::translate`], with the program and the bindings that it was made
    /// of.
    pub fn translate_program(
        &self,
        host: HostHalves,
    ) -> Result<(Arc<Prepared>, Bindings, Translation), String> {
        self.slots.check()?;
        let code = Code {
            main: self.main.0.clone(),
            preamble: self.preamble.as_ref().map(|b| b.0.clone()),
            functions: self
                .functions
                .iter()
                .map(|(at, b)| (*at, b.0.clone()))
                .collect(),
        };
        let most = match self.reached {
            Some(_) => background::MAX_RUN_CODE,
            None => background::MAX_CODE,
        };
        let mut program: Program = background::decode(&code, self.shader, &self.chosen, most)?;
        if let Some(run) = &self.reached {
            let reached = Reached {
                uniforms: run.uniforms.iter().copied().collect(),
                loads: run.loads,
                reads: run.reads.iter().map(|(at, b)| (*at, b.0.clone())).collect(),
            };
            program = reached.case(&program)?;
        }
        let program = Arc::new(Prepared::from(program));
        let program = match self.taker {
            Some(taker) => program.taken_by(taker),
            None => program,
        };
        let mut bindings = self.bindings.clone();
        if self.stage != Stage::Kernel {
            host.set(&mut bindings);
        }
        let made =
            translate::translate(&program, self.stage, &bindings).map_err(|e| e.to_string())?;
        Ok((program, bindings, made))
    }
}

/// What a translation of a draw's shader takes of the host's device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HostHalves {
    /// [`Bindings::native_halves`], [`Bindings::native_half_fma`] and
    /// [`Bindings::quads`] of a device.
    pub halves: bool,
    pub half_fma: bool,
    pub quads: bool,
}

impl HostHalves {
    /// Set what the renderer asks of the device in `bindings`.
    pub fn set(self, bindings: &mut Bindings) {
        // G2271: the programs that call through a register are long, and the
        // guest waits while the host builds them.
        bindings.native_halves = bindings.call_words && self.halves;
        bindings.native_half_fma = bindings.native_halves && self.half_fma;
        bindings.quads = self.quads;
    }
}

/// What a draw's pipeline takes beside its two shaders. The formats are
/// Vulkan's numbers.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DrawState {
    pub formats: Vec<i32>,
    pub depth: i32,
    pub stencil: i32,
    pub topology: super::draw::Topology,
    pub restart: bool,
    pub provoking_last: bool,
    pub probe: bool,
    pub samples: u32,
    pub polygon: super::draw::PolygonMode,
    pub depth_clip: bool,
    pub depth_clamp: bool,
    pub bresenham: bool,
    pub discard: bool,
    /// The components of each render target that the fragment shader writes.
    pub writes: Vec<(u32, u32)>,
}

/// A pipeline that a guest needed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[expect(clippy::large_enum_variant, reason = "one at a time is in memory")]
pub enum Entry {
    Draw {
        vertex: Guest,
        fragment: Option<Guest>,
        state: DrawState,
    },
    Kernel(Guest),
}

impl Entry {
    fn bytes(&self) -> Vec<u8> {
        let mut out = MAGIC.as_bytes().to_vec();
        serde_json::to_writer(&mut out, self).expect("an entry has a form in JSON");
        out
    }

    /// An entry from the bytes of a file, which nothing has checked.
    pub fn parse(bytes: &[u8]) -> Result<Entry, String> {
        let json = bytes
            .strip_prefix(MAGIC.as_bytes())
            .ok_or("not an entry of this version")?;
        let entry: Entry = serde_json::from_slice(json).map_err(|e| e.to_string())?;
        let stages = match &entry {
            Entry::Draw {
                vertex, fragment, ..
            } => {
                vertex.stage == Stage::Vertex
                    && fragment.as_ref().is_none_or(|f| f.stage == Stage::Fragment)
            }
            Entry::Kernel(kernel) => kernel.stage == Stage::Kernel,
        };
        stages
            .then_some(entry)
            .ok_or("a program of another stage".into())
    }
}

/// Whether a file of this name is an entry.
fn is_entry(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|b| b.is_ascii_hexdigit())
}

fn name_of(bytes: &[u8]) -> String {
    Hex(Sha256::digest(bytes).to_vec()).into()
}

/// The folder of the list.
#[derive(Clone, Debug)]
pub struct List {
    dir: PathBuf,
}

/// A VM reads or builds an entry until this is dropped.
#[derive(Debug)]
pub struct Mark {
    path: PathBuf,
    _lock: Opened,
}

impl Drop for Mark {
    /// The file goes before its lock: a mark without a lock is of a dead VM.
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The files of a list, the one that a guest needed last at the end.
struct File {
    path: PathBuf,
    bytes: u64,
    used: (i64, i64),
}

impl List {
    /// The list in `dir`, a folder that only the owner reads. It is made when it
    /// is not there. The entries on which a VM died are thrown away.
    pub fn open(dir: &Path) -> std::io::Result<List> {
        let mut make = std::fs::DirBuilder::new();
        make.recursive(true).mode(0o700).create(dir)?;
        let list = List { dir: dir.into() };
        list.drop_marked();
        Ok(list)
    }

    /// A path for a file that is not whole yet.
    fn new_path(&self) -> PathBuf {
        static COUNT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.dir.join(format!("new-{}-{n}", std::process::id()))
    }

    /// Say that this process reads or builds the entry at `path` now. Without a
    /// mark it must not.
    pub fn mark(&self, path: &Path) -> std::io::Result<Mark> {
        let name = path.file_name().and_then(|n| n.to_str());
        let name = name.filter(|n| is_entry(n));
        let name = name.ok_or_else(|| std::io::Error::other("not an entry"))?;
        let new = self.new_path();
        let lock = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&new)?;
        // The number of the file, which no other one has while this one is
        // there. It gets the name of a mark with its lock on it.
        let inode = lock.metadata().map(|meta| meta.ino());
        let marked = inode.and_then(|inode| {
            lock.try_lock()?;
            let path = self.dir.join(format!("{MARK}{name}-{inode}"));
            std::fs::rename(&new, &path)?;
            Ok(path)
        });
        match marked {
            Ok(path) => Ok(Mark { path, _lock: lock }),
            Err(why) => {
                let _ = std::fs::remove_file(&new);
                Err(why)
            }
        }
    }

    /// Throw away the entries with a mark that no process holds, and the marks.
    fn drop_marked(&self) {
        let Ok(dir) = std::fs::read_dir(&self.dir) else {
            return;
        };
        for file in dir.flatten() {
            let name = file.file_name();
            let entry = name.to_str().and_then(|n| n.strip_prefix(MARK));
            let entry = entry.and_then(|n| n.split_once('-')).map(|(name, _)| name);
            let Some(entry) = entry.filter(|n| is_entry(n)) else {
                continue;
            };
            let mark = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(file.path());
            // Another VM holds it, or its VM took it away since the look at the
            // folder.
            let Ok(mark) = mark else { continue };
            if mark.try_lock().is_err() || !mark.metadata().is_ok_and(|m| m.nlink() != 0) {
                continue;
            }
            log::warn!(
                "apple/agx: an entry of the pipeline list is thrown away: a VM ended while it read or built it"
            );
            self.drop_entry(&self.dir.join(entry));
            let _ = std::fs::remove_file(file.path());
        }
    }

    /// The files that are entries by their names, and nothing else of the
    /// folder. What a VM left half written an hour ago goes.
    fn files(&self) -> Vec<File> {
        let Ok(dir) = std::fs::read_dir(&self.dir) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for file in dir.flatten() {
            let (path, name) = (file.path(), file.file_name());
            let Some(name) = name.to_str() else { continue };
            // Not through a link: `metadata` of a directory entry.
            let Ok(meta) = file.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            if is_entry(name) {
                out.push(File {
                    path,
                    bytes: meta.len(),
                    used: (meta.mtime(), meta.mtime_nsec()),
                });
            } else if name.strip_prefix("new-").is_some()
                && meta.modified().is_ok_and(|at| {
                    at.elapsed()
                        .is_ok_and(|e| e > std::time::Duration::from_secs(3600))
                })
            {
                let _ = std::fs::remove_file(path);
            }
        }
        out.sort_by_key(|f| f.used);
        out
    }

    /// The paths of the entries, those that a guest needed last first.
    pub fn paths(&self) -> Vec<PathBuf> {
        self.files().into_iter().rev().map(|f| f.path).collect()
    }

    /// The entry at `path`. A file that is too large, cut or changed, or that
    /// has another form, is thrown away.
    pub fn read(&self, path: &Path) -> Option<Entry> {
        let read = || -> Result<Entry, String> {
            let file = std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(path)
                .map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            file.take(MAX_ENTRY_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() as u64 > MAX_ENTRY_BYTES {
                return Err(format!("more than {MAX_ENTRY_BYTES} bytes"));
            }
            if path.file_name().and_then(|n| n.to_str()) != Some(&name_of(&bytes)) {
                return Err("its bytes are not those that were written".into());
            }
            Entry::parse(&bytes)
        };
        read()
            .inspect_err(|why| {
                log::warn!("apple/agx: an entry of the pipeline list is thrown away: {why}");
                self.drop_entry(path);
            })
            .ok()
    }

    /// Throw the entry at `path` away.
    pub fn drop_entry(&self, path: &Path) {
        let _ = std::fs::remove_file(path);
    }

    /// Write `entry`, and make room for it.
    pub fn write(&self, entry: &Entry) -> std::io::Result<PathBuf> {
        let bytes = entry.bytes();
        if bytes.len() as u64 > MAX_ENTRY_BYTES {
            return Err(std::io::Error::other(format!(
                "an entry of {} bytes, past {MAX_ENTRY_BYTES}",
                bytes.len()
            )));
        }
        let name = name_of(&bytes);
        let path = self.dir.join(&name);
        let new = self.new_path();
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&new)
            .and_then(|mut file| file.write_all(&bytes))
            .and_then(|()| std::fs::rename(&new, &path));
        if let Err(why) = written {
            let _ = std::fs::remove_file(&new);
            return Err(why);
        }
        self.make_room(MAX_ENTRIES, MAX_LIST_BYTES);
        Ok(path)
    }

    /// Drop the entries that were not needed for the longest time, until at most
    /// `most` with `bytes` are left.
    fn make_room(&self, most: usize, bytes: u64) {
        let files = self.files();
        let (mut count, mut size) = (files.len(), files.iter().map(|f| f.bytes).sum::<u64>());
        for file in files {
            if count <= most && size <= bytes {
                break;
            }
            self.drop_entry(&file.path);
            count -= 1;
            size -= file.bytes;
        }
    }

    /// A guest needed the entry at `path` now.
    pub fn used(&self, path: &Path) {
        let now = std::fs::FileTimes::new().set_modified(std::time::SystemTime::now());
        let file = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NOFOLLOW)
            .open(path);
        let _ = file.and_then(|f| f.set_times(now));
    }
}

#[cfg(test)]
#[path = "shader_list_tests.rs"]
mod tests;
