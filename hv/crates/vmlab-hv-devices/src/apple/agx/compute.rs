//! A compute job (phase asahi GS2, card GZ14 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`, GP-e, GD9, GD10): the CDM stream
//! of the job walked at its start operation ([`super::cdm`]), and for each
//! launch its grid and its kernel, the USC word list and the code it names
//! read as GP-b reads a shader's, translated as a kernel of the launch's
//! local size (GZ14b) with the uniforms its words fill.
//!
//! [`run`] runs the launches in the order of the stream (GZ14c): each launch
//! with threads is one dispatch of a [`Dispatcher`], recorded after the
//! dispatches before it with a barrier between them (GD9). The words of an
//! indirect launch are read from guest memory after the dispatches before it
//! have finished (GD10): [`run`] asks the dispatcher to wait first. The job's
//! stamp is written by the caller when [`run`] returns, which is after the
//! last dispatch has finished, because it ends with a wait (GD9).
//!
//! A launch the walk, the grid or the translation refuses fails the job by
//! name (GD8). Before GZ14 a compute job completed with nothing done (GF31).
//!
//! GZ16 adds the images of a kernel (GP-g, GD14): each image an `imgw`
//! writes and each image an `rw` fetch loads is a storage image of the
//! host, read from guest memory at its first use in the job and written
//! back in its layout at each wait ([`ImageUse`], `image.rs`).
//!
//! GZ16b adds a kernel with an image atomic, which Mesa writes as a crawl of
//! the PBE descriptor from the texture table and a global `atomic` at the
//! texel's address (GF25): its images are bytes of guest memory. Such a
//! launch runs alone between two waits ([`Dispatch::by_address`]): the
//! images the launches before it wrote are written back first, and every
//! host copy of the job, GD4's copies of guest memory among them, is made
//! again before it and after it, from guest memory.
//!
//! GZ16c: such a kernel's `imgw` and `rw` loads through state slots reach
//! their texels by address too, and so do those of a kernel with an image
//! whose format the device binds as no storage image (GH10): each image is
//! an `AddressImage` of the translation (`image.rs`, `WrittenImage::address_image`),
//! the launch binds no storage image and runs alone as a launch with an
//! image atomic does.
//!
//! #1843 (R2 of `GZ23-REPORT.md`): a kernel samples textures as a draw's
//! shader does: an `smpf`, or an `smpi` without `rw`, of a state slot that
//! a texture word names or that a state store fills from memory (GZ23), with
//! the samplers of its words, of state stores and of the job's sampler heap
//! (GD19), each bound as a sampled image and a sampler of the host
//! ([`draw::sampled`]). The texture is read from guest memory when the
//! launch is recorded, so a launch that samples waits for the launches
//! before it: what they stored, and the images they wrote, are in guest
//! memory first. This is how the Vulkan driver reads back an image
//! (`vkCmdCopyImageToBuffer`): its own kernel samples the image.
//!
//! GZ16e: a multisampled store is an `imgw` whose PBE descriptor is from
//! the texture table, at the base in a uniform pair and the offset the
//! trace of the translation knows (`translate::heap_images`). The device
//! reads that descriptor: Mesa's GL driver writes it as a linear 2D image
//! 16,384 texels wide over the image's samples (`agx_batch_upload_pbe`),
//! whose index the kernel computes from the sideband. That image is an
//! image by address too, so the launch runs as one with an image atomic.
//!
//! GZ26b2e: a kernel that loads a multisampled image (an `smpi ... rw` of a
//! texture descriptor of dimension 4 or 8, Mesa's `libagx_decompress`)
//! reaches every image by address, as a launch with an image atomic does:
//! the host has no storage image of samples. A compressed one is read in
//! the layout of its samples side by side, which is what a tile the model
//! marked uncompressed holds (GD6).
//!
//! GZ28b (S4 of `GZ28-REPORT.md`): a kernel that writes or loads a
//! compressed image, as the copy kernels of Mesa's Vulkan driver do, has
//! the view's level decompressed in guest memory before its launch
//! ([`decompress`], `image::Compressed`): the launches before it are waited
//! for, the job's host copies forgotten, and the kernel then reaches the
//! image as one that is not compressed. The model writes no compressed
//! tile (GD6).
//!
//! GZ19b (F3 of `GZ19-REPORT.md`): a translated kernel is kept in a
//! [`KernelCache`] of the renderer, by the guest addresses of its code and
//! its bindings. The code is read at each launch: the program decoded from
//! the same bytes at the same addresses before is taken again, and a
//! kernel's translation is taken from the cache only when its program and
//! its bindings are equal to those it was translated from. New code at the
//! same address, or other bindings, is a miss and is translated again. What
//! a launch reads from guest memory beside its code (descriptors, textures,
//! uniforms) is read at each launch as before.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, OnceLock};

use vmlab_hv_agx::calls;
use vmlab_hv_agx::isa::{Kind, Op, Operand};
use vmlab_hv_agx::program::Program;
use vmlab_hv_agx::translate::{self, Bindings, Stage, Translation};

use super::background;
use super::cdm::{self, Grid, Launch, Size};
use super::draw::{self, Sampled};
use super::image::{self, Compressed, WrittenImage};
use super::prepared::{Origin, Prepared};
use super::queue::Job;
use super::sampling;
use super::shader_list::Recipe;
use super::target::{self, UscList};
use super::texture::{self, TEXTURE_SIZE};
use super::uat::{self, UserVm};

/// One launch, ready to run: its grid and its kernel.
#[derive(Clone, Debug)]
pub struct Kernel {
    pub launch: Launch,
    pub grid: Grid,
    pub list: UscList,
    /// Shared with the cache of translated kernels (GZ19b).
    pub program: Arc<Prepared>,
}

/// An image a kernel stores into or loads through a storage image of the
/// host (GZ16, GD14): its state slot, the image, and whether the kernel
/// writes it. The host image binds at `TEXTURE_BINDING + slot`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageUse {
    pub slot: u32,
    pub image: WrittenImage,
    pub written: bool,
    /// GZ31r: the elements of a texel buffer from the image's address, read
    /// from its texture descriptor (`texture::buffer_elements`,
    /// [`WrittenImage::buffer_elements`]): the host image reads and writes
    /// back no byte past them. `None` for every other image.
    pub elements: Option<u64>,
}

/// One launch as the device records it: the translated kernel of its local
/// size, the uniforms its USC words fill, its grid, and its images.
#[derive(Clone, Debug, PartialEq)]
pub struct Dispatch {
    /// Where the launch is in the stream, for the errors.
    pub at: u64,
    pub spirv: Vec<u32>,
    /// What the module was made of, for the list of pipelines (card #3698).
    pub recipe: Arc<Recipe>,
    pub uniforms: Vec<u8>,
    pub grid: Grid,
    /// The storage images, at most one for each slot (GZ16).
    pub images: Vec<ImageUse>,
    /// Card #3010: the slots of the written images whose rows the kernel
    /// records, in the order of the table of its record
    /// (`translate::Interface::recorded`). All of another one is copied back.
    pub recorded: Vec<u32>,
    /// The kernel holds a `store` or an `atomic`: it may change the bytes
    /// of a texture that the host keeps a copy of (GD14).
    pub stores: bool,
    /// The kernel holds `flush_memory_to_texture`, the mark of an image
    /// atomic (GF25): it reads and writes the bytes of images in guest
    /// memory by address, so no host copy of an image may stand between
    /// it and the launches around it (GD14, GZ16b). So does a kernel whose
    /// images are reached by address for their format (GZ16c).
    pub by_address: bool,
    /// The bytes of local memory of a thread group (GZ15).
    pub local_bytes: u32,
    /// The bytes of the hidden array of the subgroup exchanges beside it
    /// (GD13, GZ17).
    pub exchange_bytes: u32,
    /// The threads of a subgroup can name samplers of their own (G2559,
    /// `translate::Interface::sampler_per_thread`).
    pub sampler_per_thread: bool,
    /// The textures and samplers the kernel samples, and the job's sampler
    /// heap when it indexes it (#1843).
    pub sampled: Sampled,
    /// #1912: the bytes of a thread's record when the kernel's threads save
    /// themselves past their budget and resume in the next submission
    /// (`translate::Interface::resume_bytes`); 0 when they cannot.
    pub resume_bytes: u32,
    /// Card #3221: the module of the submissions that resume them, of a
    /// kernel with [`resume_bytes`](Self::resume_bytes).
    pub resuming: Option<Arc<Resuming>>,
    /// The kernel samples at a texel offset it computes, outside a gather
    /// (GZ28c, `translate::Interface::sample_offsets`): it needs the
    /// host's `VK_KHR_maintenance8`.
    pub sample_offsets: bool,
    /// GZ28b: the compressed images the kernel writes or loads, which
    /// [`run`] decompresses in guest memory before the launch
    /// ([`decompress`]).
    pub decompress: Vec<Compressed>,
    /// GZ28v: the kernel takes a descriptor at an offset that it computes
    /// (rung 2 of GD18): this is its probe, or its real form with the
    /// table of what the probe found.
    pub computed: KernelComputed,
}

/// Card #3221: the second module of a kernel whose threads save themselves,
/// which alone has the way back into their loops
/// (`translate::Bindings::resumes`). It is translated when a thread first
/// saved itself, which few kernels do.
#[derive(Debug)]
pub struct Resuming {
    program: Arc<Prepared>,
    bindings: Bindings,
    resume_bytes: u32,
    spirv: OnceLock<Result<Vec<u32>, String>>,
}

impl Resuming {
    /// The second module of `program`, whose first one was translated with
    /// `bindings` and writes records of `resume_bytes`.
    fn new(program: &Arc<Prepared>, bindings: &Bindings, resume_bytes: u32) -> Resuming {
        let bindings = Bindings {
            resumes: true,
            ..bindings.clone()
        };
        Resuming {
            program: Arc::clone(program),
            bindings,
            resume_bytes,
            spirv: OnceLock::new(),
        }
    }

    /// Its SPIR-V, translated at the first call.
    pub fn spirv(&self) -> Result<&[u32], String> {
        let made = self.spirv.get_or_init(|| {
            let t = translate::translate(&self.program, Stage::Kernel, &self.bindings)
                .map_err(|e| e.to_string())?;
            if t.interface.resume_bytes != self.resume_bytes {
                return Err("the module that resumes its threads reads other records than the first one writes (G1431)".into());
            }
            Ok(t.spirv)
        });
        made.as_deref().map_err(Clone::clone)
    }
}

impl PartialEq for Resuming {
    fn eq(&self, other: &Resuming) -> bool {
        **self.program == **other.program && self.bindings == other.bindings
    }
}

/// How a launch takes the descriptors at offsets its kernel computes
/// (GZ28v, rung 2 of GD18 as GZ24 built it for draws).
#[derive(Clone, Debug, Default, PartialEq)]
pub enum KernelComputed {
    /// The kernel takes none.
    #[default]
    None,
    /// The probe form: its buffer of [`translate::PROBE_BYTES`] is read
    /// back after the launch ([`Dispatcher::probe`]).
    Probe,
    /// The real form: the sorted keys of its table, padded
    /// ([`draw::padded_keys`]), and what the table binds.
    Table {
        keys: Vec<u64>,
        parts: draw::TableParts,
        /// GD38 (GZ33w): for the name of rung 3 in the line of its misses.
        dependence: translate::Dependence,
    },
}

impl Dispatch {
    /// The kernel samples a texture (#1843): its texture is read from
    /// guest memory when it is recorded.
    pub fn samples(&self) -> bool {
        !self.sampled.textures.is_empty() || matches!(self.computed, KernelComputed::Table { .. })
    }

    /// The push constants of the kernel after the address table's two
    /// addresses: the global size, one 64-bit word an axis
    /// (`translate::PUSH_GLOBAL`).
    pub fn global_words(&self) -> [u8; 24] {
        let mut out = [0u8; 24];
        for (d, size) in self.grid.global.iter().enumerate() {
            out[8 * d..8 * d + 8].copy_from_slice(&u64::from(*size).to_le_bytes());
        }
        out
    }
}

/// What runs the dispatches of a job: the Vulkan device (`vulkan.rs`), or a
/// recorder in the tests.
pub trait Dispatcher {
    /// Record `dispatch` after the dispatches before it, with a barrier
    /// between them: it sees their stores.
    fn dispatch(&mut self, users: &mut UserVm, dispatch: Dispatch) -> Result<(), String>;
    /// Run what is recorded and wait for it: guest memory then holds every
    /// store of the dispatches so far.
    fn wait(&mut self, users: &mut UserVm) -> Result<(), String>;
    /// GZ28v: record `dispatch`, a kernel in the probe form, run it with
    /// what is recorded and wait, and give the bytes of its probe's buffer
    /// ([`translate::PROBE_BYTES`]).
    fn probe(&mut self, users: &mut UserVm, dispatch: Dispatch) -> Result<Vec<u8>, String>;
    /// Whether the device has not built the kernel of `dispatch` yet.
    fn lacks(&self, _dispatch: &Dispatch) -> bool {
        false
    }
    /// Start the builds of the kernels of `kernels` that the device lacks, in
    /// their order (card #3180). A launch waits for its own kernel (G3120). What
    /// fails is left to the kernel's own launch.
    fn build(&mut self, _: &mut UserVm, _kernels: &[Dispatch]) -> Result<(), String> {
        Ok(())
    }
    /// Drop every host copy of an image and of guest memory the job holds,
    /// so that the next dispatch reads them from guest memory again (GD14,
    /// GZ16b). Called after a wait, with nothing recorded.
    fn forget_images(&mut self) {}
    /// Whether the device binds a storage image of `format` (GH10): an
    /// image of a format it does not bind is reached by address (GZ16c).
    fn binds_storage(&self, _format: ash::vk::Format) -> bool {
        true
    }
}

/// The launches of a compute job's stream, walked through its context.
pub fn launches(job: &Job, users: &mut UserVm) -> Result<Vec<Launch>, String> {
    let slot = job.vm_slot;
    let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        users.read(slot, va, buf).map_err(|f| f.to_string())
    };
    // G2561: a kernel over the tiles of a pass.
    if let Some(pass) = job.fragment {
        let tile = pass
            .tile_size
            .ok_or("a tile kernel in a pass whose tile has no known size")?;
        let size = [pass.width, pass.height];
        return Ok(vec![cdm::tile_launch(&mut read, job.stream, size, tile)?]);
    }
    cdm::walk(&mut read, job.stream)
        .map_err(|e| format!("the CDM stream at {:#x}: {e}", job.stream))
}

/// The grid of `launch`, an indirect launch's words read now: the caller
/// calls it after the dispatches before it have finished (GD10).
pub fn grid(job: &Job, users: &mut UserVm, launch: &Launch) -> Result<Grid, String> {
    let slot = job.vm_slot;
    let mut read = |va: u64, buf: &mut [u8]| -> Result<(), String> {
        users.read(slot, va, buf).map_err(|f| f.to_string())
    };
    cdm::grid(&mut read, launch)
}

/// The kernel of `launch`: its USC word list at the job's USC base, and
/// the code that list names, decoded, or taken from `cache` when the same
/// bytes are at the same addresses as when it was decoded (GZ19b).
pub fn kernel(
    job: &Job,
    users: &mut UserVm,
    launch: &Launch,
    grid: Grid,
    cache: &mut KernelCache,
) -> Result<Kernel, String> {
    let what = format!("the kernel of the launch at {:#x}", launch.at);
    let va = target::usc_words(job.usc_base, launch.pipeline as u32);
    let list = background::usc(users, job.vm_slot, va, &what)?;
    let program = cache.program(users, job, &list, &what, None)?;
    Ok(Kernel {
        launch: *launch,
        grid,
        list,
        program,
    })
}

/// The slots of the levels after 0 of a written image (G2059), past every
/// texture state slot (`draw::MAX_SLOTS`) and every descriptor's offset: with
/// the image's slot in bits 8 and up, and the level.
const LEVEL_SLOTS: u32 = 1 << 30;

/// At most this many translated kernels are kept (GD7, GR8): past it the
/// cache is dropped and starts again.
pub const MAX_CACHED_KERNELS: usize = 256;

/// The guest addresses of a kernel's main part and of its preamble.
pub type CodeAddress = (u64, Option<u64>);

/// What the cache of translated kernels did, for the tests and the log.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KernelCounts {
    /// Translations taken from the cache.
    pub hits: u64,
    /// Kernels translated, because none of the same code and bindings was
    /// kept.
    pub misses: u64,
    /// Those of `misses` that were translated at the same time as others.
    pub beside: u64,
    /// Programs decoded, because the bytes at their addresses were not
    /// those of a program decoded before.
    pub decoded: u64,
}

/// One translated kernel: what it was translated from, and the translation.
#[derive(Debug)]
struct CachedKernel {
    recipe: Arc<Recipe>,
    translation: Translation,
    resuming: Option<Arc<Resuming>>,
}

/// One decoded program: the bytes it was decoded from, and (card #3483) the
/// functions that its calls through a register may reach, by their addresses
/// from the USC base, sorted.
#[derive(Debug)]
struct CachedProgram {
    code: Arc<background::Code>,
    chosen: Vec<u32>,
    program: Arc<Prepared>,
}

/// The translated kernels of the jobs so far (GZ19b, F3 of
/// `GZ19-REPORT.md`), by the guest addresses of their code, each with the
/// decoded program and the bindings it was translated from. The
/// translation of a program as a kernel depends on nothing else, so an
/// entry whose program and bindings are equal to a launch's is that
/// launch's translation. Mesa runs the five kernels of a tessellation draw
/// at the same addresses in every job, so the second job translates none.
#[derive(Debug, Default)]
pub struct KernelCache {
    /// The programs decoded, by the addresses of their code, with the bytes
    /// they were decoded from.
    programs: HashMap<CodeAddress, CachedProgram>,
    by_code: HashMap<CodeAddress, Vec<CachedKernel>>,
    len: usize,
    counts: KernelCounts,
    /// While [`ahead`] looks what a job lacks: the translations that are not
    /// kept, which are made at the same time afterwards.
    lacks: Option<Vec<Lack>>,
}

/// A translation to make: the addresses of its code, its program and bindings.
type Lack = (CodeAddress, Arc<Prepared>, Bindings);

/// The translations of [`KernelCache::make_lacks`] run on half of the host's
/// CPUs, up to this many threads, each with a stack of these bytes.
const TRANSLATE_THREADS: usize = 16;
const TRANSLATE_STACK: usize = 8 << 20;

/// A translation, the module that resumes its threads, and what it was made of.
type Kept = (Translation, Option<Arc<Resuming>>, Arc<Recipe>);

impl KernelCache {
    /// The program that `list` names at the job's USC base: the one decoded
    /// before at the same addresses when the same bytes are there, else
    /// read and decoded, and kept. `chosen`: the functions that its calls
    /// through a register may reach, or `None` for those of the program that
    /// is kept, and for none where its bytes are others by now: the launch's
    /// probe finds them ([`run`]).
    pub fn program(
        &mut self,
        users: &mut UserVm,
        job: &Job,
        list: &UscList,
        what: &str,
        chosen: Option<&[u32]>,
    ) -> Result<Arc<Prepared>, String> {
        let at = code_address(job.usc_base, list);
        if list.shader.is_some()
            && let Some(kept) = self.programs.get(&at)
            && chosen.is_none_or(|c| c == kept.chosen)
            && let code = &kept.code
            && background::same_bytes(users, job.vm_slot, at.0, &code.main)
            && match (at.1, &code.preamble) {
                (Some(va), Some(bytes)) => background::same_bytes(users, job.vm_slot, va, bytes),
                _ => true,
            }
            && code.same_functions(users, job.vm_slot, at.0)
        {
            return Ok(kept.program.clone());
        }
        let chosen = chosen.unwrap_or_default();
        let (program, code) =
            background::program_code(users, job.vm_slot, job.usc_base, list, what, chosen)?;
        self.counts.decoded += 1;
        let code = Arc::new(code);
        let origin = Origin {
            code: code.clone(),
            shader: list.shader.unwrap_or(0),
            chosen: chosen.to_vec(),
            taker: None,
            reached: None,
        };
        let program = Arc::new(Prepared::decoded(program, origin));
        if self.programs.len() >= MAX_CACHED_KERNELS {
            self.programs.clear();
        }
        let kept = CachedProgram {
            code,
            chosen: chosen.to_vec(),
            program: program.clone(),
        };
        self.programs.insert(at, kept);
        Ok(program)
    }

    /// The functions that the calls through a register may reach in the
    /// program that is kept at the addresses of `list`.
    fn chosen(&self, job: &Job, list: &UscList) -> Vec<u32> {
        let kept = self.programs.get(&code_address(job.usc_base, list));
        kept.map_or_else(Vec::new, |p| p.chosen.clone())
    }

    /// The translation of `program` as a kernel with `bindings`, its code
    /// at `code`: from the cache when it holds one of the same program and
    /// bindings there, else translated and kept. A refusal is not kept. With
    /// it the module that resumes the kernel's threads, where they can save
    /// themselves.
    pub fn translate(
        &mut self,
        code: CodeAddress,
        program: &Arc<Prepared>,
        bindings: &Bindings,
    ) -> Result<Kept, translate::TranslateError> {
        let same = |c: &CachedKernel| {
            let Recipe {
                program: of,
                bindings: with,
                ..
            } = &*c.recipe;
            with == bindings && (Arc::ptr_eq(of, program) || ***of == ***program)
        };
        if let Some(c) = self
            .by_code
            .get(&code)
            .and_then(|v| v.iter().find(|c| same(c)))
        {
            self.counts.hits += 1;
            return Ok((c.translation.clone(), c.resuming.clone(), c.recipe.clone()));
        }
        if let Some(lacks) = &mut self.lacks {
            let is = |l: &Lack| l.0 == code && l.2 == *bindings && Arc::ptr_eq(&l.1, program);
            if !lacks.iter().any(is) {
                lacks.push((code, Arc::clone(program), bindings.clone()));
            }
            return Err(translate::TranslateError {
                part: "main",
                offset: 0,
                op: "",
                why: "it is translated with the others of its job".into(),
            });
        }
        self.counts.misses += 1;
        let t = translate::translate(program, Stage::Kernel, bindings)?;
        Ok(self.keep(code, program, bindings, t))
    }

    /// Keep `t`, the translation of `program` with `bindings`.
    fn keep(
        &mut self,
        code: CodeAddress,
        program: &Arc<Prepared>,
        bindings: &Bindings,
        t: Translation,
    ) -> Kept {
        let record = t.interface.resume_bytes;
        let resuming = (record != 0).then(|| Arc::new(Resuming::new(program, bindings, record)));
        if self.len >= MAX_CACHED_KERNELS {
            self.by_code.clear();
            self.len = 0;
        }
        let recipe = Arc::new(Recipe {
            program: Arc::clone(program),
            stage: Stage::Kernel,
            bindings: bindings.clone(),
        });
        self.by_code.entry(code).or_default().push(CachedKernel {
            recipe: recipe.clone(),
            translation: t.clone(),
            resuming: resuming.clone(),
        });
        self.len += 1;
        (t, resuming, recipe)
    }

    /// Make the translations that were asked for since `lacks` was set, on
    /// several threads, and keep them. A refused one is asked for again by its
    /// launch.
    fn make_lacks(&mut self) {
        let lacks = self.lacks.take().unwrap_or_default();
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        let threads = (cpus / 2).clamp(1, TRANSLATE_THREADS).min(lacks.len());
        // One is made by its launch, or by the walk after this.
        if threads < 2 {
            return;
        }
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut made = Vec::new();
            while let Some((code, program, bindings)) =
                lacks.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
            {
                let t = translate::translate(program, Stage::Kernel, bindings);
                made.push((code, program, bindings, t));
            }
            made
        };
        let made: Vec<_> = std::thread::scope(|s| {
            let started = (0..threads).filter_map(|_| {
                let named = std::thread::Builder::new().name("agx-translate".into());
                named.stack_size(TRANSLATE_STACK).spawn_scoped(s, work).ok()
            });
            // All of them, before the first is waited for.
            let started: Vec<_> = started.collect();
            let ended = started.into_iter().map(|t| t.join().unwrap_or_default());
            ended.flatten().collect()
        });
        for (code, program, bindings, t) in made {
            if let Ok(t) = t {
                self.counts.misses += 1;
                self.counts.beside += 1;
                self.keep(*code, program, bindings, t);
            }
        }
    }

    /// How many translations are kept.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn counts(&self) -> KernelCounts {
        self.counts
    }

    /// Drop every translation and program (GD7: the GPU keeps nothing
    /// across a reset).
    pub fn clear(&mut self) {
        self.programs.clear();
        self.by_code.clear();
        self.len = 0;
    }
}

/// The guest addresses of the code of `list` at the USC base `base`.
fn code_address(base: u64, list: &UscList) -> CodeAddress {
    let at = |offset: u32| base.wrapping_add(u64::from(offset));
    (list.shader.map_or(base, at), list.preshader.map(at))
}

/// The slots of the images of `program`: those an `imgw` writes, and
/// those an `smpi` marked `rw` loads (GZ16). Any other sampling samples a
/// texture (#1843), which [`draw::slot_descriptors`] finds.
///
/// GZ32b (V10 of GZ31v): a slot that a state store fills at an offset the
/// preamble computes is neither: its image is the probe's key's
/// (`translate::computed_state_slots`), an image by address of the table
/// for an `imgw` and the table's host copy for a load.
///
/// GZ32h (N2 of #2143): an error of the trace that finds those slots is
/// passed on, where it was dropped and every slot taken as one the
/// renderer names an image of.
pub(super) fn image_slots(program: &Program) -> Result<(Vec<u32>, Vec<u32>), String> {
    let (mut written, mut loaded) = (Vec::new(), Vec::new());
    let computed = translate::computed_state_slots(program).map_err(|e| e.to_string())?;
    for ins in program.preamble.iter().flatten().chain(&program.main) {
        let slot = |o: &Operand| {
            (o.kind == Kind::Ts && !computed.contains(&(o.value as u32))).then_some(o.value as u32)
        };
        match ins.op {
            // GZ18c: an `imgwblk` of a kernel writes the image of its slot.
            Op::Imgw | Op::Imgwblk => {
                if let Some(ts) = slot(&ins.srcs[2])
                    && !written.contains(&ts)
                {
                    written.push(ts);
                }
            }
            Op::Smpi | Op::Smpf => match slot(&ins.srcs[1]) {
                Some(ts)
                    if ins.op == Op::Smpi
                        && ins.modifier("rw") == Some(1)
                        && !loaded.contains(&ts) =>
                {
                    loaded.push(ts);
                }
                _ => {}
            },
            _ => {}
        }
    }
    Ok((written, loaded))
}

/// The descriptor bytes of state slot `ts`: those a state store of the
/// preamble copies there (GZ23), else those of the USC word that names it.
/// Mesa's Vulkan driver binds no texture word, and its preamble copies the
/// descriptor of each storage image it loads into a slot (#1890, G6 of
/// GZ27e), so both are read once by [`draw::slot_descriptors`].
fn descriptor(
    slots: &draw::SlotDescriptors,
    ts: u32,
    what: &str,
) -> Result<[u8; TEXTURE_SIZE], String> {
    slots
        .textures
        .get(&ts)
        .copied()
        .ok_or_else(|| format!("{what}: no texture word and no state store names state slot {ts}"))
}

/// GZ31r: the elements of the texel buffer whose PBE `image` state slot
/// `ts` holds, from the texture descriptor before it in guest memory
/// ([`WrittenImage::buffer_elements`]). `None` when the slot's descriptor
/// came from no address, or the bytes before it do not read or are not
/// the texture of a texel buffer of the same image.
fn pbe_buffer_elements(
    users: &mut UserVm,
    vm_slot: u32,
    slots: &draw::SlotDescriptors,
    ts: u32,
    image: &WrittenImage,
) -> Option<u64> {
    let at = slots.sources.get(&ts)?.checked_sub(TEXTURE_SIZE as u64)?;
    let mut texture = [0u8; TEXTURE_SIZE];
    users.read(vm_slot, at, &mut texture).ok()?;
    image.buffer_elements(&texture)
}

/// The dispatch of `kernel`: its program translated as a kernel of its
/// launch's local size (GZ14b), the uniforms its USC words fill, and its
/// images (GZ16): the PBE descriptor of each slot an `imgw` writes, and the
/// texture descriptor of each slot an `rw` fetch loads, which reads the
/// written image of the same address and level when there is one (GD14),
/// else a storage image of its own. A kernel with an image atomic, or with
/// an image whose format `binds` says the device has no storage image of
/// (GH10), reaches every image by address instead (GZ16c): no storage
/// image, the texel's place and format in the module. The textures and
/// samplers it samples are found as a draw's shader's are (#1843). What
/// the translation refuses, and an image neither way holds, are refused by
/// name. The translation is taken from `cache` when it holds the same
/// program with the same bindings at the same code address (GZ19b).
///
/// GZ28v: a kernel that takes a descriptor at an offset it computes is
/// translated in the probe form while `table` is `None`, and in its real
/// form with the table of the sorted keys its probe found. Card #3483: so is
/// one that calls functions through a register, whose program holds those that
/// the probe found by then.
pub fn translate(
    job: &Job,
    users: &mut UserVm,
    kernel: &Kernel,
    binds: &dyn Fn(ash::vk::Format) -> bool,
    cache: &mut KernelCache,
    table: Option<(&draw::Table, &[u64])>,
) -> Result<Dispatch, String> {
    let what = format!("the kernel of the launch at {:#x}", kernel.launch.at);
    translate_kernel(job, users, kernel, binds, cache, &what, table).inspect_err(|_| {
        // The refused kernel as Mesa's disassembler prints it, for whoever
        // asks the log for it (GZ18c: which launch of the driver it is).
        // GZ26b2e: in chunks the log keeps whole, with the descriptors of
        // its state slots and its uniforms, which a corpus is cut from.
        if log::log_enabled!(log::Level::Debug) {
            draw::log_program(&what, "refused", &kernel.program);
            if let Ok(slots) =
                draw::slot_descriptors(users, job.vm_slot, &kernel.list, &kernel.program, &what)
            {
                let mut ts: Vec<_> = slots.textures.keys().copied().collect();
                ts.sort_unstable();
                for ts in ts {
                    log::debug!(
                        "apple/agx: {what}: state slot {ts}: {}",
                        draw::hex(&slots.textures[&ts])
                    );
                }
            }
            if let Ok(u) = background::uniforms(users, job.vm_slot, &kernel.list, 64) {
                log::debug!("apple/agx: {what}: the uniforms: {}", draw::hex(&u));
            }
        }
    })
}

fn translate_kernel(
    job: &Job,
    users: &mut UserVm,
    kernel: &Kernel,
    binds: &dyn Fn(ash::vk::Format) -> bool,
    cache: &mut KernelCache,
    what: &str,
    table: Option<(&draw::Table, &[u64])>,
) -> Result<Dispatch, String> {
    let what = what.to_string();
    let (written, loaded) = kernel
        .program
        .image_slots()
        .map_err(|e| format!("{what}: {e}"))?;
    let local_bytes = local_bytes(kernel).map_err(|e| format!("{what}: {e}"))?;
    let layout = kernel.list.shared.map(|w| w.layout);
    let compute_layout = layout == Some(target::SHARED_LAYOUT_COMPUTE);
    let imageblock = imageblock(kernel).map_err(|e| format!("{what}: {e}"))?;
    // #1843: the textures it may sample, by the words and by state stores.
    let slots = draw::slot_descriptors(users, job.vm_slot, &kernel.list, &kernel.program, &what)?;
    let extended = draw::extended(kernel.launch.counts.samplers);
    let samplers = draw::program_samplers(
        users,
        job.vm_slot,
        &kernel.list,
        &slots,
        extended,
        &kernel.program,
    );
    let bound = draw::register_samplers(
        users,
        job.vm_slot,
        &kernel.list,
        &slots,
        extended,
        &kernel.program,
    );
    let mut bindings = Bindings {
        local_size: kernel.grid.local,
        local_bytes,
        textures: slots.classes.clone(),
        heap_samplers: if job.sampler_heap == 0 {
            0
        } else {
            job.sampler_count
        },
        bound_samplers: draw::bound_samplers(&kernel.list),
        // G523 (card #3046): the module divides the coordinates of these
        // where the view asks for it, as a draw's shader does.
        pixel_samplers: draw::pixel_samplers(&samplers),
        nearest: draw::nearest(&samplers, &slots, &kernel.program),
        cubic: draw::cubic(&samplers, &bound, &slots),
        mark_writes: true,
        // G2673 (card #3645): one pipeline serves the functions at every
        // address, as for a draw.
        call_words: calls::by_register(&kernel.program.main),
        copies_apart: kernel.program.copies_apart(),
        tile_threads: job.fragment.is_some(),
        image_words: true,
        ..Bindings::default()
    };
    // GZ28v: the probe form until the launch's probe has run, then the
    // table of the descriptors it found.
    let samples = kernel
        .program
        .computed_samples()
        .map_err(|e| format!("{what}: {e}"))?;
    let probed = table.is_some();
    let table = table.filter(|_| samples != 0);
    bindings.computed = match table {
        None if !probed && (samples != 0 || calls::by_register(&kernel.program.main)) => {
            translate::Computed::Probe
        }
        None => translate::Computed::Refused,
        Some((t, _)) => translate::Computed::Table {
            images: t.textures.len() as u32,
            samplers: t.samplers.len() as u32,
            class: draw::table_class(&t.textures),
        },
    };
    // GZ31z: the class of each computed sample's textures.
    if let Some((t, _)) = table {
        bindings.table_classes = draw::table_classes(t).map_err(|e| format!("{what}: {e}"))?;
    }
    // G2559 (card #3640): a sample can take any texture that is bound, as in a
    // draw.
    if kernel.program.texture_in_register() {
        bindings.null_textures = sampling::null_slots(&slots.textures);
        bindings.bound_textures = sampling::bound_textures(&slots.textures);
    }
    let probe = bindings.computed == translate::Computed::Probe;
    let all = || {
        kernel
            .program
            .preamble
            .iter()
            .flatten()
            .chain(&kernel.program.main)
    };
    let flush = all().any(|ins| ins.op == Op::FlushMemoryToTexture);
    let heap = draw::heap_pbes(users, job.vm_slot, &kernel.list, &kernel.program, &what)?;
    // Each image of the kernel: its slot, the image, whether written, and
    // the swizzle of a load.
    let mut found = Vec::new();
    // GZ28b: the compressed images among them.
    let mut decompress = Vec::new();
    // GZ31r: the elements of each texel buffer among them, by slot.
    let mut buffers = HashMap::new();
    let mut levels = Vec::new();
    for &ts in written {
        let bytes = descriptor(&slots, ts, &what)?;
        let (image, compressed) =
            image::decode_written(&bytes).map_err(|e| format!("{what}: slot {ts}: {e}"))?;
        decompress.extend(compressed);
        if let Some(n) = pbe_buffer_elements(users, job.vm_slot, &slots, ts, &image) {
            buffers.insert(ts, n);
        }
        found.push((ts, image, true, [0, 1, 2, 3]));
        // G2059: the images of the levels that a block write may name.
        let leveled = all().any(|i| {
            i.op == Op::Imgwblk
                && i.srcs[2].kind == Kind::Ts
                && i.srcs[2].value == i64::from(ts)
                && !(i.srcs[4].kind == Kind::Imm && i.srcs[4].value == 0)
        });
        if leveled {
            let views = image::later_levels(&bytes, &image)
                .map_err(|e| format!("{what}: slot {ts}: {e}"))?;
            let mut keys = Vec::new();
            for view in views {
                let key = LEVEL_SLOTS | ts << 8 | view.level;
                decompress.extend(compressed.map(|c| Compressed { image: view, ..c }));
                found.push((key, view, true, [0, 1, 2, 3]));
                keys.push(key);
            }
            levels.push((ts, keys));
        }
    }
    for &ts in loaded {
        let bytes = descriptor(&slots, ts, &what)?;
        let t = texture::decode_texture(&bytes).map_err(|e| format!("{what}: slot {ts}: {e}"))?;
        if t.shape.samples > 1 {
            // GZ26b2e: a kernel loads a multisampled image by address, a
            // sample at a time (Mesa's `libagx_decompress`). Its texels are
            // in the layout of its samples side by side when it is
            // compressed too: the model writes every tile of a compressed
            // image marked uncompressed (GD6), and only the model renders.
            let plain = texture::Texture {
                acceleration: None,
                ..t
            };
            let image = WrittenImage::from_texture(&plain)
                .map_err(|e| format!("{what}: slot {ts}: {e}"))?;
            found.push((ts, image, false, t.swizzle));
            continue;
        }
        if t.sparse {
            // #1890: a sparse image that the kernel loads is a fetch of a
            // sampled texture, read through its page table with its
            // residency codes as a draw's is (GZ27b). The kernel writes no
            // image of it: a PBE descriptor in sparse mode is refused.
            continue;
        }
        // GZ28b: a compressed image the kernel loads (the copy kernels of
        // Mesa's Vulkan driver load the tiles they do not write) is read
        // plainly after it is decompressed. GZ28j (N2): that changes guest
        // memory for a read, which is safe because no reader sees the
        // change. The model is the only reader of a compressed image's
        // texels, and every one of its readers goes through the metadata
        // (`Miptree::resolve_compression`, `Target::load_meta`,
        // `Compressed::decompress`), which gives the same texels before
        // and after: a solid tile's colour is written to its texels before
        // its word is marked plain, so a word read at any point names
        // texels that hold that colour, and a plain, zero or undefined
        // tile keeps its bytes. The guest's CPU cannot read an optimally
        // tiled image's memory in a defined way, and Mesa's own
        // `libagx_decompress` rewrites an image in place the same way.
        // Decompressing into host memory only would not serve a kernel
        // that reaches the image by address, which reads guest memory.
        let plain = texture::Texture {
            acceleration: None,
            shape: super::miptree::Shape {
                compressed: false,
                ..t.shape
            },
            ..t
        };
        let image =
            WrittenImage::from_texture(&plain).map_err(|e| format!("{what}: slot {ts}: {e}"))?;
        if let Some(meta) = t.acceleration {
            let c = Compressed { image, meta };
            c.tree().map_err(|e| format!("{what}: slot {ts}: {e}"))?;
            decompress.push(c);
        }
        if let Some(n) = texture::buffer_elements(&bytes, &t) {
            buffers.insert(ts, n);
        }
        found.push((ts, image, false, t.swizzle));
    }
    // GZ16e: each PBE descriptor from the texture table, at the base the
    // word list fills into the uniform pair.
    for (ts, image) in &heap {
        found.push((*ts, *image, true, [0, 1, 2, 3]));
    }
    // GZ31z (U3 of GZ31t): and each PBE descriptor at a computed offset
    // that the launch's probe found, by address too.
    let mut computed_pbes = Vec::new();
    if let Some((t, _)) = table {
        for (key, at, image) in draw::computed_pbes(t, &what)? {
            found.push((at, image, true, [0, 1, 2, 3]));
            computed_pbes.push((key, at));
        }
    }
    bindings.computed_pbes = computed_pbes;
    // GZ31e: a written image of the packed float R11G11B10 is reached by
    // address too, its texels encoded in the kernel bit for bit
    // (`translate::TexelFormat::encode`): Mesa's copy into it is a bitwise
    // copy of the source's bits through floats, which a host storage
    // image's conversion does not keep (a NaN's payload, a denormal).
    let unbound = found.iter().any(|(_, image, written, _)| {
        (*written && image.channels == u64::from(target::values::R11G11B10))
            || match image.storage_format() {
                Ok(f) => !binds(f),
                Err(_) => true,
            }
    });
    // GZ26b2e: a multisampled image has no storage image of the host;
    // every image of such a kernel is reached by address.
    let multisampled = found.iter().any(|(_, image, _, _)| image.shape.samples > 1);
    // G441 (card #3018): so is every image of a kernel with a store that
    // rounds toward zero (G101), which a host storage image does not.
    let toward_zero =
        all().any(|i| matches!(i.op, Op::Imgw | Op::Imgwblk) && i.modifier("rtz") == Some(1));
    let by_address = flush
        || unbound
        || multisampled
        || toward_zero
        || levels.iter().any(|(_, later)| !later.is_empty())
        || !heap.is_empty()
        || !bindings.computed_pbes.is_empty();
    // GZ18c: the extent of each written image of a kernel with an
    // imageblock, which its `imgwblk` does not write past.
    if let Some(size) = imageblock {
        let extents = found
            .iter()
            .filter(|(_, _, written, _)| *written)
            .map(|(ts, image, _, _)| {
                let at = |n: u32| (n >> image.level).max(1);
                (*ts, [at(image.shape.width), at(image.shape.height)])
            })
            .collect::<Vec<_>>();
        // G70: under the Vertex/compute layout nothing gives the size of
        // the block, which an image of one texel does not ask for.
        if compute_layout && let Some((ts, [w, h])) = extents.iter().find(|(_, e)| *e != [1, 1]) {
            return Err(format!(
                "{what}: slot {ts}: a block of the Vertex/compute layout into an image of \
                 {w} by {h}, whose size of block no word gives (G70)"
            ));
        }
        bindings.imageblock = Some(translate::Imageblock {
            size,
            extents,
            levels,
        });
    }
    let written_images: Vec<WrittenImage> = found
        .iter()
        .filter(|(_, _, written, _)| *written)
        .map(|(_, image, _, _)| *image)
        .collect();
    let mut images = Vec::new();
    // G3020: their places are words of the uniform buffer.
    let mut places = Vec::new();
    let mut writes_by_address = false;
    if by_address {
        for (ts, image, written, swizzle) in &found {
            let a = image
                .address_image(*ts, *swizzle)
                .map_err(|e| format!("{what}: slot {ts}: {e}"))?;
            let words = a.layout.words();
            places.push(words.map_err(|e| format!("{what}: slot {ts}: {e}"))?);
            bindings.address_images.push(a.form());
            writes_by_address |= *written;
        }
        // Their size is in those words too.
        for (_, size) in bindings.imageblock.iter_mut().flat_map(|b| &mut b.extents) {
            *size = [0; 2];
        }
    } else {
        for (ts, image, written, _) in found {
            if written {
                bindings.images.push((ts, image.class()));
                images.push(ImageUse {
                    slot: ts,
                    image,
                    written: true,
                    elements: buffers.get(&ts).copied(),
                });
                continue;
            }
            // GZ33e (C1 of GZ33d): a load through a view of another format
            // (a mutable-format image) is an image use of its own, which
            // the device serves from the same host image through a view of
            // the load's format; the written view's would convert its texels
            // in the other format.
            let same = images
                .iter()
                .find(|u: &&ImageUse| {
                    u.written
                        && u.image.address == image.address
                        && u.image.level == image.level
                        && u.image.storage_format().ok() == image.storage_format().ok()
                })
                .map(|u| u.slot);
            match same {
                Some(pbe) => bindings.image_loads.push((ts, pbe)),
                None => {
                    bindings.images.push((ts, image.class()));
                    bindings.image_loads.push((ts, ts));
                    images.push(ImageUse {
                        slot: ts,
                        image,
                        written: false,
                        elements: buffers.get(&ts).copied(),
                    });
                }
            }
        }
    }
    let (t, resuming, recipe) = cache
        .translate(
            code_address(job.usc_base, &kernel.list),
            &kernel.program,
            &bindings,
        )
        .map_err(|e| format!("{what}: {e}"))?;
    let i = &t.interface;
    let sampled = draw::sampled(
        users,
        job.vm_slot,
        &kernel.list,
        i,
        &slots,
        extended,
        job.sampler_heap,
        &what,
    )?;
    for t in &sampled.textures {
        let ts = t.binding - translate::TEXTURE_BINDING;
        if i.rw_samples.contains(&ts)
            && written_images
                .iter()
                .any(|w| samples_written(&t.descriptor, &t.texture, w))
        {
            return Err(format!(
                "{what}, texture {ts}: a sample with rw after a write of an image, of an image that the kernel writes (G71)"
            ));
        }
    }
    let mut uniforms = background::uniforms(users, job.vm_slot, &kernel.list, i.uniform_halves)?;
    background::zero_levels(&uniforms, &i.zero_levels).map_err(|e| format!("{what}: {e}"))?;
    // GZ27b, #1890: the residency block of each texture the kernel samples
    // in the sparse form, after its uniforms, as a draw's.
    draw::append_residency(
        users,
        job.vm_slot,
        &mut uniforms,
        &i.residency,
        &sampled.textures,
    )
    .map_err(|e| format!("{what}: {e}"))?;
    if let Some((first, count)) = i.call_words {
        draw::append_calls(&mut uniforms, &kernel.program.main, first, count);
    }
    if let Some((first, _)) = i.load_words {
        draw::append_load_offsets(&mut uniforms, &kernel.program.main, first);
    }
    if let Some(first) = i.image_words {
        uniforms.resize(first as usize * 4, 0);
        uniforms.extend(places.iter().flatten().flat_map(|w| w.to_le_bytes()));
    }
    // The probe leaves out every store, atomic and image write.
    let stores =
        !probe && (writes_by_address || all().any(|ins| matches!(ins.op, Op::Store | Op::Atomic)));
    let computed = match table {
        _ if probe => KernelComputed::Probe,
        Some((t, keys)) => KernelComputed::Table {
            keys: draw::padded_keys(keys.to_vec()),
            // A kernel's load of an image it writes reads the table's copy,
            // as before GZ31z (GZ31t T5): no address is checked.
            parts: draw::table_parts(i, t, &[], &[], &what)?,
            dependence: kernel
                .program
                .dependent_keys()
                .map_err(|e| format!("{what}: {e}"))?,
        },
        None => KernelComputed::None,
    };
    // GZ18c: the block of an imageblock is work group memory of the host,
    // a texel of 16 bytes, beside the local memory of the kernel, counted
    // against the device's limit.
    let local_bytes = match imageblock {
        // G70: under this layout the block is all the shared memory.
        Some([w, h]) if compute_layout => w * h * 16,
        Some([w, h]) => local_bytes + w * h * 16,
        None => local_bytes,
    };
    Ok(Dispatch {
        at: kernel.launch.at,
        spirv: t.spirv,
        recipe,
        uniforms,
        grid: kernel.grid,
        images,
        recorded: i.recorded.clone(),
        stores,
        by_address,
        local_bytes,
        exchange_bytes: i.exchange_bytes,
        sampler_per_thread: i.sampler_per_thread,
        sampled,
        resume_bytes: if local_bytes == 0 { i.resume_bytes } else { 0 },
        resuming,
        sample_offsets: i.sample_offsets,
        decompress,
        computed,
    })
}

/// G71 (card #2944): whether the view `t` of `descriptor`, which a kernel
/// samples, holds texels of `w`, which it writes. Two views of one layout at
/// one address meet only at a common level. Of any others the bytes of each
/// plane are compared ([`texture::plane_spans`]), and a view with no readable
/// layout is taken to meet every one after it.
pub(super) fn samples_written(descriptor: &[u8], t: &texture::Texture, w: &WrittenImage) -> bool {
    if t.sparse || (t.address == w.address && t.shape == w.shape) {
        return t.sparse || (t.first_level..=t.last_level).contains(&w.level);
    }
    let written_end = w.miptree().map_or(u64::MAX, |m| {
        w.address
            .saturating_add(m.through_level(w.level).size.max(1))
    });
    texture::plane_spans(descriptor, t)
        .iter()
        .any(|plane| plane.start < written_end && w.address < plane.end)
}

/// Decompress the compressed image `c` in guest memory (GZ28b, GD6): the
/// view's level as [`Compressed::decompress`] makes it, the bytes that
/// change written back, the texels first and then the metadata (N2 of
/// GZ28j). The span read ends at the view's level (F9, N3). Gives the
/// solid tiles.
pub fn decompress(users: &mut UserVm, slot: u32, c: &Compressed) -> Result<usize, String> {
    let at = c.image.address;
    let what = |e: String| format!("the compressed image at {at:#x}: {e}");
    let tree = c.tree().map_err(what)?.through_level(c.image.level);
    let Some(m) = tree.metadata.as_ref() else {
        return Ok(0);
    };
    let mut guest = vec![0u8; tree.size as usize];
    users
        .read(slot, at, &mut guest)
        .map_err(|f| what(f.to_string()))?;
    let mut meta = vec![0u8; m.size as usize];
    users
        .read(slot, c.meta, &mut meta)
        .map_err(|f| what(format!("its metadata at {:#x}: {f}", c.meta)))?;
    let (old_guest, old_meta) = (guest.clone(), meta.clone());
    let found = c.decompress(&tree, &mut guest, &mut meta).map_err(what)?;
    if found.undefined > 0 {
        log::debug!(
            "the compressed image at {at:#x}: {} tiles of level {} whose metadata is neither plain nor solid, memory the image never wrote, read as plain (undefined texels, F10)",
            found.undefined,
            c.image.level
        );
    }
    users
        .write_changed(slot, at, &old_guest, &guest)
        .map_err(|f| what(f.to_string()))?;
    users
        .write_changed(slot, c.meta, &old_meta, &meta)
        .map_err(|f| what(f.to_string()))?;
    Ok(found.solid)
}

/// The bytes of local memory a kernel's `USC Shared` word names (GF22,
/// GZ15): none without the word or its flag. A kernel's layout is
/// `Vertex/compute`, or that of an imageblock ([`imageblock`]); any other
/// layout is refused by name.
///
/// G2401 (card #3597), mark TR: under the layout of a block the bytes are those
/// of the block and of the local memory together. Two kernels of 27.3.1 have
/// 11,520 bytes for a block of 32 by 32 texels of 8 bytes and 3,328 of local
/// memory, and 9,984 for one of 16 by 32 and 5,888. Their local memory starts at address
/// 0, as every kernel's does, so all the bytes are taken as its size.
pub fn local_bytes(kernel: &Kernel) -> Result<u32, String> {
    let code = kernel.program.preamble.iter().flatten();
    let mut code = code.chain(&kernel.program.main);
    match kernel.list.shared {
        Some(w) if w.uses && target::block_size(w.layout).is_some() => {
            let local = code.any(|i| matches!(i.op, Op::Lload | Op::Lstore | Op::Latomic));
            Ok(if local { w.bytes } else { 0 })
        }
        Some(w) if w.uses => {
            if w.layout != target::SHARED_LAYOUT_COMPUTE {
                return Err(format!(
                    "a USC Shared word of layout {:#x}, not the Vertex/compute of a kernel",
                    w.layout
                ));
            }
            Ok(w.bytes)
        }
        _ => Ok(0),
    }
}

/// Whether a kernel has an imageblock (GZ18c): its `st_tile` and `imgwblk`
/// reach a block of the host's work group memory (`translate/block.rs` of
/// `vmlab-hv-agx`). The layout of its `USC Shared` word names the size of the
/// block ([`target::block_size`]), which is what this gives. Metal takes a group
/// that is smaller than its block, and a kernel of the window server has 9 by
/// 18 threads in 16 by 32 (G511). A larger group is refused by name, but for the 32x32
/// layout, which Mesa's blit has with its own group.
///
/// G70 of macos-m1 (card #2944): so does the Vertex/compute layout when the
/// kernel has an `st_tile`, which accesses shared memory by the pixel
/// (applegpu's `ld_tile` and `st_tile`). That layout names no size of a
/// block, so only a group of one thread is taken, whose block is one texel,
/// and none that reaches the same memory as local memory too.
pub fn imageblock(kernel: &Kernel) -> Result<Option<[u32; 2]>, String> {
    let Some(shared) = kernel.list.shared.filter(|w| w.uses) else {
        return Ok(None);
    };
    if let Some((w, h)) = target::block_size(shared.layout) {
        let [x, y, z] = kernel.grid.local;
        if shared.layout != target::SHARED_LAYOUT_32X32 && (x > w || y > h || z != 1) {
            return Err(format!(
                "a block of {w} by {h} in a group of {x} by {y} by {z} (G511)"
            ));
        }
        return Ok(Some([w.max(x), h.max(y)]));
    }
    let program = &kernel.program;
    let has = |ops: &[Op]| {
        program
            .preamble
            .iter()
            .flatten()
            .chain(&program.main)
            .any(|i| ops.contains(&i.op))
    };
    if shared.layout != target::SHARED_LAYOUT_COMPUTE || !has(&[Op::StTile]) {
        return Ok(None);
    }
    let [x, y, z] = kernel.grid.local;
    if [x, y, z] != [1, 1, 1] {
        return Err(format!(
            "st_tile under the Vertex/compute layout in a group of {x} by {y} by {z}, \
             whose size of block no word gives (G70)"
        ));
    }
    if has(&[Op::Lload, Op::Lstore, Op::Latomic]) {
        return Err(
            "st_tile under the Vertex/compute layout in a kernel with local memory (G70)".into(),
        );
    }
    Ok(Some([1, 1]))
}

/// GZ31o: a use of `images` is another view of the texels of an image in
/// `held` ([`WrittenImage::aliases`]). GZ33f (C6 of GZ33d): or a view at
/// another address whose bytes are on guest pages of a held image
/// ([`shares_pages`]), as two sparse images that the guest binds to one
/// memory are (dEQP's `image_sparse_memory_aliasing`). The job holds a
/// host storage image for each, found by its address, and writes each back
/// at the next wait in no order of the launches: the copy of the first,
/// written back after the second's stores, put its stale texels over them.
fn aliases_held(users: &mut UserVm, slot: u32, held: &[WrittenImage], images: &[ImageUse]) -> bool {
    images.iter().any(|u| {
        held.iter()
            .any(|h| h.aliases(&u.image) || shares_pages(users, slot, h, &u.image))
    })
}

/// The most guest pages of one view that [`shares_pages`] reads: 512 MiB,
/// the most bytes of a job's storage images (`MAX_JOB_IMAGE_BYTES` of
/// `vulkan_kernels.rs`). A larger view is taken to share pages (GR8).
const MAX_ALIAS_PAGES: u64 = (512 << 20) / uat::PAGE;

/// GZ33f: whether `a` and `b`, views at two addresses, have bytes on one
/// guest page in context `slot`: the bytes of each from its address
/// through its level, as [`WrittenImage::aliases`] bounds a view, page by
/// page through the UAT. A page that does not map is left out. Two views
/// at one address are [`WrittenImage::aliases`]'s to judge (the levels of
/// one image share pages and hold distinct texels). A view whose layout
/// cannot be read, or past [`MAX_ALIAS_PAGES`], shares pages with any: the
/// wait and the fresh read cost time, where a missed alias loses a write.
/// Unbound pages of two sparse images that map one scratch page share it
/// too, which costs a wait and nothing else.
fn shares_pages(users: &mut UserVm, slot: u32, a: &WrittenImage, b: &WrittenImage) -> bool {
    if a.address == b.address {
        return false;
    }
    let span = |w: &WrittenImage| -> Option<(u64, u64)> {
        let size = w.miptree().ok()?.through_level(w.level).size.max(1);
        Some((w.address, w.address.checked_add(size)?))
    };
    match (span(a), span(b)) {
        (Some(a), Some(b)) => spans_share_pages(users, slot, a, b),
        _ => true,
    }
}

/// GZ33l (N1 of GZ33f): whether the bytes `a.0..a.1` and `b.0..b.1` of
/// context `slot` have one guest page, each span read as the sorted
/// ranges of the pages it maps ([`UserVm::mapped_ranges`]) and the two
/// lists intersected: a read of each table the span reaches, not a
/// translation of each page. A span past [`MAX_ALIAS_PAGES`] shares pages
/// with any.
pub(crate) fn spans_share_pages(
    users: &mut UserVm,
    slot: u32,
    a: (u64, u64),
    b: (u64, u64),
) -> bool {
    let mut ranges = |(start, end): (u64, u64)| -> Option<Vec<(u64, u64)>> {
        let first = start & !(uat::PAGE - 1);
        if end.checked_sub(first)?.div_ceil(uat::PAGE) > MAX_ALIAS_PAGES {
            return None;
        }
        Some(users.mapped_ranges(slot, first, end))
    };
    match (ranges(a), ranges(b)) {
        (Some(ra), Some(rb)) => ranges_meet(&ra, &rb),
        _ => true,
    }
}

/// Whether two lists of ranges, each sorted and with no two that meet,
/// have a byte in common.
fn ranges_meet(a: &[(u64, u64)], b: &[(u64, u64)]) -> bool {
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        if a[i].0 < b[j].1 && b[j].0 < a[i].1 {
            return true;
        }
        if a[i].1 <= b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    false
}

/// Add `images` to the images the job holds, each once.
fn hold(held: &mut Vec<WrittenImage>, images: impl IntoIterator<Item = WrittenImage>) {
    for i in images {
        if !held.contains(&i) {
            held.push(i);
        }
    }
}

/// Run a compute job: each launch with threads is translated and given to
/// `device` in the order of the stream, and the job ends with a wait, so
/// that its stamp follows the last dispatch (GD9). The translations come
/// from `cache` when it holds them (GZ19b).
///
/// Card #3180: at the job's first launch with a kernel that the device has
/// not built, the builds of the kernels of the launches after it start with its
/// own, and go on beside the launches (stop G3120, card #3942). macOS 13.5 puts
/// hundreds of launches with about 40 new kernels into one job, and one after
/// the other they held the vCPU that rang the doorbell for seconds.
pub fn run(
    job: &Job,
    users: &mut UserVm,
    device: &mut dyn Dispatcher,
    cache: &mut KernelCache,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    let hits = cache.counts().hits;
    let mut translating = std::time::Duration::ZERO;
    let mut dispatched = 0usize;
    let mut pending = false;
    // C2 of `hv/docs/plans/phase-asahi/gz31-report/GZ31b.md`:
    // the job holds host storage images
    // since the last `forget_images`, and a dispatch since the last wait
    // stores by address.
    let mut held: Vec<WrittenImage> = Vec::new();
    let mut stored = false;
    let mut built = false;
    let launches = launches(job, users)?;
    for (n, launch) in launches.iter().enumerate() {
        // GD10: an indirect launch's words may be the stores of the
        // dispatches before it.
        if pending && !matches!(launch.size, Size::Direct { .. }) {
            device.wait(users)?;
            pending = false;
            stored = false;
        }
        let grid = grid(job, users, launch)?;
        if grid.is_empty() {
            continue;
        }
        let before = std::time::Instant::now();
        let mut kernel = kernel(job, users, launch, grid, cache)?;
        let mut search = calls::by_register(&kernel.program.main)
            .then(|| CallSearch::new(cache.chosen(job, &kernel.list)));
        let mut dispatch = translate(
            job,
            users,
            &kernel,
            &|f| device.binds_storage(f),
            cache,
            None,
        )?;
        // GU35 (GZ33w): the probe form's translation, a part of its pass.
        let probe_form_us = before.elapsed().as_micros();
        if !built && device.lacks(&dispatch) {
            built = true;
            // G3120: in the order of their launches, which do not wait for all.
            let mut kernels = vec![dispatch.clone()];
            // The first walk only says what is not translated yet.
            cache.lacks = Some(Vec::new());
            ahead(job, users, &launches[n + 1..], device, cache);
            cache.make_lacks();
            kernels.extend(ahead(job, users, &launches[n + 1..], device, cache));
            device.build(users, &kernels)?;
        }
        translating += before.elapsed();
        dispatched += 1;
        // GZ28v: a kernel that takes a descriptor at an offset it computes
        // runs its probe first, after the launches before it, and then
        // its real form with the table of what the probe found.
        //
        // Card #3483: so does a kernel that calls functions through a
        // register, at each launch, as the list of the functions is the
        // guest's to change. Its probe runs again with the functions that it
        // named, until it names no other.
        while dispatch.computed == KernelComputed::Probe {
            if pending {
                device.wait(users)?;
                pending = false;
                stored = false;
            }
            // GZ31o: the probe's images, after any other view of their
            // texels that the job holds is written back and forgotten.
            if aliases_held(users, job.vm_slot, &held, &dispatch.images) {
                device.forget_images();
                held.clear();
            }
            let images: Vec<WrittenImage> = dispatch.images.iter().map(|u| u.image).collect();
            let at = dispatch.at;
            // GD38 (GZ33w): every refusal of the table of a dependent
            // kernel names rung 3 and its places.
            let dependence = kernel
                .program
                .dependent_keys()
                .map_err(|e| format!("the kernel of the launch at {at:#x}: {e}"))?;
            let what = |e: String| {
                draw::dependent_refusal(
                    dependence,
                    &format!("the kernel of the launch at {at:#x}"),
                    e,
                )
            };
            let by_address = dispatch.by_address;
            for c in &dispatch.decompress {
                decompress(users, job.vm_slot, c).map_err(what)?;
            }
            if by_address || !dispatch.decompress.is_empty() {
                device.forget_images();
                held.clear();
            }
            hold(&mut held, images);
            let ran = std::time::Instant::now();
            if search.as_ref().is_some_and(|s| s.first_group) {
                dispatch.grid = dispatch.grid.first_group();
            }
            let bytes = device.probe(users, dispatch)?;
            let run_ns = ran.elapsed().as_nanos() as u64;
            if by_address {
                device.forget_images();
                held.clear();
            }
            let before = std::time::Instant::now();
            let made = super::probe_set::read_set(&bytes)
                .map_err(what)
                .and_then(|(mut keys, lost)| {
                    if let Some(search) = &mut search {
                        let what = format!("the kernel of the launch at {at:#x}");
                        let named = search.named(&mut keys, lost, &what)?;
                        if search.goes_on(named) {
                            let chosen = Some(&search.chosen[..]);
                            kernel.program =
                                cache.program(users, job, &kernel.list, &what, chosen)?;
                            let binds = |f| device.binds_storage(f);
                            return translate(job, users, &kernel, &binds, cache, None);
                        }
                    }
                    if lost != 0 {
                        log::warn!(
                            "apple/agx: GX16: the probe of the launch at {at:#x} lost {lost} key(s) of descriptors at computed offsets (rung 3 of GD18{}): their samples give zero",
                            draw::dependent_note(dependence)
                        );
                    }
                    let table = draw::read_table(users, job.vm_slot, &keys).map_err(what)?;
                    // N1 of card #3598: one sample of a function whose calls
                    // give it textures of two classes. The probe runs again
                    // with a name for the sample of each call.
                    if draw::table_classes(&table).is_err() && kernel.program.take_copies_apart() {
                        let binds = |f| device.binds_storage(f);
                        return translate(job, users, &kernel, &binds, cache, None);
                    }
                    translate(
                        job,
                        users,
                        &kernel,
                        &|f| device.binds_storage(f),
                        cache,
                        Some((&table, &keys)),
                    )
                    .map_err(|e| match dependence.dependent() {
                        true => format!("{}: {e}", dependence.name()),
                        false => e,
                    })
                });
            translating += before.elapsed();
            // GU35 (GZ33w): one probe pass of a launch by part, also where
            // its table is refused.
            log::debug!(
                "apple/agx: a probe pass of the launch at {at:#x}: translation of the probe form {} us, run {} us with its host pipeline, table and translation {} us{}",
                probe_form_us,
                run_ns / 1000,
                before.elapsed().as_micros(),
                if made.is_err() { ", refused" } else { "" }
            );
            dispatch = made?;
        }
        // GD14: a launch that reaches images by address sees the images
        // the launches before it wrote, in guest memory, and the launches
        // after it see its atomics there.
        let by_address = dispatch.by_address;
        // #1843: a launch that samples reads its textures from guest
        // memory, which holds the stores and images of the launches before
        // it after a wait.
        if dispatch.samples() && pending && !by_address {
            device.wait(users)?;
            pending = false;
            stored = false;
        }
        // GZ31b (C2): a launch that stores by address, as Mesa's clear of
        // an image (`libagx_fill_uint4`, `libagx_fast_clear`) does, may
        // write the bytes of an image the job holds as a host storage
        // image. That image is written back at the wait after it, over
        // the stores, and a later load of it would read the copy taken
        // before them. So the images are written back and forgotten first.
        if dispatch.stores && !held.is_empty() && !by_address {
            if pending {
                device.wait(users)?;
                pending = false;
                stored = false;
            }
            device.forget_images();
            held.clear();
        }
        // M1, M2 of `hv/docs/plans/phase-asahi/gz31-report/GZ31o.md`:
        // a storage image that is
        // another view of the texels of an image the job holds, in another
        // format or layout (Mesa's copies view an image in a format of
        // their own, a reinterpreting view in the view's), is a host image
        // of its own, read from guest memory when it is made. So the
        // images held are written back and forgotten first: the new view
        // reads what the launches before it wrote through the other, and
        // no stale copy is written back over its writes.
        if aliases_held(users, job.vm_slot, &held, &dispatch.images) {
            if pending {
                device.wait(users)?;
                pending = false;
                stored = false;
            }
            device.forget_images();
            held.clear();
        }
        // GZ31b (C2): a storage image is read from guest memory when the
        // launch is recorded, so a launch with one waits for the stores of
        // the launches before it, as a launch that samples does.
        if !dispatch.images.is_empty() && stored && pending {
            device.wait(users)?;
            pending = false;
            stored = false;
        }
        // GZ28b: a compressed image is decompressed in guest memory before
        // the launch, after the launches before it wrote it there, and
        // every host copy of the job is made again from guest memory.
        if !dispatch.decompress.is_empty() {
            if pending {
                device.wait(users)?;
                pending = false;
                stored = false;
            }
            device.forget_images();
            held.clear();
            for c in &dispatch.decompress {
                decompress(users, job.vm_slot, c)
                    .map_err(|e| format!("the kernel of the launch at {:#x}: {e}", dispatch.at))?;
            }
        }
        if by_address {
            // The images written back, and GD4's copies taken again from
            // the guest memory that holds them.
            if pending {
                device.wait(users)?;
            }
            device.forget_images();
            held.clear();
        }
        hold(&mut held, dispatch.images.iter().map(|u| u.image));
        stored |= dispatch.stores;
        device.dispatch(users, dispatch)?;
        pending = true;
        if by_address {
            device.wait(users)?;
            device.forget_images();
            pending = false;
            held.clear();
            stored = false;
        }
    }
    if pending {
        device.wait(users)?;
    }
    // GU12 (GZ18b): the job by part, for whoever asks the log for it.
    let total = started.elapsed();
    log::debug!(
        "apple/agx: a compute job of {dispatched} launch(es), {} of them from the cache of translated kernels: translation {} us, dispatch and wait {} us",
        cache.counts().hits - hits,
        translating.as_micros(),
        total.saturating_sub(translating).as_micros()
    );
    Ok(())
}

/// The search for the functions that a launch, or the draws of a fragment shader
/// (G2210), call through a register (card #3483). The guest makes the addresses, so it has an end: at most
/// [`calls::MAX_FUNCTIONS`] passes, in [`SEARCH_TIME`].
pub(super) struct CallSearch {
    started: std::time::Instant,
    passes: usize,
    /// The functions that the kernel of the last pass was made with, sorted.
    chosen: Vec<u32>,
    /// The search is of draws: functions that they do not name now stay.
    draws: bool,
    /// The next pass runs one thread group alone. A pass over a whole launch
    /// takes long, and the first ones only add a function each. The last pass
    /// always runs the whole launch.
    pub(super) first_group: bool,
}

/// The time after which a launch's search for its functions ends: each pass
/// builds a kernel on the host, and the guest waits for its job.
const SEARCH_TIME: std::time::Duration = std::time::Duration::from_secs(10);

/// The most functions called through a register that a draw's shader has when
/// its draws do not name them all.
const MAX_KEPT_CALLS: usize = 16;

/// Whether a key of a probe's set is a function that a call through a register
/// named.
pub(super) fn is_call(key: u64) -> bool {
    const KIND: u64 = translate::SAMPLER_KEY | translate::BELOW_ZERO_KEY | translate::CALL_KEY;
    key & KIND == translate::CALL_KEY
}

impl CallSearch {
    pub(super) fn new(chosen: Vec<u32>) -> CallSearch {
        CallSearch {
            started: std::time::Instant::now(),
            passes: 0,
            first_group: chosen.is_empty(),
            chosen,
            draws: false,
        }
    }

    /// The search of the draws of one fragment shader (G2210), whose passes all
    /// run the whole draws.
    pub(super) fn of_draws(chosen: Vec<u32>) -> CallSearch {
        CallSearch {
            first_group: false,
            draws: true,
            ..CallSearch::new(chosen)
        }
    }

    /// The functions that the next pass runs with.
    pub(super) fn chosen(&self) -> &[u32] {
        &self.chosen
    }

    /// The addresses of functions among the `keys` of a pass, sorted, which
    /// are taken out of them.
    pub(super) fn named(
        &mut self,
        keys: &mut Vec<u64>,
        lost: u32,
        what: &str,
    ) -> Result<Vec<u32>, String> {
        let mut named = Vec::new();
        let mut again = None;
        keys.retain(|k| {
            let call = is_call(*k);
            if call {
                named.push(*k as u32);
                // A function of the program that a call of it did not reach.
                if k & translate::CALL_MISSED != 0 && self.chosen.contains(&(*k as u32)) {
                    again = Some(*k as u32);
                }
            }
            !call
        });
        named.sort_unstable();
        named.dedup();
        if let Some(f) = again {
            return Err(format!(
                "{what}: the function at {f:#x} calls itself, through a register"
            ));
        }
        if lost != 0 {
            return Err(format!(
                "{what}: {lost} address(es) of the functions that it calls through a register are lost"
            ));
        }
        self.passes += 1;
        let over = self.passes > calls::MAX_FUNCTIONS || self.started.elapsed() > SEARCH_TIME;
        if over && self.with(&named) != self.chosen {
            return Err(format!(
                "{what}: the functions that it calls through a register are not all found after {} passes in {} ms",
                self.passes,
                self.started.elapsed().as_millis()
            ));
        }
        Ok(named)
    }

    /// Whether another pass follows one that named the functions `named`, and
    /// then takes the functions for it.
    pub(super) fn goes_on(&mut self, named: Vec<u32>) -> bool {
        if self.first_group {
            self.first_group = named != self.chosen;
            self.chosen = named;
            return true;
        }
        let next = self.with(&named);
        let other = next != self.chosen;
        self.chosen = next;
        other
    }

    /// The functions to go on with after a pass that named `named`. A shader of
    /// draws that was made with those and more stays as it is (G1613, card
    /// #3598): the host takes seconds to build one with a function less, which
    /// draws the same. No other function is added to them (G2678): each draw of
    /// a long shader calls one of many, and a set that grows with every draw is
    /// a longer module each time, in the order of the draws of this boot, which
    /// no cache of the host's driver has. The order of the draws still counts
    /// where a set that is kept has more than those named now.
    fn with(&self, named: &[u32]) -> Vec<u32> {
        let has = |to: &u32| self.chosen.contains(to);
        let keeps = self.draws && self.chosen.len() <= MAX_KEPT_CALLS && named.iter().all(has);
        if keeps { &self.chosen } else { named }.to_vec()
    }
}

/// The kernels of `launches`, each once for its local size, as they are
/// translated now, before the launches ahead of them have run. This is a
/// guess that only the builds use: [`run`] translates each launch again in
/// its turn, and a kernel that is another one by then is built there. So a
/// launch that cannot be read or translated yet is left out, and an indirect
/// one, whose words the launches before it may write (GD10), too.
fn ahead(
    job: &Job,
    users: &mut UserVm,
    launches: &[Launch],
    device: &dyn Dispatcher,
    cache: &mut KernelCache,
) -> Vec<Dispatch> {
    let mut seen = HashSet::new();
    let mut of = |launch: &Launch| -> Result<Option<Dispatch>, String> {
        if !matches!(launch.size, Size::Direct { .. }) {
            return Ok(None);
        }
        let grid = grid(job, users, launch)?;
        if grid.is_empty() || !seen.insert((launch.pipeline, grid.local)) {
            return Ok(None);
        }
        let kernel = kernel(job, users, launch, grid, cache)?;
        let binds = |f| device.binds_storage(f);
        translate(job, users, &kernel, &binds, cache, None).map(Some)
    };
    launches
        .iter()
        .filter_map(|l| of(l).ok().flatten())
        .collect()
}

/// The dispatcher of a renderer whose device did not open: the launches
/// are walked and translated, so that a refusal still fails the job by
/// name, and nothing runs.
pub struct NoDevice;

impl Dispatcher for NoDevice {
    fn dispatch(&mut self, _: &mut UserVm, _: Dispatch) -> Result<(), String> {
        Ok(())
    }

    /// An empty set: the real form is translated with an empty table.
    fn probe(&mut self, _: &mut UserVm, _: Dispatch) -> Result<Vec<u8>, String> {
        Ok(vec![0; translate::PROBE_BYTES as usize])
    }

    fn wait(&mut self, _: &mut UserVm) -> Result<(), String> {
        Ok(())
    }
}
