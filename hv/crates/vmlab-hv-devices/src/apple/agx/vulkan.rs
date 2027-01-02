//! The host renderer of the M1's GPU (phase asahi GS1, card GZ5 of
//! `hv/docs/plans/phase-asahi/GS1-GPU.md`): GD3, GD4, GD6, GD7 with GH1
//! and GH2. A Vulkan 1.3 device with dynamic rendering on the render node
//! the host pick gave (GF18), or on a software Vulkan for the tests; guest
//! RAM imported as buffer memory, a udmabuf of its memfd where the device
//! opens and the host pointer where it does not (`GZ1-REPORT.md`, GU1 and
//! F3), else the fallback of GD4, a copy of the pages a job names; the
//! address table that the model derives from the UAT of the job's context,
//! a GPU page to a device address (GD4); the render pass of a fragment job
//! with its stored attachments (GD3: one Vulkan render pass, no tiles);
//! and the write-back of each attachment to guest RAM in its guest layout
//! at the end of the job (GD6).
//!
//! The render pass runs a [`Program`]. `Guest`, the default (GZ6), is the
//! job's own background program through the shader translator
//! ([`super::background`]): each attachment is loaded from guest RAM, the
//! translated program is drawn over the whole framebuffer with its uniform
//! words and the textures of the targets it loads, and the end-of-tile
//! program, translated and checked to be the store, is the write-back.
//! Between the background program and the store the render pass records
//! the draws of the vertex job that preceded the fragment job (GZ7c, GD3,
//! [`super::draw`]): a pipeline per pair of translated shaders and fixed
//! state, cached, with the viewport, the scissor, the cull mode and the
//! front face as dynamic state, each shader's uniforms in a buffer of the
//! job, and the address table in the push constants of shaders that read
//! guest memory. GZ9b adds the depth and stencil attachment of the job
//! (cleared to the background's values or loaded from guest memory, stored
//! back when the job stores it), each draw's depth and stencil state as
//! dynamic state, and the input attachments of a fragment shader that reads
//! the tile, by `VK_KHR_dynamic_rendering_local_read`: the draws then run
//! in a second rendering of the colour attachments in
//! `RENDERING_LOCAL_READ_KHR`, after the background program's, and a draw
//! that reads the tile is issued a primitive at a time with a barrier by
//! region between them. The two fixed programs of GZ5 stay for the tests: `Preserve` loads each
//! attachment and stores it back unchanged; `Test` draws the fixed test
//! shader of the proof (P3) over the whole framebuffer: red is the pixel's
//! column, green its row (both modulo 256), blue and alpha are bytes 2 and
//! 3 of a word the shader reads from guest RAM by its GPU address through
//! the address table.
//!
//! A compute job runs its CDM launches at its start (GZ14c, GD9, GD10,
//! [`super::compute`]): each launch is one dispatch of its kernel,
//! translated for its local size, with a pipeline per kernel and local size,
//! cached, and a barrier between dispatches; the stores reach guest RAM
//! through the import, or are written back from the copies of GD4's
//! fallback (`vulkan_kernels.rs`).
//!
//! The Vulkan objects are caches (GD7): the device, the import and the
//! pipelines live as long as the renderer. What a job is done with waits for
//! a later one within a limit ([`super::spares`]). Nothing of them is in a
//! snapshot.
//!
//! Sources: the Vulkan 1.3 specification; `GZ1-REPORT.md` and its probe
//! `measure/gz1/gz1probe.c` (ours) for the import; the Linux UAPI
//! `linux/udmabuf.h` (`UDMABUF_CREATE`, `F_SEAL_SHRINK`).

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{CStr, c_void};
use std::ops::Range;
use std::os::fd::{AsRawFd, FromRawFd, IntoRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use ash::vk;
use vm_memory::{
    FileOffset, GuestAddress, GuestMemoryBackend, GuestMemoryRegion, MemoryRegionAddress,
};
use vmlab_hv_agx::translate::general::forms;
use vmlab_hv_agx::translate::{
    self, Class, GENERAL_PUSH_BYTES, PROBE_BYTES, PROBE_MISSES, PUSH_DRAW_BUDGET, PUSH_DRAW_STATUS,
    PUSH_LOOKUP, PUSH_PLANES, PUSH_PROBE, PUSH_VIEWPORT,
};
use vmlab_hv_agx::translate::{LineParts, LineStage, PlaneStage, RectStage};
use vmlab_hv_proto::host::GpuRamFacts;
use vmlab_hv_proto::udmabuf::{self, Udmabuf};

use super::background::{self, Background};
use super::builds::Builds;
use super::compute;
use super::costs::{Costs, Part};
use super::draw::{self, Plan, Shader, Topology, ZsPlan};
use super::general::Stages;
use super::kept::{self, Kept, KeptTargets, PageLog, Reader};
use super::parts::{Held, Parts};
use super::queue::{Built, JOB_DEADLINE_NS, Job, RenderError, Renderer, Stop, pipe};
use super::sampling::{self, HostBorder, HostImage};
use super::shader_cache::{self, ShaderCache};
use super::shader_list::Slots;
use super::spares::{self, Spares};
use super::sparse;
use super::target::{self, Format, Target, Tilebuffer};
use super::texcache::{self, DeviceImage, DeviceImages, Found, TextureCache};
use super::texture::TEXTURE_SIZE;
use super::uat::{self, UserVm};
use super::zs::{self, Compare, DepthFormat, StencilFace, StencilOp};
use crate::{GuestMemory, PageWatch};

/// Which Vulkan device the renderer opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    /// The physical device of this render node (`VK_EXT_physical_device_drm`).
    Render(PathBuf),
    /// The first device of type CPU: the software Vulkan of the tests.
    Software,
}

/// The Vulkan drivers of a test process (#2322). Each render test opens
/// its own renderer, and more than a hundred of them run in parallel. An
/// instance destroyed while it is the last one lets the loader `dlclose`
/// the drivers, and the NVIDIA driver can be torn down under its own
/// worker thread, which crashes the test binary. So the first open makes
/// one instance that is never destroyed, which keeps every driver loaded,
/// and a node whose device was refused is refused again from the cache,
/// with no new instance: a host with no software device skips each test
/// without loading a driver.
#[cfg(test)]
mod test_drivers {
    use std::sync::{Mutex, OnceLock};

    use ash::vk;

    use super::{Node, VkResult};

    /// The instance that keeps the drivers loaded, if the loader made one.
    struct Pin {
        _entry: ash::Entry,
        _instance: ash::Instance,
    }

    static PIN: OnceLock<Option<Pin>> = OnceLock::new();
    static REFUSED: Mutex<Vec<(Node, String)>> = Mutex::new(Vec::new());

    /// Keep the drivers loaded; the cached refusal of `node`, if any.
    pub(super) fn pin(node: &Node) -> VkResult<()> {
        PIN.get_or_init(|| {
            // SAFETY: the loader is called with structures ash builds; the
            // instance is never destroyed, on purpose.
            unsafe {
                let entry = ash::Entry::load().ok()?;
                let instance = entry
                    .create_instance(&vk::InstanceCreateInfo::default(), None)
                    .ok()?;
                // The drivers start what they start on enumeration, under
                // this instance and not under a test's.
                let _ = instance.enumerate_physical_devices();
                Some(Pin {
                    _entry: entry,
                    _instance: instance,
                })
            }
        });
        let refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
        match refused.iter().find(|(n, _)| n == node) {
            Some((_, why)) => Err(why.clone()),
            None => Ok(()),
        }
    }

    /// Remember that no device of `node` is fit, for the tests after.
    pub(super) fn refused(node: &Node, why: &str) {
        let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
        if !refused.iter().any(|(n, _)| n == node) {
            refused.push((node.clone(), why.to_string()));
        }
    }
}

/// How guest RAM reaches the device. `Auto` is the order of GZ1; the
/// others are for the tests, which prove each way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportMode {
    /// A udmabuf of the memfd, else the host pointer, else copies.
    Auto,
    /// The host pointer, else copies.
    HostPointer,
    /// No import: the fallback of GD4.
    Copy,
}

/// How one region of guest RAM reached the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Imported {
    Udmabuf,
    HostPointer,
    /// Not imported: the pages a job names are copied.
    Copy,
}

/// The program of the render pass.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Program {
    /// The job's background program, translated (GZ6).
    Guest,
    /// Load each attachment, draw nothing, store it.
    Preserve,
    /// The test shader, with the GPU address of its word.
    Test { word: u64 },
}

/// The most translated programs whose pipelines the renderer keeps (GR8,
/// GD7): past it the cache is dropped and starts again.
pub const MAX_GUEST_PIPELINES: usize = 64;

/// The largest table the model derives: the pages of a context it maps
/// (GR8), 16 GiB of 16K pages.
pub const MAX_TABLE_PAGES: usize = 1 << 20;
/// The first level of the address table: one entry for each 32 MiB of the
/// 39-bit VA, the span of one last-level table of the UAT.
pub const TABLE_TOP: usize = 1 << (uat::VA_BITS - 25);
/// Entries of a second level: the pages of 32 MiB.
pub const TABLE_SECOND: usize = 2048;
/// The words between the two levels, the first of them the device address of
/// the marks (card #3215, `translate::TABLE_MARKS`).
pub const TABLE_HEAD: usize = translate::TABLE_HEAD as usize;

/// The address table of GD4 as words: [`TABLE_TOP`] entries, each 0 or
/// the device address of a second level of [`TABLE_SECOND`] entries, each
/// 0 or the device address of a page. `base` is where the table is: the
/// second levels follow the first, and the [`TABLE_HEAD`] words behind it, in
/// the order of their chunks. `marks` is where the shaders mark the pages that
/// they store into, 0 for a job whose shaders store nothing by address.
pub fn address_table(
    pages: &[(u64, u64)],
    base: u64,
    marks: u64,
    mut device: impl FnMut(u64, u64) -> Option<u64>,
) -> Vec<u64> {
    let mut table = vec![0u64; TABLE_TOP + TABLE_HEAD];
    table[translate::TABLE_MARKS as usize] = marks;
    let mut chunks: HashMap<usize, usize> = HashMap::new();
    for &(va, pa) in pages {
        let Some(address) = device(va, pa) else {
            continue;
        };
        let chunk = (va >> 25) as usize;
        let at = *chunks.entry(chunk).or_insert_with(|| {
            let at = table.len();
            table.resize(at + TABLE_SECOND, 0);
            table[chunk] = base + 8 * at as u64;
            at
        });
        table[at + ((va >> 14) as usize & (TABLE_SECOND - 1))] = address;
    }
    table
}

/// The guest physical address of each page that `marks`, the words behind
/// [`translate::TABLE_MARKS`], say a shader stored into, with the `table` at
/// `base` that the shaders had and the `pages` it was made of, in the order of
/// their addresses in the context.
pub fn marked_pages(table: &[u64], base: u64, pages: &[(u64, u64)], marks: &[u32]) -> Vec<u64> {
    let marked: Vec<usize> = marks
        .iter()
        .enumerate()
        .flat_map(|(word, bits)| {
            let set = (0..32).filter(move |bit| bits >> bit & 1 != 0);
            set.map(move |bit| 32 * word + bit)
        })
        .collect();
    if marked.is_empty() {
        return Vec::new();
    }
    let first = base + 8 * (TABLE_TOP + TABLE_HEAD) as u64;
    let mut chunks = vec![None; marks.len() * 32 / TABLE_SECOND];
    for (chunk, second) in table[..TABLE_TOP].iter().enumerate() {
        if *second != 0 {
            chunks[((second - first) / 8) as usize / TABLE_SECOND] = Some(chunk);
        }
    }
    marked
        .into_iter()
        .filter_map(|entry| {
            let chunk = chunks[entry / TABLE_SECOND]? as u64;
            let va = (chunk << 25) + ((entry % TABLE_SECOND) as u64 * uat::PAGE);
            let at = pages.binary_search_by_key(&va, |(va, _)| *va).ok()?;
            Some(pages[at].1)
        })
        .collect()
}

/// What the address table gives for `va`, as the test shader looks it up:
/// for the tests of the table without a device.
pub fn look_up(table: &[u64], base: u64, va: u64) -> Option<u64> {
    let second = table[(va >> 25) as usize];
    if second == 0 {
        return None;
    }
    let index = ((second - base) / 8) as usize + ((va >> 14) as usize & (TABLE_SECOND - 1));
    let page = table[index];
    (page != 0).then_some(page + (va & (uat::PAGE - 1)))
}

/// The render targets a fragment job stores: the PBE of each `Texture`
/// word of its end-of-tile program's USC words (GD6) that the program
/// stores a tile into. Mesa binds exactly the descriptors its program
/// stores. Apple's driver of 13.5 binds its whole table of descriptors
/// with one word, more than there are render targets, and stores into
/// some of them (card #2867, GPU YC5, stop G13): a descriptor the program
/// does not store into is no render target, and is not read. Where the
/// program's stores cannot be read, every descriptor the words bind is a
/// target, as before; the tilebuffer then says why.
///
/// G2052 (card #3484, mark TR): a descriptor of zeros stores nothing
/// ([`background::is_null_target`]), so it is no target.
///
/// G445 (card #3028, mark TR): in a pass of several samples an image of one
/// sample takes their mean, and slots 8 to 15 name such images
/// ([`target::target_of_slot`]).
pub fn targets(job: &Job, users: &mut UserVm) -> Result<Vec<Target>, String> {
    let Some(fragment) = job.fragment else {
        return Ok(Vec::new());
    };
    let slot = job.vm_slot;
    let words_va = target::usc_words(fragment.usc_base, fragment.eot_usc);
    // Read the words to the end of their page first: the next page need
    // not be mapped.
    let in_page = (uat::PAGE - (words_va & (uat::PAGE - 1))) as usize;
    let mut words = vec![0u8; in_page.min(target::MAX_USC)];
    users
        .read(slot, words_va, &mut words)
        .map_err(|f| format!("the end-of-tile program's USC words at {words_va:#x}: {f}"))?;
    let list = match target::texture_words(&words) {
        Err(_) if words.len() < target::MAX_USC => {
            words = vec![0u8; target::MAX_USC];
            users.read(slot, words_va, &mut words).map_err(|f| {
                format!("the end-of-tile program's USC words at {words_va:#x}: {f}")
            })?;
            target::texture_words(&words)?
        }
        other => other?,
    };
    let stored = stored_slots(users, slot, fragment.usc_base, &words);
    let mut out = Vec::new();
    for word in list {
        let bound = word.start..word.start + word.count;
        if let Err(why) = &stored
            && bound.end > target::MAX_TARGETS
        {
            return Err(format!(
                "a Texture word of render targets {} to {}, and {why}",
                bound.start, bound.end
            ));
        }
        for n in 0..word.count {
            let index = word.start + n;
            if stored.as_ref().is_ok_and(|s| !s.contains(&index)) {
                continue;
            }
            let rt = target::target_of_slot(index, fragment.samples).ok_or_else(|| {
                format!(
                    "the end-of-tile program stores into texture slot {index}, past the {} render targets",
                    target::MAX_TARGETS
                )
            })?;
            let at = word.buffer + u64::from(n) * target::PBE_SIZE;
            let mut pbe = [0u8; target::PBE_SIZE as usize];
            users
                .read(slot, at, &mut pbe)
                .map_err(|f| format!("the PBE at {at:#x}: {f}"))?;
            if background::is_null_target(users, slot, &pbe) {
                continue;
            }
            let mut t = target::decode_pbe(rt, &pbe)?;
            if rt != index || fragment.samples > 1 && t.view.samples == 1 {
                t = t.resolving(fragment.samples)?;
            }
            host_format(t.format).ok_or_else(|| {
                format!(
                    "render target {}: {:?}, which the renderer gives no host colour attachment",
                    t.index, t.format
                )
            })?;
            out.push(t);
        }
    }
    target::job_bytes(&out)?;
    Ok(out)
}

/// The texture slots the end-of-tile program of USC words `words` stores
/// a tile into, or why its program or its stores cannot be read.
fn stored_slots(
    users: &mut UserVm,
    slot: u32,
    base: u64,
    words: &[u8],
) -> Result<Vec<u32>, String> {
    let what = "the end-of-tile program";
    let list = target::usc_list(words).map_err(|why| format!("{what}'s USC words: {why}"))?;
    if !list.loader.is_empty() {
        return Err(format!("{what}'s USC words begin with a loader (G2559)"));
    }
    let program = background::program(users, slot, base, &list, what)?;
    let uniforms = background::uniform_halves(users, slot, &list)?;
    let stores = background::stores(users, slot, &program, &uniforms)
        .map_err(|why| format!("{what}: {why}"))?;
    Ok(stores.iter().map(|s| s.slot).collect())
}

/// A device that opens on a thread of its own (card #2980). A drop waits for
/// the thread, so that no host driver starts while the process ends.
struct Opening(Option<std::thread::JoinHandle<VkResult<Gpu>>>);

impl Opening {
    /// Start `open`. `None`: the host starts no thread now.
    fn start(open: impl FnOnce() -> VkResult<Gpu> + Send + 'static) -> Option<Self> {
        std::thread::Builder::new()
            .name("agx-open".into())
            .spawn(open)
            .ok()
            .map(|thread| Self(Some(thread)))
    }

    /// What it opened, once it is done.
    fn finish(mut self) -> VkResult<Gpu> {
        match self.0.take().map(std::thread::JoinHandle::join) {
            Some(Ok(opened)) => opened,
            _ => Err("the thread that opens it ended".into()),
        }
    }
}

impl Drop for Opening {
    fn drop(&mut self) {
        if let Some(thread) = self.0.take() {
            let _ = thread.join();
        }
    }
}

/// The renderer of GZ5. The device opens on a thread of its own when the
/// guest's driver initializes the firmware ([`Renderer::prepare`]), and else
/// at the first fragment job. An open takes about a second, and the call of
/// the first job is made by a vCPU, which stood still for it with the lock
/// of the GPU's block held (card #2980).
pub struct VulkanRenderer {
    memory: GuestMemory,
    node: Node,
    mode: ImportMode,
    /// The host's udmabuf facts of a test; read at the open without them.
    udmabuf: Option<Udmabuf>,
    program: Program,
    gpu: Option<Gpu>,
    /// The device that opens for the first job.
    opening: Option<Opening>,
    /// The device did not open: every job completes with nothing drawn.
    failed: Option<String>,
    /// The time of the last fragment job by part (GU3).
    timing: Option<Timing>,
    /// The host forms of the textures the draws sample (GZ10b, GZ10d, GD7):
    /// kept while the guest leaves their pages alone.
    cache: TextureCache,
    /// The translated kernels of the compute jobs (GZ19b, GD7).
    kernels: compute::KernelCache,
    /// The host's time of the last compute job by part (card #3001).
    kernel_parts: KernelParts,
    /// The programs and the translations of the fragment jobs' shaders
    /// (card #2998, GD7).
    shaders: ShaderCache,
    /// The probes of the job that runs take every quad (G2680).
    probe_all: bool,
    /// How many jobs ran their probes in a few quads, and how many in every one.
    #[cfg(test)]
    pub(super) probes: (usize, usize),
    /// With a count, a probe of every quad forgets its keys, which it counts here.
    #[cfg(test)]
    pub(super) forgotten: Option<usize>,
    /// The page watch of the machine's guest RAM, set once the bus exists;
    /// with none, every texture is converted at each job.
    watch: Arc<OnceLock<Arc<dyn PageWatch>>>,
    /// Its log, for the texture cache and the kept targets (card #3169).
    log: Option<Arc<PageLog>>,
    /// The start of the job that runs, in host time (GD32).
    job_started: std::time::Instant,
    /// The firmware's word that the job is to end (card #3220).
    stop: Stop,
    /// From how many words of a shader on its pipeline is built beside the jobs
    /// ([`BESIDE_SHADER`]).
    beside: usize,
    /// The folder of the list of pipelines (card #3698), if there is one.
    list: Option<std::path::PathBuf>,
    /// From how many words of a shader on a pipeline is in it.
    list_from: usize,
    /// Whether long programs run in the general shader (card #3736).
    general: super::general::Switch,
    /// How often a job ended because it waits for a pipeline.
    #[cfg(test)]
    pub(super) waited: u32,
}

/// A watch that arms nothing: the cache keeps no image.
struct NoWatch;

impl PageWatch for NoWatch {
    fn arm(&self, _: u64, _: u64) -> bool {
        false
    }

    fn take(&self) -> Vec<u64> {
        Vec::new()
    }
}

/// A texture of a job, ready to upload: the bytes the cache keeps, its host
/// image and the copies of its levels (GZ10d).
pub struct Upload {
    pub host: Arc<[u8]>,
    pub image: HostImage,
    pub copies: Vec<sampling::Copy>,
    /// What the cache keeps it as, with the state that `host` is.
    pub state: Option<(texcache::Key, Found)>,
    /// The texture it was made from and the guest memory it read, for a
    /// draw after one that stores there (G448, [`Plan::refreshes`]). A
    /// texture in sparse mode and a blank image have none.
    pub source: Option<draw::TextureUse>,
    pub spans: Vec<Range<u64>>,
}

/// The textures of a job's draws: each distinct one once, and for each
/// shader of the plan the upload of each texture it samples.
#[derive(Default)]
pub struct Textures {
    pub uploads: Vec<Upload>,
    pub of_shader: Vec<Vec<usize>>,
    /// For each shader the upload of each element of its table of
    /// computed textures (GZ24), or of its blank image.
    pub of_table: Vec<Vec<usize>>,
}

/// The time of one fragment job by part (GU3), in nanoseconds: the walk of
/// the VDM stream and the translation of its programs, the conversion of
/// the textures its draws sample (GZ11), the render pass with the read-back
/// of its attachments, and the write-back of those to guest RAM in their
/// guest layouts. `render_ns` is the sum of the last two. `probe_ns` is
/// the probe of the draws with a texture at a computed offset, their
/// translation again with its table and the conversion of its textures
/// (GZ24); 0 for a job with no such draw.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timing {
    pub draws: usize,
    pub translate_ns: u64,
    pub convert_ns: u64,
    pub render_ns: u64,
    pub write_back_ns: u64,
    pub probe_ns: u64,
    /// GU35 (GZ33w): the probe by part.
    pub probe_parts: ProbeParts,
}

/// GU35 of GS1 (GZ33w): the time of one probe pass by part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProbeParts {
    /// The probe's render outside the three parts below: its staging, its
    /// buffers and its sets.
    pub setup_ns: u64,
    /// The host pipelines of the probe form.
    pub pipeline_ns: u64,
    /// Its submissions, less the pipelines made in them.
    pub run_ns: u64,
    /// The read of its sets.
    pub read_back_ns: u64,
    /// The table and the translation of the real form (`draw::resolve`).
    pub translate_ns: u64,
    /// The host copies of the table's textures.
    pub convert_ns: u64,
}

impl VulkanRenderer {
    pub fn new(memory: GuestMemory, node: Node) -> Self {
        Self {
            memory,
            node,
            mode: ImportMode::Auto,
            udmabuf: None,
            program: Program::Guest,
            gpu: None,
            opening: None,
            failed: None,
            timing: None,
            cache: TextureCache::default(),
            kernels: compute::KernelCache::default(),
            kernel_parts: KernelParts::default(),
            shaders: ShaderCache::default(),
            probe_all: false,
            #[cfg(test)]
            probes: (0, 0),
            #[cfg(test)]
            forgotten: None,
            watch: Arc::new(OnceLock::new()),
            log: None,
            job_started: std::time::Instant::now(),
            stop: Stop::default(),
            beside: BESIDE_SHADER,
            list: None,
            list_from: fill::FROM_WORDS,
            general: super::general::Switch::default(),
            #[cfg(test)]
            waited: 0,
        }
    }

    /// Keep the list of pipelines in the folder `dir`, and fill the cache of the
    /// host's driver from it when the device opens (card #3698).
    pub fn with_list(mut self, dir: Option<std::path::PathBuf>) -> Self {
        self.list = dir;
        self
    }

    /// Have every pipeline in the list, for a test.
    #[cfg(test)]
    pub(super) fn lists_all(mut self) -> Self {
        self.list_from = 0;
        self.shaders.ahead = Arc::new(shader_cache::Ahead::of_words(0));
        self
    }

    /// Wait until the cache is filled from the list, for a test: how many of its
    /// pipelines were built.
    #[cfg(test)]
    pub(super) fn wait_for_fill(&self) -> usize {
        self.gpu.as_ref().unwrap().fill.as_ref().unwrap().wait()
    }

    /// Build the pipeline of each shader of `words` or more beside the jobs
    /// ([`BESIDE_SHADER`]), for a test.
    #[cfg(test)]
    pub(super) fn builds_beside_from(mut self, words: usize) -> Self {
        self.beside = words;
        self
    }

    /// Compile each fragment shader of `words` or more alone (G2711), for a
    /// test; the renderer has its device.
    #[cfg(test)]
    pub(super) fn parts_from(&mut self, words: usize) {
        self.gpu.as_mut().unwrap().part_from = words;
    }

    /// How many pipelines of draws there are, and how many fragment shaders
    /// they share.
    #[cfg(test)]
    pub(super) fn shared_parts(&self) -> (usize, usize) {
        let gpu = self.gpu.as_ref().unwrap();
        (gpu.draws.len(), gpu.parts.len())
    }

    /// The slot the machine puts its page watch in once its bus exists
    /// (GZ10d): the texture cache keeps images from then on.
    pub fn watch_slot(&self) -> Arc<OnceLock<Arc<dyn PageWatch>>> {
        self.watch.clone()
    }

    /// The log of the page watch, that of [`NoWatch`] before there is one.
    fn page_log(&mut self) -> Arc<PageLog> {
        if self.log.is_none() {
            let watch = self.watch.get().cloned();
            self.log = watch.map(|watch| Arc::new(PageLog::new(watch)));
        }
        let none = || Arc::new(PageLog::new(Arc::new(NoWatch)));
        self.log.clone().unwrap_or_else(none)
    }

    /// What the kept render targets did, once the device is open (card
    /// #3169).
    pub fn target_counts(&self) -> Option<kept::Counts> {
        self.gpu.as_ref().map(|gpu| gpu.kept_targets.counts)
    }

    /// What the textures of the draws took of the images kept on the host
    /// GPU, once the device is open (card #3169).
    pub fn texture_image_counts(&self) -> Option<texcache::DeviceCounts> {
        self.gpu.as_ref().map(|gpu| gpu.kept_textures.counts)
    }

    /// A shader stored to guest memory by address (GD14, GZ26b4), behind the
    /// page watch: into `pages`, or into unknown ones after a job that failed.
    /// Another address space can map the same pages. They go to the renderer's
    /// own log: a device has it from its first render on, and the textures
    /// outlive a device that the host lost.
    fn stored_by_address(&mut self, pages: Option<Vec<u64>>) {
        if let Some(pages) = pages {
            self.page_log().stored(&pages);
            return;
        }
        self.cache.suspect();
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.kept_targets.suspect();
        }
    }

    /// The device goes, as after a job that lost it: the next job opens
    /// another.
    #[cfg(test)]
    pub(super) fn lose_device(&mut self) {
        self.gpu = None;
    }

    /// The pages that `job` stored into by address when its launches' table is
    /// freed behind them, as before a launch that takes the job's images
    /// again (card #3215).
    #[cfg(test)]
    pub(super) fn stored_before_a_new_table(&mut self, job: &Job, users: &mut UserVm) -> Vec<u64> {
        let gpu = self.gpu.as_mut().expect("the device is open");
        let mut device = kernels::Dispatches::new(gpu, job.vm_slot);
        compute::run(job, users, &mut device, &mut self.kernels).unwrap();
        compute::Dispatcher::forget_images(&mut device);
        let pages = device.stored();
        device.release();
        pages
    }

    /// Whether a device opens on a thread of its own, for a test.
    #[cfg(test)]
    pub fn is_opening(&self) -> bool {
        self.opening.is_some()
    }

    /// What the cache of translated kernels did (GZ19b).
    pub fn kernel_counts(&self) -> compute::KernelCounts {
        self.kernels.counts()
    }

    /// What the cache of the fragment jobs' shaders did (card #2998).
    pub fn shader_counts(&self) -> shader_cache::Counts {
        self.shaders.counts()
    }

    /// What the texture cache did, for the tests and the log.
    pub fn texture_counts(&self) -> texcache::Counts {
        self.cache.counts()
    }

    /// GZ33i (C10 of GZ33d): whether the renderer is on the software
    /// Vulkan, whose sampled textures of 8-bit unorm channels are host
    /// images of 16-bit channels ([`sampling::widened_unorm8`]).
    fn widens_unorm8(&self) -> bool {
        matches!(self.node, Node::Software)
    }

    /// The time of the last fragment job by part (GU3).
    pub fn timing(&self) -> Option<Timing> {
        self.timing
    }

    /// Another way to import guest RAM, for a test.
    pub fn with_import(mut self, mode: ImportMode) -> Self {
        self.mode = mode;
        self
    }

    /// The host's udmabuf facts in place of those it reads, for a test.
    #[cfg(test)]
    pub(super) fn with_udmabuf(mut self, facts: Udmabuf) -> Self {
        self.udmabuf = Some(facts);
        self
    }

    fn udmabuf(&self) -> Udmabuf {
        self.udmabuf.clone().unwrap_or_else(Udmabuf::read)
    }

    /// Refuse a host GPU that reaches guest RAM by copies alone (card #3272),
    /// by the import of the open device: macOS names more pages in a job than the
    /// fallback of GD4 copies, so its login window never comes. The refusal
    /// is one line, which a start quotes from the log.
    pub fn require_imported_ram(&mut self) -> Result<(), String> {
        let host = self.udmabuf();
        let largest = self.memory.iter().map(|region| region.len()).max();
        let gpu = self.open()?;
        if !gpu.imported.contains(&Imported::Copy) {
            return Ok(());
        }
        let fixes = udmabuf::fixes(&host.problems(largest.unwrap_or(0)));
        Err(format!(
            "{} cannot import the machine's RAM: {}. {}",
            gpu.name,
            gpu.import_failures.join("; "),
            fixes.join("; ")
        ))
    }

    /// Whether the open device converts halves itself (G2271), for a test.
    #[cfg(test)]
    pub(super) fn converts_halves(&self) -> bool {
        self.shaders.native_halves
    }

    /// One of the fixed programs, for a test.
    pub fn with_program(mut self, program: Program) -> Self {
        self.program = program;
        self
    }

    /// How many translated programs have their pipelines cached, once the
    /// device is open.
    pub fn cached_programs(&self) -> Option<usize> {
        self.gpu.as_ref().map(|gpu| gpu.guest.len())
    }

    /// The host's time of the last compute job by part (card #3001).
    pub fn kernel_parts(&self) -> KernelParts {
        self.kernel_parts
    }

    /// The host's nanoseconds of the submission that the open made, and of
    /// one more that has nothing in it either (card #3001).
    #[cfg(test)]
    pub(super) fn empty_submissions(&self) -> Option<(u64, u64)> {
        let gpu = self.gpu.as_ref()?;
        // SAFETY: no command is pending: each job waits for its own.
        let again = unsafe { gpu.empty_submission() }.unwrap();
        Some((gpu.first_submission_ns, again))
    }

    /// How many storage images of compute jobs are kept, once the device is
    /// open (card #3001).
    pub fn kept_images(&self) -> Option<usize> {
        self.gpu.as_ref().map(|gpu| gpu.kept_images.len())
    }

    /// Keep at most `limit` bytes of storage images; the bytes that the kept
    /// ones take now.
    #[cfg(test)]
    pub(super) fn limit_kept_images(&mut self, limit: usize) -> Option<usize> {
        let gpu = self.gpu.as_mut()?;
        gpu.kept_images.limit = limit;
        Some(gpu.kept_images.bytes())
    }

    /// Targets from `bytes` on stay on the device, once it is open.
    #[cfg(test)]
    pub(super) fn stays_from(&mut self, bytes: usize) {
        self.gpu.as_mut().expect("the device is open").stays_from = bytes;
    }

    /// Record the rows that kernels write for images from `bytes` on, `None`
    /// for no image, which copies all of each back (card #3010).
    #[cfg(test)]
    pub(super) fn record_from(&mut self, bytes: Option<usize>) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.kept_images.record_from = bytes.unwrap_or(usize::MAX);
        }
    }

    /// What the last pass took (card #3729).
    #[cfg(test)]
    pub(super) fn costs(&self) -> &Costs {
        &self.gpu.as_ref().expect("the device is open").costs
    }

    /// The buffers that wait for a job, and how many were taken so far.
    #[cfg(test)]
    pub(super) fn spare_buffers(&self) -> (usize, u64) {
        let gpu = self.gpu.as_ref().expect("the device is open");
        let spares = gpu.spare_buffers.borrow();
        (spares.entries().count(), spares.taken)
    }

    /// The buffers that wait after the host refused the positions of a capture
    /// whose draws count their steps.
    #[cfg(test)]
    pub(super) fn waiting_after_a_refused_capture(&mut self) -> usize {
        let gpu = self.gpu.as_mut().expect("the device is open");
        // SAFETY: no command uses a buffer that waits, and the refused call
        // leaves no buffer with this function.
        unsafe {
            gpu.drop_spares();
            assert!(gpu.captured_buffers(true, 1 << 60).is_err());
        }
        self.spare_buffers().0
    }

    /// Fill each buffer that waits for a job with `byte`.
    #[cfg(test)]
    pub(super) fn fill_spare_buffers(&mut self, byte: u8) {
        let gpu = self.gpu.as_mut().expect("the device is open");
        for (_, buffer, _) in gpu.spare_buffers.get_mut().entries() {
            // SAFETY: the mapping holds as many bytes, and no command uses a
            // buffer that waits.
            unsafe { std::ptr::write_bytes(buffer.map, byte, buffer.bytes as usize) };
        }
    }

    /// The bytes of a buffer as a job of `size` bytes takes it, which is given
    /// back.
    #[cfg(test)]
    pub(super) fn taken_buffer(&mut self, size: u64, reads: Reads) -> Vec<u8> {
        let gpu = self.gpu.as_mut().expect("the device is open");
        // SAFETY: the mapping holds the bytes, and no command uses them.
        unsafe {
            let buffer = gpu.mapped_buffer(size, reads).unwrap();
            let bytes = std::slice::from_raw_parts(buffer.map, buffer.bytes as usize).to_vec();
            gpu.free(&buffer);
            bytes
        }
    }

    /// What `run` gives while the buffers that wait are held back, so that no
    /// job of it takes one of them.
    #[cfg(test)]
    pub(super) fn without_spare_buffers<R>(&mut self, run: impl FnOnce(&mut Self) -> R) -> R {
        let none = || Spares::new(spares::MAX_SPARE_BUFFER_BYTES, spares::MAX_SPARES);
        let held = |renderer: &mut Self, spares| {
            let gpu = renderer.gpu.as_mut().expect("the device is open");
            gpu.spare_buffers.replace(spares)
        };
        let waiting = held(self, none());
        let result = run(self);
        let mut made = held(self, waiting);
        let gpu = self.gpu.as_ref().expect("the device is open");
        for buffer in made.clear() {
            // SAFETY: no command uses a buffer that waits.
            unsafe { gpu.destroy_buffer(&buffer) };
        }
        result
    }

    /// The images that wait for a job, and how many were taken so far.
    #[cfg(test)]
    pub(super) fn spare_images(&self) -> (usize, u64) {
        let gpu = self.gpu.as_ref().expect("the device is open");
        let spares = gpu.spare_images.borrow();
        (spares.entries().count(), spares.taken)
    }

    /// The address tables that wait for a job, and how many were taken so far.
    #[cfg(test)]
    pub(super) fn kept_tables(&self) -> (usize, u64) {
        let gpu = self.gpu.as_ref().expect("the device is open");
        (gpu.kept_tables.entries().count(), gpu.kept_tables.taken)
    }

    /// Clear each image that waits for a job to a colour, a depth and a
    /// stencil that no test draws.
    #[cfg(test)]
    pub(super) fn fill_spare_images(&mut self) {
        let gpu = self.gpu.as_mut().expect("the device is open");
        // SAFETY: no command uses an image that waits.
        unsafe { gpu.fill_spare_images() }.unwrap();
    }

    /// The time to build a kernel of `spirv` on the open device.
    #[cfg(test)]
    pub(super) fn time_of_build(&self, spirv: &[u32]) -> std::time::Duration {
        self.gpu.as_ref().unwrap().time_of_build(spirv).unwrap()
    }

    /// Refuse the next `count` new images of kernels as a host with no memory
    /// for them does; how many of those asked for before were not refused yet.
    #[cfg(test)]
    pub(super) fn refuse_images(&mut self, count: usize) -> usize {
        self.gpu.as_mut().map_or(0, |gpu| {
            std::mem::replace(gpu.kept_images.refuse.get_mut(), count)
        })
    }

    /// How many kernel pipelines are cached, once the device is open.
    pub fn cached_kernels(&self) -> Option<usize> {
        self.gpu.as_ref().map(|gpu| gpu.kernels.len())
    }

    /// Each build of a kernel beside the launches takes `longer` from now on.
    #[cfg(test)]
    pub(super) fn slow_kernels(&mut self, longer: std::time::Duration) {
        self.gpu.as_mut().unwrap().kernel_builds.longer = longer;
    }

    /// How many submissions copied the marks of their stores for the CPU.
    #[cfg(test)]
    pub(super) fn copied_marks(&self) -> usize {
        self.gpu.as_ref().map_or(0, |gpu| gpu.copied_marks.get())
    }

    /// How many command buffers the compute jobs made.
    #[cfg(test)]
    pub(super) fn kernel_commands(&self) -> Option<usize> {
        self.gpu.as_ref().map(|gpu| gpu.kernel_commands)
    }

    /// How many descriptor pools the compute jobs made.
    #[cfg(test)]
    pub(super) fn set_pools(&self) -> Option<usize> {
        self.gpu.as_ref().map(|gpu| gpu.set_pools)
    }

    /// How many save areas the jobs took, and whether each was zeros again at
    /// its job's end.
    #[cfg(test)]
    pub(super) fn save_areas(&self) -> Option<(usize, bool)> {
        self.gpu.as_ref().map(|gpu| gpu.save_areas)
    }

    /// The most kernels that were not built when a launch had its own.
    #[cfg(test)]
    pub(super) fn kernels_left(&self) -> usize {
        self.gpu.as_ref().map_or(0, |gpu| gpu.kernel_builds.left)
    }

    /// How many draw pipelines are cached, once the device is open.
    pub fn cached_draws(&self) -> Option<usize> {
        self.gpu.as_ref().map(|gpu| gpu.draws.len())
    }

    /// The host's largest point (`pointSizeRange`), once the device is
    /// open: for a test of the refusal of N3 of GZ33o.
    #[cfg(test)]
    pub fn largest_point(&self) -> Option<f32> {
        self.gpu.as_ref().map(|gpu| gpu.features.point_size_max)
    }

    /// Set the budget of a render's steps (#1889), once the device is
    /// open: for a test of the refusal.
    #[cfg(test)]
    pub fn set_render_steps(&mut self, steps: u64) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.render_steps = steps;
        }
    }

    /// Set the steps one thread of a draw may take (GD28 of GZ31y), once the
    /// device is open: for a test of the refusal of one thread.
    #[cfg(test)]
    pub fn set_draw_thread_steps(&mut self, steps: u64) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.draw_thread_steps = steps;
        }
    }

    /// Set the budget of a kernel thread's steps and the most it grows to
    /// (#1912), once the device is open: for a test of a loop that goes on
    /// in the next submission.
    #[cfg(test)]
    pub fn set_step_budget(&mut self, steps: u64) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.step_budget = steps;
            gpu.step_most = steps;
        }
    }

    /// Pin the deadline of a job (GD32) at `ns` of host time, once the
    /// device is open: for a test of a job stopped by it, at 0 after its
    /// first submission whatever the host's speed.
    #[cfg(test)]
    pub fn set_job_deadline(&mut self, ns: u64) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.job_deadline_ns = ns;
        }
    }

    /// Wait no longer than `ns` for a submission of the open device: for a test
    /// of a device that does not answer (G2511).
    #[cfg(test)]
    pub fn set_wait(&mut self, ns: u64) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.wait_ns = ns;
        }
    }

    /// The submissions of the open device end as those that a host's driver
    /// stopped: their fence is signalled, and their last timestamp is missing
    /// (G2511).
    #[cfg(test)]
    pub fn end_without_results(&mut self) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.without_results = true;
        }
    }

    /// GZ31o: give every launch a save area (#1912), once the device is
    /// open, so that each is submitted as it is recorded, as a launch whose
    /// threads save themselves is.
    #[cfg(test)]
    pub fn set_save_always(&mut self) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.save_always = true;
        }
    }

    /// GZ32i: the time of the last render's submission, on the host and
    /// on the device, once the device is open and a render has run.
    #[cfg(test)]
    pub fn last_render_time(&self) -> Option<super::cdm::SubmissionTime> {
        self.gpu.as_ref().and_then(|gpu| gpu.last_render)
    }

    /// GZ32l: run every render with draws in parts of at most `pixels`
    /// pixels each, once the device is open, whatever its steps: for a
    /// test that compares a render in parts with the whole render (GU26).
    #[cfg(test)]
    pub fn set_render_part_pixels(&mut self, pixels: Option<u64>) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.forced_part_pixels = pixels;
        }
    }

    /// GZ32l: the parts the last render ran in, `None` when it ran whole.
    #[cfg(test)]
    pub fn last_render_parts(&self) -> Option<u32> {
        self.gpu.as_ref().and_then(|gpu| gpu.last_parts)
    }

    /// GZ32l: how many times the last job's render ran its draws: 1, 2
    /// for a render that ran whole and then again in parts (GD30), and one
    /// more for each start in parts after a refused part (GD33 of GS1), at
    /// most `1 + cdm::MAX_RENDER_STARTS`.
    #[cfg(test)]
    pub fn last_render_runs(&self) -> Option<u32> {
        self.gpu.as_ref().map(|gpu| gpu.last_runs)
    }

    /// G2120: the submissions of the last start of the last job's render, less
    /// its last one, and whether the device checks parts in one submission.
    #[cfg(test)]
    pub fn last_render_submissions(&self) -> Option<(u32, bool)> {
        self.gpu
            .as_ref()
            .map(|gpu| (gpu.last_submissions, gpu.conditional.is_some()))
    }

    /// G2654: measure each render of more than `few` triangles, once the
    /// device is open.
    #[cfg(test)]
    pub fn set_few_triangles(&mut self, few: u32) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.few_triangles = few;
            gpu.last_groups = None;
        }
    }

    /// G2654: the groups of the last measured render, and its triangles.
    /// `None` inside for none, and outside where the device captures nothing.
    #[cfg(test)]
    pub fn last_groups(&self) -> Option<Option<(usize, usize)>> {
        let gpu = self.gpu.as_ref().filter(|gpu| gpu.features.capture)?;
        Some(gpu.last_groups)
    }

    /// Card #3574: give each part of a render a submission of its own, as on a
    /// device without `VK_EXT_conditional_rendering`, once the device is open.
    #[cfg(test)]
    pub fn set_parts_alone(&mut self, alone: bool) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.parts_alone = alone;
        }
    }

    /// Pin the budget of a render's steps (GZ32a) at `steps`, once the
    /// device is open, as `VMLAB_HV_AGX_RENDER_STEPS` does: no render sizes
    /// it, for a test whose parts must not depend on the host's speed.
    #[cfg(test)]
    pub fn pin_render_steps(&mut self, steps: u64) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.render_steps = steps;
            gpu.render_pinned = true;
        }
    }

    /// The submissions in which a kernel's saved thread went on (#1912),
    /// once the device is open.
    #[cfg(test)]
    pub fn resumed_submissions(&self) -> Option<u64> {
        self.gpu.as_ref().map(|gpu| gpu.resumes)
    }

    /// The view of a kernel's texture `t` in context `slot`, made, submitted
    /// and freed, once the device is open: for a test of what a kernel's
    /// texture needs (GZ32c, V12).
    #[cfg(test)]
    pub fn kernel_texture(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        t: &super::draw::TextureUse,
    ) -> Result<(), String> {
        self.open()?;
        let gpu = self.gpu.as_mut().expect("open");
        kernels::Dispatches::texture_alone(gpu, users, slot, t)
    }

    /// Take the general shader for each program of `from` instructions or more.
    #[cfg(test)]
    pub(super) fn general_from(&mut self, from: usize) {
        self.general = super::general::Switch(Some(from));
    }

    /// Wait until the general shader of the open device is compiled; false when it
    /// has none.
    #[cfg(test)]
    pub(super) fn general_compiled(&mut self) -> bool {
        let done = |gpu: &mut Gpu| gpu.compiling.as_mut().map(compiling::Compiling::wait);
        self.gpu.as_mut().and_then(done).is_some()
            && (self.shaders.general.as_ref()).is_some_and(|set| set.all_ready())
    }

    /// Open the device now; the error says why it does not.
    pub fn open(&mut self) -> Result<&Gpu, String> {
        if let Some(why) = &self.failed {
            return Err(why.clone());
        }
        if self.gpu.is_none() {
            let opened = match self.opening.take() {
                Some(opening) => opening.finish(),
                None => Gpu::open(&self.node, &self.memory, self.mode, &self.udmabuf()),
            };
            match opened {
                Ok(mut gpu) => {
                    gpu.job_started = self.job_started;
                    gpu.stop = self.stop.clone();
                    log::info!("apple/agx: the renderer is on {}", gpu.describe());
                    log::debug!(
                        "apple/agx: the first submission took {} us, at the open",
                        gpu.first_submission_ns / 1000
                    );
                    self.shaders.native_halves = gpu.features.native_halves;
                    self.shaders.native_half_fma = gpu.features.native_half_fma;
                    self.shaders.quads = gpu.features.quad_swaps;
                    if let Some(dir) = &self.list {
                        gpu.fill_from(dir, self.list_from, self.shaders.ahead.clone());
                    }
                    self.shaders.general = self.general.make().map(Arc::new);
                    if let Some(set) = &self.shaders.general
                        && let Err(lacks) = gpu.compile_general(set)
                    {
                        log::warn!("apple/agx: the general shader is off: the device has {lacks}");
                        self.shaders.general = None;
                    }
                    self.gpu = Some(gpu);
                }
                Err(why) => {
                    let why = format!("the Vulkan device does not open: {why}");
                    log::warn!("apple/agx: {why}; jobs complete with nothing drawn");
                    self.failed = Some(why.clone());
                    return Err(why);
                }
            }
        }
        Ok(self.gpu.as_ref().unwrap())
    }

    /// Load `targets` of context `slot` from guest RAM and store them again,
    /// a render pass with no program (card #2989): the time of the whole
    /// render and of its write-back, for the test and the measurement of
    /// the write-back.
    #[cfg(test)]
    pub(super) fn preserve(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        targets: &[Target],
    ) -> Result<(std::time::Duration, std::time::Duration), String> {
        self.render_with(users, slot, targets, Program::Preserve)
    }

    /// [`VulkanRenderer::preserve`] with `program` in place of none.
    #[cfg(test)]
    pub(super) fn render_with(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        targets: &[Target],
        program: Program,
    ) -> Result<(std::time::Duration, std::time::Duration), String> {
        self.open()?;
        let log = self.page_log();
        let gpu = self.gpu.as_mut().expect("open");
        gpu.log = log;
        let extent = targets.iter().fold((u32::MAX, u32::MAX), |(w, h), t| {
            (w.min(t.width), h.min(t.height))
        });
        let samples = target::job_samples(targets)?;
        let started = std::time::Instant::now();
        gpu.render(
            users,
            slot,
            targets,
            extent,
            samples,
            1,
            program,
            None,
            None,
            &Textures::default(),
            Pass::Real(None),
        )?;
        Ok((
            started.elapsed(),
            std::time::Duration::from_nanos(gpu.write_back_ns),
        ))
    }

    /// Take the open device as a card with a memory of its own, or as one
    /// without, for a test of G2676.
    #[cfg(test)]
    pub(super) fn own_memory(&mut self, own: bool) {
        self.gpu.as_mut().unwrap().features.own_memory = own;
    }

    /// Whose memory the word of the last draws' barriers was in (G3021).
    #[cfg(test)]
    pub(super) fn barrier_word(&self) -> Option<Reads> {
        self.gpu.as_ref().unwrap().barrier_word
    }

    /// The sets of probes that the device copied for the CPU so far.
    #[cfg(test)]
    pub(super) fn copied_sets(&self) -> usize {
        self.gpu.as_ref().unwrap().copied_sets
    }

    /// GZ34a: the open device's widest line as `most`, as a host whose
    /// `lineWidthRange` ends there, for a test that draws a line wider
    /// than that in parts on a host that draws it whole: the device's own
    /// widest, `None` without `wideLines` or a device.
    #[cfg(test)]
    pub(super) fn limit_line_width(&mut self, most: f32) -> Option<f32> {
        let gpu = self.gpu.as_mut()?;
        let widest = gpu.features.wide_lines;
        gpu.features.wide_lines = widest.map(|w| w.min(most));
        widest
    }
}

impl Renderer for VulkanRenderer {
    fn run(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        // GZ4: the stream must map in its context, else the job is a GPU
        // fault, as with the renderer of GZ3 (card #2867: not the
        // attachments).
        super::queue::check_mapped(job, users)?;
        // GD32: the job's deadline runs from here.
        self.job_started = std::time::Instant::now();
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.job_started = self.job_started;
        }
        // What the renderer does not take is refused by name (GD8). A lost
        // device is dropped, and the next job opens a new one (B4). A job
        // past its deadline is late (GD32).
        self.shaders.again = false;
        self.probe_all = false;
        let mut result = self.draw(job, users);
        // N1 of card #3598: what the draws found is resolved before anything is
        // written, so the job starts again with the samples of a program named
        // apart. Each start names those of one more program.
        // G2680: so it does, one time, with probes of every quad, when those of a
        // few did not find enough.
        for _ in 0..=MAX_STARTS {
            let Err(why) = &result else { break };
            if !self.probe_all && why.contains(TOO_FEW_QUADS) {
                log::debug!("apple/agx: the job starts again with probes of every quad: {why}");
                self.probe_all = true;
            } else if std::mem::take(&mut self.shaders.again) {
                log::debug!("apple/agx: the job starts again, each call with samples of its own");
            } else {
                break;
            }
            result = self.draw(job, users);
        }
        result.map_err(|why| {
            let waits = self.gpu.as_mut().and_then(|gpu| gpu.waits.take());
            if let Some(built) = waits.filter(|_| why.contains(BUILDS)) {
                RenderError::Builds(built)
            } else if late(&why) {
                log::warn!("apple/agx: {why}");
                RenderError::Late(why)
            } else if stopped(&why) {
                RenderError::Stopped(why)
            } else if device_lost(&why) {
                log::warn!(
                    "apple/agx: the host lost the Vulkan device: {why}; the next job opens it again"
                );
                self.gpu = None;
                // Its modules went with it.
                self.shaders.general = None;
                RenderError::Lost(why)
            } else {
                RenderError::Refused(why)
            }
        })
    }

    fn run_beside(&mut self, job: &Job, users: &mut UserVm) -> Result<(), RenderError> {
        let _ = self.open();
        let words = self.beside;
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.beside = Some(words);
        }
        let result = self.run(job, users);
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.beside = None;
        }
        #[cfg(test)]
        {
            self.waited += u32::from(matches!(result, Err(RenderError::Builds(_))));
        }
        result
    }

    fn stop_by(&mut self, stop: Stop) {
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.stop = stop.clone();
        }
        self.stop = stop;
    }

    fn prepare(&mut self) {
        if self.gpu.is_some() || self.opening.is_some() || self.failed.is_some() {
            return;
        }
        let (node, memory, mode) = (self.node.clone(), self.memory.clone(), self.mode);
        let udmabuf = self.udmabuf();
        self.opening = Opening::start(move || Gpu::open(&node, &memory, mode, &udmabuf));
    }

    fn reset(&mut self) {
        // GD7: the GPU keeps nothing across a reset.
        self.cache.clear();
        self.kernels.clear();
        self.shaders.clear();
        if let Some(gpu) = self.gpu.as_mut() {
            // SAFETY: no command is pending: each job waits for its own.
            unsafe {
                gpu.drop_kept_images();
                gpu.drop_kept_targets();
                gpu.drop_kept_textures();
                gpu.drop_kept_tables();
                gpu.drop_spares();
            }
        }
    }
}

impl VulkanRenderer {
    fn draw(&mut self, job: &Job, users: &mut UserVm) -> Result<(), String> {
        // GD9: a compute job runs its launches at its start (GZ14), one
        // dispatch each (GZ14c).
        if job.pipe == pipe::COMPUTE {
            // G2561: the pass of a tile kernel stores nothing at the end of a
            // tile. The kernel makes each store itself.
            if let Some(pass) = &job.fragment
                && let stored = targets(job, users)?.len()
                && stored != 0
            {
                return Err(format!(
                    "a RunBlitter of {} by {} whose end-of-tile program stores {stored} targets",
                    pass.width, pass.height
                ));
            }
            if self.open().is_err() {
                // The device did not open: the launches are translated, so
                // a refusal still fails by name, and nothing runs; `open`
                // said why once.
                return compute::run(job, users, &mut compute::NoDevice, &mut self.kernels);
            }
            let gpu = self.gpu.as_mut().unwrap();
            let mut device = kernels::Dispatches::new(gpu, job.vm_slot);
            let result = compute::run(job, users, &mut device, &mut self.kernels);
            let written = std::mem::take(&mut device.written);
            let stores = device.stores;
            let pages = result.is_ok().then(|| device.stored());
            let parts = device.release();
            // Card #3581: a slow one says by itself what it did.
            let slow = parts.textures.as_nanos() > u128::from(super::LONG_CALL_NS);
            let level = if slow {
                log::Level::Warn
            } else {
                log::Level::Debug
            };
            log::log!(
                level,
                "apple/agx: the host's time of a compute job: {parts}"
            );
            self.kernel_parts = parts;
            // GZ16, GD14: what the job's images wrote back is converted
            // again, and so are the pages that its kernels stored into. After
            // a job that failed every texture, of each address space (G1020),
            // is checked by its hash at its next use.
            self.cache.invalidate(&written);
            if stores {
                self.stored_by_address(pages);
            }
            return result;
        }
        // GD3: the vertex job only completes its stamp. The fragment job that
        // follows it has its stream, walks it and draws.
        if job.pipe != pipe::FRAGMENT {
            return Ok(());
        }
        let Some(fragment) = job.fragment else {
            return Ok(());
        };
        let (stream, stream_layers) = match job.stream {
            0 => (None, None),
            stream => (Some(stream), Some(job.layers)),
        };
        if fragment.width == 0
            || fragment.height == 0
            || fragment.width > target::MAX_SIZE
            || fragment.height > target::MAX_SIZE
        {
            return Err(format!(
                "a framebuffer of {} by {}",
                fragment.width, fragment.height
            ));
        }
        let pass_started = std::time::Instant::now();
        self.shaders.records_ns = 0;
        if let Some(gpu) = self.gpu.as_mut() {
            gpu.general_times.clear();
        }
        let program = self.program;
        // G2062 (card #3484), mark TR: a pass with no background program whose
        // draws rasterize nothing leaves each tile empty. The hardware runs
        // the end-of-tile program of an empty tile only when the command asks
        // for it, which a pass with a clear does
        // (`DRM_ASAHI_RENDER_PROCESS_EMPTY_TILES`). 27.3.1 leaves what memory
        // held before in the target's descriptor of such a pass, so it is not
        // read, and the pass runs its vertex shaders alone.
        let empty = program == Program::Guest
            && fragment.bg_usc == 0
            && stream.is_some_and(|s| draw::rasterizes_nothing(users, job.vm_slot, s));
        let mut targets = if empty {
            Vec::new()
        } else {
            targets(job, users)?
        };
        // R1 of GZ25b: a job that stores no render target (attachments of
        // `storeOp` DONT_CARE, or none) still runs the draws of its stream,
        // whose depth tests and occlusion queries count; with no stream it
        // has nothing to do.
        if targets.is_empty() && (program != Program::Guest || stream.is_none()) {
            log::debug!(
                "apple/agx: a fragment job of no render target and no vertex stream ({:?}) draws nothing",
                program
            );
            return Ok(());
        }
        // The samples of the render pass: its targets', or with none those
        // of its sample locations.
        let samples = if targets.is_empty() {
            target::samples_of_locations(fragment.multisamplectl)?
        } else {
            target::job_samples(&targets)?
        };
        target::sample_locations(fragment.multisamplectl, samples)?;
        // GZ26b: where each target is in the tile, and whether it is sRGB,
        // are the end-of-tile program's stores (F4, F5 of GZ26).
        let tile = match program {
            Program::Guest if empty => Tilebuffer {
                samples,
                ..Tilebuffer::default()
            },
            Program::Guest => {
                let mut tile = background::tilebuffer(users, job.vm_slot, &fragment, &mut targets)?;
                tile.samples = samples;
                for t in &targets {
                    host_format(t.format).ok_or_else(|| {
                        format!(
                            "render target {}: {:?}, which the renderer gives no host colour attachment",
                            t.index, t.format
                        )
                    })?;
                }
                tile
            }
            _ => Tilebuffer::default(),
        };
        log::debug!(
            "apple/agx: a pass of {}x{}, {} targets",
            fragment.width,
            fragment.height,
            targets.len()
        );
        let extent = targets
            .iter()
            .fold((fragment.width, fragment.height), |(w, h), target| {
                (w.min(target.width), h.min(target.height))
            });
        let started = std::time::Instant::now();
        let kept = self.shaders.counts().translated;
        // G2271: what the device converts itself is in the translation. A
        // device that does not open stops no translation: a program that it
        // refuses still fails the job by name (GD8), and `open` said why.
        let _ = self.open();
        // GZ6: the guest's programs, translated: a program the translation
        // refuses fails the job by name (GD8).
        let bg = match program {
            Program::Guest if empty => None,
            Program::Guest => {
                background::end_of_tile(
                    users,
                    job.vm_slot,
                    &fragment,
                    &targets,
                    &tile,
                    &mut self.shaders,
                )?;
                // G1978 (card #3444), mark TR: a word of 0, with none of the
                // flags of a program's address, names no program. The guest
                // asks for no start of the tile, and here it is what guest
                // memory has.
                let bg = if fragment.bg_usc == 0 {
                    None
                } else {
                    Some(background::background(
                        users,
                        job.vm_slot,
                        &fragment,
                        &targets,
                        &tile,
                        &mut self.shaders,
                    )?)
                };
                // G460: the tile of these holds the encoded colour.
                if let Some(bg) = &bg {
                    srgb_targets(&mut targets, &bg.srgb)?;
                }
                bg
            }
            _ => None,
        };
        // GZ7c: the draws of the vertex job's stream, as values (GD3).
        let plan = match (program, stream) {
            (Program::Guest, Some(stream)) => {
                self.shaders.srgb.clear();
                let mut plan = |targets: &[Target], shaders: &mut _| {
                    draw::plan(
                        users,
                        job.vm_slot,
                        &fragment,
                        targets,
                        &tile,
                        bg.as_ref(),
                        extent,
                        stream,
                        shaders,
                    )
                };
                let mut planned = plan(&targets, &mut self.shaders);
                // G2551 (card #3640): a pass whose target starts with nothing
                // has no background program that names the target's place in
                // the tile, so the first draw that does says that it is sRGB.
                // Each turn takes one more target.
                while planned.is_err() {
                    let srgb = std::mem::take(&mut self.shaders.srgb);
                    let started = bg.as_ref().map_or(&[][..], |bg| &bg.outputs);
                    if srgb.is_empty() || srgb.iter().any(|rt| started.contains(rt)) {
                        break;
                    }
                    srgb_targets(&mut targets, &srgb)?;
                    planned = plan(&targets, &mut self.shaders);
                }
                Some(planned?)
            }
            _ => None,
        };
        // GZ26b2b: the layers the render pass draws; GZ32q: its depth and
        // stencil buffers have as many, each layer apart in guest memory and
        // a layer of the host attachment.
        let layers = match program {
            Program::Guest => render_layers(&targets, tile.layered, stream_layers)?,
            _ => 1,
        };
        let mut plan = plan;
        // GZ33i (C10 of GZ33d): llvmpipe rounds a filtered 8-bit unorm
        // texel to 8 bits.
        if let (Some(p), true) = (plan.as_mut(), self.widens_unorm8()) {
            p.widen_unorm8();
        }
        if let Some(z) = plan.as_mut().and_then(|p| p.zs.as_mut()) {
            *z = z.of_layers(layers)?;
        }
        // GZ9c: a job with no draws still stores the depth and stencil
        // buffers it names, which the render pass takes only for draws:
        // their values move without the device.
        if program == Program::Guest
            && plan.as_ref().is_none_or(|p| p.draws.is_empty())
            && let Some(z) = draw::zs_plan(&fragment, &Plan::default(), samples)?
        {
            zs_without_draws(users, job.vm_slot, &z.of_layers(layers)?)?;
        }
        // R1 of GZ25b: with no draw, a job that stores no target writes
        // nothing more.
        if targets.is_empty() && plan.as_ref().is_none_or(|p| p.draws.is_empty()) {
            return Ok(());
        }
        let translated = started.elapsed();
        // GZ10d: the host form of each texture the draws sample, from the
        // cache or converted from guest RAM.
        let textures = match &plan {
            Some(plan) => self.textures(users, job.vm_slot, plan)?,
            None => Textures::default(),
        };
        let mut converted = started.elapsed();
        if self.open().is_err() {
            // The device did not open: the job completes with nothing
            // drawn; `open` said why once.
            return Ok(());
        }
        let log = self.page_log();
        let gpu = self.gpu.as_mut().expect("open");
        gpu.log = log;
        gpu.places.clear();
        // GZ24: the draws with a texture at a computed offset run their
        // probe first, and are translated again with the table of what it
        // found, whose textures are converted then.
        let mut textures = textures;
        let mut probe_ns = 0;
        let mut probe_parts = ProbeParts::default();
        let mut probed_draws = 0;
        // G2395: the plan before its tables and the keys of its probes.
        let mut again = None;
        // G2680 (card #3652): a probe costs the device as much as its draws, so
        // it runs in a few quads. The real pass says when it misses a key that
        // those did not name, before anything is written.
        // A draw that stores runs one time, so its probe finds every key. An
        // image write through a computed descriptor is a store only when its key
        // is known, so the probe and the passes below look again.
        let stores =
            bg.as_ref().is_some_and(|b| b.push) || plan.as_ref().is_some_and(|p| p.writes_memory());
        let mut few = !self.probe_all && !stores;
        let quads = match few {
            true => few_quads(extent),
            false => 0,
        };
        if let Some(p) = plan.as_mut()
            && let Some((probe_plan, at)) = p.probe_plan(quads)
        {
            probed_draws = at.len();
            few &= at
                .iter()
                .any(|n| p.shaders[p.draws[*n].fs].probe_word.is_some());
            #[cfg(test)]
            match few {
                true => self.probes.0 += 1,
                false => self.probes.1 += 1,
            }
            let mut probed = Vec::new();
            // G2210 (card #3571): a draw whose fragment shader calls functions
            // through a register is probed again with those that it named, until
            // it names no other.
            let mut searches = draw::CallSearches::default();
            let mut probe_plan = probe_plan;
            let mut open = at.clone();
            // G2654: where the triangles of the draws are, which the probe's
            // vertex stage says.
            let mut places: super::apart::Places = vec![None; p.draws.len()];
            let mut passes = 0;
            loop {
                passes += 1;
                let mut found = Vec::new();
                let pass = std::time::Instant::now();
                // G1613: a shader that is new here is new to the host too.
                let ahead = (self.shaders.counts().translated != kept)
                    .then(|| {
                        draw::ahead(
                            users,
                            job.vm_slot,
                            &fragment,
                            &targets,
                            &tile,
                            p,
                            &open,
                            &mut self.shaders,
                        )
                    })
                    .flatten();
                self.gpu.as_mut().unwrap().render(
                    users,
                    job.vm_slot,
                    &targets,
                    extent,
                    samples,
                    layers,
                    program,
                    None,
                    Some(&probe_plan),
                    &textures,
                    Pass::Probe(&mut found, ahead.as_ref()),
                )?;
                let rendered = pass.elapsed().as_nanos() as u64;
                let gpu = self.gpu.as_ref().unwrap();
                probe_parts.pipeline_ns += gpu.pipeline_ns;
                probe_parts.run_ns += gpu.run_ns.saturating_sub(gpu.pipeline_ns);
                probe_parts.read_back_ns += gpu.read_back_ns;
                probe_parts.setup_ns += rendered.saturating_sub(gpu.run_ns + gpu.read_back_ns);
                for one in &mut found {
                    one.draw = open[one.draw];
                }
                let measured = std::mem::take(&mut self.gpu.as_mut().unwrap().places);
                for (n, place) in open.iter().zip(measured) {
                    places[*n] = place;
                }
                let searching = std::time::Instant::now();
                open = draw::find_calls(
                    users,
                    job.vm_slot,
                    &fragment,
                    &targets,
                    &tile,
                    p,
                    found,
                    &mut searches,
                    &mut probed,
                    &mut self.shaders,
                )?;
                probe_parts.translate_ns += searching.elapsed().as_nanos() as u64;
                if open.is_empty() {
                    break;
                }
                let converting = std::time::Instant::now();
                textures = self.textures(users, job.vm_slot, p)?;
                probe_parts.convert_ns += converting.elapsed().as_nanos() as u64;
                probe_plan = p.probe_plan_of(&open, quads);
            }
            self.gpu.as_mut().unwrap().places = places;
            probed.sort_by_key(|p| p.draw);
            #[cfg(test)]
            if let Some(count) = self.forgotten.as_mut().filter(|_| !few) {
                *count += probed.iter().map(|p| p.keys.len()).sum::<usize>();
                probed.iter_mut().for_each(|p| p.keys.clear());
            }
            // GD38 (GZ33w): a host copy of the table of a dependent draw
            // that is refused names rung 3 too.
            let dependence = at.iter().map(|n| p.dependence(&p.draws[*n])).fold(
                vmlab_hv_agx::translate::Dependence::default(),
                vmlab_hv_agx::translate::Dependence::and,
            );
            let resolved = std::time::Instant::now();
            let unresolved = p.clone();
            let made = draw::resolve(
                users,
                job.vm_slot,
                &fragment,
                &targets,
                &tile,
                p,
                &probed,
                &mut self.shaders,
            );
            probe_parts.translate_ns += resolved.elapsed().as_nanos() as u64;
            let converting = std::time::Instant::now();
            let made = made.and_then(|()| {
                self.textures(users, job.vm_slot, p)
                    .map_err(|why| match dependence.dependent() {
                        true => format!("{}: {why}", dependence.name()),
                        false => why,
                    })
            });
            probe_parts.convert_ns += converting.elapsed().as_nanos() as u64;
            // GU35 (GZ33w): one probe pass by part, also where its table is
            // refused, which ends the job before the frame's line.
            log::debug!(
                "apple/agx: a probe of {} draw(s) in {passes} pass(es): translation of the job {} us, setup {} us, host pipeline {} us, run {} us, read-back {} us, table and translation {} us, conversion {} us{}",
                at.len(),
                translated.as_micros(),
                probe_parts.setup_ns / 1000,
                probe_parts.pipeline_ns / 1000,
                probe_parts.run_ns / 1000,
                probe_parts.read_back_ns / 1000,
                probe_parts.translate_ns / 1000,
                probe_parts.convert_ns / 1000,
                if made.is_err() { ", refused" } else { "" }
            );
            // A function that the probe named can store too.
            let made = made.and_then(|t| match few && p.writes_memory() {
                true => Err("a draw stores".to_string()),
                false => Ok(t),
            });
            textures = match made {
                Err(why) if few && !self.shaders.again => {
                    return Err(format!("{TOO_FEW_QUADS}: {why}"));
                }
                made => made?,
            };
            again = Some((unresolved, probed));
            let now = started.elapsed();
            probe_ns = (now - converted).as_nanos() as u64;
            converted = now;
        }
        let mut stores =
            bg.as_ref().is_some_and(|b| b.push) || plan.as_ref().is_some_and(|p| p.stores());
        // What a pass stored by address stays, so it does not run twice.
        if bg.as_ref().is_some_and(|b| b.push) || plan.as_ref().is_some_and(|p| p.writes_memory()) {
            again = None;
        }
        few &= again.is_some();
        let mut passes = 1;
        let result = loop {
            let mut missed = Vec::new();
            let result = self.gpu.as_mut().unwrap().render(
                users,
                job.vm_slot,
                &targets,
                extent,
                samples,
                layers,
                program,
                bg.as_ref(),
                plan.as_ref(),
                &textures,
                Pass::Real(again.is_some().then_some(&mut missed)),
            );
            let Some((unresolved, probed)) = again.as_mut() else {
                break result;
            };
            if let Err(why) = &result
                && few
                && !ended(why)
            {
                break Err(format!("{TOO_FEW_QUADS}: {why}"));
            }
            if result.is_err() || missed.is_empty() {
                break result;
            }
            // G2395: the pass wrote nothing back. It runs again with the
            // textures that it missed; without them when they cannot be had.
            let resolving = std::time::Instant::now();
            let mut fuller = unresolved.clone();
            let made = match draw::add_missed(probed, &missed) {
                false => Err("no key of them is new".to_string()),
                true => draw::resolve(
                    users,
                    job.vm_slot,
                    &fragment,
                    &targets,
                    &tile,
                    &mut fuller,
                    probed,
                    &mut self.shaders,
                )
                .and_then(|()| self.textures(users, job.vm_slot, &fuller)),
            };
            log::debug!(
                "apple/agx: G2395: {} draw(s) missed textures at computed offsets in pass {passes}: table and conversion {} us",
                missed.len(),
                resolving.elapsed().as_micros()
            );
            match made {
                // The key of an image write: nothing is stored yet, and the next
                // pass would store, so the job starts again.
                Ok(_) if few && fuller.writes_memory() => {
                    break Err(format!("{TOO_FEW_QUADS}: a missed key makes a draw store"));
                }
                Ok(t) => {
                    textures = t;
                    stores |= fuller.stores();
                    if fuller.writes_memory() {
                        again = None;
                    }
                    plan = Some(fuller);
                }
                // The job starts again.
                Err(why) if self.shaders.again => break Err(why),
                Err(why) if few => break Err(format!("{TOO_FEW_QUADS}: {why}")),
                Err(why) => {
                    log::warn!(
                        "apple/agx: G2395: the textures at computed offsets that a pass missed are not in its table: {why}"
                    );
                    again = None;
                }
            }
            passes += 1;
            if passes >= MAX_MISSED_PASSES {
                if few {
                    break Err(format!("{TOO_FEW_QUADS}: keys missed in {passes} passes"));
                }
                again = None;
            }
        };
        // GZ26b4: the stores of a spilled render target reach guest RAM
        // behind the watch of the texture cache, as a kernel's do (GD14);
        // GZ30a: so do a vertex shader's, the transform feedback.
        if stores {
            let pages = self.gpu.as_mut().unwrap().stored.take();
            self.stored_by_address(pages);
        }
        let gpu = self.gpu.as_ref().unwrap();
        let timing = Timing {
            draws: plan.as_ref().map_or(0, |p| p.draws.len()),
            translate_ns: translated.as_nanos() as u64,
            convert_ns: (converted - translated).as_nanos() as u64,
            render_ns: (started.elapsed() - converted).as_nanos() as u64,
            write_back_ns: gpu.write_back_ns,
            probe_ns,
            probe_parts,
        };
        // GU3 (GZ11): the frame by part, for whoever asks the log for it,
        // and how many of its draws ran a probe first (GU15 of GZ30).
        log::debug!(
            "apple/agx: a frame of {} draw(s): translation {} us, conversion {} us, probe {} us (setup {} us, host pipeline {} us, run {} us, read-back {} us, table and translation {} us, conversion {} us), render pass {} us, write-back {} us, {} draw(s) with a probe",
            timing.draws,
            timing.translate_ns / 1000,
            timing.convert_ns / 1000,
            timing.probe_ns / 1000,
            probe_parts.setup_ns / 1000,
            probe_parts.pipeline_ns / 1000,
            probe_parts.run_ns / 1000,
            probe_parts.read_back_ns / 1000,
            probe_parts.translate_ns / 1000,
            probe_parts.convert_ns / 1000,
            (timing.render_ns - timing.write_back_ns.min(timing.render_ns)) / 1000,
            timing.write_back_ns / 1000,
            probed_draws
        );
        self.timing = Some(timing);
        if !gpu.general_times.is_empty() {
            let us = |t: &super::cdm::SubmissionTime| {
                format!("{} ({})", t.host_ns / 1000, t.device_ns.unwrap_or(0) / 1000)
            };
            // Each program by its instructions and its backward jumps.
            let programs: std::collections::BTreeSet<_> = (plan.iter())
                .flat_map(|p| {
                    p.draws
                        .iter()
                        .flat_map(|d| [d.fs, d.vs].map(|n| &p.shaders[n]))
                })
                .filter_map(|s| s.general.as_ref())
                .map(|g| (g.instructions, g.loops))
                .collect();
            let programs: Vec<String> = programs.iter().map(|(n, l)| format!("{n}/{l}")).collect();
            log::debug!(
                "apple/agx: a pass of {}x{} with the general shader, {} draw(s): {} us, records {} us, submissions of (on the device) {} us, programs {}",
                fragment.width,
                fragment.height,
                timing.draws,
                pass_started.elapsed().as_micros(),
                self.shaders.records_ns / 1000,
                gpu.general_times
                    .iter()
                    .map(us)
                    .collect::<Vec<_>>()
                    .join(", "),
                programs.join(" ")
            );
        }
        result
    }
}

impl VulkanRenderer {
    /// The textures of `plan`'s shaders: each distinct descriptor once, its
    /// host form from the cache, which arms its pages before it reads them
    /// (GZ10b), keyed by the context's table base (GD7).
    fn textures(&mut self, users: &mut UserVm, slot: u32, plan: &Plan) -> Result<Textures, String> {
        let mut out = Textures::default();
        // GZ28k: the format too, as a comparison samples a texture as a
        // depth image and another sample the same texture as a colour one.
        let mut known: HashMap<([u8; TEXTURE_SIZE], vk::ImageViewType, vk::Format), usize> =
            HashMap::new();
        let context = users
            .ttb0(slot)
            .map_err(|f| format!("the table base of context {slot}: {f}"))?;
        let log = self.page_log();
        let watch = log.of(Reader::Textures);
        let mut bytes = 0u64;
        let before = self.cache.counts();
        // The bytes of the host forms made whole or in part, and of those the
        // ones whose texture is a target that the model drew (card #3729).
        let (mut made, mut drawn) = (0, 0);
        for shader in &plan.shaders {
            let mut uses = Vec::with_capacity(shader.textures.len() + shader.table.len());
            for t in shader.textures.iter().chain(&shader.table) {
                let key = (t.descriptor, t.image.view_type, t.image.format.format);
                if let Some(at) = known.get(&key) {
                    uses.push(*at);
                    continue;
                }
                let what = |e: String| format!("the texture at {:#x}: {e}", t.texture.address);
                let cache_key = texcache::Key {
                    context,
                    descriptor: t.descriptor,
                };
                // GZ28l (F9): the span ends at the view's last level.
                let tree = t.texture.read_tree().map_err(what)?;
                if t.texture.sparse {
                    let found = self.sparse_texture(users, slot, context, &watch, t, &tree);
                    let found = found.map_err(what)?;
                    bytes += found.host.len() as u64;
                    if bytes > sampling::MAX_JOB_TEXTURE_BYTES {
                        return Err(format!(
                            "textures of more than {} bytes in one job",
                            sampling::MAX_JOB_TEXTURE_BYTES
                        ));
                    }
                    out.uploads.push(Upload {
                        copies: sampling::copies(&tree, &t.image),
                        image: t.image,
                        host: found.host.clone(),
                        state: Some((cache_key, found)),
                        source: None,
                        spans: Vec::new(),
                    });
                    known.insert(key, out.uploads.len() - 1);
                    uses.push(out.uploads.len() - 1);
                    continue;
                }
                // GZ28r: a texel buffer's last row past its elements reads
                // zero.
                let span = super::texture::read_span(&t.descriptor, &t.texture, &tree);
                let mut ranges = ranges(users, slot, t.texture.address, span).map_err(what)?;
                // GZ28a: a compressed texture's metadata is read and watched
                // beside its texels, which it says how to read.
                let meta = metadata_span(&t.texture, &tree).map_err(what)?;
                if let Some((va, size)) = meta {
                    ranges.extend(self::ranges(users, slot, va, size).map_err(what)?);
                }
                // G52: the second plane is read and watched beside the first.
                let plane = super::texture::second_plane(&t.descriptor, &t.texture);
                let plane = plane.map_err(what)?;
                if let Some((va, tree)) = &plane {
                    ranges.extend(self::ranges(users, slot, *va, tree.size).map_err(what)?);
                }
                let mut source = TextureSource {
                    users,
                    slot,
                    t,
                    parts: TextureParts {
                        tree: &tree,
                        span,
                        meta,
                        plane: &plane,
                    },
                    ranges: &ranges,
                };
                let had = self.cache.counts();
                let found = self.cache.lookup(&watch, cache_key, &ranges, &mut source);
                let found = found.map_err(what)?;
                bytes += found.host.len() as u64;
                let now = self.cache.counts();
                if (now.conversions, now.patched) != (had.conversions, had.patched) {
                    made += found.host.len() as u64;
                    let gpu = self.gpu.as_ref();
                    if gpu.is_some_and(|g| g.kept_targets.holds(&ranges)) {
                        drawn += found.host.len() as u64;
                    }
                }
                if bytes > sampling::MAX_JOB_TEXTURE_BYTES {
                    return Err(format!(
                        "textures of more than {} bytes in one job",
                        sampling::MAX_JOB_TEXTURE_BYTES
                    ));
                }
                let first = (t.texture.address, span);
                let second = plane.map(|(va, tree)| (va, tree.size));
                out.uploads.push(Upload {
                    copies: sampling::copies(&tree, &t.image),
                    image: t.image,
                    host: found.host.clone(),
                    state: Some((cache_key, found)),
                    source: Some(t.clone()),
                    spans: [Some(first), second]
                        .into_iter()
                        .flatten()
                        .map(|(va, size)| va..va.saturating_add(size))
                        .collect(),
                });
                known.insert(key, out.uploads.len() - 1);
                uses.push(out.uploads.len() - 1);
            }
            // GZ24: the table's elements after the shader's own textures.
            let mut table = uses.split_off(shader.textures.len());
            if let Some((blank, elements)) = &shader.table_blank {
                let (host, copies) = sampling::blank_upload(blank);
                out.uploads.push(Upload {
                    copies,
                    image: *blank,
                    host: host.into(),
                    state: None,
                    source: None,
                    spans: Vec::new(),
                });
                let blank = out.uploads.len() - 1;
                table.extend((0..*elements).map(|_| blank));
            }
            out.of_shader.push(uses);
            out.of_table.push(table);
        }
        let after = self.cache.counts();
        if (after.written, after.conversions) != (before.written, before.conversions) {
            log::debug!(
                "apple/agx: the textures of a job: {} have a page that was written since, {} are as they were, {} got some rows again, {} were made again, {} are at other pages, {} conversions in all, {} KiB made, {} KiB of them drawn by this GPU; {} kept",
                after.written - before.written,
                after.hits - before.hits,
                after.patched - before.patched,
                after.rewritten - before.rewritten,
                after.moved - before.moved,
                after.conversions - before.conversions,
                made / 1024,
                drawn / 1024,
                self.cache.len()
            );
        }
        Ok(out)
    }
}

impl VulkanRenderer {
    /// The host form of a texture in sparse mode (GZ27, GD20): its sparse
    /// page table read at the descriptor's address, then each enabled page
    /// by its own address, a page that is not enabled zero. The guest
    /// ranges of the image are the table's and the enabled pages', so a
    /// bind, which writes the table, converts it again; a table that
    /// changes between this read and the arm gives other ranges at the
    /// next lookup, which converts again too. The conversion reads the
    /// table a second time, after the arm, and assembles from that one. No
    /// hash is kept: GD14's check drops the image after a kernel's store.
    fn sparse_texture(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        context: u64,
        watch: &dyn PageWatch,
        t: &draw::TextureUse,
        tree: &super::miptree::Miptree,
    ) -> Result<Found, String> {
        let table = sparse::Table::new(tree)?;
        let read_pages = |users: &mut UserVm| -> Result<sparse::Pages, String> {
            let mut bytes = vec![0u8; table.bytes() as usize];
            users
                .read(slot, t.texture.address, &mut bytes)
                .map_err(|f| format!("the sparse page table: {f}"))?;
            sparse::Pages::read(table, &bytes)
        };
        let pages = read_pages(users)?;
        let mut all = ranges(users, slot, t.texture.address, table.bytes())?;
        for (_, va, len) in pages.spans(tree) {
            all.extend(ranges(users, slot, va, len)?);
        }
        let key = texcache::Key {
            context,
            descriptor: t.descriptor,
        };
        self.cache.get_or_convert(watch, key, &all, || {
            let pages = read_pages(users)?;
            let guest = pages.assemble(tree, |va, into| {
                users.read(slot, va, into).map_err(|f| f.to_string())
            })?;
            let host = tree.to_host(&guest);
            Ok(match t.image.format.decoded {
                Some(d) => d.decode_host(tree, &host),
                None => host,
            })
        })
    }
}

/// The VA and the size of the metadata buffer of a compressed texture
/// (GZ28a, #1945), or `None` for one that is not compressed.
pub fn metadata_span(
    texture: &super::texture::Texture,
    tree: &super::miptree::Miptree,
) -> Result<Option<(u64, u64)>, String> {
    match (&tree.metadata, texture.acceleration) {
        (None, _) => Ok(None),
        (Some(m), Some(va)) => Ok(Some((va, m.size))),
        (Some(_), None) => Err("a compressed texture with no acceleration buffer".into()),
    }
}

/// What a conversion of a texture that is not sparse reads: the layout of
/// its first plane and the bytes from its address, the address and size of
/// its metadata, and its second plane.
struct TextureParts<'a> {
    tree: &'a super::miptree::Miptree,
    span: u64,
    meta: Option<(u64, u64)>,
    plane: &'a Option<(u64, super::miptree::Miptree)>,
}

/// A texture that is not sparse, for the cache: its `parts` at the guest
/// physical `ranges`.
struct TextureSource<'a> {
    users: &'a mut UserVm,
    slot: u32,
    t: &'a draw::TextureUse,
    parts: TextureParts<'a>,
    ranges: &'a [(u64, u64)],
}

impl texcache::Source for TextureSource<'_> {
    fn read(&mut self, at: u64, out: &mut [u8]) -> bool {
        let memory = self.users.memory();
        vm_memory::Bytes::read_slice(memory, out, vm_memory::GuestAddress(at)).is_ok()
    }

    fn convert(&mut self) -> Result<(Vec<u8>, Vec<u64>), String> {
        let pieces = texcache::pieces(self.ranges);
        let lens = pieces.iter().map(|(_, bytes)| bytes.len());
        convert_texture(self.users, self.slot, self.t, &self.parts, lens)
    }

    fn patch(
        &mut self,
        stale: &[Range<usize>],
        host: &mut [u8],
    ) -> Result<Option<Vec<Range<u32>>>, String> {
        patch_texture(self.users, self.slot, self.t, &self.parts, stale, host)
    }
}

/// Make the rows of `host`, the host form of the texture `t`, again that lie
/// on the bytes `stale` of its planes, and give them (card #3169). `None` for
/// a texture whose rows are not made alone: of more than one level, layer or
/// sample, compressed, of blocks, or of an interpolated second plane.
fn patch_texture(
    users: &mut UserVm,
    slot: u32,
    t: &draw::TextureUse,
    parts: &TextureParts<'_>,
    stale: &[Range<usize>],
    host: &mut [u8],
) -> Result<Option<Vec<Range<u32>>>, String> {
    use sampling::Decoded;
    let TextureParts {
        tree,
        span,
        meta,
        plane,
    } = parts;
    let decoded = t.image.format.decoded;
    let by_pixel = match decoded {
        None => plane.is_none(),
        Some(Decoded::PlanesXr10A8) => plane.is_some(),
        Some(Decoded::Rgb10a2Sint | Decoded::Unorm8(_) | Decoded::Xr10Wide | Decoded::Xr10) => {
            plane.is_none()
        }
        Some(
            Decoded::Etc(_)
            | Decoded::Astc(_)
            | Decoded::Planes420(_)
            | Decoded::Planes420Ten(_)
            | Decoded::Planes444(_),
        ) => false,
    };
    let element = tree.shape.element;
    if !by_pixel
        || meta.is_some()
        || *span != tree.size
        || (element.width, element.height) != (1, 1)
        || (tree.levels.len(), tree.levels[0].layers, tree.shape.samples) != (1, 1, 1)
    {
        return Ok(None);
    }
    let planes: Vec<(u64, &super::miptree::Miptree)> = [(t.texture.address, *tree)]
        .into_iter()
        .chain(plane.iter().map(|(va, tree)| (*va, tree)))
        .collect();
    let bands: Vec<_> = planes.iter().map(|(_, tree)| tree.bands(0)).collect();
    let mut rows = Vec::new();
    let mut from = 0;
    for ((_, tree), bands) in planes.iter().zip(&bands) {
        for band in &bands.list {
            let at = from + band.guest.start..from + band.guest.end;
            if stale.iter().any(|s| s.start < at.end && at.start < s.end) {
                rows.push(band.rows.clone());
            }
        }
        from += tree.size as usize;
    }
    let rows = texcache::merged(rows);
    let row = host.len() / tree.levels[0].height_el as usize;
    for rows in &rows {
        let mut made = Vec::new();
        for ((va, tree), bands) in planes.iter().zip(&bands) {
            // Only the bytes of the bands are read and touched.
            let mut guest = vec![0u8; tree.size as usize];
            for band in &bands.list {
                let take = band.rows.start.max(rows.start)..band.rows.end.min(rows.end);
                if take.is_empty() {
                    continue;
                }
                let bytes = &mut guest[band.guest.clone()];
                users
                    .read(slot, va + band.guest.start as u64, bytes)
                    .map_err(|f| f.to_string())?;
                let at = made.len();
                made.resize(at + take.len() * bands.row, 0);
                let band = super::miptree::Band {
                    rows: take,
                    ..band.clone()
                };
                tree.band_to_host(bands, &band, &guest, &mut made[at..]);
            }
        }
        let made = match decoded {
            Some(d) => d.decode_host(tree, &made),
            None => made,
        };
        host[rows.start as usize * row..rows.end as usize * row].copy_from_slice(&made);
    }
    Ok(Some(rows))
}

/// The host form of the texture `t` from guest memory, and the hashes of
/// what was read for the cache's checks, piece by piece as they read them:
/// `lens` are the lengths of the pieces.
fn convert_texture(
    users: &mut UserVm,
    slot: u32,
    t: &draw::TextureUse,
    parts: &TextureParts<'_>,
    mut lens: impl Iterator<Item = usize>,
) -> Result<(Vec<u8>, Vec<u64>), String> {
    let TextureParts {
        tree,
        span,
        meta,
        plane,
    } = parts;
    let mut guest = vec![0u8; tree.size as usize];
    users
        .read(slot, t.texture.address, &mut guest[..*span as usize])
        .map_err(|f| f.to_string())?;
    let metadata = match *meta {
        Some((va, size)) => {
            let mut m = vec![0u8; size as usize];
            users
                .read(slot, va, &mut m)
                .map_err(|f| format!("the metadata at {va:#x}: {f}"))?;
            m
        }
        None => Vec::new(),
    };
    let second = second_plane_bytes(users, slot, plane)?;
    let mut h = Vec::new();
    // Each of the three starts a range of its own.
    for mut read in [&guest[..*span as usize], &metadata, &second] {
        while !read.is_empty() {
            let len = lens.next().unwrap_or(read.len());
            let (part, rest) = read.split_at(len.min(read.len()));
            h.push(part);
            read = rest;
        }
    }
    let h = texcache::hashes(&h);
    let undefined = tree.resolve_compression(&mut guest, &metadata)?;
    note_undefined_tiles(t.texture.address, undefined);
    let mut host = tree.to_host(&guest);
    if let Some((_, tree)) = plane {
        host.extend(tree.to_host(&second));
    }
    Ok((
        match t.image.format.decoded {
            Some(d) => d.decode_host(tree, &host),
            None => host,
        },
        h,
    ))
}

/// G448: the host form of an upload's texture as guest memory holds it
/// now, after a draw of the pass stored there.
fn convert_again(users: &mut UserVm, slot: u32, upload: &Upload) -> Result<Vec<u8>, String> {
    let t = upload.source.as_ref().ok_or("an upload of no texture")?;
    let what = |e: String| {
        format!(
            "the texture at {:#x}, which an earlier draw of the pass wrote (G448): {e}",
            t.texture.address
        )
    };
    if upload.image.samples > 1 {
        return Err(what("a multisampled one is not converted again".into()));
    }
    let tree = t.texture.read_tree().map_err(what)?;
    let plane = super::texture::second_plane(&t.descriptor, &t.texture).map_err(what)?;
    let parts = TextureParts {
        tree: &tree,
        span: super::texture::read_span(&t.descriptor, &t.texture, &tree),
        meta: metadata_span(&t.texture, &tree).map_err(what)?,
        plane: &plane,
    };
    let (host, _) = convert_texture(users, slot, t, &parts, std::iter::empty()).map_err(what)?;
    if host.len() != upload.host.len() {
        return Err(what(format!(
            "{} bytes in place of {}",
            host.len(),
            upload.host.len()
        )));
    }
    Ok(host)
}

/// The guest's bytes of the second plane `plane` of a texture (G52), from
/// its address; none for a texture of one plane.
fn second_plane_bytes(
    users: &mut UserVm,
    slot: u32,
    plane: &Option<(u64, super::miptree::Miptree)>,
) -> Result<Vec<u8>, String> {
    let Some((va, tree)) = plane else {
        return Ok(Vec::new());
    };
    let mut bytes = vec![0u8; tree.size as usize];
    users
        .read(slot, *va, &mut bytes)
        .map_err(|f| format!("the second plane at {va:#x}: {f}"))?;
    Ok(bytes)
}

/// GZ28j (F10): one debug line for a compressed texture read with
/// `undefined` tiles whose metadata is neither plain nor solid, which
/// `Miptree::resolve_compression` read as plain: memory the image never
/// wrote, undefined texels.
pub fn note_undefined_tiles(address: u64, undefined: usize) {
    if undefined > 0 {
        log::debug!(
            "the texture at {address:#x}: {undefined} tiles whose metadata is neither plain nor solid, memory the image never wrote, read as plain (undefined texels, F10)"
        );
    }
}

/// GZ28l (F10): one debug line for a render target loaded with `undefined`
/// tiles whose metadata, at `meta`, is neither plain nor solid, which
/// `Target::load_meta` loaded as plain: memory the image never wrote,
/// undefined texels.
pub(super) fn note_undefined_target_tiles(index: u32, meta: u64, undefined: usize) {
    if undefined > 0 {
        log::debug!(
            "render target {index} (metadata at {meta:#x}): {undefined} tiles whose metadata is neither plain nor solid, memory the image never wrote, loaded as plain (undefined texels, F10)"
        );
    }
}

/// The guest physical ranges of the `size` bytes at `va` of context `slot`,
/// page by page through the UAT, adjacent pages merged.
pub fn ranges(
    users: &mut UserVm,
    slot: u32,
    va: u64,
    size: u64,
) -> Result<Vec<(u64, u64)>, String> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    let end = va
        .checked_add(size)
        .ok_or("a texture past the end of the VA")?;
    let mut at = va;
    while at < end {
        let take = (uat::PAGE - (at & (uat::PAGE - 1))).min(end - at);
        let pa = users
            .translate(slot, at)
            .map_err(|f| format!("at {at:#x}: {f}"))?;
        match out.last_mut() {
            Some((start, len)) if *start + *len == pa => *len += take,
            _ => out.push((pa, take)),
        }
        at += take;
    }
    Ok(out)
}

/// Write back each byte of the copies of `table` that differs from
/// `before`, the copies as they were at the last write-back (GD4's
/// fallback), and remember them as they are now. The other bytes of a page
/// are left as guest RAM holds them.
///
/// # Safety
///
/// The copies' mapping holds a page for each copied page, and no command
/// that writes them is pending.
unsafe fn write_back_copies(users: &UserVm, table: &Table, before: &mut [u8]) -> VkResult<()> {
    use vm_memory::{Bytes, GuestAddress};
    let Some(copies) = &table.copies else {
        return Ok(());
    };
    let page = uat::PAGE as usize;
    for (n, (va, pa)) in table.copied.iter().enumerate() {
        // SAFETY: the function's contract.
        let now = unsafe { std::slice::from_raw_parts(copies.map.add(n * page), page) };
        let before = &mut before[n * page..(n + 1) * page];
        if now == before {
            continue;
        }
        let mut ram = vec![0u8; page];
        users
            .memory()
            .read_slice(&mut ram, GuestAddress(*pa))
            .map_err(|e| format!("the page at {va:#x}: {e}"))?;
        for ((r, n), b) in ram.iter_mut().zip(now).zip(before.iter()) {
            if n != b {
                *r = *n;
            }
        }
        users
            .memory()
            .write_slice(&ram, GuestAddress(*pa))
            .map_err(|e| format!("the write-back of the page at {va:#x}: {e}"))?;
        before.copy_from_slice(now);
    }
    Ok(())
}

/// A mapped buffer for `reads` from `new`. On a refusal `drop_spares` gives up
/// what waits for a job, and `new` is asked again if there was any. What
/// shaders read then goes to the host's memory: the part of the card's memory
/// that the CPU sees can be small, or full of the buffers of other VMs.
pub(super) fn allocate_or_fall_back<T>(
    reads: Reads,
    mut new: impl FnMut(Reads) -> VkResult<T>,
    drop_spares: impl FnOnce() -> bool,
) -> VkResult<T> {
    let mut made = new(reads);
    if made.is_err() && drop_spares() {
        made = new(reads);
    }
    match made {
        Err(_) if reads == Reads::Shaders => new(Reads::Device),
        made => made,
    }
}

/// The first of the memory types `types` that `bits` allows and that has
/// `flags`.
fn memory_type_of(
    types: &[vk::MemoryPropertyFlags],
    bits: u32,
    flags: vk::MemoryPropertyFlags,
) -> Option<u32> {
    (0..types.len() as u32).find(|i| bits & (1 << i) != 0 && types[*i as usize].contains(flags))
}

/// Who reads a mapped buffer.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(super) enum Reads {
    /// The device, after the CPU wrote it.
    Device,
    /// The CPU, after the device wrote it.
    Cpu,
    /// Every thread of a shader, on a card with a memory of its own. Each read
    /// of the host's memory goes over the bus there, and a load of guest memory
    /// has two reads of the address table: the picture of the language window of
    /// 27.3.1 took more than 10 s (G2491, card #3598).
    Shaders,
}

/// The memory type of a mapped buffer: host-visible and coherent, and by its
/// reader one that the CPU caches (card #2989) or the card's own, where there
/// is one.
pub(super) fn host_type(types: &[vk::MemoryPropertyFlags], bits: u32, reads: Reads) -> Option<u32> {
    let mapped = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
    let best = match reads {
        Reads::Device => mapped,
        Reads::Cpu => mapped | vk::MemoryPropertyFlags::HOST_CACHED,
        Reads::Shaders => mapped | vk::MemoryPropertyFlags::DEVICE_LOCAL,
    };
    memory_type_of(types, bits, best).or_else(|| memory_type_of(types, bits, mapped))
}

/// One buffer over an imported region: at most `maxBufferSize`, so a
/// region of more is several windows (GZ1, GD4).
struct Window {
    guest: u64,
    size: u64,
    buffer: vk::Buffer,
    address: u64,
}

/// A buffer with its memory and, when host-visible, its mapping.
#[derive(Clone, Copy)]
struct Allocation {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    map: *mut u8,
    address: u64,
    /// Its size, and who reads it.
    bytes: u64,
    reads: Reads,
}

/// The address table of a job (GD4) and the copies of GD4's fallback: the
/// pages that are not imported, each copied at `copies` in the order of
/// `copied`, its VA and its PA.
struct Table {
    table: Allocation,
    copies: Option<Allocation>,
    copied: Vec<(u64, u64)>,
    /// The marks of the pages that the job's shaders store into by address
    /// (card #3215).
    marks: Option<Allocation>,
    /// Where the device copies the marks for the CPU, when they are in the
    /// memory of a card ([`MarksIn::Card`]).
    marks_out: Option<Allocation>,
    /// The words of the table and the pages it was made of.
    words: Vec<u64>,
    pages: Vec<(u64, u64)>,
    /// The page tables it was made of, for a later job in the address space of
    /// this table base, `None` where it is of this job alone.
    of: Option<(u64, uat::Tables)>,
    /// Sixteen zero bytes, the page of an address that maps nothing, for
    /// a translated background program that takes the table (GZ26b3).
    zero: Option<Allocation>,
}

/// An address table between two jobs (card #3455): the page tables that it was
/// made of, its words, its pages and the buffer that holds the words.
struct KeptTable {
    tables: uat::Tables,
    words: Vec<u64>,
    pages: Vec<(u64, u64)>,
    table: Allocation,
}

impl KeptTable {
    /// Put `new`, the pages that the entries of the last table `chunk` map
    /// now, into the words, the buffer and the pages: `false` where the table
    /// has no place for them or one of them has no `device` address.
    ///
    /// # Safety
    ///
    /// The device does not use the buffer.
    unsafe fn put(
        &mut self,
        chunk: u64,
        new: &[(u64, u64)],
        device: impl Fn(u64) -> Option<u64>,
    ) -> bool {
        let from = self.pages.partition_point(|(va, _)| va >> 25 < chunk);
        let to = self.pages.partition_point(|(va, _)| va >> 25 <= chunk);
        if self.pages.len() - (to - from) + new.len() > MAX_TABLE_PAGES {
            return false;
        }
        let second = self.words[chunk as usize];
        if second == 0 {
            return new.is_empty();
        }
        let at = ((second - self.table.address) / 8) as usize;
        let words = &mut self.words[at..at + TABLE_SECOND];
        words.fill(0);
        for (va, pa) in new {
            let Some(address) = device(*pa) else {
                return false;
            };
            words[(va >> 14) as usize & (TABLE_SECOND - 1)] = address;
        }
        // SAFETY: the function's contract; the buffer holds the words.
        unsafe {
            let map = (self.table.map as *mut u64).add(at);
            std::ptr::copy_nonoverlapping(words.as_ptr(), map, words.len());
        }
        self.pages.splice(from..to, new.iter().copied());
        true
    }

    /// The bytes of the host that it takes.
    fn bytes(&self) -> u64 {
        let pages = std::mem::size_of_val(&self.pages[..]) as u64;
        self.tables.bytes() + 8 * self.words.len() as u64 + self.table.bytes + pages
    }
}

/// Where the marks of the pages that the shaders of a job store into are.
#[derive(Clone, Copy, PartialEq, Eq)]
enum MarksIn {
    /// The job marks none.
    Nowhere,
    /// In memory that the CPU caches.
    Host,
    /// In the memory of a card that has its own, and copied for the CPU by
    /// [`Gpu::copy_marks`] at the end of each submission (stop G3120). Each
    /// thread that stores reads a mark first, and a read of the host's memory
    /// goes over the bus.
    Card,
}

impl Table {
    /// The guest physical address of each page that the shaders stored into,
    /// `None` where nothing marks them.
    ///
    /// # Safety
    ///
    /// The device wrote the marks and does no more.
    unsafe fn stored(&self) -> Option<Vec<u64>> {
        let buffer = self.marks_out.as_ref().or(self.marks.as_ref())?;
        let (words, pages) = (&self.words, &self.pages);
        let count = (words.len() - TABLE_TOP - TABLE_HEAD) / 32;
        // SAFETY: the function's contract; the buffer maps a bit for each
        // entry of the second levels.
        let marks = unsafe { std::slice::from_raw_parts(buffer.map as *const u32, count) };
        Some(marked_pages(words, self.table.address, pages, marks))
    }
}

/// The Vulkan objects of a translated background program (GD7: cached).
#[derive(Clone, Copy)]
struct GuestPipeline {
    module: vk::ShaderModule,
    set_layout: vk::DescriptorSetLayout,
    layout: vk::PipelineLayout,
    pipeline: vk::Pipeline,
}

/// The Vulkan objects of a draw's pair of translated shaders and fixed
/// state (GP-b step 4, GD7: cached): set 0 is the fragment shader's uniform
/// buffer, set 1 the vertex shader's, and the push constants the address
/// table of shaders that read guest memory, for both stages.
#[derive(Clone)]
struct DrawPipeline {
    vs: vk::ShaderModule,
    fs: vk::ShaderModule,
    /// GZ34a: the geometry shader that draws wide lines in parts, or null,
    /// and the parts.
    gs: vk::ShaderModule,
    lines: Option<LineParts>,
    /// The stages that its push constants are for.
    push_stages: vk::ShaderStageFlags,
    sets: [vk::DescriptorSetLayout; 2],
    layout: vk::PipelineLayout,
    /// What the pipeline links, or null and `None` for a whole one (G2711): the
    /// part of its own, and the one of the fragment shader. They stay as long
    /// as the pipeline: NVIDIA's driver reads them when it draws.
    rest: vk::Pipeline,
    part: Option<Held<ShaderPart>>,
    /// The parts of the general vertex shader (card #3851).
    stages: Vec<Held<ShaderPart>>,
    pipeline: vk::Pipeline,
    /// G2654: the vertex shader alone, which captures the positions of its
    /// vertices ([`Gpu::measure`]), or null.
    capture: vk::Pipeline,
    /// Card #3851: the draw of the vertices that were captured, or null.
    kept: vk::Pipeline,
}

/// The words of a translated module as a part of a cache's key (G2672, card
/// #3645). Its hash takes the length and at most [`HASHED_WORDS`] words from
/// all over the module: a shader of 27.3.1 has up to 700,000 words, and to hash
/// all of them for each draw of each pass took longer than the draws. Two
/// modules with one hash are told apart by their words, which are compared only
/// where they are not the very same allocation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct ModuleKey(pub Arc<Vec<u32>>);

/// The most words of a module that [`ModuleKey`]'s hash reads.
const HASHED_WORDS: usize = 64;

impl std::hash::Hash for ModuleKey {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        state.write_usize(self.0.len());
        let step = self.0.len().div_ceil(HASHED_WORDS).max(1);
        for word in self.0.iter().step_by(step) {
            state.write_u32(*word);
        }
    }
}

/// What a [`GuestPipeline`] is found by: the program, the formats of the
/// attachments, whether they have layers, and their samples.
type GuestKey = (ModuleKey, Vec<vk::Format>, bool, u32);

/// What a draw pipeline is cached by: the two modules, the attachment
/// formats, the depth and stencil formats, the topology, the primitive
/// restart, the push constants, the last vertex as the provoking one, the
/// probe, the samples of the attachments (GZ26b2c) and the polygon mode
/// (GZ31k).
type DrawKey = (
    ModuleKey,
    ModuleKey,
    Vec<vk::Format>,
    (vk::Format, vk::Format),
    Topology,
    bool,
    u32,
    bool,
    bool,
    u32,
    HostRaster,
    Option<GeneralDraw>,
);

/// What the pipeline of a draw with the general shader (card #3736) has beside its
/// modules, which are the same for every program: the components that it writes
/// ([`Shader::writes`]). Its planes are in the push constants.
type GeneralDraw = Vec<(u32, u32)>;

/// What the making of a draw's pipeline takes of the device: its functions and
/// its features. A device's pipelines are made on any thread (Vulkan 1.3, 3.6,
/// "Threading Behavior").
#[derive(Clone)]
struct Maker {
    device: ash::Device,
    features: Features,
    /// The fragment shaders that are compiled alone, and from how many words
    /// on ([`BESIDE_SHADER`]).
    parts: Arc<ShaderParts>,
    part_from: usize,
    /// Two pipelines whose shaders have so many words are built side by side:
    /// [`LONG_SHADER`], or any two on a device with the general shader.
    beside_from: usize,
}

/// What a [`ShaderPart`] is found by: the module, the bytes of the push
/// constants and the stages that take them, the samples of the attachments, and
/// for the general vertex shader (card #3851) what is beside it.
type PartKey = (
    ModuleKey,
    u32,
    vk::ShaderStageFlags,
    u32,
    Option<(super::general::Stages, HostRaster)>,
);

/// A fragment shader that the host compiled alone (G2711), with its layout, for
/// the pipelines of every vertex shader and of targets of every format. Or the
/// general vertex shader with its geometry shader.
#[derive(Clone, Copy)]
struct ShaderPart {
    pipeline: vk::Pipeline,
    layout: vk::PipelineLayout,
}

/// What of a pipeline a call makes: all of it, a fragment shader for others to
/// link, or the rest of one that links such a [`ShaderPart`] (G2711).
#[derive(Clone, Copy)]
enum Share {
    Whole,
    Fragment,
    Rest,
    /// The shaders ahead of the fragment shader (card #3851), and what is left
    /// of a pipeline that links them and a [`ShaderPart`]: its ends.
    Stages,
    Ends,
    /// The vertex shader of a pipeline that captures its positions.
    Capture,
}

type ShaderParts = Parts<PartKey, ShaderPart>;

/// The most fragment shaders that are kept compiled alone. A boot of 27.3.1 had
/// 47 long ones, each in up to 48 pipelines.
const MAX_FRAGMENT_PARTS: usize = 128;

/// A pipeline to build for a draw, and whether it is only for a draw that may
/// come ([`draw::ahead`]).
struct Build<'a> {
    key: DrawKey,
    vs: &'a Shader,
    fs: &'a Shader,
    /// The descriptors of the fragment and the vertex shader.
    slots: [Slots; 2],
    topology: Topology,
    ahead: bool,
}

/// How a host pipeline rasterizes (GZ31k): the polygon mode of its
/// triangles, and its depth clip and depth clamp.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct HostRaster {
    polygon: vk::PolygonMode,
    depth_clip: bool,
    depth_clamp: bool,
    bresenham: bool,
    /// GZ33h: `rasterizerDiscardEnable`, the vertex stage alone.
    discard: bool,
    /// GZ34a: Bresenham lines wider than the host's widest, drawn in
    /// parts by a geometry shader ([`host_lines`]).
    lines: Option<LineParts>,
}

impl HostRaster {
    /// Filled triangles, clipped in depth: the renderer's own pipelines.
    const FILL: HostRaster = HostRaster {
        polygon: vk::PolygonMode::FILL,
        depth_clip: true,
        depth_clamp: false,
        bresenham: false,
        discard: false,
        lines: None,
    };

    /// The host form of a draw's [`draw::Raster`].
    fn of(r: &draw::Raster) -> HostRaster {
        HostRaster {
            polygon: match r.polygon {
                draw::PolygonMode::Fill => vk::PolygonMode::FILL,
                draw::PolygonMode::Line => vk::PolygonMode::LINE,
                draw::PolygonMode::Point => vk::PolygonMode::POINT,
            },
            depth_clip: r.depth_clip,
            depth_clamp: r.depth_clamp,
            bresenham: r.bresenham,
            discard: r.discard,
            lines: None,
        }
    }
}

/// Name a build of `what` that the host spent on the vertex shader `vs` for longer
/// than [`kernels::SLOW_BUILD`] (G3141).
fn slow_vertex(what: &str, vs: &Shader, started: std::time::Instant) {
    let took = started.elapsed();
    if took > kernels::SLOW_BUILD {
        log::info!(
            "apple/agx: G3141: the host built {what} in {} ms: {} words of the vertex shader",
            took.as_millis(),
            vs.spirv.len()
        );
    }
}

/// [`GeneralDraw`] of a draw with the fragment shader `fs`, `None` for a translated
/// one, whose module says it.
fn general_draw(fs: &Shader) -> Option<GeneralDraw> {
    fs.general.as_ref()?;
    Some(fs.writes.clone())
}

/// The records of `shader` for the general one, none for a translated one.
fn records_of(shader: &Shader) -> &[u32] {
    shader.general.as_ref().map_or(&[], |g| &g.records)
}

/// The host write mask of render target `rt` (GZ31i): the components of
/// `writes` (bit `c` for component `c`, `translate::Output::mask`) where
/// the fragment shader names `rt`, else every component.
pub fn write_mask(writes: &[(u32, u32)], rt: u32) -> vk::ColorComponentFlags {
    match writes.iter().find(|(r, _)| *r == rt) {
        Some((_, mask)) => vk::ColorComponentFlags::from_raw(mask & 0xf),
        None => vk::ColorComponentFlags::RGBA,
    }
}

/// The host form of a job's depth and stencil attachment (GZ9b): its format
/// and aspects, and where each aspect's values are in the job's buffer of
/// them, tightly packed rows. GZ32q: a layer after the other, each
/// `layer_size` bytes, the depth and the stencil of a layer in it.
#[derive(Clone, Copy, Debug)]
struct ZsHost {
    format: vk::Format,
    depth: bool,
    stencil: bool,
    /// The bytes of a depth value in the buffer: 4 for a float, 2 for a
    /// 16-bit depth alone.
    depth_texel: usize,
    /// Where a layer's stencil is in the layer.
    stencil_at: usize,
    /// The bytes of a layer, and of every layer.
    layer_size: usize,
    layers: u32,
    size: usize,
}

impl ZsHost {
    /// A 16-bit depth with a stencil is a float depth on the host, which
    /// has no combined 16-bit format everywhere; a depth or a stencil alone
    /// keeps its own format.
    fn of(z: &ZsPlan) -> ZsHost {
        let float = z.buffers.depth_format == DepthFormat::Float32;
        let (format, depth_texel) = match (z.depth, z.stencil, float) {
            (true, true, _) => (vk::Format::D32_SFLOAT_S8_UINT, 4),
            (true, false, true) => (vk::Format::D32_SFLOAT, 4),
            (true, false, false) => (vk::Format::D16_UNORM, 2),
            _ => (vk::Format::S8_UINT, 0),
        };
        // GZ26b2d: every sample of a pixel, side by side.
        let pixels = z.width as usize * z.height as usize * z.samples.max(1) as usize;
        let stencil_at = (pixels * depth_texel).next_multiple_of(16);
        let layer_size = (stencil_at + if z.stencil { pixels } else { 0 }).next_multiple_of(16);
        let layers = z.layers.max(1);
        ZsHost {
            format,
            depth: z.depth,
            stencil: z.stencil,
            depth_texel,
            stencil_at,
            layer_size,
            layers,
            size: layer_size * layers as usize,
        }
    }

    fn aspects(&self) -> vk::ImageAspectFlags {
        let mut a = vk::ImageAspectFlags::empty();
        if self.depth {
            a |= vk::ImageAspectFlags::DEPTH;
        }
        if self.stencil {
            a |= vk::ImageAspectFlags::STENCIL;
        }
        a
    }

    /// The pipeline's depth and stencil attachment formats.
    fn formats(&self) -> (vk::Format, vk::Format) {
        (
            if self.depth {
                self.format
            } else {
                vk::Format::UNDEFINED
            },
            if self.stencil {
                self.format
            } else {
                vk::Format::UNDEFINED
            },
        )
    }
}

fn vk_compare(c: Compare) -> vk::CompareOp {
    match c {
        Compare::Never => vk::CompareOp::NEVER,
        Compare::Less => vk::CompareOp::LESS,
        Compare::Equal => vk::CompareOp::EQUAL,
        Compare::LessOrEqual => vk::CompareOp::LESS_OR_EQUAL,
        Compare::Greater => vk::CompareOp::GREATER,
        Compare::NotEqual => vk::CompareOp::NOT_EQUAL,
        Compare::GreaterOrEqual => vk::CompareOp::GREATER_OR_EQUAL,
        Compare::Always => vk::CompareOp::ALWAYS,
    }
}

fn vk_stencil_op(o: StencilOp) -> vk::StencilOp {
    match o {
        StencilOp::Keep => vk::StencilOp::KEEP,
        StencilOp::Zero => vk::StencilOp::ZERO,
        StencilOp::Replace => vk::StencilOp::REPLACE,
        StencilOp::IncrementClamp => vk::StencilOp::INCREMENT_AND_CLAMP,
        StencilOp::DecrementClamp => vk::StencilOp::DECREMENT_AND_CLAMP,
        StencilOp::Invert => vk::StencilOp::INVERT,
        StencilOp::IncrementWrap => vk::StencilOp::INCREMENT_AND_WRAP,
        StencilOp::DecrementWrap => vk::StencilOp::DECREMENT_AND_WRAP,
    }
}

/// The stencil state of a draw with no stencil test.
const NO_STENCIL: StencilFace = StencilFace {
    compare: Compare::Always,
    fail: StencilOp::Keep,
    depth_fail: StencilOp::Keep,
    pass: StencilOp::Keep,
    read_mask: 0xff,
    write_mask: 0,
    reference: 0,
};

/// The stages of a draw pipeline's push constants, the address table: both
/// shaders read the same 16 bytes.
const PUSH_STAGES: vk::ShaderStageFlags = vk::ShaderStageFlags::from_raw(
    vk::ShaderStageFlags::VERTEX.as_raw() | vk::ShaderStageFlags::FRAGMENT.as_raw(),
);

/// The alignment of each uniform block in a job's buffer of them: at least
/// `minUniformBufferOffsetAlignment`, which Vulkan caps at 256.
const UNIFORM_ALIGN: usize = 256;

/// The words of the trace that give a submission's time on the device
/// (#1916, #1928): empty where the queue writes no timestamps.
fn on_device(took: super::cdm::SubmissionTime) -> String {
    took.device_ns.map_or_else(String::new, |ns| {
        format!(", {} us on the device", ns / 1000)
    })
}

/// A render target of a job: what guest memory holds, and the mapped buffer of
/// its host form, which the device loads it from and stores it into.
struct Staged {
    kept: Kept,
    buffers: TargetBuffers,
}

/// The mapped buffer of the host form of a kept target, and what stays on the
/// device with it.
struct TargetBuffers {
    /// The device loads the target from it and stores it into it.
    held: Allocation,
    /// `None` for a target that is copied in and back whole
    /// ([`stays_on_device`]).
    images: Option<TargetImages>,
}

/// The images of a target that stay on the device from one job to the next
/// (card #3205): a job copies into them the rows that are no longer those of
/// [`TargetBuffers::held`]. The log of written pages ([`PageLog`]) says which
/// the guest wrote since, and the write-back which the job before changed.
struct TargetImages {
    /// The colour attachment.
    attachment: Option<TargetImage>,
    /// The copy that a background program samples: the target before the job.
    before: Option<TargetImage>,
    /// Two words for each row of the target ([`Gpu::find_rows`]): the texels
    /// from the first that the job changed to the end of the row, and those
    /// from its start through the last. Both are 0 where it changed none.
    spans: Allocation,
}

impl TargetImages {
    fn kept(&self) -> impl Iterator<Item = &TargetImage> {
        self.attachment.iter().chain(&self.before)
    }

    fn kept_mut(&mut self) -> impl Iterator<Item = &mut TargetImage> {
        self.attachment.iter_mut().chain(&mut self.before)
    }
}

/// An image of a kept target, its layout between two jobs, and for each row
/// of its layers, one layer behind another, whether it is to be copied in
/// again.
struct TargetImage {
    made: MadeImage,
    usage: vk::ImageUsageFlags,
    layout: vk::ImageLayout,
    stale: Vec<bool>,
    /// Of an attachment, the view that the pass of its changed rows reads.
    raw: Option<RawView>,
}

/// A view of an attachment as unsigned words, in a descriptor set of its own.
struct RawView {
    view: vk::ImageView,
    pool: vk::DescriptorPool,
    set: vk::DescriptorSet,
}

impl TargetImage {
    /// The copies that bring the image to `target` in its buffer, and their
    /// bytes. The image is that after them.
    fn copies(&mut self, target: &Target) -> (Vec<vk::BufferImageCopy>, u64) {
        let row = target.packed_size() / self.stale.len();
        let height = target.height as usize;
        let mut out = Vec::new();
        let mut rows = 0;
        for (z, layer) in self.stale.chunks(height).enumerate() {
            let mut y = 0;
            for run in layer.chunk_by(|a, b| a == b) {
                if run[0] {
                    rows += run.len();
                    out.push(
                        vk::BufferImageCopy::default()
                            .buffer_offset(((z * height + y) * row) as u64)
                            .image_subresource(vk::ImageSubresourceLayers {
                                aspect_mask: vk::ImageAspectFlags::COLOR,
                                mip_level: 0,
                                base_array_layer: z as u32,
                                layer_count: 1,
                            })
                            .image_offset(vk::Offset3D {
                                x: 0,
                                y: y as i32,
                                z: 0,
                            })
                            .image_extent(vk::Extent3D {
                                width: target.width,
                                height: run.len() as u32,
                                depth: 1,
                            }),
                    );
                }
                y += run.len();
            }
        }
        if rows == self.stale.len() {
            self.layout = vk::ImageLayout::UNDEFINED;
        }
        self.stale.fill(false);
        (out, (rows * row) as u64)
    }
}

/// The least bytes of the host form of a target that stays on the device: the
/// CPU compares a smaller one in the time of a dispatch.
pub(super) const STAYS_FROM_BYTES: usize = 256 << 10;

/// The threads of a group of `shaders/changed-rows.comp` along each axis, one
/// for each texel.
const ROWS_GROUP: u32 = 8;

/// The push constants of that pass: two addresses, the texels of a row, the
/// rows of a layer and the words of a texel.
const ROWS_PUSH_BYTES: usize = 32;

/// The format of the view of an attachment of `target` as unsigned words, for
/// the texels of its host form that are 1, 2 or 4 of them.
fn words_format(target: &Target) -> Option<vk::Format> {
    let texels = target.width as usize * target.height as usize * target.view.layers as usize;
    match target.packed_size() / texels {
        4 => Some(vk::Format::R32_UINT),
        8 => Some(vk::Format::R32G32_UINT),
        16 => Some(vk::Format::R32G32B32A32_UINT),
        _ => None,
    }
}

/// Whether the image of `target` stays on the device from job to job and the
/// device finds the rows that a job changed: one of `from` bytes and more, of
/// one sample, with no metadata, whose texels are whole words. Any other is
/// copied in and back whole, and compared on the CPU.
pub(super) fn stays_on_device(target: &Target, from: usize) -> bool {
    target.view.samples == 1
        && target.view.resolve.is_none()
        && target.view.meta.is_none()
        && words_format(target).is_some()
        && target.packed_size() >= from
}

impl Staged {
    /// The bytes of the buffer of `target`: the host form of what the pass
    /// draws into.
    fn size(target: &Target) -> usize {
        target.attachment().packed_size()
    }

    /// The bytes of the buffer and the images of `target`.
    fn bytes(&self, target: &Target) -> usize {
        Self::size(target) * if self.buffers.images.is_some() { 3 } else { 1 }
    }

    /// Fill the buffer with the target as guest memory holds it: the load of a
    /// render, and of its run again in parts after a refusal (GD30 of GZ32l).
    ///
    /// # Safety
    ///
    /// The device does not use the buffer.
    unsafe fn fill(&self, target: &Target) {
        // SAFETY: the function's contract; the buffer maps this many bytes.
        let map =
            unsafe { std::slice::from_raw_parts_mut(self.buffers.held.map, Self::size(target)) };
        // G445: guest memory holds no samples of a target that takes a
        // resolve.
        match target.view.resolve {
            Some(_) => map.fill(0),
            None => map.copy_from_slice(self.kept.packed()),
        }
    }

    /// The next run copies the whole attachment in from the buffer: a run whose
    /// result is not stored drew into it.
    fn reload_attachment(&mut self) {
        if let Some(images) = &mut self.buffers.images
            && let Some(image) = &mut images.attachment
        {
            image.stale.fill(true);
        }
    }
}

/// The packed form that the write-back of a resolve stores (G445): the mean
/// of the samples of `drawn`, the packed form of the target's attachment,
/// inside the `extent` and the `layers` that the pass rendered. The pass
/// touches no pixel outside them, and those keep what guest memory holds,
/// `held`.
fn resolved_target(
    target: &Target,
    held: &[u8],
    drawn: &[u8],
    extent: (u32, u32),
    layers: u32,
) -> Vec<u8> {
    let mean = target.resolved(drawn);
    if (target.width, target.height) == extent && target.view.layers <= layers {
        return mean;
    }
    let mut packed = held.to_vec();
    target.copy_area(&mean, extent, layers, &mut packed);
    packed
}

/// A render's background program with its uniform buffer and its samplers,
/// each with its binding.
type BoundBackground<'a> = (&'a Background, &'a Allocation, &'a [(u32, vk::Sampler)]);

/// The images of a render that take a copy of guest RAM as colour images:
/// the `filled` first ones (the attachments and the copies a background
/// program loads) and the one-sample images from `wide_at` to `raw_at`.
/// The depth and stencil attachment between them has other aspects and its
/// own barrier: a barrier of the colour aspect on it is not valid Vulkan
/// (found with G41, card #2929).
pub(super) fn colour_copies(
    filled: usize,
    wide_at: usize,
    raw_at: usize,
) -> [std::ops::Range<usize>; 2] {
    [0..filled, wide_at..raw_at]
}

/// The images of `ranges`, in order.
fn images_of(
    images: &[(vk::Image, vk::ImageView, vk::DeviceMemory)],
    ranges: &[std::ops::Range<usize>],
) -> Vec<(vk::Image, vk::ImageView, vk::DeviceMemory)> {
    ranges
        .iter()
        .flat_map(|r| images[r.clone()].iter().copied())
        .collect()
}

/// What the submissions of a render gave (GZ32l): the last one's time,
/// the host's queries of the parts before the last, added, the last part's
/// number of a render in parts, and the budget of a render's steps after
/// the parts before the last.
struct Rendered {
    took: super::cdm::SubmissionTime,
    queries: Vec<u64>,
    part: Option<u32>,
    render_steps: u64,
    /// GD33 of GS1: the refusal by the render's count of a part before the
    /// last, after which nothing more of the render ran; `part` is its
    /// number. The refusal of the last part is the caller's to read.
    refused: Option<String>,
}

/// A run of a render in parts (GD29 of GZ32l, GD33 of GS1): the budget of
/// one thread's steps, which no part repeats (GD31), the start in parts,
/// counted from 0, and the most steps of one thread before it, 0 at the
/// first start (`cdm::first_render_part_of`).
#[derive(Clone, Copy, Debug)]
struct PartsRun {
    thread_steps: u64,
    start: u32,
    most: u64,
}

/// The words of a draw's status buffer after a submission (#1889, #1908,
/// #1916, GD30 of GZ32l).
#[derive(Clone, Copy, Debug)]
struct StepsStatus {
    /// A thread was refused: past its own budget or the render's count.
    over: bool,
    /// The render's count of chunks, with its carry.
    count: u64,
    /// The limit of the count, in chunks.
    limit: u32,
    /// The most chunks one thread of the render reached so far.
    most: u32,
}

/// The words of the status buffer at `status`, and the status word, the
/// count and its carry cleared for the next part of a render (GZ32l); the
/// word of the most chunks of a thread is kept, because it is the render's
/// so far.
///
/// # Safety
///
/// `status` is the mapped, host-coherent status buffer of
/// `translate::DRAW_STATUS_BYTES`, and the submission that wrote it has
/// been waited for.
unsafe fn take_steps_status(status: *mut u8) -> StepsStatus {
    use vmlab_hv_agx::translate::{
        DRAW_STATUS_CARRY, DRAW_STATUS_COUNT, DRAW_STATUS_LIMIT, DRAW_STATUS_MOST,
    };
    // SAFETY: the function's contract.
    unsafe {
        let at = |k: u64| status.add(k as usize).cast::<u32>();
        let word = std::ptr::read_volatile(at(0));
        let count = std::ptr::read_volatile(at(DRAW_STATUS_COUNT));
        let limit = std::ptr::read_volatile(at(DRAW_STATUS_LIMIT));
        // #1916: the carry of the count, so that a wrapped count is still
        // past its limit.
        let carry = std::ptr::read_volatile(at(DRAW_STATUS_CARRY));
        let most = std::ptr::read_volatile(at(DRAW_STATUS_MOST));
        for k in [0, DRAW_STATUS_COUNT, DRAW_STATUS_CARRY] {
            std::ptr::write_volatile(at(k), 0);
        }
        StepsStatus {
            over: word != 0,
            count: super::cdm::render_count(count, carry),
            limit,
            most,
        }
    }
}

/// G2120 (card #3561): the words of [`Gpu::next_part`] after those of the
/// translator in the status buffer: the predicate of the parts of a submission
/// after the first, the parts that are done, less the last one, and the chunks
/// of steps they took.
const STATUS_GO_ON: u64 = vmlab_hv_agx::translate::DRAW_STATUS_BYTES;
const STATUS_DONE: u64 = STATUS_GO_ON + 4;
const STATUS_CHUNKS: u64 = STATUS_GO_ON + 8;
const STATUS_BYTES: u64 = STATUS_GO_ON + 12;

/// Set the words of [`Gpu::next_part`] in the status buffer at `status` for a
/// submission of parts.
///
/// # Safety
///
/// `status` is a mapped, host-coherent status buffer of [`STATUS_BYTES`], and
/// no submission that uses it is pending.
unsafe fn set_parts_status(status: *mut u8) {
    for (at, word) in [(STATUS_GO_ON, 1), (STATUS_DONE, 0), (STATUS_CHUNKS, 0)] {
        // SAFETY: the function's contract.
        unsafe { std::ptr::write_volatile(status.add(at as usize).cast::<u32>(), word) }
    }
}

/// Draws the triangles of a draw in their groups (G2654) with the function it
/// is given, which draws the one of a number.
type InGroups<'a> = dyn FnMut(&dyn Fn(u32)) + 'a;

/// What the host writes for [`Gpu::places`] (G2654): the positions of the
/// vertices, and the status of the shaders that count their steps.
#[derive(Clone, Copy)]
struct Captured {
    positions: Allocation,
    status: Option<Allocation>,
}

/// The parts that ran of a submission of `parts` parts, and the chunks of
/// steps of all but the last of them.
///
/// # Safety
///
/// As for [`set_parts_status`], after the submission.
unsafe fn parts_run(status: *mut u8, parts: usize) -> (usize, u32) {
    // SAFETY: the function's contract.
    let at = |k: u64| unsafe { std::ptr::read_volatile(status.add(k as usize).cast::<u32>()) };
    let last = usize::from(at(STATUS_GO_ON) != 0);
    // The first part always runs, and none past the last.
    let ran = (at(STATUS_DONE) as usize + last).clamp(1, parts);
    (ran, at(STATUS_CHUNKS))
}

/// The most chunks one thread of the render reached so far, the word of
/// the status buffer at `status` that no part clears (GD33 of GS1).
///
/// # Safety
///
/// As for [`take_steps_status`].
unsafe fn steps_most(status: *mut u8) -> u32 {
    // SAFETY: the function's contract.
    unsafe {
        std::ptr::read_volatile(
            status
                .add(vmlab_hv_agx::translate::DRAW_STATUS_MOST as usize)
                .cast::<u32>(),
        )
    }
}

/// N3 of GZ33o (#2254): the word [`DRAW_STATUS_POINT`] of the status
/// buffer at `status`: the bits of the largest point size a vertex thread
/// wrote past the host's largest point, 0 for none.
///
/// # Safety
///
/// As for [`take_steps_status`].
///
/// [`DRAW_STATUS_POINT`]: vmlab_hv_agx::translate::DRAW_STATUS_POINT
unsafe fn point_status_bits(status: *mut u8) -> u32 {
    // SAFETY: the function's contract.
    unsafe {
        std::ptr::read_volatile(
            status
                .add(vmlab_hv_agx::translate::DRAW_STATUS_POINT as usize)
                .cast::<u32>(),
        )
    }
}

/// N3 of GZ33o (#2254): the refusal of a render whose draws of points
/// wrote a point size past `most`, the host's largest point
/// (`pointSizeRange`), which the host clamps without a word; `bits` is the
/// word of [`point_status_bits`]. Every draw of points that checks its size
/// is named, because the word is the render's.
fn point_refusal(plan: &Plan, bits: u32, most: f32, host: &str) -> Result<(), String> {
    if bits == 0 {
        return Ok(());
    }
    let draws: Vec<String> = plan
        .draws
        .iter()
        .enumerate()
        .filter(|(_, d)| plan.checks_points(d))
        .map(|(n, _)| n.to_string())
        .collect();
    Err(format!(
        "draw {} wrote a point size of {}, past {most}, the largest point of {host}, which would clamp it (N3 of GZ33o)",
        draws.join(", "),
        f32::from_bits(bits)
    ))
}

/// G2031 (card #3522): the refusal of a render whose status buffer holds
/// `word` at [`DRAW_STATUS_TEXTURE`]: a thread took the number of a texture from
/// a register, and the draw binds no texture of that number which the sample
/// can take. Every draw that checks its numbers is named, because the word is
/// the render's.
///
/// [`DRAW_STATUS_TEXTURE`]: vmlab_hv_agx::translate::DRAW_STATUS_TEXTURE
fn texture_number_refusal(plan: &Plan, word: u32) -> Result<(), String> {
    if word == 0 {
        return Ok(());
    }
    let draws: Vec<String> = plan
        .draws
        .iter()
        .enumerate()
        .filter(|(_, d)| plan.checks_textures(d))
        .map(|(n, _)| n.to_string())
        .collect();
    Err(format!(
        "a thread of draw {} took the number {} of a texture from a register, and the draw binds no texture there that the sample can take (G2031)",
        draws.join(", "),
        word - 1
    ))
}

/// G2210 (card #3571): the refusal of a render whose status buffer holds
/// `word` at [`DRAW_STATUS_CALL`]: a thread called a function through a register
/// that the probe of its draw did not find. Every draw that calls so is named,
/// because the word is the render's.
///
/// [`DRAW_STATUS_CALL`]: vmlab_hv_agx::translate::DRAW_STATUS_CALL
fn call_refusal(plan: &Plan, word: u32) -> Result<(), String> {
    if word == 0 {
        return Ok(());
    }
    let draws: Vec<String> = plan
        .draws
        .iter()
        .enumerate()
        .filter(|(_, d)| plan.checks_calls(d))
        .map(|(n, _)| n.to_string())
        .collect();
    Err(format!(
        "a thread of draw {} called the function at {:#x} through a register, which the probe of the draw did not name (G2210)",
        draws.join(", "),
        word & !1
    ))
}

/// GD34 of GS1: the words a refusal of a render that stores gains, which
/// name the parts that ran and stored before `part`, the refused one, a
/// render whose parts run from the start (GD30 of GZ32l).
fn stored_parts(part: Option<u32>) -> String {
    match part {
        None | Some(0) => {
            "; no part of the render ran before it, and nothing of it is in guest RAM (GD34)"
                .to_string()
        }
        Some(1) => "; part 0 of the render ran before it, and its stores are in guest RAM (GD34)"
            .to_string(),
        Some(n) => format!(
            "; parts 0 to {} of the render ran before it, and their stores are in guest RAM (GD34)",
            n - 1
        ),
    }
}

/// The limit of the render's count for the next part of a render in parts
/// (GZ32l), from the budget of a render's steps (`cdm::render_chunk_limit`).
///
/// # Safety
///
/// As for [`take_steps_status`].
unsafe fn set_steps_limit(status: *mut u8, render_steps: u64) {
    let limit = super::cdm::render_chunk_limit(render_steps);
    // SAFETY: the function's contract.
    unsafe {
        std::ptr::write_volatile(
            status
                .add(vmlab_hv_agx::translate::DRAW_STATUS_LIMIT as usize)
                .cast::<u32>(),
            limit,
        );
    }
}

/// GD28 of GZ31y (GU24): a render's count of steps in its debug line, in
/// whole chunks (the steps short of a chunk of each invocation are not
/// counted), the limit it ran under, and GZ32l the most steps of one
/// thread and the part of a render in parts. G2120: with the last part come
/// the parts of the submission, and the chunks of those before the last.
fn log_render_steps(
    plan: &Plan,
    took: super::cdm::SubmissionTime,
    words: &StepsStatus,
    part: Option<(u32, usize, u32)>,
) {
    let before = part.map_or(0, |(_, _, chunks)| u64::from(chunks));
    let chunk = 1u64 << vmlab_hv_agx::translate::RENDER_CHUNK_SHIFT;
    log::debug!(
        "apple/agx: a render of {} draws{} took {} us on the host{}, {} counted steps of a limit of {}, {} the most of a thread{}",
        plan.draws.len(),
        part.map_or_else(String::new, |(n, ran, _)| match ran {
            1 => format!(", part {n}"),
            _ => format!(", parts {} to {n}", n + 1 - ran as u32),
        }),
        took.host_ns / 1000,
        on_device(took),
        words.count.saturating_add(before).saturating_mul(chunk),
        u64::from(words.limit) * chunk,
        u64::from(words.most) * chunk,
        if words.over { ", refused" } else { "" }
    );
}

/// The refusal of a render whose status `words` say a thread was refused
/// (#1889, #1908): `Ok(Some)` by the render's count, which a render in
/// parts may answer (GD30 of GZ32l), `Err` by a thread's own budget of
/// `thread_steps`, which nothing repeats (GD31), `Ok(None)` when no
/// thread was refused. `part` names the part of a render in parts.
fn steps_refusal(
    plan: &Plan,
    words: &StepsStatus,
    thread_steps: u64,
    part: Option<u32>,
) -> Result<Option<String>, String> {
    if !words.over {
        return Ok(None);
    }
    let chunk = 1u64 << vmlab_hv_agx::translate::RENDER_CHUNK_SHIFT;
    let draws: Vec<String> = plan
        .draws
        .iter()
        .enumerate()
        .filter(|(_, d)| plan.counts_steps(d))
        .map(|(n, _)| n.to_string())
        .collect();
    let of = part.map_or_else(String::new, |n| {
        format!(" in part {n} of their render (GZ32l)")
    });
    if words.count > u64::from(words.limit) {
        // #1908: the render's count, which overdraw reaches.
        return Ok(Some(format!(
            "the threads of draw {} ran past the {} steps of their render in one submission (#1908){of}",
            draws.join(", "),
            u64::from(words.limit) * chunk
        )));
    }
    Err(format!(
        "a thread of draw {} ran past its {thread_steps} steps of one submission (#1889){of}: a fragment thread does not go on in a later submission (GD31 of GZ32l), and the host would run it past its time of a submission",
        draws.join(", ")
    ))
}

/// The first of the two timestamps of a submission of kernels in the
/// renderer's pool (#1916), and of a render's (#1928). Each submission is
/// waited for before the next is recorded, so one pair each is enough.
const KERNEL_TIMESTAMPS: u32 = 0;
const RENDER_TIMESTAMPS: u32 = 2;

/// The most draw pipelines the renderer keeps (GR8, GD7): a job that would
/// pass it drops the cache first, and a job of more distinct pipelines than
/// this is refused by name.
pub const MAX_DRAW_PIPELINES: usize = 256;
/// The words of a module from which a host takes a notable part of a second for
/// its pipeline (G1613): two or more of them are built side by side.
const LONG_SHADER: usize = 50_000;

/// From one set of a probe to the next in the buffer of a pass: no two are in
/// one line of a cache, as each has atomic operations of many threads.
const PROBE_STRIDE: u64 = PROBE_BYTES.next_multiple_of(256);

/// The buffers of a job's draws: every shader's uniforms in one buffer, every
/// draw's indices in another, and the push constants of the address table.
#[derive(Default)]
struct DrawBuffers {
    uniforms: vk::Buffer,
    /// Where each shader's uniforms are, by its index in the plan.
    uniform_offsets: Vec<usize>,
    /// Where the records of each shader for the general one are in the same buffer
    /// (card #3736).
    record_offsets: Vec<usize>,
    indices: vk::Buffer,
    /// Where each indexed draw's indices are, by draw.
    index_offsets: Vec<u64>,
    /// The device addresses of the address table and of sixteen zero bytes.
    push: [u8; 16],
    /// GZ10d: the buffer the textures are uploaded from, each texture's
    /// image, and for each shader of the plan the view of each texture it
    /// samples and each of its samplers, in the order of its bindings.
    texture_staging: vk::Buffer,
    /// G448: where each texture's bytes are in that buffer, mapped.
    texture_maps: Vec<*mut u8>,
    textures: Vec<SampledImage>,
    shader_views: Vec<Vec<vk::ImageView>>,
    shader_samplers: Vec<Vec<vk::Sampler>>,
    /// GZ23: for each shader the host sampler of each entry of the job's
    /// sampler heap it indexes, or nothing.
    shader_heaps: Vec<Vec<vk::Sampler>>,
    /// GZ24: for each shader the view of each element of its table of
    /// computed textures, or nothing.
    shader_tables: Vec<Vec<vk::ImageView>>,
    /// GZ28v: for each shader the host sampler of each element of its
    /// table of computed samplers, or nothing.
    shader_table_samplers: Vec<Vec<vk::Sampler>>,
    /// GZ24: each draw's push constants: the address table's two words,
    /// then for a draw with a computed texture the device address of its
    /// table's keys and that of its probe's buffer, then for a draw that
    /// counts its steps the budget of a thread and the address of the
    /// status word (#1889).
    draw_push: Vec<[u8; GENERAL_PUSH_BYTES as usize]>,
    /// #1889: the word a thread of a draw past its budget of steps sets,
    /// mapped, when a draw's shader counts its steps.
    steps_status: Option<*mut u8>,
    /// G2120: that buffer and its device address, for [`Gpu::next_part`].
    parts_status: Option<(vk::Buffer, u64)>,
    /// N3 of GZ33o (#2254): the same status buffer, mapped, when a draw
    /// of points checks its point size; its word [`DRAW_STATUS_POINT`] is
    /// the largest size past the host's largest point.
    ///
    /// [`DRAW_STATUS_POINT`]: vmlab_hv_agx::translate::DRAW_STATUS_POINT
    point_status: Option<*mut u8>,
    /// G2031: the same status buffer, mapped, when a draw's shader checks the
    /// number of a texture that it takes from a register.
    texture_status: Option<*mut u8>,
    /// G2210: the same status buffer, mapped, when a draw's fragment shader
    /// checks the function that it calls through a register.
    call_status: Option<*mut u8>,
    /// GZ24: each draw's probe buffer, mapped, and its bytes: the set and
    /// the lost count of a probe, the miss count of a real draw.
    probes: Vec<Option<(*mut u8, usize)>>,
    /// The sets of a probe where they are in the card's own memory, with the
    /// buffer that the CPU reads, which takes them at the end of the pass, and
    /// their bytes (G2676, card #3645): each sample of each pixel has eight
    /// atomic operations on its set, which went over the bus one by one.
    sets: Option<(vk::Buffer, vk::Buffer, u64)>,
    /// GZ24: the pass is a probe's: colour, depth and stencil writes off.
    probe: bool,
}

/// G448: for each draw the textures that are converted again before it
/// ([`Plan::refreshes`]), and what writes their bytes as guest memory holds
/// them now into the job's texture buffer.
struct Refresh<'a> {
    before: &'a [Vec<usize>],
    convert: &'a mut dyn FnMut(&[usize]) -> VkResult<()>,
}

/// G2395 (card #3597): the most passes of one job of whose draws miss
/// textures at computed offsets. Each pass can find those that the texels of
/// the pass before lead to.
const MAX_MISSED_PASSES: u32 = 4;
/// The most times that a job starts again to name the samples of a program's
/// calls apart (N1 of card #3598): one start for each such program.
const MAX_STARTS: u32 = 16;

/// Which pass a render is (GZ24): the job's, or the probe of its draws
/// with a computed texture, which writes nothing back and gives each
/// draw's set.
pub enum Pass<'a> {
    /// The job's. G2395 (card #3597): with a list, a pass whose draws miss a
    /// texture at a computed offset writes nothing back and leaves the keys
    /// here, for a pass with a fuller table; without one the misses are zero.
    Real(Option<&'a mut Vec<draw::Probed>>),
    /// The keys that the probe found, and the plan whose draws come after it, as
    /// far as it is known: its pipelines are built beside those of the probe
    /// ([`draw::ahead`]).
    Probe(&'a mut Vec<draw::Probed>, Option<&'a Plan>),
}

impl Pass<'_> {
    /// Whether a real pass missed textures and runs again (G2395).
    fn runs_again(&self) -> bool {
        matches!(self, Pass::Real(Some(missed)) if !missed.is_empty())
    }
}

/// The host image of a texture of a job, and the copies that fill it from
/// the job's texture buffer.
struct SampledImage {
    image: vk::Image,
    /// Colour, or depth for the depth image of a comparison (GZ28k).
    aspect: vk::ImageAspectFlags,
    levels: u32,
    layers: u32,
    copies: Vec<vk::BufferImageCopy>,
    /// Whether the image keeps what the copies leave (card #3169): it is one
    /// of an earlier job, which holds the texture's other rows. With no copy
    /// it holds the texture.
    keeps: bool,
    /// GZ26b2d: a multisampled texture, which the copies fill through.
    ms: Option<MsTexture>,
}

/// The one-sample image a multisampled texture of a draw is filled from
/// (GZ26b2d), as a multisampled target is (GZ26b2c): its packed form, a
/// pixel's samples side by side, which the copies write, and for each
/// layer the raw view of the texture's layer that the upload pass writes
/// and the view of the one-sample image's layer that it reads.
struct MsTexture {
    wide: vk::Image,
    raw: vk::Format,
    width: u32,
    height: u32,
    samples: u32,
    layers: Vec<(vk::ImageView, vk::ImageView)>,
}

/// One pass of a multisampled target (GZ26b2c): its pipeline and set, the
/// view it writes and its size, whether it is the read-back, and the
/// samples of the target.
#[derive(Clone, Copy)]
struct MsPass {
    pipeline: vk::Pipeline,
    set: vk::DescriptorSet,
    view: vk::ImageView,
    width: u32,
    height: u32,
    back: bool,
    samples: u32,
}

/// What an image was made with ([`Gpu::image_of`]): one of the same serves in
/// the place of a new one.
#[derive(Clone, Copy, PartialEq)]
struct ImageKey {
    format: vk::Format,
    width: u32,
    height: u32,
    layers: u32,
    array: bool,
    usage: vk::ImageUsageFlags,
    aspects: vk::ImageAspectFlags,
    samples: u32,
    words: Option<vk::Format>,
}

/// The images that a later job may take: those of [`Gpu::image_of`] and those
/// of [`Gpu::sampled_image`].
#[derive(Clone, Copy, PartialEq)]
enum SpareImage {
    Made(ImageKey),
    Sampled(HostImage),
}

impl SpareImage {
    #[cfg(test)]
    fn aspects(&self) -> vk::ImageAspectFlags {
        match self {
            SpareImage::Made(key) => key.aspects,
            SpareImage::Sampled(h) => h.aspect(),
        }
    }
}

/// Images with their views and memory, which a job makes and destroys.
type Made = Vec<MadeImage>;
/// An image, its view and its memory.
type MadeImage = (vk::Image, vk::ImageView, vk::DeviceMemory);

/// The optional features of sampling the device has, enabled where it has
/// them (GZ10d).
#[derive(Clone, Copy, Debug, Default)]
struct Features {
    /// `samplerAnisotropy`, with `maxSamplerAnisotropy`.
    anisotropy: Option<f32>,
    /// `samplerMirrorClampToEdge`.
    mirror_clamp: bool,
    /// `imageCubeArray`.
    cube_array: bool,
    /// `VK_EXT_custom_border_color` with `customBorderColorWithoutFormat`.
    custom_border: bool,
    /// `VK_EXT_non_seamless_cube_map`: a sampler of a cube that filters
    /// within one face (GZ28q).
    non_seamless: bool,
    /// `shaderSampledImageArrayDynamicIndexing`: the array of the sampler
    /// heap (GD19, GZ23).
    dynamic_indexing: bool,
    /// `shaderStorageImageReadWithoutFormat` and `...WriteWithoutFormat`:
    /// the storage images of a kernel (GZ16, GH10).
    storage_without_format: bool,
    /// `VK_EXT_provoking_vertex` with `provokingVertexLast` (GZ9c).
    provoking_last: bool,
    /// `depthBiasClamp` (GZ9c).
    depth_bias_clamp: bool,
    /// `VK_EXT_depth_bias_control` with `floatRepresentation`: a depth
    /// bias whose constant is an offset in depth units, the hardware's
    /// integer formula, which any job whose `isp_ctl` has
    /// [`zs::DBIAS_IS_INT`] takes, whatever its depth format (GZ25d,
    /// GZ25e); with `depthBiasExact`, `exact`.
    depth_bias_float: bool,
    depth_bias_exact: bool,
    /// `fragmentStoresAndAtomics`, `shaderBufferInt64Atomics` and
    /// `shaderSampledImageArrayNonUniformIndexing`: a texture at a computed
    /// offset in a fragment shader, its probe and its table (GZ24).
    computed: bool,
    /// `vertexPipelineStoresAndAtomics`: the same in a vertex shader.
    vertex_stores: bool,
    /// `fragmentStoresAndAtomics`: a fragment or background program that
    /// writes a spilled render target by address (GZ26b3), and the status
    /// word a fragment shader's thread past its budget of steps sets
    /// (#1889).
    fragment_stores: bool,
    /// `occlusionQueryPrecise`: the exact count of a counting occlusion
    /// query (GD21, GZ25).
    occlusion_precise: bool,
    /// GZ33i (C10 of GZ33d): the software Vulkan, whose filter of an 8-bit
    /// unorm image rounds the result to 8 bits: a sampled texture of one or
    /// two such channels is a host image of 16-bit channels
    /// ([`sampling::widened_unorm8`]).
    widen_unorm8: bool,
    /// `shaderOutputLayer` and `shaderOutputViewportIndex`: `Layer` from a
    /// vertex shader, the background program's of a layered render pass
    /// and a draw's that writes the layer (GZ26b2b).
    output_layer: bool,
    /// `maxClipDistances` when the device has `shaderClipDistance`, else
    /// 0: the user clip distances of a draw's vertex shader (GZ31k).
    clip_distances: u32,
    /// `depthClamp`: a draw that clamps its depth (GZ31k).
    depth_clamp: bool,
    /// `VK_EXT_depth_clip_enable`: a draw whose depth clip is not the
    /// opposite of its depth clamp (GZ31k).
    depth_clip_enable: bool,
    /// `VK_EXT_line_rasterization` with `bresenhamLines`: a draw of
    /// Bresenham lines (GZ31k).
    bresenham: bool,
    /// `VK_EXT_graphics_pipeline_library`, whose parts link fast and may name
    /// their varyings each for itself: the part that the draws with one long
    /// fragment shader share (G2711).
    pipeline_parts: bool,
    /// `fillModeNonSolid`: a draw of triangles in the polygon mode `Line`
    /// or `Point` (GZ31k).
    fill_non_solid: bool,
    /// `wideLines`, with the most of `lineWidthRange`: a draw of lines
    /// wider than one pixel (GZ31k).
    wide_lines: Option<f32>,
    /// GZ34a: the components a vertex of a geometry shader takes in and
    /// gives out, the smaller of `maxGeometryInputComponents` and
    /// `maxGeometryOutputComponents`; 0 without `geometryShader`. A line
    /// wider than [`Features::wide_lines`] is drawn in parts by one.
    geometry_components: u32,
    /// `maxGeometryOutputComponents`; 0 without `geometryShader`.
    geometry_outputs: u32,
    /// `scalarBlockLayout`, taken for the general shader alone (card #3736).
    scalar_layout: bool,
    /// The most of `pointSizeRange`: a point the host draws larger than
    /// that it clamps, so a draw of points the guest writes larger is
    /// refused by name (N3 of GZ33o, #2254).
    point_size_max: f32,
    /// `multiViewport`, with `maxViewports`: a draw of several viewports
    /// (GZ28d).
    multi_viewport: Option<u32>,
    /// `maxColorAttachments` (GH14).
    colour_attachments: u32,
    /// `sampleRateShading`: `SampleId` in a fragment shader, which the
    /// upload of a multisampled attachment runs on, and a translated
    /// program that writes single samples (GZ26b2c).
    sample_rate_shading: bool,
    /// `framebufferColorSampleCounts` (GZ26b2c). The integer formats of the
    /// passes are checked by their image format properties.
    ms_counts: vk::SampleCountFlags,
    /// `VK_EXT_conditional_rendering`: the device itself leaves out the parts
    /// of a render that may not run (G2120, [`Gpu::next_part`]).
    conditional: bool,
    /// `VK_EXT_transform_feedback`: the positions of a draw's vertices, for the
    /// triangles that need no barrier between them (G2654, [`Gpu::measure`]).
    capture: bool,
    /// `VK_EXT_shader_stencil_export`: the upload of a multisampled stencil
    /// attachment writes each sample's stencil from a shader (GZ26b2d).
    stencil_export: bool,
    /// The widest one-sample image a multisampled attachment moves
    /// through, `maxImageDimension2D` and `maxFramebufferWidth`
    /// (GZ26b2c).
    max_width: u32,
    /// The input attachments one fragment shader may read: the smaller of
    /// `maxPerStageDescriptorInputAttachments` and
    /// `maxDescriptorSetInputAttachments` (GH3, GH14).
    input_attachments: u32,
    /// `maxPerStageDescriptorSamplers` and `maxDescriptorSetSamplers`, the
    /// smaller ([`draw::check_sampler_count`]).
    stage_samplers: u32,
    /// `VK_KHR_maintenance8` and `shaderImageGatherExtended`: `Offset`, a
    /// texel offset the shader computes, on a sample that is not a gather
    /// (GZ28c, `translate::Interface::sample_offsets`).
    sample_offsets: bool,
    /// The quad operations of a subgroup in the fragment stage: the swap of
    /// a quad (G377, `translate::Interface::quad_swaps`).
    quad_swaps: bool,
    /// `shaderFloat64`: the planes of a draw's varyings (G1180).
    float64: bool,
    /// `geometryShader`: `PrimitiveId` in a fragment shader, a binding of
    /// coefficient source 3 (GZ30e, `translate::Interface::primitive_id`).
    primitive_id: bool,
    /// `VK_KHR_shader_fma` and `shaderFmaFloat32`: a translated module's
    /// `Fma` is the fused `OpFmaKHR` (GZ31w, `spirv::fuse_fma`).
    fused_fma: bool,
    /// `shaderSignedZeroInfNanPreserveFloat32`, a property of Vulkan 1.2's
    /// float controls: a translated module keeps its
    /// `SignedZeroInfNanPreserve` (GZ31w, R3). Without it the module goes
    /// to the host without the mode, or is refused where its result
    /// depends on the mode (GZ32d, `spirv::without_float_preserve`).
    float_preserve: bool,
    /// `shaderFloat16` with `shaderDenormPreserveFloat16`,
    /// `shaderRoundingModeRTEFloat16` and
    /// `shaderSignedZeroInfNanPreserveFloat16`: the host converts halves as a
    /// module asks (G2271, `translate::Bindings::native_halves`).
    native_halves: bool,
    /// `shaderFmaFloat16` beside `shaderFloat16` (G1613,
    /// `translate::Bindings::native_half_fma`).
    native_half_fma: bool,
    /// The device is a card with a memory of its own ([`Reads::Shaders`]).
    own_memory: bool,
    /// How the host bounds an image access outside its image (GZ31v, S5,
    /// [`robust_images`]).
    robust_images: RobustImages,
}

/// GZ31v (S5): the robustness the host device's images are created under.
/// Mesa's Vulkan driver leaves the bounds of an image access to the
/// hardware, which reads zero and writes nothing outside the image: it
/// sends a texel fetch or image load at a layer or level past the view,
/// and any access of a texel buffer or a multisampled store past its
/// image, to the coordinate 0xFFF0 (`agx_nir_lower_texture.c`,
/// `libagx_lower_txf_robustness`), "hardware-level robustness2
/// behaviour". The translation keeps that coordinate, so without a
/// robustness feature the host's result is undefined: lavapipe reads
/// zero, a GPU that clamps an array layer reads a texel of the last layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum RobustImages {
    /// Neither feature: the host's own behaviour outside an image.
    #[default]
    None,
    /// `robustImageAccess` (Vulkan 1.3): zero, or an alpha of one.
    Access,
    /// `robustImageAccess2` of `VK_EXT_robustness2`: zero, the hardware's.
    Access2,
}

/// The [`RobustImages`] of a host device: `robustImageAccess2` where it has
/// `VK_EXT_robustness2` (`robustness2`) with the feature (`access2`), else
/// `robustImageAccess` where it has that (`access`).
pub(crate) fn robust_images(robustness2: bool, access2: bool, access: bool) -> RobustImages {
    if robustness2 && access2 {
        RobustImages::Access2
    } else if access {
        RobustImages::Access
    } else {
        RobustImages::None
    }
}

/// `VkPhysicalDeviceMaintenance8FeaturesKHR` (GZ28c), which the `ash` of
/// the workspace (Vulkan 1.3.281) predates: the structure as the Vulkan
/// headers declare it, chained as `ash` chains its own.
#[repr(C)]
#[derive(Clone, Copy)]
struct Maintenance8Features {
    s_type: vk::StructureType,
    p_next: *mut c_void,
    maintenance8: vk::Bool32,
}

/// `VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MAINTENANCE_8_FEATURES_KHR`.
const MAINTENANCE_8_FEATURES: vk::StructureType = vk::StructureType::from_raw(1_000_574_000);
/// `VK_KHR_MAINTENANCE_8_EXTENSION_NAME`.
const MAINTENANCE_8_NAME: &CStr = c"VK_KHR_maintenance8";

impl Maintenance8Features {
    fn new(maintenance8: bool) -> Self {
        Maintenance8Features {
            s_type: MAINTENANCE_8_FEATURES,
            p_next: std::ptr::null_mut(),
            maintenance8: maintenance8.into(),
        }
    }
}

// SAFETY: the layout of `VkPhysicalDeviceMaintenance8FeaturesKHR`, an
// `sType` and a `pNext` first as every structure of a chain has.
unsafe impl vk::ExtendsPhysicalDeviceFeatures2 for Maintenance8Features {}
// SAFETY: as above.
unsafe impl vk::ExtendsDeviceCreateInfo for Maintenance8Features {}

/// `VkPhysicalDeviceShaderFmaFeaturesKHR` (GZ31w), which the `ash` of the
/// workspace predates too.
#[repr(C)]
#[derive(Clone, Copy)]
struct ShaderFmaFeatures {
    s_type: vk::StructureType,
    p_next: *mut c_void,
    float16: vk::Bool32,
    float32: vk::Bool32,
    float64: vk::Bool32,
}

/// `VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FMA_FEATURES_KHR`.
const SHADER_FMA_FEATURES: vk::StructureType = vk::StructureType::from_raw(1_000_579_000);
/// `VK_KHR_SHADER_FMA_EXTENSION_NAME`.
const SHADER_FMA_NAME: &CStr = c"VK_KHR_shader_fma";

impl ShaderFmaFeatures {
    fn new(float32: bool, float16: bool) -> Self {
        ShaderFmaFeatures {
            s_type: SHADER_FMA_FEATURES,
            p_next: std::ptr::null_mut(),
            float16: float16.into(),
            float32: float32.into(),
            float64: vk::FALSE,
        }
    }
}

// SAFETY: the layout of `VkPhysicalDeviceShaderFmaFeaturesKHR`, an `sType`
// and a `pNext` first as every structure of a chain has.
unsafe impl vk::ExtendsPhysicalDeviceFeatures2 for ShaderFmaFeatures {}
// SAFETY: as above.
unsafe impl vk::ExtendsDeviceCreateInfo for ShaderFmaFeatures {}

/// The layers a fragment job's render pass draws (GZ26b2b): those of its
/// vertex job's tiling parameters (`vertex`, [`super::queue::layers_of`]),
/// or of the fewest layered view when the render has no vertex stream.
/// A layered end-of-tile program (`layered`, the stores' `2d_array`) draws
/// every layer of the render, each no more than every view holds; one
/// that stores one layer draws one, and a render of more layers is
/// refused by name. The layers of a view past the render's are loaded and
/// stored back unchanged. GZ31e: a render that stores no render target
/// (a depth or stencil buffer alone) has no store to be of one layer or of
/// layers, so it draws the layers of its vertex job.
pub fn render_layers(
    targets: &[Target],
    layered: bool,
    vertex: Option<u32>,
) -> Result<u32, String> {
    let fewest = targets.iter().map(|t| t.view.layers).min().unwrap_or(1);
    if targets.is_empty() {
        return Ok(vertex.unwrap_or(1).max(1));
    }
    if !layered {
        return match vertex {
            Some(n) if n > 1 => Err(format!(
                "a render of {n} layers whose end-of-tile program stores one layer"
            )),
            _ => Ok(1),
        };
    }
    let n = vertex.unwrap_or(fewest);
    if n == 0 || n > fewest {
        return Err(format!(
            "a render of {n} layers into a render target view of {fewest}"
        ));
    }
    Ok(n)
}

/// The host check of a job's colour attachments (GH14): the attachments
/// by render target number, `slots` of them (the highest stored target's
/// number and one), must fit `maxColorAttachments`, and each draw's
/// fragment shader that reads the tile (GH3) reads its attachments as
/// input attachments, which must fit the device's input attachments of
/// one shader. A job past either is refused by name, before anything is
/// recorded.
pub fn host_attachments(
    name: &str,
    slots: usize,
    reads: impl IntoIterator<Item = usize>,
    colour: u32,
    input: u32,
) -> Result<(), String> {
    if slots > colour as usize {
        return Err(format!(
            "{slots} colour attachments, past the {colour} of {name}'s maxColorAttachments (GH14)"
        ));
    }
    for (n, read) in reads.into_iter().enumerate() {
        if read > input as usize {
            return Err(format!(
                "draw {n} reads the tile of {read} attachments, past the {input} input attachments of one shader on {name} (GH3, GH14)"
            ));
        }
    }
    Ok(())
}

/// What [`host_lines`] takes of a draw that draws lines (GZ34a).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HostLines<'a> {
    /// The guest's width, in pixels.
    pub width: f32,
    /// Bresenham lines ([`draw::Raster::bresenham`]).
    pub bresenham: bool,
    /// The width and height of each of the draw's viewports (GZ34d).
    pub viewports: &'a [(f32, f32)],
    /// The vertex shader writes the layer and the viewport, and whether
    /// it writes them again where a geometry shader reads them
    /// (`draw::Shader::layer_varying`, GZ34d).
    pub layer: Option<bool>,
    /// The components of a vertex of the vertex shader's outputs: the
    /// position, the user varyings, the clip distances and the float of
    /// the layer and viewport.
    pub components: u32,
}

/// The host check of the width of a draw's lines (GZ31k, GZ33t, GZ34a),
/// and how the host draws them: whole (`None`), or, for Bresenham lines
/// wider than the host's widest (the most of `lineWidthRange`,
/// `wide_lines`), in parts ([`LineParts`]) by a geometry shader of
/// `geometry` components a vertex ([`Features::geometry_components`]),
/// each part in a viewport of its own of the host's `viewports`
/// (`maxViewports` with `multiViewport`).
/// The guest's driver states a wider range than some hosts (Mesa's Vulkan
/// driver 16 pixels, RADV 8, K6 of GZ33n). A line wider than one pixel
/// needs `wideLines`, and what the parts cannot give exactly is refused by
/// name, before anything is recorded: lines that are not Bresenham lines
/// (a run across the minor axis is the rule of a Bresenham line alone), a
/// host without `geometryShader` or with fewer components than the
/// vertex shader gives out, or with fewer viewports than the parts take,
/// and a vertex shader that writes the layer and the viewport but not
/// again where the geometry shader reads them.
///
/// GZ34d: the parts are drawn in the draw's first viewport, which every
/// line of a draw whose vertex shader picks none lands in; where it picks
/// one, in each of the draw's viewports, `2 * parts` host viewports for
/// each, and the geometry shader writes the layer. A draw of 16 pixels
/// wide lines on RADV (8, two parts, `maxViewports` 16) takes at most 4
/// such viewports.
pub fn host_lines(
    name: &str,
    lines: Option<HostLines<'_>>,
    wide_lines: Option<f32>,
    geometry: u32,
    viewports: Option<u32>,
) -> Result<Option<LineParts>, String> {
    let Some(l) = lines else {
        return Ok(None);
    };
    let most = match wide_lines {
        None if l.width != 1.0 => {
            return Err(format!(
                "a draw of lines {} pixels wide, which needs wideLines, which {name} lacks (GZ31k)",
                l.width
            ));
        }
        None => return Ok(None),
        Some(most) => most,
    };
    let past = |why: String| {
        Err(format!(
            "a draw of lines {} pixels wide, past the {most} of {name}'s lineWidthRange, {why} (GZ34a)",
            l.width
        ))
    };
    let views = match l.layer {
        Some(_) => l.viewports,
        None => &l.viewports[..l.viewports.len().min(1)],
    };
    let Some(parts) = LineParts::of(l.width, most, views) else {
        return Ok(None);
    };
    if !l.bresenham {
        return past("which are not Bresenham lines, the only lines drawn in parts".into());
    }
    if geometry == 0 {
        return past(format!(
            "which drawing them in parts needs geometryShader, which {name} lacks"
        ));
    }
    if l.components > geometry {
        return past(format!(
            "whose vertex shader gives out {} components, past the {geometry} of a geometry shader on {name}, which draws them in parts",
            l.components
        ));
    }
    if views.len() > vmlab_hv_agx::translate::MAX_LINE_VIEWS
        || viewports.is_none_or(|v| v < parts.viewports())
    {
        return past(format!(
            "which drawing them in parts needs multiViewport and {} viewports, {} for each of {} of the draw's, which {name} lacks",
            2 * parts.count() * views.len() as u32,
            2 * parts.count(),
            views.len()
        ));
    }
    if l.layer == Some(false) {
        return past(
            "whose vertex shader writes the layer and the viewport at no place the geometry shader that draws them in parts reads".into(),
        );
    }
    Ok(Some(parts))
}

/// The host viewports of a draw of lines in `parts` (GZ34a): the draw's
/// viewports of `views` (GZ34d: the first [`LineParts::views`]), each
/// moved as [`LineParts::viewport`] says, with its scissor, which does not
/// move.
pub fn line_views(parts: &LineParts, views: &draw::Views) -> draw::Views {
    if views.0.len() < parts.views as usize || views.1.len() < parts.views as usize {
        return views.clone();
    }
    (0..parts.viewports())
        .map(|at| {
            let (view, (x, y)) = parts.viewport(at);
            let (v, s) = (&views.0[view as usize], views.1[view as usize]);
            (
                draw::Viewport {
                    x: v.x + x,
                    y: v.y + y,
                    ..*v
                },
                s,
            )
        })
        .unzip()
}

/// What [`Gpu::select`] found and made.
struct Selected {
    physical: vk::PhysicalDevice,
    name: String,
    family: u32,
    device: ash::Device,
    dmabuf: bool,
    host_pointer: bool,
    host_align: u64,
    window: u64,
    limits: ComputeLimits,
    local_read: bool,
    features: Features,
}

/// The device's limits of a thread group (GH7): `maxComputeWorkGroupSize`,
/// `maxComputeWorkGroupInvocations` and `maxComputeSharedMemorySize`.
#[derive(Clone, Copy, Debug, Default)]
struct ComputeLimits {
    size: [u32; 3],
    invocations: u32,
    /// `maxComputeSharedMemorySize` (GZ15, GD11).
    shared: u32,
}

/// The Vulkan device of the renderer.
pub struct Gpu {
    entry: ash::Entry,
    instance: ash::Instance,
    physical: vk::PhysicalDevice,
    device: HostDevice,
    queue: vk::Queue,
    pool: vk::CommandPool,
    fence: vk::Fence,
    name: String,
    imported: Vec<Imported>,
    /// Why each way that was tried imported a region not.
    import_failures: Vec<String>,
    windows: Vec<Window>,
    memories: Vec<vk::DeviceMemory>,
    vert: vk::ShaderModule,
    /// The layered vertex shader of the background program (GZ26b2b), or
    /// null where the device has no `shaderOutputLayer`.
    vert_layered: vk::ShaderModule,
    frag: vk::ShaderModule,
    layout: vk::PipelineLayout,
    pipelines: HashMap<Vec<vk::Format>, vk::Pipeline>,
    /// The upload and the read-back of a multisampled attachment
    /// (GZ26b2c, `shaders/spread.frag`, `gather.frag`), null where the
    /// device has no `sampleRateShading`: their modules, the set layout
    /// of their one sampled image, their pipeline layout with the sample
    /// count as a push constant, and their pipelines by the raw format
    /// ([`raw_format`]), the samples and the direction (`true` the
    /// read-back).
    spread: vk::ShaderModule,
    gather: vk::ShaderModule,
    ms_set_layout: vk::DescriptorSetLayout,
    ms_layout: vk::PipelineLayout,
    ms_pipelines: HashMap<(vk::Format, u32, bool), vk::Pipeline>,
    /// The upload and the read-back of a multisampled depth and stencil
    /// attachment (GZ26b2d, `shaders/zs-*.frag`), null where the device
    /// has no `sampleRateShading` (and the stencil's upload where it has
    /// no `VK_EXT_shader_stencil_export`), with their pipelines by the
    /// format of the attachment they write, the samples and the pass.
    zs_spread_depth: vk::ShaderModule,
    zs_spread_stencil: vk::ShaderModule,
    zs_gather_depth: vk::ShaderModule,
    zs_gather_stencil: vk::ShaderModule,
    zs_pipelines: HashMap<(vk::Format, vk::Format, u32, ZsPass), vk::Pipeline>,
    /// The pipelines of translated background programs, by their SPIR-V,
    /// attachment formats, layers and samples (GD7: a cache).
    guest: HashMap<GuestKey, GuestPipeline>,
    /// The pipelines of draws (GZ7c, GD7: a cache).
    draws: HashMap<DrawKey, DrawPipeline>,
    /// The pipelines of draws that are built beside the jobs (G2670).
    builds: Builds<DrawKey, DrawPipeline>,
    /// From how many words of a shader on; `None` for a job that nobody starts
    /// again ([`Renderer::run`]).
    beside: Option<usize>,
    /// The long fragment shaders that are compiled alone (G2711), and from how
    /// many words on.
    parts: Arc<ShaderParts>,
    part_from: usize,
    /// What the job that runs waits for, when it ended with [`BUILDS`].
    waits: Option<Built>,
    /// What fills the cache of the host's driver beside the jobs, and keeps the
    /// list for it (card #3698); `None` without a list.
    fill: Option<fill::Fill>,
    /// The threads that compile the general shader (card #3736).
    compiling: Option<compiling::Compiling>,
    /// The submissions of the job with the general shader, those of its probes
    /// too.
    general_times: Vec<super::cdm::SubmissionTime>,
    /// `vkCmdSetDepthBias2EXT`, where the device has the float
    /// representation of a depth bias (GZ25d).
    depth_bias2: Option<ash::ext::depth_bias_control::Device>,
    /// G2120: `VK_EXT_conditional_rendering`, where the device has it.
    conditional: Option<ash::ext::conditional_rendering::Device>,
    /// G2654: `VK_EXT_transform_feedback`, where the device has it.
    capture: Option<ash::ext::transform_feedback::Device>,
    /// The pipelines of kernels, by their SPIR-V, which holds the local
    /// size (GZ14c, GD7: a cache).
    kernels: HashMap<Vec<u32>, kernels::KernelPipeline>,
    /// G3120: the kernels that are built while the launches run.
    kernel_builds: kernels::KernelBuilds,
    /// The pipelines of the modules that resume saved threads
    /// (`compute::Resuming`), by their SPIR-V (card #3221, GD7: a cache).
    resuming: HashMap<Vec<u32>, kernels::KernelPipeline>,
    /// The host's time of the submission that the open made (card #3001,
    /// [`Gpu::empty_submission`]).
    first_submission_ns: u64,
    /// The storage images of the compute jobs so far (card #3001, GD7: a
    /// cache).
    kept_images: kernels::KeptImages,
    /// The render targets kept between the fragment jobs, with the buffer
    /// that each is uploaded from and read back into (card #3169), and the
    /// log that says which pages of them were written.
    kept_targets: KeptTargets<TargetBuffers>,
    /// The pass that finds the rows of a target that a job changed (card
    /// #3205, `shaders/changed-rows.comp`).
    rows_set_layout: vk::DescriptorSetLayout,
    rows_layout: vk::PipelineLayout,
    /// [`STAYS_FROM_BYTES`], less in a test.
    stays_from: usize,
    rows_pipeline: vk::Pipeline,
    /// G2120: the pipeline of [`Gpu::next_part`], with the same layout.
    next_part_pipeline: vk::Pipeline,
    /// The images of the textures kept between the fragment jobs (card #3169).
    kept_textures: DeviceImages<MadeImage>,
    /// The buffers that no job uses, by their size and whether the host reads
    /// them back (card #3455).
    spare_buffers: RefCell<Spares<(u64, Reads), Allocation>>,
    /// The address tables of the contexts between two jobs, by the table base.
    kept_tables: Spares<u64, KeptTable>,
    /// What the time of the last pass went into (card #3729).
    costs: Costs,
    /// The images that no job uses, and those that one does, with their bytes
    /// on the device.
    spare_images: RefCell<Spares<SpareImage, (MadeImage, u64)>>,
    lent_images: RefCell<HashMap<vk::Image, (SpareImage, u64)>>,
    log: Arc<PageLog>,
    limits: ComputeLimits,
    /// `dynamicRenderingLocalRead` is on: a fragment shader may read the
    /// tile (GZ9b).
    local_read: bool,
    features: Features,
    /// The pages that the last render's shaders stored into by address, once it
    /// ended without an error (card #3215).
    stored: Option<Vec<u64>>,
    /// The time of the last job's write-back to guest RAM (GU3).
    write_back_ns: u64,
    /// GU35 (GZ33w): of the last render, the time of making its draws'
    /// host pipelines, of its submissions with the pipelines (the run),
    /// and of reading its probe's sets or its misses back.
    pipeline_ns: u64,
    run_ns: u64,
    read_back_ns: u64,
    /// The start of the job that runs, in host time, and its deadline
    /// from there (GD32): [`JOB_DEADLINE_NS`], less in a test.
    job_started: std::time::Instant,
    job_deadline_ns: u64,
    /// The longest wait for one submission (G2511): [`JOB_DEADLINE_NS`], less
    /// in a test.
    wait_ns: u64,
    /// [`VulkanRenderer::end_without_results`].
    #[cfg(test)]
    without_results: bool,
    /// [`VulkanRenderer::stop`].
    stop: Stop,
    /// The steps a thread of a kernel may take in one submission, from the
    /// rate of the submissions before (#1882, `cdm::next_budget`).
    step_budget: u64,
    /// The most that budget grows to: [`super::cdm::MAX_THREAD_STEPS`],
    /// less in a test of a loop that continues in the next submission
    /// (#1912).
    step_most: u64,
    /// The submissions in which a saved thread went on (#1912).
    resumes: u64,
    /// GZ31o: every launch gets a save area, as one whose threads save
    /// themselves does (#1912), and so is submitted as it is recorded: for
    /// a test of a kernel with no loop.
    #[cfg(test)]
    save_always: bool,
    /// How many submissions copied the marks of their stores for the CPU.
    #[cfg(test)]
    copied_marks: std::cell::Cell<usize>,
    /// How many descriptor pools the compute jobs made.
    #[cfg(test)]
    set_pools: usize,
    /// How many command buffers the compute jobs made.
    #[cfg(test)]
    kernel_commands: usize,
    /// How many save areas the jobs took, and whether each was zeros again at
    /// its job's end.
    #[cfg(test)]
    save_areas: (usize, bool),
    /// G2676: the sets of probes that were copied for the CPU.
    #[cfg(test)]
    copied_sets: usize,
    /// G3021: whose memory the word of the last draws' barriers was in.
    #[cfg(test)]
    barrier_word: Option<Reads>,
    /// GZ32i: the time of the last render's submission, for a test that
    /// prints it.
    #[cfg(test)]
    last_render: Option<super::cdm::SubmissionTime>,
    /// GZ32l: the pixels of every part of a render that a test forces into
    /// parts, and the parts of the last render.
    #[cfg(test)]
    forced_part_pixels: Option<u64>,
    #[cfg(test)]
    last_parts: Option<u32>,
    #[cfg(test)]
    last_runs: u32,
    /// G2120: the submissions of the last job's render before its last.
    #[cfg(test)]
    last_submissions: u32,
    /// Card #3574: no part shares a submission, as a test asks.
    #[cfg(test)]
    parts_alone: bool,
    /// G2654: a render of no more triangles in draws that read the tile keeps
    /// a barrier before each ([`super::apart`]).
    few_triangles: u32,
    /// Where the triangles of the job's draws are, from its probe or its first
    /// pass.
    places: super::apart::Places,
    /// The groups of triangles of the last measured render, and its triangles.
    #[cfg(test)]
    last_groups: Option<(usize, usize)>,
    /// The steps all the threads of the draws of one render may take, from
    /// the rate of the renders before (#1889, `cdm::next_budget`).
    render_steps: u64,
    /// GZ32a: the budget of a render is pinned by
    /// [`super::cdm::RENDER_STEPS_ENV`], and no render sizes it.
    render_pinned: bool,
    /// The steps one thread of a draw may take in one submission (GD28 of
    /// GZ31y): [`super::cdm::MAX_THREAD_STEPS`], less in a test of the
    /// refusal of one thread.
    draw_thread_steps: u64,
    /// #1916: two timestamps that bracket each submission of kernels
    /// ([`KERNEL_TIMESTAMPS`]) and two each render's
    /// ([`RENDER_TIMESTAMPS`], #1928), the nanoseconds of a tick and the
    /// valid bits of a timestamp, where the queue writes timestamps: the
    /// device's time of a submission, which sizes the budgets of steps
    /// (`cdm::SubmissionTime`), beside the host's, which also holds what
    /// the driver does before and after the job (its start-up on the
    /// device's first). A null pool where the queue has none.
    timestamps: vk::QueryPool,
    timestamp_ns: f64,
    timestamp_bits: u32,
    /// The RAM the import maps: kept until the device is gone.
    _memory: GuestMemory,
}

// SAFETY: the handles are used from one thread at a time, under the
// firmware's lock; the mappings are of memory the Gpu owns.
unsafe impl Send for Gpu {}

/// The copy of the one-sample image of an aspect of a multisampled depth
/// and stencil attachment (GZ26b2d) to or from its packed rows in the
/// job's buffer of them: `samples` texels a pixel.
fn zs_wide_copy(a: &ZsMsAspect) -> vk::BufferImageCopy {
    vk::BufferImageCopy::default()
        .buffer_offset(a.at as u64)
        .image_subresource(vk::ImageSubresourceLayers {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            base_array_layer: 0,
            layer_count: 1,
        })
        .image_extent(vk::Extent3D {
            width: a.width,
            height: a.height,
            depth: 1,
        })
}

/// The copies of one aspect of the depth and stencil attachment to or from
/// its packed rows at `at` in each layer of the job's buffer of them, one
/// for each layer (GZ32q).
fn zs_copies(
    z: &ZsPlan,
    host: &ZsHost,
    aspect: vk::ImageAspectFlags,
    at: usize,
) -> Vec<vk::BufferImageCopy> {
    (0..host.layers)
        .map(|layer| {
            vk::BufferImageCopy::default()
                .buffer_offset((layer as usize * host.layer_size + at) as u64)
                .image_subresource(vk::ImageSubresourceLayers {
                    aspect_mask: aspect,
                    mip_level: 0,
                    base_array_layer: layer,
                    layer_count: 1,
                })
                .image_extent(vk::Extent3D {
                    width: z.width,
                    height: z.height,
                    depth: 1,
                })
        })
        .collect()
}

/// The address of layer `layer` of a buffer whose layer 0 is at `address`,
/// `stride` bytes from one layer to the next (GZ32q).
fn zs_layer_address(address: u64, stride: u64, layer: u32) -> u64 {
    address + stride * u64::from(layer)
}

/// The depth (`stencil` false) or the stencil buffer of the job in guest
/// memory at `address`: its span, and the image that lays it out.
fn zs_span(
    users: &mut UserVm,
    slot: u32,
    z: &ZsPlan,
    stencil: bool,
    address: u64,
) -> Result<(Target, Vec<u8>), String> {
    let image = z.image(stencil, address);
    let buffer = if stencil {
        z.buffers.stencil
    } else {
        z.buffers.depth
    };
    let mut span = vec![0u8; image.reach(buffer.is_some_and(|b| b.compressed))];
    users.read(slot, address, &mut span).map_err(|f| {
        format!(
            "the {} buffer at {address:#x}: {f}",
            if stencil { "stencil" } else { "depth" }
        )
    })?;
    Ok((image, span))
}

/// The format of the host attachment of a render target that a draw reads
/// and the job does not store (GZ25d), by its layout in the tile (G376):
/// one that keeps and clamps what the layout does, else one wide enough for
/// the class, as it is never written back.
fn unstored_format(kind: background::TileKind) -> vk::Format {
    use background::TileKind;
    match kind {
        TileKind::Integer(_) => vk::Format::R32G32B32A32_UINT,
        TileKind::Unorm8 => vk::Format::R8G8B8A8_UNORM,
        TileKind::Srgb8 => vk::Format::R8G8B8A8_SRGB,
        TileKind::Rgb10A2 => vk::Format::A2B10G10R10_UNORM_PACK32,
        TileKind::Half | TileKind::Float(_) => vk::Format::R16G16B16A16_SFLOAT,
    }
}

/// GZ9c: the metadata at `meta` of a compressed buffer the job loads.
fn zs_meta_read(
    users: &mut UserVm,
    slot: u32,
    z: &ZsPlan,
    stencil: bool,
    meta: u64,
) -> Result<Vec<u8>, String> {
    let what = if stencil { "stencil" } else { "depth" };
    let tree = z.meta_tree(stencil)?;
    let mut bytes = vec![0u8; zs::meta_size(&tree)];
    users
        .read(slot, meta, &mut bytes)
        .map_err(|f| format!("the {what} buffer's metadata at {meta:#x}: {f}"))?;
    Ok(bytes)
}

/// The values of a buffer the job loads, from its memory `span`, into
/// `packed`: of a compressed one, whose metadata is at `meta`, its solid
/// tiles decoded (GZ31l) and a tile neither plain nor solid read as plain,
/// with one debug line (GZ28l, F10).
fn zs_load_values(
    users: &mut UserVm,
    slot: u32,
    z: &ZsPlan,
    stencil: bool,
    meta: Option<u64>,
    (image, span): (&Target, &[u8]),
    packed: &mut [u8],
) -> Result<(), String> {
    image.load(span, packed);
    let Some(meta) = meta else {
        return Ok(());
    };
    let what = if stencil { "stencil" } else { "depth" };
    let bytes = zs_meta_read(users, slot, z, stencil, meta)?;
    let found = zs::load_meta(image, &bytes, span, packed, what)?;
    if found.undefined > 0 {
        log::debug!(
            "the {what} buffer (metadata at {meta:#x}): {} tiles whose metadata is neither plain nor solid, memory the buffer never wrote, read as plain (undefined values, F10)",
            found.undefined
        );
    }
    Ok(())
}

/// GZ9c: mark every tile of a compressed buffer the job stored
/// uncompressed in its metadata at `meta`, the form of GD6.
fn zs_meta_mark(
    users: &mut UserVm,
    slot: u32,
    z: &ZsPlan,
    stencil: bool,
    meta: u64,
) -> Result<(), String> {
    let what = if stencil { "stencil" } else { "depth" };
    let tree = z.meta_tree(stencil)?;
    let mut bytes = vec![0u8; zs::meta_size(&tree)];
    users
        .read(slot, meta, &mut bytes)
        .map_err(|f| format!("the {what} buffer's metadata at {meta:#x}: {f}"))?;
    static SAID: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if !SAID.swap(true, std::sync::atomic::Ordering::Relaxed) {
        log::info!(
            "apple/agx: a compressed {what} buffer of {} by {} is stored with its tiles marked uncompressed (GD6)",
            z.width,
            z.height
        );
    }
    tree.mark_uncompressed(&mut bytes);
    users
        .write(slot, meta, &bytes)
        .map_err(|f| format!("the write-back of the {what} buffer's metadata at {meta:#x}: {f}"))
}

/// Fill the job's buffer of depth and stencil values at `map` from guest
/// memory, for the aspects the job loads: a 16-bit depth that the host holds
/// as a float is converted. A compressed buffer is loaded through its
/// metadata (GZ9c), its solid tiles decoded (GZ31l).
///
/// # Safety
///
/// `map` is the mapping of at least `host.size` bytes.
unsafe fn zs_load(
    users: &mut UserVm,
    slot: u32,
    z: &ZsPlan,
    host: &ZsHost,
    map: *mut u8,
) -> Result<(), String> {
    // SAFETY: the function's contract: every write stays in `host.size`.
    let all = unsafe { std::slice::from_raw_parts_mut(map, host.size) };
    // GZ32q: each layer from its own buffer in guest memory.
    for (layer, out) in (0..host.layers).zip(all.chunks_exact_mut(host.layer_size)) {
        if let Some(b) = z.buffers.depth.filter(|b| b.load.is_some() && host.depth) {
            let address = zs_layer_address(b.load.unwrap_or(0), b.layer_stride, layer);
            let meta = b
                .meta_load
                .map(|m| zs_layer_address(m, b.meta_layer_stride, layer));
            let (image, span) = zs_span(users, slot, z, false, address)?;
            let mut packed = vec![0u8; image.packed_size()];
            zs_load_values(users, slot, z, false, meta, (&image, &span), &mut packed)?;
            if z.buffers.depth_format == DepthFormat::Unorm16 && host.depth_texel == 4 {
                for (v, o) in packed
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .zip(out.as_chunks_mut::<4>().0)
                {
                    let d = f32::from(u16::from_le_bytes(*v)) / 65535.0;
                    *o = d.to_le_bytes();
                }
            } else {
                out[..packed.len()].copy_from_slice(&packed);
            }
        }
        if let Some(b) = z
            .buffers
            .stencil
            .filter(|b| b.load.is_some() && host.stencil)
        {
            let address = zs_layer_address(b.load.unwrap_or(0), b.layer_stride, layer);
            let meta = b
                .meta_load
                .map(|m| zs_layer_address(m, b.meta_layer_stride, layer));
            let (image, span) = zs_span(users, slot, z, true, address)?;
            let packed = &mut out[host.stencil_at..];
            zs_load_values(users, slot, z, true, meta, (&image, &span), packed)?;
        }
    }
    Ok(())
}

/// Write the aspects the job stores from its buffer of depth and stencil
/// values at `map` into guest memory, in their layout, the padding kept.
///
/// # Safety
///
/// `map` is the mapping of at least `host.size` bytes, which the device
/// has finished writing.
unsafe fn zs_store(
    users: &mut UserVm,
    slot: u32,
    z: &ZsPlan,
    host: &ZsHost,
    map: *const u8,
) -> Result<(), String> {
    // SAFETY: the function's contract.
    let all = unsafe { std::slice::from_raw_parts(map, host.size) };
    // GZ32q: each layer into its own buffer in guest memory.
    for (layer, values) in (0..host.layers).zip(all.chunks_exact(host.layer_size)) {
        if let Some(b) = z.buffers.depth.filter(|b| b.store.is_some() && host.depth) {
            let address = zs_layer_address(b.store.unwrap_or(0), b.layer_stride, layer);
            let (image, mut span) = zs_span(users, slot, z, false, address)?;
            let packed: Vec<u8> =
                if z.buffers.depth_format == DepthFormat::Unorm16 && host.depth_texel == 4 {
                    values[..image.packed_size() * 2]
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|v| {
                            let d = f32::from_le_bytes(*v);
                            ((d.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes()
                        })
                        .collect()
                } else {
                    values[..image.packed_size()].to_vec()
                };
            image.store(&packed, &mut span);
            users
                .write(slot, address, &span)
                .map_err(|f| format!("the write-back of the depth buffer at {address:#x}: {f}"))?;
            if let Some(meta) = b.meta_store {
                let meta = zs_layer_address(meta, b.meta_layer_stride, layer);
                zs_meta_mark(users, slot, z, false, meta)?;
            }
        }
        if let Some(b) = z
            .buffers
            .stencil
            .filter(|b| b.store.is_some() && host.stencil)
        {
            let address = zs_layer_address(b.store.unwrap_or(0), b.layer_stride, layer);
            let (image, mut span) = zs_span(users, slot, z, true, address)?;
            image.store(&values[host.stencil_at..], &mut span);
            users.write(slot, address, &span).map_err(|f| {
                format!("the write-back of the stencil buffer at {address:#x}: {f}")
            })?;
            if let Some(meta) = b.meta_store {
                let meta = zs_layer_address(meta, b.meta_layer_stride, layer);
                zs_meta_mark(users, slot, z, true, meta)?;
            }
        }
    }
    Ok(())
}

/// The depth and stencil buffers of a job with no draws (GZ9c): each aspect
/// it stores holds what it loaded, else the background's value, the clear.
fn zs_without_draws(users: &mut UserVm, slot: u32, z: &ZsPlan) -> Result<(), String> {
    let stores = |b: Option<zs::Buffer>| b.is_some_and(|b| b.store.is_some());
    if !stores(z.buffers.depth) && !stores(z.buffers.stencil) {
        return Ok(());
    }
    log::info!(
        "apple/agx: a job with no draws stores its {}{}{} buffer of {} by {}",
        if stores(z.buffers.depth) { "depth" } else { "" },
        if stores(z.buffers.depth) && stores(z.buffers.stencil) {
            " and "
        } else {
            ""
        },
        if stores(z.buffers.stencil) {
            "stencil"
        } else {
            ""
        },
        z.width,
        z.height
    );
    let host = ZsHost::of(z);
    let mut values = vec![0u8; host.size];
    // GZ32q: every layer cleared.
    for layer in values.chunks_exact_mut(host.layer_size) {
        zs_clear_layer(z, &host, layer);
    }
    // SAFETY: `values` holds `host.size` bytes, and no device writes it.
    unsafe {
        zs_load(users, slot, z, &host, values.as_mut_ptr())?;
        zs_store(users, slot, z, &host, values.as_ptr())
    }
}

/// One layer of the job's buffer of depth and stencil values, `values`,
/// filled with the background's values, the clear.
fn zs_clear_layer(z: &ZsPlan, host: &ZsHost, values: &mut [u8]) {
    if host.depth {
        let pixels = z.width as usize * z.height as usize * z.samples.max(1) as usize;
        let clear = z.buffers.clear_depth;
        let value: Vec<u8> = if host.depth_texel == 2 {
            ((clear.clamp(0.0, 1.0) * 65535.0).round() as u16)
                .to_le_bytes()
                .to_vec()
        } else {
            clear.to_le_bytes().to_vec()
        };
        for v in values[..pixels * host.depth_texel].chunks_exact_mut(host.depth_texel) {
            v.copy_from_slice(&value);
        }
    }
    if host.stencil {
        values[host.stencil_at..].fill(z.buffers.clear_stencil);
    }
}

/// The host format of a render target's format, whose texels have the
/// bytes of the guest's in memory, but for the conversions at load and
/// store ([`Format::to_host`]), or `None` where the renderer
/// has none.
///
/// GZ31d C4: whether the device renders to one is asked when the job runs
/// ([`VulkanRenderer`]'s check of its attachments).
pub fn host_format(format: Format) -> Option<vk::Format> {
    use target::values::*;
    use vk::Format as F;
    let by_kind = |unorm, snorm, uint, sint, float| match format.kind {
        UNORM => unorm,
        SNORM => snorm,
        UINT => uint,
        SINT => sint,
        FLOAT => float,
        _ => None,
    };
    match (format.channels, format.srgb, format.bgra) {
        (R8, true, _) => Some(F::R8_SRGB),
        (R8, false, _) => by_kind(
            Some(F::R8_UNORM),
            Some(F::R8_SNORM),
            Some(F::R8_UINT),
            Some(F::R8_SINT),
            None,
        ),
        (R8G8, true, _) => Some(F::R8G8_SRGB),
        (R8G8, false, _) => by_kind(
            Some(F::R8G8_UNORM),
            Some(F::R8G8_SNORM),
            Some(F::R8G8_UINT),
            Some(F::R8G8_SINT),
            None,
        ),
        (R8G8B8A8, true, false) => Some(F::R8G8B8A8_SRGB),
        (R8G8B8A8, true, true) => Some(F::B8G8R8A8_SRGB),
        (R8G8B8A8, false, false) => by_kind(
            Some(F::R8G8B8A8_UNORM),
            Some(F::R8G8B8A8_SNORM),
            Some(F::R8G8B8A8_UINT),
            Some(F::R8G8B8A8_SINT),
            None,
        ),
        (R8G8B8A8, false, true) => by_kind(
            Some(F::B8G8R8A8_UNORM),
            Some(F::B8G8R8A8_SNORM),
            Some(F::B8G8R8A8_UINT),
            Some(F::B8G8R8A8_SINT),
            None,
        ),
        (R16, _, _) => by_kind(
            Some(F::R16_UNORM),
            Some(F::R16_SNORM),
            Some(F::R16_UINT),
            Some(F::R16_SINT),
            Some(F::R16_SFLOAT),
        ),
        (R16G16, _, _) => by_kind(
            Some(F::R16G16_UNORM),
            Some(F::R16G16_SNORM),
            Some(F::R16G16_UINT),
            Some(F::R16G16_SINT),
            Some(F::R16G16_SFLOAT),
        ),
        // G281, G461: `Format::to_host` makes the half floats.
        (R16G16B16A16, false, true) if format.kind == XR => Some(F::R16G16B16A16_SFLOAT),
        (R16G16B16A16, _, _) => by_kind(
            Some(F::R16G16B16A16_UNORM),
            Some(F::R16G16B16A16_SNORM),
            Some(F::R16G16B16A16_UINT),
            Some(F::R16G16B16A16_SINT),
            Some(F::R16G16B16A16_SFLOAT),
        ),
        (R32, _, _) => by_kind(
            None,
            None,
            Some(F::R32_UINT),
            Some(F::R32_SINT),
            Some(F::R32_SFLOAT),
        ),
        (R32G32, _, _) => by_kind(
            None,
            None,
            Some(F::R32G32_UINT),
            Some(F::R32G32_SINT),
            Some(F::R32G32_SFLOAT),
        ),
        (R32G32B32A32, _, _) => by_kind(
            None,
            None,
            Some(F::R32G32B32A32_UINT),
            Some(F::R32G32B32A32_SINT),
            Some(F::R32G32B32A32_SFLOAT),
        ),
        // Red in the low bits, as Vulkan's packed formats name them from
        // the high bits.
        (R10G10B10A2, false, true) if format.kind == XR => Some(F::R16G16B16A16_SFLOAT),
        (R10G10B10A2, _, false) => by_kind(
            Some(F::A2B10G10R10_UNORM_PACK32),
            None,
            Some(F::A2B10G10R10_UINT_PACK32),
            None,
            None,
        ),
        (R10G10B10A2, _, true) => by_kind(
            Some(F::A2R10G10B10_UNORM_PACK32),
            None,
            Some(F::A2R10G10B10_UINT_PACK32),
            None,
            None,
        ),
        (R11G11B10, _, _) => by_kind(None, None, None, None, Some(F::B10G11R11_UFLOAT_PACK32)),
        // G2554 (card #3640): half floats, as in the M1's tile, which
        // `Format::to_guest` packs.
        (R5G6B5, _, _) | (R5G5B5A1 | R4G4B4A4, false, _) => {
            by_kind(Some(F::R16G16B16A16_SFLOAT), None, None, None, None)
        }
        (R9G9B9E5, false, _) => by_kind(None, None, None, None, Some(F::E5B9G9R9_UFLOAT_PACK32)),
        // G2057: `Target::join` makes the packed form.
        (PLANES_444, false, false) => by_kind(Some(F::R8G8B8A8_UNORM), None, None, None, None),
        // G162: `Target::join` makes the packed form.
        (PLANES_XR10A8, false, true) if format.kind == XR => Some(F::R16G16B16A16_SFLOAT),
        _ => None,
    }
}

/// Make those of `targets` whose index is in `srgb` sRGB: the tile holds their
/// encoded colour (G460).
fn srgb_targets(targets: &mut [Target], srgb: &[u32]) -> Result<(), String> {
    for t in targets.iter_mut().filter(|t| srgb.contains(&t.index)) {
        t.format = t
            .format
            .with_srgb()
            .ok()
            .filter(|f| host_format(*f).is_some())
            .ok_or_else(|| {
                format!(
                    "render target {}: in the tile as srgba8, but {:?} has no sRGB form",
                    t.index, t.format
                )
            })?;
    }
    Ok(())
}

/// The Vulkan sample count of `samples`, 1, 2 or 4 (`View::samples`).
fn sample_count(samples: u32) -> vk::SampleCountFlags {
    match samples {
        2 => vk::SampleCountFlags::TYPE_2,
        4 => vk::SampleCountFlags::TYPE_4,
        _ => vk::SampleCountFlags::TYPE_1,
    }
}

fn vk_format(format: Format) -> vk::Format {
    host_format(format).expect("checked when the render targets were read")
}

/// The SPIR-V of the test shader (`shaders/test.vert`, `test.frag`).
const TEST_VERT: &[u8] = include_bytes!("shaders/test.vert.spv");
const TEST_FRAG: &[u8] = include_bytes!("shaders/test.frag.spv");
/// The background program's vertex shader of a layered render pass
/// (GZ26b2b): `test.vert`'s triangle into the instance's layer.
const LAYERED_VERT: &[u8] = include_bytes!("shaders/layered.vert.spv");
/// The upload and the read-back of a multisampled attachment (GZ26b2c):
/// each sample from, and into, a one-sample image of the packed form.
const SPREAD_FRAG: &[u8] = include_bytes!("shaders/spread.frag.spv");
const GATHER_FRAG: &[u8] = include_bytes!("shaders/gather.frag.spv");
/// The rows of a target that a job changed (card #3205).
const CHANGED_ROWS_COMP: &[u8] = include_bytes!("shaders/changed-rows.comp.spv");
const NEXT_PART_COMP: &[u8] = include_bytes!("shaders/next-part.comp.spv");
/// The upload and the read-back of a multisampled depth and stencil
/// attachment (GZ26b2d): each sample's depth or stencil from, and into, a
/// one-sample image of the packed form of its buffer.
const ZS_SPREAD_DEPTH_FRAG: &[u8] = include_bytes!("shaders/zs-spread-depth.frag.spv");
const ZS_SPREAD_STENCIL_FRAG: &[u8] = include_bytes!("shaders/zs-spread-stencil.frag.spv");
const ZS_GATHER_DEPTH_FRAG: &[u8] = include_bytes!("shaders/zs-gather-depth.frag.spv");
const ZS_GATHER_STENCIL_FRAG: &[u8] = include_bytes!("shaders/zs-gather-stencil.frag.spv");

/// The format of the one-sample image that the depth (`stencil` false) or
/// the stencil of a multisampled depth and stencil attachment moves through
/// (GZ26b2d): a float depth as `R32_SFLOAT`, a 16-bit one as `R16_UNORM`,
/// which a float carries exactly, and the stencil as `R8_UINT`; the
/// texels of the buffer of the host's values ([`ZsHost`]).
fn zs_wide_format(host: &ZsHost, stencil: bool) -> vk::Format {
    match (stencil, host.depth_texel) {
        (true, _) => vk::Format::R8_UINT,
        (false, 2) => vk::Format::R16_UNORM,
        _ => vk::Format::R32_SFLOAT,
    }
}

/// One aspect of a multisampled depth and stencil attachment (GZ26b2d):
/// its one-sample image of the samples side by side and that image's view,
/// its format, the view of the aspect of the attachment that the read-back
/// samples, where its values are in the job's buffer of them, and whether
/// the job loads and stores it.
#[derive(Clone, Copy)]
struct ZsMsAspect {
    stencil: bool,
    wide: vk::Image,
    wide_view: vk::ImageView,
    /// The one-sample image's width, the pixels' samples side by side, and
    /// height.
    width: u32,
    height: u32,
    format: vk::Format,
    view: vk::ImageView,
    at: usize,
    load: bool,
    store: bool,
}

/// A pass of a multisampled depth and stencil attachment (GZ26b2d): the
/// upload of an aspect into the attachment, or its read-back into the
/// aspect's one-sample image.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum ZsPass {
    SpreadDepth,
    SpreadStencil,
    GatherDepth,
    GatherStencil,
}

/// The format a multisampled attachment moves through its upload and
/// read-back in (GZ26b2c): unsigned normalised components of the texel's
/// bytes, of the same compatibility class, which a float carries exactly,
/// so that every bit of an 8-bit or 16-bit component moves unchanged (a
/// signed normalised -128 would come back as -127 in its own format, an
/// sRGB value would be decoded and encoded again). Integer formats are not
/// used: most devices render no multisampled integer framebuffer
/// (`framebufferIntegerColorSampleCounts`). A texel of 16 bytes moves as
/// four 32-bit floats (F1 of `GZ26b2c-REPORT.md`).
fn raw_format(bytes: usize) -> Option<vk::Format> {
    use vk::Format as F;
    Some(match bytes {
        1 => F::R8_UNORM,
        2 => F::R8G8_UNORM,
        4 => F::R8G8B8A8_UNORM,
        8 => F::R16G16B16A16_UNORM,
        16 => F::R32G32B32A32_SFLOAT,
        _ => return None,
    })
}

/// `struct udmabuf_create` and its ioctl, `_IOW('u', 0x42, ...)`.
#[repr(C)]
struct UdmabufCreate {
    memfd: u32,
    flags: u32,
    offset: u64,
    size: u64,
}
const UDMABUF_CREATE: libc::c_ulong = 0x4018_7542;
const UDMABUF_FLAGS_CLOEXEC: u32 = 1;

/// Make the pages of a region of guest RAM through its mapping, as huge pages
/// where the host has them, before a udmabuf pins them (G2370, card #3695).
///
/// A udmabuf makes the pages that the memfd does not have yet, and all of
/// them small: the wish for huge pages belongs to a mapping, not to the file.
/// The host moves small pages to make room for huge ones of other programs,
/// also pinned ones, where it fails after it took them out of the mappings. A
/// vCPU that touches such a page meanwhile sleeps until the host is done. A
/// huge page is never moved for that.
pub(super) fn make_huge(region: &crate::GuestRegion) {
    let (at, size) = (region.as_ptr().cast(), region.len() as usize);
    // SAFETY: the whole mapping of the region, which the caller borrows. The
    // first advice changes no content, and the second one faults the pages in
    // as a write that writes nothing.
    let made = unsafe {
        // A host without huge pages refuses it: the pages are small then.
        libc::madvise(at, size, libc::MADV_HUGEPAGE);
        // The udmabuf holds the pages anyway. Locked, the host does not try to
        // swap them out, for which it takes them out of the mapping. An account
        // whose limit is lower gets a refusal, and the tries go on.
        libc::mlock2(at, size, libc::MLOCK_ONFAULT);
        let made = libc::madvise(at, size, libc::MADV_POPULATE_WRITE);
        // A fault that found no free block of 2 MiB took small pages. This
        // call moves them into huge ones, and is refused while there is no
        // free block. The guest does not run yet, so there is time to ask
        // again.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
        while made == 0
            && libc::madvise(at, size, libc::MADV_COLLAPSE) != 0
            && matches!(
                std::io::Error::last_os_error().raw_os_error(),
                Some(libc::ENOMEM | libc::EAGAIN)
            )
            && std::time::Instant::now() < end
        {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        made
    };
    if made != 0 {
        // The udmabuf makes the pages, or says why it cannot.
        log::info!(
            "apple/agx: the pages of RAM at {:#x} are not made ahead: {}",
            region.start_addr().0,
            std::io::Error::last_os_error()
        );
    }
}

/// A dma-buf of `size` bytes of the memfd `memfd` from `offset`. The
/// memfd gains `F_SEAL_SHRINK`, which a udmabuf needs; guest RAM never
/// shrinks.
pub(super) fn udmabuf(memfd: i32, offset: u64, size: u64) -> Result<OwnedFd, String> {
    // SAFETY: plain syscalls on descriptors this function owns or borrows;
    // the ioctl's argument is a live, correctly laid out struct.
    unsafe {
        let device = libc::open(c"/dev/udmabuf".as_ptr(), libc::O_RDWR | libc::O_CLOEXEC);
        if device < 0 {
            return Err(format!("/dev/udmabuf: {}", std::io::Error::last_os_error()));
        }
        let device = OwnedFd::from_raw_fd(device);
        if libc::fcntl(memfd, libc::F_ADD_SEALS, libc::F_SEAL_SHRINK) != 0 {
            return Err(format!(
                "the memfd takes no F_SEAL_SHRINK: {}",
                std::io::Error::last_os_error()
            ));
        }
        let create = UdmabufCreate {
            memfd: memfd as u32,
            flags: UDMABUF_FLAGS_CLOEXEC,
            offset,
            size,
        };
        let fd = libc::ioctl(device.as_raw_fd(), UDMABUF_CREATE as _, &create);
        if fd < 0 {
            return Err(format!(
                "UDMABUF_CREATE: {}",
                std::io::Error::last_os_error()
            ));
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

type VkResult<T> = Result<T, String>;

fn vkerr(what: &'static str) -> impl Fn(vk::Result) -> String {
    move |e| vkerr_text(what, e)
}

/// How long the device works on a submission before a line says so.
const LONG_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// The error of a device that ended `what` without its results, in the form of
/// [`device_lost`] (G2511). A host's driver that ends work which ran too long
/// may signal the fence as for work that ended well: amdgpu does.
fn no_results(what: &str) -> String {
    vkerr_text(
        &format!("the device ended {what} without its results"),
        vk::Result::ERROR_DEVICE_LOST,
    )
}

/// The text of a Vulkan call's error, as the renderer's refusals carry it.
pub(super) fn vkerr_text(what: &str, e: vk::Result) -> String {
    format!("{what}: {e}")
}

/// Whether a refusal of the renderer is a Vulkan call that returned
/// `VK_ERROR_DEVICE_LOST` ([`vkerr`]'s form): the host's driver ended the
/// device's work, and every later call on that device fails the same way.
pub(super) fn device_lost(why: &str) -> bool {
    why.contains(&vk::Result::ERROR_DEVICE_LOST.to_string())
}

/// The words of a job that the renderer stopped at its deadline (GD32),
/// which [`late`] tells from a refusal.
const LATE: &str = "a job past its deadline of host time (JOB_DEADLINE_NS, GD32)";

/// Whether a refusal of the renderer is a job stopped at its deadline
/// ([`Gpu::deadline_checked`]'s form).
pub(super) fn late(why: &str) -> bool {
    why.contains(LATE)
}

/// The fewest pixels of a pass whose probes run in blocks of quads
/// ([`translate::PROBE_BLOCKS`]).
const PROBE_BLOCKS_FROM: u64 = 1 << 16;

/// G2652 (card #3641): the quads that a probe of a few of them takes in a pass of
/// `extent` pixels: blocks of them, where the pass has many. A draw over few
/// pixels can lie between the blocks: then the pass misses its keys.
pub(super) fn few_quads(extent: (u32, u32)) -> u32 {
    match u64::from(extent.0) * u64::from(extent.1) >= PROBE_BLOCKS_FROM {
        true => translate::PROBE_BLOCKS,
        false => translate::PROBE_QUADS,
    }
}

/// The words of a job whose probes did not find enough in a few quads
/// (G2680): it starts again with probes of every quad.
const TOO_FEW_QUADS: &str = "a probe of a few quads is not enough (G2680)";

/// The words of a job that waits for a pipeline of the host (G2670).
const BUILDS: &str = "a job that waits for a pipeline of the host (G2670)";

/// From how many words of a shader on its pipeline is built beside the jobs
/// (G2670, card #3645): the host takes about 3 s for this many when its own
/// cache does not have them, and no shader of 13.5 is as long.
pub const BESIDE_SHADER: usize = 200_000;

/// The words of a job that the renderer ended because the firmware halts,
/// which [`stopped`] tells from a refusal.
const STOPPED: &str = "a job stopped by the halt of the firmware (card #3220)";

/// Whether a refusal of the renderer is a job that the firmware stopped
/// ([`Gpu::stop_checked`]'s form).
fn stopped(why: &str) -> bool {
    why.contains(STOPPED)
}

/// Whether `why` ends the job whatever its probes found: it waits for a
/// pipeline, is late or stopped, or its device is lost.
fn ended(why: &str) -> bool {
    why.contains(BUILDS) || late(why) || stopped(why) || device_lost(why)
}

/// The features that every translated module needs of a device whose
/// features are `base`: the capabilities `Int64` (GD4) and `Int16` (F2 of
/// card #2929), which each module declares. A device that lacks one runs no
/// job: it is refused by the feature's name when it is opened.
pub(super) fn module_features(
    base: &vk::PhysicalDeviceFeatures,
) -> Result<vk::PhysicalDeviceFeatures, &'static str> {
    if base.shader_int64 == 0 {
        return Err("shaderInt64 (GH2, GD4)");
    }
    if base.shader_int16 == 0 {
        return Err("shaderInt16, which every translated module declares");
    }
    Ok(vk::PhysicalDeviceFeatures::default()
        .shader_int64(true)
        .shader_int16(true))
}

/// A translated module as a host takes it: with `fused_fma`, each `Fma`
/// the fused `OpFmaKHR` (GZ31w, M5, `spirv::fuse_fma`), and without
/// `float_preserve` (`shaderSignedZeroInfNanPreserveFloat32`) with no
/// `SignedZeroInfNanPreserve`, or refused where the module's result
/// depends on it (GZ32d, `spirv::without_float_preserve`).
pub(crate) fn host_module(
    words: &[u32],
    fused_fma: bool,
    float_preserve: bool,
) -> Result<Cow<'_, [u32]>, String> {
    let mut module = Cow::Borrowed(words);
    if !float_preserve {
        module = Cow::Owned(vmlab_hv_agx::spirv::without_float_preserve(words)?);
    }
    if fused_fma && let Some(fused) = vmlab_hv_agx::spirv::fuse_fma(&module) {
        module = Cow::Owned(fused);
    }
    Ok(module)
}

/// The refusal of a host whose GPU cannot render the jobs of the M1's GPU,
/// for the reason `why` that [`Gpu::open`] gave: of a start, and of the
/// probe before one.
pub fn no_host_gpu(why: &str) -> String {
    format!("the Apple M1's GPU needs a host GPU with Vulkan 1.3: {why}")
}

impl Gpu {
    /// A translated module as this host takes it ([`host_module`]).
    pub(super) fn host_module<'a>(&self, words: &'a [u32]) -> VkResult<Cow<'a, [u32]>> {
        host_module(words, self.features.fused_fma, self.features.float_preserve)
    }

    /// What makes the pipelines of draws, on any thread.
    fn maker(&self) -> Maker {
        Maker {
            device: self.device.clone(),
            features: self.features,
            parts: self.parts.clone(),
            part_from: self.part_from,
            beside_from: self.compiling.as_ref().map_or(LONG_SHADER, |_| 0),
        }
    }

    /// Open the device of `node`, check GH1 and GH2, and import guest RAM.
    pub fn open(
        node: &Node,
        memory: &GuestMemory,
        mode: ImportMode,
        udmabuf: &Udmabuf,
    ) -> VkResult<Self> {
        #[cfg(test)]
        test_drivers::pin(node)?;
        // SAFETY: the loader is called with structures ash builds and with
        // handles of this instance; every object is destroyed on failure
        // or by Drop.
        unsafe {
            let (entry, instance) = Self::instance()?;
            Self::device(entry, instance, node, memory, (mode, udmabuf))
        }
    }

    /// The Vulkan loader and an instance of it.
    ///
    /// # Safety
    ///
    /// The caller destroys the instance before it drops the entry.
    unsafe fn instance() -> VkResult<(ash::Entry, ash::Instance)> {
        // SAFETY: the loader is called with structures ash builds.
        unsafe {
            let entry = ash::Entry::load().map_err(|e| format!("the Vulkan loader: {e}"))?;
            let app = vk::ApplicationInfo::default()
                .application_name(c"vmlab-hv apple/agx")
                .api_version(vk::API_VERSION_1_3);
            let instance = entry
                .create_instance(
                    &vk::InstanceCreateInfo::default().application_info(&app),
                    None,
                )
                .map_err(vkerr("vkCreateInstance"))?;
            Ok((entry, instance))
        }
    }

    /// Whether the device of `node` imports a pointer into guest RAM, tried
    /// on a small memfd (card #3272): with no machine, for a user who asks
    /// before a start. Where a driver takes a mapping of a memfd at all, it
    /// takes one of any size.
    pub fn probe_host_pointer(node: &Node) -> VkResult<GpuRamFacts> {
        const BYTES: usize = 2 << 20;
        // SAFETY: memfd_create with a NUL-terminated name; the descriptor
        // is owned by the File from here.
        let file = unsafe {
            let fd = libc::memfd_create(c"vmlab-gpu-ram".as_ptr(), libc::MFD_CLOEXEC);
            if fd < 0 {
                return Err(format!("memfd_create: {}", std::io::Error::last_os_error()));
            }
            std::fs::File::from_raw_fd(fd)
        };
        file.set_len(BYTES as u64)
            .map_err(|e| format!("sizing the memfd: {e}"))?;
        let ranges = [(GuestAddress(0), BYTES, Some(FileOffset::new(file, 0)))];
        let memory = GuestMemory::from_ranges_with_files(ranges)
            .map_err(|e| format!("mapping the memfd: {e}"))?;
        let gpu = Self::open(node, &memory, ImportMode::HostPointer, &Udmabuf::read())?;
        let facts = GpuRamFacts {
            device: gpu.name.clone(),
            host_pointer: gpu.imported == [Imported::HostPointer],
            why: gpu.import_failures.first().cloned(),
        };
        // To unload a driver under its own threads can crash (#2322), and
        // the process ends after this.
        std::mem::forget(gpu);
        Ok(facts)
    }

    /// The device on `instance`, which this owns from here: on an error
    /// it is destroyed.
    unsafe fn device(
        entry: ash::Entry,
        instance: ash::Instance,
        node: &Node,
        memory: &GuestMemory,
        (mode, udmabuf): (ImportMode, &Udmabuf),
    ) -> VkResult<Self> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let selected = match Self::select(&instance, node) {
                Ok(selected) => selected,
                Err(why) => {
                    instance.destroy_instance(None);
                    #[cfg(test)]
                    test_drivers::refused(node, &why);
                    return Err(why);
                }
            };
            let Selected {
                physical,
                name,
                family,
                device,
                dmabuf,
                host_pointer,
                host_align,
                window,
                limits,
                local_read,
                features,
            } = selected;
            // GZ32a (GU25): a budget of a render pinned for a measurement.
            let value = std::env::var(super::cdm::RENDER_STEPS_ENV).ok();
            let pinned = super::cdm::pinned_render_steps(value.as_deref());
            match (pinned, value) {
                (Some(steps), _) => {
                    log::info!("apple/agx: the budget of a render's steps is pinned at {steps}");
                }
                (None, Some(value)) => {
                    log::warn!(
                        "apple/agx: {} is not a count of steps: {value:?}",
                        super::cdm::RENDER_STEPS_ENV
                    );
                }
                (None, None) => {}
            }
            let depth_bias2 = features
                .depth_bias_float
                .then(|| ash::ext::depth_bias_control::Device::new(&instance, &device));
            let conditional = features
                .conditional
                .then(|| ash::ext::conditional_rendering::Device::new(&instance, &device));
            let capture = features
                .capture
                .then(|| ash::ext::transform_feedback::Device::new(&instance, &device));
            let mut gpu = Gpu {
                entry,
                instance,
                physical,
                queue: device.get_device_queue(family, 0),
                pool: vk::CommandPool::null(),
                fence: vk::Fence::null(),
                device: HostDevice::new(device),
                name,
                imported: Vec::new(),
                import_failures: Vec::new(),
                windows: Vec::new(),
                memories: Vec::new(),
                vert: vk::ShaderModule::null(),
                vert_layered: vk::ShaderModule::null(),
                frag: vk::ShaderModule::null(),
                layout: vk::PipelineLayout::null(),
                pipelines: HashMap::new(),
                spread: vk::ShaderModule::null(),
                gather: vk::ShaderModule::null(),
                zs_spread_depth: vk::ShaderModule::null(),
                zs_spread_stencil: vk::ShaderModule::null(),
                zs_gather_depth: vk::ShaderModule::null(),
                zs_gather_stencil: vk::ShaderModule::null(),
                zs_pipelines: HashMap::new(),
                ms_set_layout: vk::DescriptorSetLayout::null(),
                ms_layout: vk::PipelineLayout::null(),
                ms_pipelines: HashMap::new(),
                guest: HashMap::new(),
                depth_bias2,
                conditional,
                capture,
                draws: HashMap::new(),
                builds: Builds::default(),
                beside: None,
                parts: Arc::new(Parts::new(MAX_FRAGMENT_PARTS)),
                part_from: BESIDE_SHADER,
                waits: None,
                fill: None,
                compiling: None,
                general_times: Vec::new(),
                kernels: HashMap::new(),
                kernel_builds: kernels::KernelBuilds::default(),
                resuming: HashMap::new(),
                kept_images: kernels::KeptImages::default(),
                kept_targets: KeptTargets::default(),
                rows_set_layout: vk::DescriptorSetLayout::null(),
                rows_layout: vk::PipelineLayout::null(),
                stays_from: STAYS_FROM_BYTES,
                rows_pipeline: vk::Pipeline::null(),
                next_part_pipeline: vk::Pipeline::null(),
                kept_textures: DeviceImages::default(),
                spare_buffers: RefCell::new(Spares::new(
                    spares::MAX_SPARE_BUFFER_BYTES,
                    spares::MAX_SPARES,
                )),
                spare_images: RefCell::new(Spares::new(
                    spares::MAX_SPARE_IMAGE_BYTES,
                    spares::MAX_SPARES,
                )),
                lent_images: RefCell::default(),
                costs: Costs::default(),
                kept_tables: Spares::new(spares::MAX_KEPT_TABLE_BYTES, spares::MAX_KEPT_TABLES),
                log: Arc::new(PageLog::new(Arc::new(NoWatch))),
                limits,
                local_read,
                features,
                stored: None,
                write_back_ns: 0,
                pipeline_ns: 0,
                run_ns: 0,
                read_back_ns: 0,
                job_started: std::time::Instant::now(),
                job_deadline_ns: JOB_DEADLINE_NS,
                wait_ns: JOB_DEADLINE_NS,
                #[cfg(test)]
                without_results: false,
                stop: Stop::default(),
                step_budget: super::cdm::MAX_THREAD_STEPS,
                step_most: super::cdm::MAX_THREAD_STEPS,
                resumes: 0,
                #[cfg(test)]
                save_always: false,
                #[cfg(test)]
                copied_marks: std::cell::Cell::new(0),
                #[cfg(test)]
                set_pools: 0,
                #[cfg(test)]
                kernel_commands: 0,
                #[cfg(test)]
                save_areas: (0, true),
                #[cfg(test)]
                copied_sets: 0,
                #[cfg(test)]
                barrier_word: None,
                #[cfg(test)]
                last_render: None,
                #[cfg(test)]
                forced_part_pixels: None,
                #[cfg(test)]
                last_parts: None,
                #[cfg(test)]
                last_runs: 0,
                #[cfg(test)]
                last_submissions: 0,
                #[cfg(test)]
                parts_alone: false,
                few_triangles: super::apart::FEW_TRIANGLES,
                places: Vec::new(),
                #[cfg(test)]
                last_groups: None,
                render_steps: pinned.unwrap_or(super::cdm::MAX_RENDER_STEPS),
                render_pinned: pinned.is_some(),
                draw_thread_steps: super::cdm::MAX_THREAD_STEPS,
                first_submission_ns: 0,
                timestamps: vk::QueryPool::null(),
                timestamp_ns: 0.0,
                timestamp_bits: 0,
                _memory: memory.clone(),
            };
            // From here Drop destroys what was made, the instance included.
            let made = (|| -> VkResult<()> {
                gpu.pool = gpu
                    .device
                    .create_command_pool(
                        &vk::CommandPoolCreateInfo::default()
                            .queue_family_index(family)
                            .flags(vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER),
                        None,
                    )
                    .map_err(vkerr("vkCreateCommandPool"))?;
                gpu.fence = gpu
                    .device
                    .create_fence(&vk::FenceCreateInfo::default(), None)
                    .map_err(vkerr("vkCreateFence"))?;
                gpu.timestamps(family)?;
                gpu.shaders()?;
                let udmabuf = dmabuf.then_some(udmabuf);
                gpu.import(memory, mode, udmabuf, host_pointer, host_align, window);
                gpu.first_submission_ns = gpu.empty_submission()?;
                Ok(())
            })();
            made.map(|()| gpu)
        }
    }

    /// Submit a command buffer with no command, and wait for it: the host's
    /// nanoseconds. The kernel maps the guest RAM that was imported for the
    /// device at the first submission, whatever it holds, which takes longer
    /// the more RAM there is. The open makes that submission, on a thread of
    /// its own, so that the first job of the guest does not hold a vCPU for
    /// it (card #3001).
    unsafe fn empty_submission(&self) -> VkResult<u64> {
        let started = std::time::Instant::now();
        // SAFETY: the function's contract: handles of this live device, and
        // the command buffer is waited for before it is freed.
        unsafe {
            let d = &self.device;
            let buffers = d
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(self.pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )
                .map_err(vkerr("vkAllocateCommandBuffers"))?;
            let ran = (|| -> VkResult<()> {
                let begin = vk::CommandBufferBeginInfo::default()
                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT);
                d.begin_command_buffer(buffers[0], &begin)
                    .map_err(vkerr("vkBeginCommandBuffer"))?;
                d.end_command_buffer(buffers[0])
                    .map_err(vkerr("vkEndCommandBuffer"))?;
                let submit = vk::SubmitInfo::default().command_buffers(&buffers);
                d.queue_submit(self.queue, &[submit], self.fence)
                    .map_err(vkerr("vkQueueSubmit"))?;
                self.wait_for_device("an empty submission")
            })();
            d.free_command_buffers(self.pool, &buffers);
            ran?;
        }
        Ok(started.elapsed().as_nanos() as u64)
    }

    /// Wait for the submission of `what` that signals the renderer's fence,
    /// and make the fence ready for the next. A long wait is told while it lasts
    /// and at its end, so that a log tells it from the build of a pipeline
    /// (card #3598).
    ///
    /// A device that does not end it in [`Self::wait_ns`] counts as lost
    /// (G2511), and is [left](HostDevice::leave) with its work. The wait starts
    /// at the submission and not at the job, so that a long build before it
    /// takes nothing from it.
    ///
    /// # Safety
    ///
    /// A submission to signal the fence is pending.
    unsafe fn wait_for_device(&self, what: &str) -> VkResult<()> {
        let started = std::time::Instant::now();
        let d = &self.device;
        // SAFETY: the function's contract. The fence is reset only when no
        // submission is pending on it.
        unsafe {
            let first = self.wait_ns.min(LONG_WAIT.as_nanos() as u64);
            let mut waited = d.wait_for_fences(&[self.fence], true, first);
            if waited == Err(vk::Result::TIMEOUT) {
                log::info!("apple/agx: the device works on {what} for more than 1 s");
                waited = d.wait_for_fences(&[self.fence], true, self.wait_ns - first);
                let took = started.elapsed().as_millis();
                if waited == Err(vk::Result::TIMEOUT) {
                    d.leave();
                    return Err(vkerr_text(
                        &format!("the device did not end {what} in {took} ms"),
                        vk::Result::ERROR_DEVICE_LOST,
                    ));
                }
                log::info!("apple/agx: the device was done with {what} after {took} ms");
            }
            d.reset_fences(&[self.fence])
                .map_err(vkerr("vkResetFences"))?;
            waited.map_err(vkerr("vkWaitForFences"))
        }
    }

    /// The results `out` of the queries of `pool` from `first`, which `what`
    /// wrote. They are there once the fence is signalled, so one that is missing
    /// says that the host's driver ended the work (G2511): a call that waits for
    /// it stands for two minutes on RADV.
    ///
    /// # Safety
    ///
    /// `pool` is a pool of this device that holds these queries, and the
    /// submission that wrote them has been waited for.
    unsafe fn query_results(
        &self,
        pool: vk::QueryPool,
        first: u32,
        out: &mut [u64],
        what: &str,
    ) -> VkResult<()> {
        let flags = vk::QueryResultFlags::TYPE_64;
        // SAFETY: the function's contract.
        match unsafe { self.device.get_query_pool_results(pool, first, out, flags) } {
            Err(vk::Result::NOT_READY) => Err(no_results(what)),
            got => got.map_err(vkerr("vkGetQueryPoolResults")),
        }
    }

    /// #1916: the pool of the two timestamps of a submission of kernels
    /// and the two of a render's (#1928), where the device writes
    /// timestamps on compute and graphics queues and `family` has valid
    /// bits.
    unsafe fn timestamps(&mut self, family: u32) -> VkResult<()> {
        // SAFETY: the function's contract: handles of this live device.
        unsafe {
            let props = self.instance.get_physical_device_properties(self.physical);
            let families = self
                .instance
                .get_physical_device_queue_family_properties(self.physical);
            let bits = families
                .get(family as usize)
                .map_or(0, |f| f.timestamp_valid_bits);
            if props.limits.timestamp_compute_and_graphics == vk::FALSE || bits == 0 {
                return Ok(());
            }
            self.timestamps = self
                .device
                .create_query_pool(
                    &vk::QueryPoolCreateInfo::default()
                        .query_type(vk::QueryType::TIMESTAMP)
                        .query_count(4),
                    None,
                )
                .map_err(vkerr("vkCreateQueryPool"))?;
            self.timestamp_ns = f64::from(props.limits.timestamp_period);
            self.timestamp_bits = bits;
            Ok(())
        }
    }

    /// #1928: reset the two timestamps from `first` and write the first
    /// of them at the top of `cb`, where the queue writes timestamps.
    ///
    /// # Safety
    ///
    /// `cb` is a command buffer of this device in the recording state.
    unsafe fn time_from(&self, cb: vk::CommandBuffer, first: u32) {
        if self.timestamps == vk::QueryPool::null() {
            return;
        }
        // SAFETY: the function's contract.
        unsafe {
            self.device
                .cmd_reset_query_pool(cb, self.timestamps, first, 2);
            self.device.cmd_write_timestamp(
                cb,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                self.timestamps,
                first,
            );
        }
    }

    /// #1928: write the second of the two timestamps from `first` at the
    /// end of `cb`, after every command [`Self::time_from`] began.
    ///
    /// # Safety
    ///
    /// As for [`Self::time_from`], which recorded the first.
    unsafe fn time_to(&self, cb: vk::CommandBuffer, first: u32) {
        if self.timestamps == vk::QueryPool::null() {
            return;
        }
        #[cfg(test)]
        if self.without_results {
            return;
        }
        // SAFETY: the function's contract.
        unsafe {
            self.device.cmd_write_timestamp(
                cb,
                vk::PipelineStageFlags::BOTTOM_OF_PIPE,
                self.timestamps,
                first + 1,
            );
        }
    }

    /// #1928: the device's nanoseconds between the two timestamps from
    /// `first`, `None` where the queue writes none.
    ///
    /// # Safety
    ///
    /// The submission that wrote them has been waited for.
    unsafe fn timed(&self, first: u32) -> VkResult<Option<u64>> {
        if self.timestamps == vk::QueryPool::null() {
            return Ok(None);
        }
        let mut ticks = [0u64; 2];
        // SAFETY: the function's contract.
        unsafe { self.query_results(self.timestamps, first, &mut ticks, "a submission")? };
        Ok(Some(super::cdm::device_ns(
            ticks[0],
            ticks[1],
            self.timestamp_bits,
            self.timestamp_ns,
        )))
    }

    /// The physical device of `node`, checked for GH1 and GH2, and its
    /// logical device with the extensions of the import.
    unsafe fn select(instance: &ash::Instance, node: &Node) -> VkResult<Selected> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let physicals = instance
                .enumerate_physical_devices()
                .map_err(vkerr("vkEnumeratePhysicalDevices"))?;
            let physical = match node {
                Node::Render(path) => {
                    let dev = std::fs::metadata(path)
                        .map_err(|e| format!("{}: {e}", path.display()))?
                        .rdev();
                    physicals
                        .into_iter()
                        .find(|physical| {
                            let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
                            let mut props =
                                vk::PhysicalDeviceProperties2::default().push_next(&mut drm);
                            instance.get_physical_device_properties2(*physical, &mut props);
                            drm.has_render != 0
                                && drm.render_major == libc::major(dev) as i64
                                && drm.render_minor == libc::minor(dev) as i64
                        })
                        .ok_or_else(|| {
                            format!("no Vulkan device is the render node {}", path.display())
                        })?
                }
                Node::Software => physicals
                    .into_iter()
                    .find(|physical| {
                        instance
                            .get_physical_device_properties(*physical)
                            .device_type
                            == vk::PhysicalDeviceType::CPU
                    })
                    .ok_or("no software Vulkan device")?,
            };
            let mut v11 = vk::PhysicalDeviceVulkan11Properties::default();
            let mut v12 = vk::PhysicalDeviceVulkan12Properties::default();
            let mut v13 = vk::PhysicalDeviceVulkan13Properties::default();
            let mut host = vk::PhysicalDeviceExternalMemoryHostPropertiesEXT::default();
            let mut props = vk::PhysicalDeviceProperties2::default()
                .push_next(&mut v11)
                .push_next(&mut v12)
                .push_next(&mut v13)
                .push_next(&mut host);
            instance.get_physical_device_properties2(physical, &mut props);
            let props = props.properties;
            let name = CStr::from_ptr(props.device_name.as_ptr())
                .to_string_lossy()
                .into_owned();
            if props.api_version < vk::API_VERSION_1_3 {
                return Err(format!(
                    "{name} has Vulkan {:#x}, GH1 needs 1.3",
                    props.api_version
                ));
            }
            // GZ31w (R3), GZ32d: a translated module keeps signed zeros,
            // infinities and NaNs of 32 bits only where the host has the
            // float control; elsewhere a module whose result depends on it
            // is refused (`host_module`).
            let quad_swaps = v11
                .subgroup_supported_operations
                .contains(vk::SubgroupFeatureFlags::QUAD)
                && v11
                    .subgroup_supported_stages
                    .contains(vk::ShaderStageFlags::FRAGMENT);
            let float_preserve = v12.shader_signed_zero_inf_nan_preserve_float32 != 0;
            if !float_preserve {
                log::warn!(
                    "apple/agx: {name} lacks shaderSignedZeroInfNanPreserveFloat32: a translated shader goes to it without SignedZeroInfNanPreserve, and one whose result depends on it is refused (GZ32d)"
                );
            }
            let mut f12 = vk::PhysicalDeviceVulkan12Features::default();
            let mut f13 = vk::PhysicalDeviceVulkan13Features::default();
            let mut fborder = vk::PhysicalDeviceCustomBorderColorFeaturesEXT::default();
            let mut fprovoking = vk::PhysicalDeviceProvokingVertexFeaturesEXT::default();
            let mut fbias = vk::PhysicalDeviceDepthBiasControlFeaturesEXT::default();
            let mut fseam = vk::PhysicalDeviceNonSeamlessCubeMapFeaturesEXT::default();
            let mut fclip = vk::PhysicalDeviceDepthClipEnableFeaturesEXT::default();
            let mut flines = vk::PhysicalDeviceLineRasterizationFeaturesEXT::default();
            let base = {
                let mut features = vk::PhysicalDeviceFeatures2::default()
                    .push_next(&mut f12)
                    .push_next(&mut f13)
                    .push_next(&mut fborder)
                    .push_next(&mut fprovoking)
                    .push_next(&mut fbias)
                    .push_next(&mut fseam)
                    .push_next(&mut fclip)
                    .push_next(&mut flines);
                instance.get_physical_device_features2(physical, &mut features);
                features.features
            };
            if f13.dynamic_rendering == 0 || f12.buffer_device_address == 0 {
                return Err(format!(
                    "{name} lacks dynamicRendering (GH1) or bufferDeviceAddress (GH2, GD4)"
                ));
            }
            let required = module_features(&base).map_err(|e| format!("{name} lacks {e}"))?;
            let family = instance
                .get_physical_device_queue_family_properties(physical)
                .iter()
                .position(|q| {
                    q.queue_flags
                        .contains(vk::QueueFlags::GRAPHICS | vk::QueueFlags::COMPUTE)
                })
                .ok_or_else(|| format!("{name} has no queue of graphics and compute"))?
                as u32;
            let available = instance
                .enumerate_device_extension_properties(physical)
                .map_err(vkerr("vkEnumerateDeviceExtensionProperties"))?;
            let has = |want: &CStr| {
                available
                    .iter()
                    .any(|p| CStr::from_ptr(p.extension_name.as_ptr()) == want)
            };
            let dmabuf = has(ash::khr::external_memory_fd::NAME)
                && has(ash::ext::external_memory_dma_buf::NAME);
            let host_pointer = has(ash::ext::external_memory_host::NAME);
            // GZ9b: the input attachments of a fragment shader that reads
            // the tile, inside dynamic rendering.
            let local_read = has(ash::khr::dynamic_rendering_local_read::NAME) && {
                let mut lr = vk::PhysicalDeviceDynamicRenderingLocalReadFeaturesKHR::default();
                let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut lr);
                instance.get_physical_device_features2(physical, &mut features);
                lr.dynamic_rendering_local_read != 0
            };
            // GZ28c: `Offset` outside a gather.
            let maintenance8 = has(MAINTENANCE_8_NAME) && {
                let mut m8 = Maintenance8Features::new(false);
                let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut m8);
                instance.get_physical_device_features2(physical, &mut features);
                m8.maintenance8 != 0
            };
            // GZ31w (M5): a fused `Fma`.
            let (fused_fma, half_fma) = if has(SHADER_FMA_NAME) {
                let mut fma = ShaderFmaFeatures::new(false, false);
                let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut fma);
                instance.get_physical_device_features2(physical, &mut features);
                (fma.float32 != 0, fma.float16 != 0)
            } else {
                (false, false)
            };
            let conditional = has(ash::ext::conditional_rendering::NAME) && {
                let mut c = vk::PhysicalDeviceConditionalRenderingFeaturesEXT::default();
                let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut c);
                instance.get_physical_device_features2(physical, &mut features);
                c.conditional_rendering != 0
            };
            let capture = has(ash::ext::transform_feedback::NAME) && {
                let mut t = vk::PhysicalDeviceTransformFeedbackFeaturesEXT::default();
                let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut t);
                instance.get_physical_device_features2(physical, &mut features);
                t.transform_feedback != 0
            };
            // G2711: the part of a pipeline that the draws with one fragment
            // shader share.
            let pipeline_parts = has(ash::khr::pipeline_library::NAME)
                && has(ash::ext::graphics_pipeline_library::NAME)
                && {
                    let mut l = vk::PhysicalDeviceGraphicsPipelineLibraryFeaturesEXT::default();
                    let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut l);
                    instance.get_physical_device_features2(physical, &mut features);
                    let mut p = vk::PhysicalDeviceGraphicsPipelineLibraryPropertiesEXT::default();
                    let mut props = vk::PhysicalDeviceProperties2::default().push_next(&mut p);
                    instance.get_physical_device_properties2(physical, &mut props);
                    l.graphics_pipeline_library != 0
                        && p.graphics_pipeline_library_fast_linking != 0
                        && p.graphics_pipeline_library_independent_interpolation_decoration != 0
                };
            let robustness2 = has(ash::ext::robustness2::NAME);
            let access2 = robustness2 && {
                let mut r2 = vk::PhysicalDeviceRobustness2FeaturesEXT::default();
                let mut features = vk::PhysicalDeviceFeatures2::default().push_next(&mut r2);
                instance.get_physical_device_features2(physical, &mut features);
                r2.robust_image_access2 != 0
            };
            let features = Features {
                anisotropy: (base.sampler_anisotropy != 0)
                    .then_some(props.limits.max_sampler_anisotropy),
                mirror_clamp: f12.sampler_mirror_clamp_to_edge != 0,
                cube_array: base.image_cube_array != 0,
                dynamic_indexing: base.shader_sampled_image_array_dynamic_indexing != 0,
                custom_border: has(ash::ext::custom_border_color::NAME)
                    && fborder.custom_border_colors != 0
                    && fborder.custom_border_color_without_format != 0,
                non_seamless: has(ash::ext::non_seamless_cube_map::NAME)
                    && fseam.non_seamless_cube_map != 0,
                storage_without_format: base.shader_storage_image_read_without_format != 0
                    && base.shader_storage_image_write_without_format != 0,
                provoking_last: has(ash::ext::provoking_vertex::NAME)
                    && fprovoking.provoking_vertex_last != 0,
                depth_bias_clamp: base.depth_bias_clamp != 0,
                depth_bias_float: has(ash::ext::depth_bias_control::NAME)
                    && fbias.depth_bias_control != 0
                    && fbias.float_representation != 0,
                depth_bias_exact: fbias.depth_bias_exact != 0,
                computed: base.fragment_stores_and_atomics != 0
                    && f12.shader_buffer_int64_atomics != 0
                    && f12.shader_sampled_image_array_non_uniform_indexing != 0,
                vertex_stores: base.vertex_pipeline_stores_and_atomics != 0,
                fragment_stores: base.fragment_stores_and_atomics != 0,
                occlusion_precise: base.occlusion_query_precise != 0,
                widen_unorm8: matches!(node, Node::Software),
                output_layer: f12.shader_output_layer != 0 && f12.shader_output_viewport_index != 0,
                depth_clamp: base.depth_clamp != 0,
                depth_clip_enable: has(ash::ext::depth_clip_enable::NAME)
                    && fclip.depth_clip_enable != 0,
                bresenham: has(ash::ext::line_rasterization::NAME) && flines.bresenham_lines != 0,
                pipeline_parts,
                fill_non_solid: base.fill_mode_non_solid != 0,
                wide_lines: (base.wide_lines != 0).then_some(props.limits.line_width_range[1]),
                point_size_max: props.limits.point_size_range[1],
                clip_distances: if base.shader_clip_distance != 0 {
                    props.limits.max_clip_distances
                } else {
                    0
                },
                multi_viewport: (base.multi_viewport != 0).then_some(props.limits.max_viewports),
                colour_attachments: props.limits.max_color_attachments,
                sample_rate_shading: base.sample_rate_shading != 0,
                ms_counts: props.limits.framebuffer_color_sample_counts,
                conditional,
                capture,
                stencil_export: has(ash::ext::shader_stencil_export::NAME),
                max_width: props
                    .limits
                    .max_image_dimension2_d
                    .min(props.limits.max_framebuffer_width),
                input_attachments: props
                    .limits
                    .max_per_stage_descriptor_input_attachments
                    .min(props.limits.max_descriptor_set_input_attachments),
                stage_samplers: props
                    .limits
                    .max_per_stage_descriptor_samplers
                    .min(props.limits.max_descriptor_set_samplers),
                sample_offsets: maintenance8 && base.shader_image_gather_extended != 0,
                quad_swaps,
                primitive_id: base.geometry_shader != 0,
                float64: base.shader_float64 != 0,
                geometry_components: if base.geometry_shader != 0 {
                    props
                        .limits
                        .max_geometry_input_components
                        .min(props.limits.max_geometry_output_components)
                } else {
                    0
                },
                geometry_outputs: if base.geometry_shader != 0 {
                    props.limits.max_geometry_output_components
                } else {
                    0
                },
                scalar_layout: f12.scalar_block_layout != 0,
                fused_fma,
                native_half_fma: half_fma && f12.shader_float16 != 0,
                own_memory: props.device_type == vk::PhysicalDeviceType::DISCRETE_GPU,
                float_preserve,
                // A mode of 16 bits beside none of 32 bits needs the
                // independence of the two.
                native_halves: float_preserve
                    && v12.denorm_behavior_independence
                        != vk::ShaderFloatControlsIndependence::NONE
                    && v12.rounding_mode_independence != vk::ShaderFloatControlsIndependence::NONE
                    && f12.shader_float16 != 0
                    && v12.shader_denorm_preserve_float16 != 0
                    && v12.shader_rounding_mode_rte_float16 != 0
                    && v12.shader_signed_zero_inf_nan_preserve_float16 != 0,
                robust_images: robust_images(robustness2, access2, f13.robust_image_access != 0),
            };
            let mut extensions = Vec::new();
            if local_read {
                extensions.push(ash::khr::dynamic_rendering_local_read::NAME.as_ptr());
            }
            if features.custom_border {
                extensions.push(ash::ext::custom_border_color::NAME.as_ptr());
            }
            if features.non_seamless {
                extensions.push(ash::ext::non_seamless_cube_map::NAME.as_ptr());
            }
            if features.provoking_last {
                extensions.push(ash::ext::provoking_vertex::NAME.as_ptr());
            }
            if features.depth_clip_enable {
                extensions.push(ash::ext::depth_clip_enable::NAME.as_ptr());
            }
            if features.bresenham {
                extensions.push(ash::ext::line_rasterization::NAME.as_ptr());
            }
            if features.depth_bias_float {
                extensions.push(ash::ext::depth_bias_control::NAME.as_ptr());
            }
            if dmabuf {
                extensions.push(ash::khr::external_memory_fd::NAME.as_ptr());
                extensions.push(ash::ext::external_memory_dma_buf::NAME.as_ptr());
            }
            if host_pointer {
                extensions.push(ash::ext::external_memory_host::NAME.as_ptr());
            }
            if features.conditional {
                extensions.push(ash::ext::conditional_rendering::NAME.as_ptr());
            }
            if features.capture {
                extensions.push(ash::ext::transform_feedback::NAME.as_ptr());
            }
            if features.stencil_export {
                extensions.push(ash::ext::shader_stencil_export::NAME.as_ptr());
            }
            if features.sample_offsets {
                extensions.push(MAINTENANCE_8_NAME.as_ptr());
            }
            if features.fused_fma || features.native_halves && features.native_half_fma {
                extensions.push(SHADER_FMA_NAME.as_ptr());
            }
            if features.pipeline_parts {
                extensions.push(ash::khr::pipeline_library::NAME.as_ptr());
                extensions.push(ash::ext::graphics_pipeline_library::NAME.as_ptr());
            }
            if features.robust_images == RobustImages::Access2 {
                extensions.push(ash::ext::robustness2::NAME.as_ptr());
            }
            let mut e12 = vk::PhysicalDeviceVulkan12Features::default()
                .buffer_device_address(true)
                .sampler_mirror_clamp_to_edge(features.mirror_clamp)
                .shader_buffer_int64_atomics(features.computed)
                .shader_sampled_image_array_non_uniform_indexing(features.computed)
                .shader_output_layer(features.output_layer)
                .shader_output_viewport_index(features.output_layer)
                .shader_float16(features.native_halves)
                .scalar_block_layout(features.scalar_layout && super::general::is_wanted());
            let mut e13 = vk::PhysicalDeviceVulkan13Features::default()
                .dynamic_rendering(true)
                .robust_image_access(features.robust_images != RobustImages::None);
            let mut erobust =
                vk::PhysicalDeviceRobustness2FeaturesEXT::default().robust_image_access2(true);
            let mut eborder = vk::PhysicalDeviceCustomBorderColorFeaturesEXT::default()
                .custom_border_colors(true)
                .custom_border_color_without_format(true);
            let enabled = required
                .sampler_anisotropy(features.anisotropy.is_some())
                .image_cube_array(features.cube_array)
                .shader_sampled_image_array_dynamic_indexing(features.dynamic_indexing)
                .shader_storage_image_read_without_format(features.storage_without_format)
                .shader_storage_image_write_without_format(features.storage_without_format)
                .depth_bias_clamp(features.depth_bias_clamp)
                .fragment_stores_and_atomics(features.computed || features.fragment_stores)
                .vertex_pipeline_stores_and_atomics(features.vertex_stores)
                .occlusion_query_precise(features.occlusion_precise)
                .multi_viewport(features.multi_viewport.is_some())
                .shader_clip_distance(features.clip_distances != 0)
                .fill_mode_non_solid(features.fill_non_solid)
                .depth_clamp(features.depth_clamp)
                .wide_lines(features.wide_lines.is_some())
                .sample_rate_shading(features.sample_rate_shading)
                .shader_image_gather_extended(base.shader_image_gather_extended != 0)
                .geometry_shader(features.primitive_id)
                .shader_float64(features.float64);
            let mut eseam = vk::PhysicalDeviceNonSeamlessCubeMapFeaturesEXT::default()
                .non_seamless_cube_map(true);
            let mut eprovoking =
                vk::PhysicalDeviceProvokingVertexFeaturesEXT::default().provoking_vertex_last(true);
            let mut eclip =
                vk::PhysicalDeviceDepthClipEnableFeaturesEXT::default().depth_clip_enable(true);
            let mut elines =
                vk::PhysicalDeviceLineRasterizationFeaturesEXT::default().bresenham_lines(true);
            let mut econditional = vk::PhysicalDeviceConditionalRenderingFeaturesEXT::default()
                .conditional_rendering(true);
            let mut ecapture =
                vk::PhysicalDeviceTransformFeedbackFeaturesEXT::default().transform_feedback(true);
            let mut elr = vk::PhysicalDeviceDynamicRenderingLocalReadFeaturesKHR::default()
                .dynamic_rendering_local_read(true);
            let mut ebias = vk::PhysicalDeviceDepthBiasControlFeaturesEXT::default()
                .depth_bias_control(true)
                .float_representation(true)
                .depth_bias_exact(features.depth_bias_exact);
            let priorities = [1.0];
            let queues = [vk::DeviceQueueCreateInfo::default()
                .queue_family_index(family)
                .queue_priorities(&priorities)];
            let mut info = vk::DeviceCreateInfo::default()
                .queue_create_infos(&queues)
                .enabled_extension_names(&extensions)
                .enabled_features(&enabled)
                .push_next(&mut e12)
                .push_next(&mut e13);
            if local_read {
                info = info.push_next(&mut elr);
            }
            if features.conditional {
                info = info.push_next(&mut econditional);
            }
            if features.capture {
                info = info.push_next(&mut ecapture);
            }
            if features.custom_border {
                info = info.push_next(&mut eborder);
            }
            if features.non_seamless {
                info = info.push_next(&mut eseam);
            }
            if features.provoking_last {
                info = info.push_next(&mut eprovoking);
            }
            if features.depth_clip_enable {
                info = info.push_next(&mut eclip);
            }
            if features.bresenham {
                info = info.push_next(&mut elines);
            }
            if features.depth_bias_float {
                info = info.push_next(&mut ebias);
            }
            if features.robust_images == RobustImages::Access2 {
                info = info.push_next(&mut erobust);
            }
            let mut eparts = vk::PhysicalDeviceGraphicsPipelineLibraryFeaturesEXT::default()
                .graphics_pipeline_library(true);
            if features.pipeline_parts {
                info = info.push_next(&mut eparts);
            }
            let mut em8 = Maintenance8Features::new(true);
            if features.sample_offsets {
                info = info.push_next(&mut em8);
            }
            let half_fma = features.native_halves && features.native_half_fma;
            let mut efma = ShaderFmaFeatures::new(features.fused_fma, half_fma);
            if features.fused_fma || half_fma {
                info = info.push_next(&mut efma);
            }
            let device = instance
                .create_device(physical, &info, None)
                .map_err(vkerr("vkCreateDevice"))?;
            let window = (v13.max_buffer_size.min(1 << 32)) & !(uat::PAGE - 1);
            Ok(Selected {
                physical,
                name,
                family,
                device,
                dmabuf,
                host_pointer,
                host_align: host.min_imported_host_pointer_alignment,
                window,
                limits: ComputeLimits {
                    size: props.limits.max_compute_work_group_size,
                    invocations: props.limits.max_compute_work_group_invocations,
                    shared: props.limits.max_compute_shared_memory_size,
                },
                local_read,
                features,
            })
        }
    }

    /// The device's name and how each region of RAM reached it.
    pub fn describe(&self) -> String {
        format!("{}, guest RAM {:?}", self.name, self.imported)
    }

    /// How each region of guest RAM reached the device.
    pub fn imported(&self) -> &[Imported] {
        &self.imported
    }

    /// The layouts and the pipeline of [`Self::find_rows`] from its module, and
    /// that of [`Self::next_part`] from `next`.
    unsafe fn rows_pass(
        &mut self,
        module: vk::ShaderModule,
        next: vk::ShaderModule,
    ) -> VkResult<()> {
        let ranges = [vk::PushConstantRange::default()
            .stage_flags(vk::ShaderStageFlags::COMPUTE)
            .size(ROWS_PUSH_BYTES as u32)];
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let after = [vk::DescriptorSetLayoutBinding::default()
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::COMPUTE)];
            self.rows_set_layout = self
                .device
                .create_descriptor_set_layout(
                    &vk::DescriptorSetLayoutCreateInfo::default().bindings(&after),
                    None,
                )
                .map_err(vkerr("vkCreateDescriptorSetLayout"))?;
            self.rows_layout = self
                .device
                .create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default()
                        .set_layouts(&[self.rows_set_layout])
                        .push_constant_ranges(&ranges),
                    None,
                )
                .map_err(vkerr("vkCreatePipelineLayout"))?;
            let pipeline = |module| -> VkResult<vk::Pipeline> {
                let stage = vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::COMPUTE)
                    .module(module)
                    .name(c"main");
                let info = vk::ComputePipelineCreateInfo::default()
                    .stage(stage)
                    .layout(self.rows_layout);
                Ok(self
                    .device
                    .create_compute_pipelines(vk::PipelineCache::null(), &[info], None)
                    .map_err(|(_, e)| format!("vkCreateComputePipelines: {e}"))?[0])
            };
            let rows = pipeline(module)?;
            let next = pipeline(next);
            self.rows_pipeline = rows;
            self.next_part_pipeline = next?;
            Ok(())
        }
    }

    unsafe fn shaders(&mut self) -> VkResult<()> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let module = |bytes: &[u8]| -> VkResult<vk::ShaderModule> {
                let words = ash::util::read_spv(&mut std::io::Cursor::new(bytes))
                    .map_err(|e| format!("the test shader: {e}"))?;
                self.device
                    .create_shader_module(&vk::ShaderModuleCreateInfo::default().code(&words), None)
                    .map_err(vkerr("vkCreateShaderModule"))
            };
            self.vert = module(TEST_VERT)?;
            if self.features.output_layer {
                self.vert_layered = module(LAYERED_VERT)?;
            }
            self.frag = module(TEST_FRAG)?;
            let ranges = [vk::PushConstantRange::default()
                .stage_flags(vk::ShaderStageFlags::FRAGMENT)
                .size(16)];
            self.layout = self
                .device
                .create_pipeline_layout(
                    &vk::PipelineLayoutCreateInfo::default().push_constant_ranges(&ranges),
                    None,
                )
                .map_err(vkerr("vkCreatePipelineLayout"))?;
            // GZ26b2c: the passes of a multisampled attachment.
            if self.features.sample_rate_shading {
                self.spread = module(SPREAD_FRAG)?;
                self.gather = module(GATHER_FRAG)?;
                self.zs_spread_depth = module(ZS_SPREAD_DEPTH_FRAG)?;
                self.zs_gather_depth = module(ZS_GATHER_DEPTH_FRAG)?;
                self.zs_gather_stencil = module(ZS_GATHER_STENCIL_FRAG)?;
                if self.features.stencil_export {
                    self.zs_spread_stencil = module(ZS_SPREAD_STENCIL_FRAG)?;
                }
                let bindings = [vk::DescriptorSetLayoutBinding::default()
                    .binding(0)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT)];
                self.ms_set_layout = self
                    .device
                    .create_descriptor_set_layout(
                        &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                        None,
                    )
                    .map_err(vkerr("vkCreateDescriptorSetLayout"))?;
                let sets = [self.ms_set_layout];
                let ranges = [vk::PushConstantRange::default()
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT)
                    .size(4)];
                self.ms_layout = self
                    .device
                    .create_pipeline_layout(
                        &vk::PipelineLayoutCreateInfo::default()
                            .set_layouts(&sets)
                            .push_constant_ranges(&ranges),
                        None,
                    )
                    .map_err(vkerr("vkCreatePipelineLayout"))?;
            }
            let rows = module(CHANGED_ROWS_COMP)?;
            let made = module(NEXT_PART_COMP).and_then(|next| {
                let made = self.rows_pass(rows, next);
                self.device.destroy_shader_module(next, None);
                made
            });
            self.device.destroy_shader_module(rows, None);
            made
        }
    }

    fn memory_type(&self, bits: u32, flags: vk::MemoryPropertyFlags) -> Option<u32> {
        memory_type_of(self.memory_types().as_slice(), bits, flags)
    }

    /// The property flags of the device's memory types.
    fn memory_types(&self) -> Vec<vk::MemoryPropertyFlags> {
        // SAFETY: the physical device belongs to the live instance.
        let memory = unsafe {
            self.instance
                .get_physical_device_memory_properties(self.physical)
        };
        memory.memory_types[..memory.memory_type_count as usize]
            .iter()
            .map(|t| t.property_flags)
            .collect()
    }

    /// The buffer usage of every window and allocation.
    const USAGE: vk::BufferUsageFlags = vk::BufferUsageFlags::from_raw(
        vk::BufferUsageFlags::STORAGE_BUFFER.as_raw()
            | vk::BufferUsageFlags::SHADER_DEVICE_ADDRESS.as_raw()
            | vk::BufferUsageFlags::UNIFORM_BUFFER.as_raw()
            | vk::BufferUsageFlags::INDEX_BUFFER.as_raw()
            | vk::BufferUsageFlags::TRANSFER_SRC.as_raw()
            | vk::BufferUsageFlags::TRANSFER_DST.as_raw(),
    );

    unsafe fn buffer(
        &self,
        size: u64,
        external: Option<vk::ExternalMemoryHandleTypeFlags>,
    ) -> VkResult<vk::Buffer> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let mut ext = vk::ExternalMemoryBufferCreateInfo::default()
                .handle_types(external.unwrap_or_default());
            // G2120: the predicate of a render's parts is in one of these.
            // G2654: and the positions of a draw's vertices.
            let mut usage = Self::USAGE;
            if self.features.conditional && external.is_none() {
                usage |= vk::BufferUsageFlags::CONDITIONAL_RENDERING_EXT;
            }
            if self.features.capture && external.is_none() {
                usage |= vk::BufferUsageFlags::TRANSFORM_FEEDBACK_BUFFER_EXT;
            }
            let mut info = vk::BufferCreateInfo::default().size(size).usage(usage);
            if external.is_some() {
                info = info.push_next(&mut ext);
            }
            self.device
                .create_buffer(&info, None)
                .map_err(vkerr("vkCreateBuffer"))
        }
    }

    unsafe fn address(&self, buffer: vk::Buffer) -> u64 {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            self.device
                .get_buffer_device_address(&vk::BufferDeviceAddressInfo::default().buffer(buffer))
        }
    }

    /// Import each region of guest RAM in the order of `mode`; a region
    /// that imports no way is [`Imported::Copy`].
    unsafe fn import(
        &mut self,
        memory: &GuestMemory,
        mode: ImportMode,
        udmabuf: Option<&Udmabuf>,
        host_pointer: bool,
        host_align: u64,
        window: u64,
    ) {
        for region in memory.iter() {
            let guest = region.start_addr().0;
            let size = region.len();
            let mut how = Imported::Copy;
            let mut failed = Vec::new();
            if mode == ImportMode::Auto {
                match udmabuf {
                    // SAFETY: the region is of guest RAM, which outlives
                    // the renderer.
                    Some(host) => match unsafe { self.import_udmabuf(region, host, window) } {
                        Ok(()) => how = Imported::Udmabuf,
                        Err(why) => failed.push(format!("by udmabuf: {why}")),
                    },
                    None => failed.push("by udmabuf: the device imports no dma-buf".into()),
                }
            }
            if how == Imported::Copy && mode != ImportMode::Copy {
                if host_pointer {
                    // SAFETY: as above.
                    match unsafe { self.import_host(region, host_align, window) } {
                        Ok(()) => how = Imported::HostPointer,
                        Err(why) => failed.push(format!("by host pointer: {why}")),
                    }
                } else {
                    failed.push("by host pointer: the device imports none".into());
                }
            }
            for why in &failed {
                log::info!("apple/agx: RAM at {guest:#x} {why}");
            }
            if how == Imported::Copy {
                self.import_failures.extend(failed);
            }
            log::debug!("apple/agx: RAM at {guest:#x}, {size:#x} bytes: {how:?}");
            self.imported.push(how);
        }
    }

    /// The memory type for an import whose handle allows `bits`.
    unsafe fn import_type(
        &self,
        bits: u32,
        kind: vk::ExternalMemoryHandleTypeFlags,
        window: u64,
    ) -> VkResult<u32> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let probe = self.buffer(window.min(uat::PAGE), Some(kind))?;
            let req = self.device.get_buffer_memory_requirements(probe);
            self.device.destroy_buffer(probe, None);
            self.memory_type(
                bits & req.memory_type_bits,
                vk::MemoryPropertyFlags::empty(),
            )
            .ok_or_else(|| format!("no memory type in {bits:#x}"))
        }
    }

    /// The windows over `memory`, an import of the region at `guest`.
    unsafe fn windows(
        &mut self,
        memory: vk::DeviceMemory,
        guest: u64,
        size: u64,
        kind: vk::ExternalMemoryHandleTypeFlags,
        window: u64,
    ) -> VkResult<()> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            self.memories.push(memory);
            let first = self.windows.len();
            let made = self.bind_windows(memory, guest, size, kind, window);
            if made.is_err() {
                // A region is imported whole or not at all: the windows
                // already bound go with the memory, so `device_address`
                // and `imported` agree.
                for window in self.windows.drain(first..) {
                    self.device.destroy_buffer(window.buffer, None);
                }
                self.memories.pop();
                self.device.free_memory(memory, None);
            }
            made
        }
    }

    unsafe fn bind_windows(
        &mut self,
        memory: vk::DeviceMemory,
        guest: u64,
        size: u64,
        kind: vk::ExternalMemoryHandleTypeFlags,
        window: u64,
    ) -> VkResult<()> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let mut at = 0;
            while at < size {
                let len = window.min(size - at);
                let buffer = self.buffer(len, Some(kind))?;
                let req = self.device.get_buffer_memory_requirements(buffer);
                if !at.is_multiple_of(req.alignment) {
                    self.device.destroy_buffer(buffer, None);
                    return Err(format!(
                        "a window at {at:#x} is not aligned to {:#x}",
                        req.alignment
                    ));
                }
                if let Err(e) = self.device.bind_buffer_memory(buffer, memory, at) {
                    self.device.destroy_buffer(buffer, None);
                    return Err(format!("vkBindBufferMemory: {e}"));
                }
                let address = self.address(buffer);
                self.windows.push(Window {
                    guest: guest + at,
                    size: len,
                    buffer,
                    address,
                });
                at += len;
            }
            Ok(())
        }
    }

    fn allocate_flags() -> vk::MemoryAllocateFlagsInfo<'static> {
        vk::MemoryAllocateFlagsInfo::default().flags(vk::MemoryAllocateFlags::DEVICE_ADDRESS)
    }

    unsafe fn import_udmabuf(
        &mut self,
        region: &crate::GuestRegion,
        host: &Udmabuf,
        window: u64,
    ) -> VkResult<()> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let file = region.file_offset().ok_or("the region has no memfd")?;
            let size = region.len();
            // The ioctl answers `Invalid argument` for more than the limit.
            let problems = host.problems(size);
            if !problems.is_empty() {
                return Err(udmabuf::causes(&problems));
            }
            make_huge(region);
            let fd = udmabuf(file.file().as_raw_fd(), file.start(), size)?;
            let kind = vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT;
            let api = ash::khr::external_memory_fd::Device::new(&self.instance, &self.device);
            let mut props = vk::MemoryFdPropertiesKHR::default();
            api.get_memory_fd_properties(kind, fd.as_raw_fd(), &mut props)
                .map_err(vkerr("vkGetMemoryFdPropertiesKHR"))?;
            let index = self.import_type(props.memory_type_bits, kind, window)?;
            let mut import = vk::ImportMemoryFdInfoKHR::default()
                .handle_type(kind)
                .fd(fd.as_raw_fd());
            let mut flags = Self::allocate_flags();
            let memory = self
                .device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(size)
                        .memory_type_index(index)
                        .push_next(&mut import)
                        .push_next(&mut flags),
                    None,
                )
                .map_err(vkerr("vkAllocateMemory of the dma-buf"))?;
            // A successful import owns the descriptor.
            let _ = fd.into_raw_fd();
            self.windows(memory, region.start_addr().0, size, kind, window)
        }
    }

    unsafe fn import_host(
        &mut self,
        region: &crate::GuestRegion,
        align: u64,
        window: u64,
    ) -> VkResult<()> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let size = region.len();
            let pointer = region
                .get_host_address(MemoryRegionAddress(0))
                .map_err(|e| format!("the region's mapping: {e}"))?;
            if align == 0 || !(pointer as u64).is_multiple_of(align) || !size.is_multiple_of(align)
            {
                return Err(format!("the mapping is not aligned to {align:#x}"));
            }
            let kind = vk::ExternalMemoryHandleTypeFlags::HOST_ALLOCATION_EXT;
            let api = ash::ext::external_memory_host::Device::new(&self.instance, &self.device);
            let mut props = vk::MemoryHostPointerPropertiesEXT::default();
            (api.fp().get_memory_host_pointer_properties_ext)(
                self.device.handle(),
                kind,
                pointer as *const c_void,
                &mut props,
            )
            .result()
            .map_err(vkerr("vkGetMemoryHostPointerPropertiesEXT"))?;
            let index = self.import_type(props.memory_type_bits, kind, window)?;
            let mut import = vk::ImportMemoryHostPointerInfoEXT::default()
                .handle_type(kind)
                .host_pointer(pointer as *mut c_void);
            let mut flags = Self::allocate_flags();
            let memory = self
                .device
                .allocate_memory(
                    &vk::MemoryAllocateInfo::default()
                        .allocation_size(size)
                        .memory_type_index(index)
                        .push_next(&mut import)
                        .push_next(&mut flags),
                    None,
                )
                .map_err(vkerr("vkAllocateMemory of the host pointer"))?;
            self.windows(memory, region.start_addr().0, size, kind, window)
        }
    }

    /// The device address of the guest physical address `pa`, when its
    /// region is imported.
    pub fn device_address(&self, pa: u64) -> Option<u64> {
        self.windows
            .iter()
            .find(|w| pa >= w.guest && pa - w.guest < w.size)
            .map(|w| w.address + (pa - w.guest))
    }

    /// A host-visible buffer of `size` bytes with a device address.
    unsafe fn host_buffer(&self, size: u64) -> VkResult<Allocation> {
        // SAFETY: the function's contract.
        unsafe { self.mapped_buffer(size, Reads::Device) }
    }

    /// A [`Gpu::host_buffer`] whose bytes the CPU reads after the device
    /// wrote them, in memory that the CPU caches where the device has it
    /// (card #2989). The first host-visible type of a device is often one
    /// that the CPU does not cache: on RADV each read of it goes to RAM, and
    /// the store of a 1920 by 1080 target, one read a pixel, took 0.5 s.
    unsafe fn read_back_buffer(&self, size: u64) -> VkResult<Allocation> {
        // SAFETY: the function's contract.
        unsafe { self.mapped_buffer(size, Reads::Cpu) }
    }

    /// A [`Gpu::host_buffer`] that the threads of a shader read
    /// ([`Reads::Shaders`]).
    unsafe fn shader_buffer(&self, size: u64) -> VkResult<Allocation> {
        // SAFETY: the function's contract.
        unsafe { self.mapped_buffer(size, self.shader_reads()) }
    }

    /// Who reads a buffer that the threads of a shader read.
    fn shader_reads(&self) -> Reads {
        match self.features.own_memory {
            true => Reads::Shaders,
            false => Reads::Device,
        }
    }

    /// The buffer of an earlier job, filled with zeros, or a new one. On a
    /// refusal what waits for a job is given up, and the host asked again.
    unsafe fn mapped_buffer(&self, size: u64, reads: Reads) -> VkResult<Allocation> {
        // SAFETY: the function's contract.
        unsafe { self.taken_or_new(size, reads, 0) }
    }

    /// A [`Gpu::mapped_buffer`] whose first `size` bytes the caller writes
    /// before the device or the CPU reads any of them: they are not filled with
    /// zeros first, which took 2 to 3 ms of a job with large ones (card #3729).
    unsafe fn overwritten_buffer(&self, size: u64, reads: Reads) -> VkResult<Allocation> {
        // SAFETY: the function's contract.
        unsafe { self.taken_or_new(size, reads, size) }
    }

    /// The buffer of an earlier job, zeros from byte `from` on, or a new one.
    unsafe fn taken_or_new(&self, size: u64, reads: Reads, from: u64) -> VkResult<Allocation> {
        let spare = spares::buffer_size(size);
        let bytes = spare.unwrap_or(size);
        // SAFETY: the function's contract, and no command uses a buffer that
        // an earlier job gave back; its mapping holds `bytes`, and `from` is at
        // most `size`.
        unsafe {
            if spare.is_some() {
                let had = self.spare_buffers.borrow_mut().take(&(bytes, reads));
                if let Some(had) = had {
                    Costs::count(&self.costs.cleared, bytes - from, || {
                        std::ptr::write_bytes(
                            had.map.add(from as usize),
                            0,
                            (bytes - from) as usize,
                        )
                    });
                    return Ok(had);
                }
            }
            allocate_or_fall_back(
                reads,
                |reads| Costs::count(&self.costs.made, bytes, || self.new_buffer(bytes, reads)),
                || self.drop_spares(),
            )
        }
    }

    unsafe fn new_buffer(&self, size: u64, reads: Reads) -> VkResult<Allocation> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let buffer = self.buffer(size, None)?;
            let req = self.device.get_buffer_memory_requirements(buffer);
            let Some(index) = host_type(&self.memory_types(), req.memory_type_bits, reads) else {
                self.device.destroy_buffer(buffer, None);
                return Err("no host-visible memory type".into());
            };
            let mut flags = Self::allocate_flags();
            let memory = match self.device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size)
                    .memory_type_index(index)
                    .push_next(&mut flags),
                None,
            ) {
                Ok(memory) => memory,
                Err(e) => {
                    self.device.destroy_buffer(buffer, None);
                    return Err(format!("vkAllocateMemory: {e}"));
                }
            };
            let mut allocation = Allocation {
                buffer,
                memory,
                map: std::ptr::null_mut(),
                address: 0,
                bytes: size,
                reads,
            };
            let made = (|| -> VkResult<()> {
                self.device
                    .bind_buffer_memory(buffer, memory, 0)
                    .map_err(vkerr("vkBindBufferMemory"))?;
                allocation.map = self
                    .device
                    .map_memory(memory, 0, vk::WHOLE_SIZE, vk::MemoryMapFlags::empty())
                    .map_err(vkerr("vkMapMemory"))? as *mut u8;
                allocation.address = self.address(buffer);
                Ok(())
            })();
            match made {
                Ok(()) => Ok(allocation),
                Err(why) => {
                    self.destroy_buffer(&allocation);
                    Err(why)
                }
            }
        }
    }

    /// Give the table of a job up: its words wait for a later job in the same
    /// address space. No command uses it.
    unsafe fn free_table(&mut self, table: Table) {
        let parts = [table.copies, table.marks, table.marks_out, table.zero];
        let mut gone: Vec<Allocation> = parts.into_iter().flatten().collect();
        match table.of {
            Some((base, tables)) => {
                let kept = KeptTable {
                    tables,
                    words: table.words,
                    pages: table.pages,
                    table: table.table,
                };
                let bytes = kept.bytes();
                let out = self.kept_tables.keep(base, kept, bytes);
                gone.extend(out.iter().map(|k| k.table));
            }
            None => gone.push(table.table),
        }
        for buffer in &gone {
            // SAFETY: the function's contract.
            unsafe { self.free(buffer) };
        }
    }

    /// The table of an earlier job in the address space of `base`, with what
    /// the guest changed in its page tables since, `None` where it is to be
    /// made again. No command is pending.
    unsafe fn kept_table(&mut self, users: &UserVm, base: u64) -> Option<KeptTable> {
        let mut kept = self.kept_tables.take(&base)?;
        let changed = users.changed_tables(&mut kept.tables);
        let holds = changed.is_some_and(|changed| {
            changed.iter().all(|(chunk, pages)| {
                // SAFETY: the function's contract.
                unsafe { kept.put(*chunk, pages, |pa| self.device_address(pa)) }
            })
        });
        if holds {
            return Some(kept);
        }
        // SAFETY: the function's contract.
        unsafe { self.free(&kept.table) };
        None
    }

    /// Drop the address tables kept between jobs. No command is pending.
    unsafe fn drop_kept_tables(&mut self) -> bool {
        let gone = self.kept_tables.clear();
        for kept in &gone {
            // SAFETY: the function's contract.
            unsafe { self.free(&kept.table) };
        }
        !gone.is_empty()
    }

    /// Give a buffer back, for a later job. No command uses it.
    unsafe fn free(&self, allocation: &Allocation) {
        let (key, bytes) = ((allocation.bytes, allocation.reads), allocation.bytes);
        let gone = match spares::buffer_size(bytes) {
            Some(size) if size == bytes => {
                let mut spares = self.spare_buffers.borrow_mut();
                spares.keep(key, *allocation, bytes)
            }
            _ => vec![*allocation],
        };
        for gone in &gone {
            // SAFETY: the function's contract.
            unsafe { self.destroy_buffer(gone) };
        }
    }

    /// Destroy what waits for a later job: whether there was any.
    unsafe fn drop_spares(&self) -> bool {
        let buffers = self.spare_buffers.borrow_mut().clear();
        for buffer in &buffers {
            // SAFETY: the function's contract: no command uses what an earlier
            // job gave back.
            unsafe { self.destroy_buffer(buffer) };
        }
        let images = self.spare_images.borrow_mut().clear();
        for made in &images {
            // SAFETY: as above.
            unsafe { self.destroy_image_of(made.0, made.1) };
        }
        !buffers.is_empty() || !images.is_empty()
    }

    unsafe fn destroy_buffer(&self, allocation: &Allocation) {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            Costs::count(&self.costs.freed, allocation.bytes, || {
                self.device.destroy_buffer(allocation.buffer, None);
                self.device.free_memory(allocation.memory, None);
            });
        }
    }

    /// The pipeline of the test shader for these attachment formats.
    unsafe fn pipeline(&mut self, formats: &[vk::Format]) -> VkResult<vk::Pipeline> {
        if let Some(pipeline) = self.pipelines.get(formats) {
            return Ok(*pipeline);
        }
        // SAFETY: the function's contract.
        let pipeline = unsafe { self.graphics(self.frag, self.layout, formats, 1)? };
        self.pipelines.insert(formats.to_vec(), pipeline);
        Ok(pipeline)
    }

    /// A pipeline of one triangle over the framebuffer, with the fragment
    /// shader `frag`, for attachments of `formats` (`UNDEFINED` for none)
    /// of `samples` samples.
    unsafe fn graphics(
        &self,
        frag: vk::ShaderModule,
        layout: vk::PipelineLayout,
        formats: &[vk::Format],
        samples: u32,
    ) -> VkResult<vk::Pipeline> {
        // SAFETY: the function's contract.
        unsafe { self.graphics_of(self.vert, frag, layout, formats, samples) }
    }

    /// [`Gpu::graphics`] with the vertex shader `vert`: the layered one of
    /// a layered render pass (GZ26b2b), which draws the triangle once for
    /// each instance into the instance's layer.
    unsafe fn graphics_of(
        &self,
        vert: vk::ShaderModule,
        frag: vk::ShaderModule,
        layout: vk::PipelineLayout,
        formats: &[vk::Format],
        samples: u32,
    ) -> VkResult<vk::Pipeline> {
        // SAFETY: the function's contract.
        unsafe {
            self.maker().pipeline_of(
                vert,
                vk::ShaderModule::null(),
                frag,
                layout,
                formats,
                vk::PrimitiveTopology::TRIANGLE_LIST,
                false,
                false,
                None,
                false,
                true,
                &[],
                samples,
                HostRaster::FILL,
                Share::Whole,
            )
        }
    }
}

impl Maker {
    /// A pipeline of the vertex shader `vert` and the fragment shader
    /// `frag` for attachments of `formats`, with the viewport and the
    /// scissor as dynamic state, and the cull mode and the front face too
    /// when `cull` is set. With `zs`, the depth and stencil attachment
    /// formats (`UNDEFINED` for none), the depth and stencil state is
    /// dynamic too (GZ9b). The attachments have `samples` samples
    /// (GZ26b2c). `writes` are the components `frag` writes into each
    /// render target it names ([`write_mask`]). `share` says which part of a
    /// pipeline it is (G2711). GZ31k: the pipeline
    /// rasterizes as `rasterize` says, and with `cull` the line width is
    /// dynamic too.
    #[allow(clippy::too_many_arguments)]
    unsafe fn pipeline_of(
        &self,
        vert: vk::ShaderModule,
        geom: vk::ShaderModule,
        frag: vk::ShaderModule,
        layout: vk::PipelineLayout,
        formats: &[vk::Format],
        topology: vk::PrimitiveTopology,
        restart: bool,
        cull: bool,
        zs: Option<(vk::Format, vk::Format)>,
        provoking_last: bool,
        colour_writes: bool,
        writes: &[(u32, u32)],
        samples: u32,
        rasterize: HostRaster,
        share: Share,
    ) -> VkResult<vk::Pipeline> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let stage = |stage, module| {
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(stage)
                    .module(module)
                    .name(c"main")
            };
            let mut stages = vec![stage(vk::ShaderStageFlags::VERTEX, vert)];
            // GZ34a: a geometry shader that draws wide lines in parts.
            if geom != vk::ShaderModule::null() {
                stages.push(stage(vk::ShaderStageFlags::GEOMETRY, geom));
            }
            // GZ25d: a null `frag` is a pipeline of the vertex stage alone.
            match share {
                Share::Fragment => stages = vec![stage(vk::ShaderStageFlags::FRAGMENT, frag)],
                Share::Whole if frag != vk::ShaderModule::null() => {
                    stages.push(stage(vk::ShaderStageFlags::FRAGMENT, frag));
                }
                // The part has it.
                Share::Ends => stages.clear(),
                Share::Whole | Share::Rest | Share::Stages | Share::Capture => {}
            }
            let stages = &stages[..];
            let vertex = vk::PipelineVertexInputStateCreateInfo::default();
            let assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
                .topology(topology)
                .primitive_restart_enable(restart);
            // GZ28d: the count of viewports and scissors is dynamic too,
            // as a draw gives the host each of its viewports.
            let viewport = vk::PipelineViewportStateCreateInfo::default();
            let mut provoking =
                vk::PipelineRasterizationProvokingVertexStateCreateInfoEXT::default()
                    .provoking_vertex_mode(vk::ProvokingVertexModeEXT::LAST_VERTEX);
            let mut clip = vk::PipelineRasterizationDepthClipStateCreateInfoEXT::default()
                .depth_clip_enable(rasterize.depth_clip);
            let mut raster = vk::PipelineRasterizationStateCreateInfo::default()
                .polygon_mode(rasterize.polygon)
                .rasterizer_discard_enable(rasterize.discard)
                .depth_clamp_enable(rasterize.depth_clamp)
                .cull_mode(vk::CullModeFlags::NONE)
                .line_width(1.0);
            // GZ9c: GL's provoking vertex, the last.
            if provoking_last {
                raster = raster.push_next(&mut provoking);
            }
            // GZ31k: a depth clip that is not the depth clamp's opposite
            // (`VK_EXT_depth_clip_enable`, which the plan's check asks for).
            if rasterize.depth_clip == rasterize.depth_clamp {
                raster = raster.push_next(&mut clip);
            }
            // GZ31k: Bresenham lines (`VK_EXT_line_rasterization`, which
            // the plan's check asks for).
            let mut lines = vk::PipelineRasterizationLineStateCreateInfoEXT::default()
                .line_rasterization_mode(vk::LineRasterizationModeEXT::BRESENHAM);
            if rasterize.bresenham {
                raster = raster.push_next(&mut lines);
            }
            let multisample = vk::PipelineMultisampleStateCreateInfo::default()
                .rasterization_samples(sample_count(samples));
            // GZ31i: a target takes only the components the fragment
            // shader writes into it, as a `st_tile` keeps the others in
            // the tile.
            let blend: Vec<_> = (0u32..)
                .zip(formats)
                .map(|(rt, _)| {
                    vk::PipelineColorBlendAttachmentState::default().color_write_mask(
                        if colour_writes {
                            write_mask(writes, rt)
                        } else {
                            vk::ColorComponentFlags::empty()
                        },
                    )
                })
                .collect();
            let blending = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend);
            let mut dynamic = vec![
                vk::DynamicState::VIEWPORT_WITH_COUNT,
                vk::DynamicState::SCISSOR_WITH_COUNT,
            ];
            if cull {
                dynamic.extend([
                    vk::DynamicState::CULL_MODE,
                    vk::DynamicState::FRONT_FACE,
                    vk::DynamicState::LINE_WIDTH,
                ]);
            }
            if zs.is_some() {
                dynamic.extend([
                    vk::DynamicState::DEPTH_TEST_ENABLE,
                    vk::DynamicState::DEPTH_WRITE_ENABLE,
                    vk::DynamicState::DEPTH_COMPARE_OP,
                    vk::DynamicState::STENCIL_TEST_ENABLE,
                    vk::DynamicState::STENCIL_OP,
                    vk::DynamicState::STENCIL_COMPARE_MASK,
                    vk::DynamicState::STENCIL_WRITE_MASK,
                    vk::DynamicState::STENCIL_REFERENCE,
                    vk::DynamicState::DEPTH_BIAS_ENABLE,
                    vk::DynamicState::DEPTH_BIAS,
                ]);
            }
            let dynamic = vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dynamic);
            let (depth_format, stencil_format) =
                zs.unwrap_or((vk::Format::UNDEFINED, vk::Format::UNDEFINED));
            let mut rendering = vk::PipelineRenderingCreateInfo::default()
                .color_attachment_formats(formats)
                .depth_attachment_format(depth_format)
                .stencil_attachment_format(stencil_format);
            let depth_stencil = vk::PipelineDepthStencilStateCreateInfo::default();
            use vk::GraphicsPipelineLibraryFlagsEXT as Of;
            // What of a pipeline this is, unless it is a whole one.
            let of = match share {
                Share::Whole => Of::empty(),
                Share::Fragment => Of::FRAGMENT_SHADER,
                Share::Rest => {
                    Of::VERTEX_INPUT_INTERFACE
                        | Of::PRE_RASTERIZATION_SHADERS
                        | Of::FRAGMENT_OUTPUT_INTERFACE
                }
                Share::Stages => Of::PRE_RASTERIZATION_SHADERS,
                Share::Ends => Of::VERTEX_INPUT_INTERFACE | Of::FRAGMENT_OUTPUT_INTERFACE,
                Share::Capture => Of::VERTEX_INPUT_INTERFACE | Of::PRE_RASTERIZATION_SHADERS,
            };
            let mut of = vk::GraphicsPipelineLibraryCreateInfoEXT::default().flags(of);
            let mut info = vk::GraphicsPipelineCreateInfo::default()
                .stages(stages)
                .vertex_input_state(&vertex)
                .input_assembly_state(&assembly)
                .viewport_state(&viewport)
                .rasterization_state(&raster)
                .multisample_state(&multisample)
                .color_blend_state(&blending)
                .depth_stencil_state(&depth_stencil)
                .dynamic_state(&dynamic)
                .layout(layout)
                .push_next(&mut rendering);
            if !matches!(share, Share::Whole) {
                info = info
                    .flags(vk::PipelineCreateFlags::LIBRARY_KHR)
                    .push_next(&mut of);
            }
            Ok(self
                .device
                .create_graphics_pipelines(vk::PipelineCache::null(), &[info], None)
                .map_err(|(_, e)| format!("vkCreateGraphicsPipelines: {e}"))?[0])
        }
    }
}

impl Gpu {
    /// The address table of the job's context, in a host-visible buffer:
    /// a page's device address is its imported RAM's, or, for a page of
    /// RAM that is not imported and that the job names, its copy's. `stores`:
    /// where the marks of the pages that the job stores into are.
    unsafe fn table(
        &mut self,
        users: &UserVm,
        slot: u32,
        copy: impl Fn(u64) -> bool,
        limit: usize,
        stores: MarksIn,
    ) -> VkResult<Table> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let of_tables = |f| format!("the context {slot}'s tables: {f}");
            let base = users.ttb0(slot).map_err(of_tables)?;
            if let Some(kept) = self.kept_table(users, base) {
                let chunks = (kept.words.len() - TABLE_TOP - TABLE_HEAD) / TABLE_SECOND;
                let (marks, marks_out) = match self.marks(chunks, stores) {
                    Ok(marks) => marks,
                    Err(why) => {
                        self.free(&kept.table);
                        return Err(why);
                    }
                };
                let mut table = Table {
                    table: kept.table,
                    copies: None,
                    copied: Vec::new(),
                    marks,
                    marks_out,
                    words: kept.words,
                    pages: kept.pages,
                    of: Some((base, kept.tables)),
                    zero: None,
                };
                let at = translate::TABLE_MARKS as usize;
                table.words[at] = table.marks.as_ref().map_or(0, |m| m.address);
                *(table.table.map as *mut u64).add(at) = table.words[at];
                return Ok(table);
            }
            let (tables, pages, complete) =
                users.tables(slot, MAX_TABLE_PAGES).map_err(of_tables)?;
            if !complete {
                return Err(format!(
                    "the context {slot} maps more than {MAX_TABLE_PAGES} pages (GR8)"
                ));
            }
            // The copies of GD4's fallback: each page `copy` names that
            // maps and is not imported.
            let copied: Vec<(u64, u64)> = pages
                .iter()
                .copied()
                .filter(|(va, pa)| copy(*va) && self.device_address(*pa).is_none())
                .collect();
            if copied.len() > limit {
                return Err(format!(
                    "the context {slot} has {} pages of RAM that are not imported, past the {limit} the fallback of GD4 copies (GR8)",
                    copied.len()
                ));
            }
            let copies = if copied.is_empty() {
                None
            } else {
                let copies = self.read_back_buffer(copied.len() as u64 * uat::PAGE)?;
                for (n, (_, pa)) in copied.iter().enumerate() {
                    let out = std::slice::from_raw_parts_mut(
                        copies.map.add(n * uat::PAGE as usize),
                        uat::PAGE as usize,
                    );
                    use vm_memory::Bytes;
                    if users
                        .memory()
                        .read_slice(out, vm_memory::GuestAddress(*pa))
                        .is_err()
                    {
                        self.free(&copies);
                        return Err(format!("a named page at {pa:#x} is not RAM"));
                    }
                }
                Some(copies)
            };
            // Count the second levels first: the table's size gives its
            // address, which the first level holds.
            let chunks: std::collections::BTreeSet<u64> =
                pages.iter().map(|(va, _)| va >> 25).collect();
            let words = TABLE_TOP + TABLE_HEAD + chunks.len() * TABLE_SECOND;
            let made = self.shader_buffer(words as u64 * 8).and_then(|table| {
                let marks = self
                    .marks(chunks.len(), stores)
                    .inspect_err(|_| self.free(&table))?;
                Ok((table, marks))
            });
            let (table, (marks, marks_out)) = match made {
                Ok(made) => made,
                Err(why) => {
                    if let Some(copies) = &copies {
                        self.free(copies);
                    }
                    return Err(why);
                }
            };
            let at = marks.as_ref().map_or(0, |m| m.address);
            // A page that has no address of its own is of this job alone.
            let mut whole = true;
            let words = address_table(&pages, table.address, at, |va, pa| {
                self.device_address(pa).or_else(|| {
                    whole = false;
                    let copies = copies.as_ref()?;
                    let n = copied.iter().position(|(c, _)| *c == va)?;
                    Some(copies.address + n as u64 * uat::PAGE)
                })
            });
            std::ptr::copy_nonoverlapping(words.as_ptr() as *const u8, table.map, words.len() * 8);
            Ok(Table {
                table,
                copies,
                copied,
                marks,
                marks_out,
                words,
                pages,
                of: tables.filter(|_| whole).map(|tables| (base, tables)),
                zero: None,
            })
        }
    }

    /// The buffer that the shaders of a job mark their pages in, a bit for each
    /// entry of the `chunks` second levels, all clear, and its copy for the CPU.
    unsafe fn marks(
        &self,
        chunks: usize,
        stores: MarksIn,
    ) -> VkResult<(Option<Allocation>, Option<Allocation>)> {
        let bytes = (chunks * TABLE_SECOND / 8).max(16);
        // SAFETY: the function's contract; the mappings hold the bytes, and no
        // command uses a buffer that was just made.
        unsafe {
            if stores == MarksIn::Nowhere {
                return Ok((None, None));
            }
            let read = self.read_back_buffer(bytes as u64)?;
            std::ptr::write_bytes(read.map, 0, bytes);
            if stores == MarksIn::Host {
                return Ok((Some(read), None));
            }
            let made = self.shader_buffer(bytes as u64);
            let marks = made.inspect_err(|_| self.free(&read))?;
            std::ptr::write_bytes(marks.map, 0, bytes);
            Ok((Some(marks), Some(read)))
        }
    }

    /// Record the copy of the marks of `table` for the CPU, where they are in
    /// the memory of a card, behind the kernels in `cb`.
    ///
    /// # Safety
    ///
    /// `cb` is a command buffer of this device that records outside a
    /// rendering, and the table lives until the device is done.
    unsafe fn copy_marks(&self, cb: vk::CommandBuffer, table: &Table) {
        use vk::{AccessFlags as A, PipelineStageFlags as S};
        let (Some(marks), Some(out)) = (&table.marks, &table.marks_out) else {
            return;
        };
        #[cfg(test)]
        self.copied_marks.set(self.copied_marks.get() + 1);
        let d = &self.device;
        let none = vk::DependencyFlags::empty();
        let barrier = |src, dst| {
            vk::MemoryBarrier::default()
                .src_access_mask(src)
                .dst_access_mask(dst)
        };
        let copy = vk::BufferCopy::default().size(marks.bytes.min(out.bytes));
        let wrote = barrier(A::SHADER_WRITE, A::TRANSFER_READ);
        let read = barrier(A::TRANSFER_WRITE, A::HOST_READ);
        // SAFETY: the function's contract; both buffers hold the bytes.
        unsafe {
            d.cmd_pipeline_barrier(cb, S::COMPUTE_SHADER, S::TRANSFER, none, &[wrote], &[], &[]);
            d.cmd_copy_buffer(cb, marks.buffer, out.buffer, &[copy]);
            d.cmd_pipeline_barrier(cb, S::TRANSFER, S::HOST, none, &[read], &[], &[]);
        }
    }

    /// The render pass of one fragment job (GD3) with its stored
    /// attachments, and their write-back to guest RAM (GD6). `samples` is
    /// the job's samples: its targets', or those of its sample locations
    /// when it stores none (R1 of GZ25b).
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        targets: &[Target],
        extent: (u32, u32),
        samples: u32,
        layers: u32,
        program: Program,
        bg: Option<&Background>,
        plan: Option<&Plan>,
        textures: &Textures,
        mut pass: Pass<'_>,
    ) -> Result<(), String> {
        self.stored = None;
        self.write_back_ns = 0;
        self.pipeline_ns = 0;
        self.run_ns = 0;
        self.read_back_ns = 0;
        let probe = matches!(pass, Pass::Probe(..));
        self.costs.begin();
        let mut staged = Vec::with_capacity(targets.len());
        // SAFETY: handles of this live device; every submission of the job is
        // waited for, so the device uses no buffer of the targets.
        unsafe {
            let result = self
                .stage(users, slot, targets, bg, extent, &mut staged)
                .and_then(|()| {
                    self.costs.end_of(Part::Targets);
                    self.render_staged(
                        users,
                        slot,
                        targets,
                        extent,
                        samples,
                        layers,
                        program,
                        bg,
                        plan,
                        textures,
                        &mut pass,
                        &mut staged,
                    )
                })
                .and_then(|()| match probe || pass.runs_again() {
                    // GZ24: a probe writes nothing back; G2395: nor does a
                    // pass that runs again.
                    true => {
                        for (target, s) in targets.iter().zip(&mut staged) {
                            s.fill(target);
                            // The pass drew into the attachment; a probe has
                            // images of its own.
                            if !probe {
                                s.reload_attachment();
                            }
                        }
                        Ok(())
                    }
                    false => self.write_back(users, slot, targets, extent, layers, &mut staged),
                });
            self.costs.end_of(Part::Store);
            // After a job that failed the buffers are not the targets.
            for (target, s) in targets.iter().zip(staged) {
                let gone = match &result {
                    Ok(()) => {
                        let bytes = s.bytes(target);
                        self.kept_targets.keep(s.kept, s.buffers, bytes)
                    }
                    Err(_) => {
                        self.kept_targets.forget(s.kept);
                        vec![s.buffers]
                    }
                };
                for buffers in gone {
                    self.free_target(&buffers);
                }
            }
            self.costs.end_of(Part::Free);
            log::debug!(
                "apple/agx: a {} by part: {}",
                if probe { "probe pass" } else { "pass" },
                self.costs
            );
            result
        }
    }

    /// The targets of a job as guest memory holds them, into `staged`: those
    /// kept from an earlier job, brought up to date, or read whole (card
    /// #3169).
    ///
    /// # Safety
    ///
    /// The device uses no buffer of a kept target.
    unsafe fn stage(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        targets: &[Target],
        bg: Option<&Background>,
        extent: (u32, u32),
        staged: &mut Vec<Staged>,
    ) -> Result<(), String> {
        let log = self.log.clone();
        let watch = log.of(Reader::Targets);
        self.kept_targets.sync(&watch);
        let context = users.ttb0(slot).ok();
        for target in targets {
            // GZ11e L10: a target the background program overwrites takes
            // nothing from its metadata, whose modes may be stale
            // (`Background::overwrites`).
            let overwritten = bg.is_some_and(|b| b.overwrites(target, extent));
            let counts = &mut self.kept_targets.counts;
            let mut counted = *counts;
            let held = context.and_then(|c| self.kept_targets.take(c, target));
            // SAFETY: the function's contract, for the buffers' mappings and
            // the free of one.
            unsafe {
                let mut buffers = None;
                if let Some((mut kept, held)) = held {
                    if let Some(changed) = kept.refresh(users, slot, &watch, &mut counted) {
                        let mut s = Staged {
                            kept,
                            buffers: held,
                        };
                        let row = Staged::size(target)
                            / (target.height as usize * target.view.layers as usize);
                        for image in s.buffers.images.iter_mut().flat_map(|i| i.kept_mut()) {
                            for r in &changed {
                                image.stale[r.start / row..r.end.div_ceil(row)].fill(true);
                            }
                        }
                        if target.view.resolve.is_some() {
                            s.fill(target);
                        } else {
                            let map = std::slice::from_raw_parts_mut(
                                s.buffers.held.map,
                                Staged::size(target),
                            );
                            for r in changed {
                                map[r.clone()].copy_from_slice(&s.kept.packed()[r]);
                            }
                        }
                        staged.push(s);
                        self.kept_targets.counts = counted;
                        continue;
                    }
                    self.kept_targets.forget(kept);
                    buffers = Some(held);
                }
                let made = Kept::load(users, slot, &watch, target, overwritten, &mut counted);
                self.kept_targets.counts = counted;
                let kept = match made {
                    Ok(kept) => kept,
                    Err(why) => {
                        if let Some(buffers) = &buffers {
                            self.free_target(buffers);
                        }
                        return Err(why);
                    }
                };
                let buffers = match buffers {
                    Some(mut buffers) => {
                        for image in buffers.images.iter_mut().flat_map(|i| i.kept_mut()) {
                            image.stale.fill(true);
                        }
                        buffers
                    }
                    None => self.target_buffers(target)?,
                };
                let s = Staged { kept, buffers };
                s.fill(target);
                staged.push(s);
            }
        }
        Ok(())
    }

    /// The buffers of `target`.
    ///
    /// # Safety
    ///
    /// The caller fills them ([`Staged::fill`]) before a use, and frees them
    /// ([`Self::free_target`]).
    unsafe fn target_buffers(&self, target: &Target) -> VkResult<TargetBuffers> {
        let rows = target.height as u64 * u64::from(target.view.layers);
        // SAFETY: the function's contract.
        unsafe {
            // `Staged::fill` writes all of it; the padding of a target under 16
            // bytes is not used.
            let held = self.overwritten_buffer(Staged::size(target).max(16) as u64, Reads::Cpu)?;
            let images = match stays_on_device(target, self.stays_from) {
                false => None,
                true => Some(TargetImages {
                    attachment: None,
                    before: None,
                    spans: self
                        .read_back_buffer(rows * 8)
                        .inspect_err(|_| self.free(&held))?,
                }),
            };
            Ok(TargetBuffers { held, images })
        }
    }

    /// # Safety
    ///
    /// The device uses none of the buffers.
    unsafe fn free_target(&self, buffers: &TargetBuffers) {
        // SAFETY: the function's contract.
        unsafe {
            self.free(&buffers.held);
            if let Some(images) = &buffers.images {
                self.free(&images.spans);
                for image in images.kept() {
                    self.destroy_target_image(image);
                }
            }
        }
    }

    /// # Safety
    ///
    /// The device does not use the image.
    unsafe fn destroy_target_image(&self, image: &TargetImage) {
        // SAFETY: the function's contract.
        unsafe {
            if let Some(raw) = &image.raw {
                self.device.destroy_descriptor_pool(raw.pool, None);
                self.device.destroy_image_view(raw.view, None);
            }
            self.destroy_made(image.made);
        }
    }

    /// GD6: each attachment back in its guest layout, the rows that the job
    /// changed.
    ///
    /// # Safety
    ///
    /// The device has written the buffers of `staged`, and does no more.
    unsafe fn write_back(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        targets: &[Target],
        extent: (u32, u32),
        layers: u32,
        staged: &mut [Staged],
    ) -> Result<(), String> {
        let written = std::time::Instant::now();
        let counts = &mut self.kept_targets.counts;
        let result = targets.iter().zip(staged).try_for_each(|(target, s)| {
            let TargetBuffers { held, images } = &mut s.buffers;
            // SAFETY: the function's contract; the buffer maps this many bytes.
            let drawn = unsafe { std::slice::from_raw_parts_mut(held.map, Staged::size(target)) };
            if target.view.resolve.is_some() {
                let mut mean = resolved_target(target, s.kept.packed(), drawn, extent, layers);
                return s.kept.store(users, slot, &mut mean, None, counts).map(drop);
            }
            let Some(images) = images else {
                return s.kept.store(users, slot, drawn, None, counts).map(drop);
            };
            let rows = target.height as usize * target.view.layers as usize;
            // SAFETY: the function's contract; the buffer maps two words for
            // each row.
            let spans =
                unsafe { std::slice::from_raw_parts(images.spans.map as *const [u32; 2], rows) };
            let changed = (0..rows)
                .zip(spans)
                .filter(|(_, [_, through])| *through != 0)
                .map(|(n, [from, through])| (n, (target.width - from) as usize..*through as usize))
                .collect();
            let stored = s.kept.store(users, slot, drawn, Some(changed), counts)?;
            for (image, rows) in [
                (&mut images.attachment, &stored.rounded),
                (&mut images.before, &stored.changed),
            ] {
                if let Some(image) = image {
                    rows.iter().for_each(|n| image.stale[*n] = true);
                }
            }
            Ok(())
        });
        self.write_back_ns = written.elapsed().as_nanos() as u64;
        result
    }

    /// Drop the targets kept between jobs. No command is pending.
    unsafe fn drop_kept_targets(&mut self) {
        for buffers in self.kept_targets.clear() {
            // SAFETY: the function's contract.
            unsafe { self.free_target(&buffers) };
        }
    }

    /// [`Gpu::render`] between the load of its targets and their write-back.
    ///
    /// # Safety
    ///
    /// No command is pending, and `staged` are the targets.
    #[allow(clippy::too_many_arguments)]
    unsafe fn render_staged(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        stored: &[Target],
        extent: (u32, u32),
        samples: u32,
        layers: u32,
        program: Program,
        bg: Option<&Background>,
        plan: Option<&Plan>,
        textures: &Textures,
        pass: &mut Pass<'_>,
        staged: &mut [Staged],
    ) -> Result<(), String> {
        let (probe, ahead) = match &pass {
            Pass::Probe(_, ahead) => (true, *ahead),
            Pass::Real(_) => (false, None),
        };
        // G445: the pass draws into the attachments, and the write-back
        // stores into the targets, which are the same but for a resolve.
        let targets: &[Target] = &stored.iter().map(Target::attachment).collect::<Vec<_>>();
        if let Program::Test { word } = program {
            if !word.is_multiple_of(4) {
                return Err(format!(
                    "the test shader's word at {word:#x} is not aligned"
                ));
            }
            if targets.iter().any(|t| t.format.is_integer()) {
                return Err("the test shader writes no integer target".into());
            }
        }
        let staging: Vec<vk::Buffer> = staged.iter().map(|s| s.buffers.held.buffer).collect();
        // SAFETY: every handle below is of this device; the command buffer
        // is waited for before any of its objects is destroyed or its
        // staging memory read.
        unsafe {
            let tables = match program {
                Program::Test { word } => {
                    match self.table(
                        users,
                        slot,
                        |va| va == word & !(uat::PAGE - 1),
                        1,
                        MarksIn::Nowhere,
                    ) {
                        Ok(tables) => Some(tables),
                        Err(why) => {
                            return Err(why);
                        }
                    }
                }
                // GZ26b3: a background program that clears a spilled
                // render target writes its image through the table, and the
                // draws' shaders that read guest memory read it through the
                // same table. GZ26b4: each page of the context that is not
                // imported is copied (GD4's fallback, as a compute job's
                // are), once for the whole job, so that a draw reads its
                // vertices and sees the clear and the stores before it, and
                // what the stores change is written back after the job.
                Program::Guest
                    if bg.is_some_and(|b| b.push)
                        || plan.is_some_and(|p| !p.draws.is_empty() && p.needs_table()) =>
                {
                    if bg.is_some_and(|b| b.push) && !self.features.fragment_stores {
                        return Err(format!(
                            "a background program that clears a spilled render target by address, which needs fragmentStoresAndAtomics, which {} lacks (GZ26b3)",
                            self.name
                        ));
                    }
                    let stores = bg.is_some_and(|b| b.push) || plan.is_some_and(|p| p.stores());
                    let stores = match stores {
                        true => MarksIn::Host,
                        false => MarksIn::Nowhere,
                    };
                    let made = self
                        .table(users, slot, |_| true, kernels::MAX_COPY_PAGES, stores)
                        // G3021: the barrier of a fragment shader is an atomic
                        // operation on this word, for each pixel of each draw. A
                        // card with a memory of its own has it there: over the
                        // bus that took 10 to 15 ns for each pixel.
                        .and_then(|mut t| match self.shader_buffer(16) {
                            Ok(zero) => {
                                std::ptr::write_bytes(zero.map, 0, 16);
                                #[cfg(test)]
                                {
                                    self.barrier_word = Some(zero.reads);
                                }
                                t.zero = Some(zero);
                                Ok(t)
                            }
                            Err(why) => {
                                self.free_table(t);
                                Err(why)
                            }
                        });
                    match made {
                        Ok(tables) => Some(tables),
                        Err(why) => {
                            return Err(why);
                        }
                    }
                }
                Program::Preserve | Program::Guest => None,
            };
            // GZ26b4: the copies as they were made, against which the
            // write-back finds what the job's stores changed.
            let mut before = match tables
                .as_ref()
                .and_then(|t| t.copies.as_ref().map(|c| (t, c)))
            {
                Some((t, c)) => {
                    std::slice::from_raw_parts(c.map, t.copied.len() * uat::PAGE as usize).to_vec()
                }
                None => Vec::new(),
            };
            let uniforms = match bg {
                Some(bg) => match self.host_buffer(bg.uniforms.len() as u64) {
                    Ok(buffer) => {
                        std::ptr::copy_nonoverlapping(
                            bg.uniforms.as_ptr(),
                            buffer.map,
                            bg.uniforms.len(),
                        );
                        Some(buffer)
                    }
                    Err(why) => {
                        if let Some(tables) = tables {
                            self.free_table(tables);
                        }
                        return Err(why);
                    }
                },
                None => None,
            };
            self.costs.end_of(Part::Table);
            let mut images = Vec::new();
            let mut pool = vk::DescriptorPool::null();
            let mut queries = vk::QueryPool::null();
            let mut extra = Vec::new();
            // G448: a probe's draws store nothing.
            let refreshes = match plan {
                Some(p) if !probe => {
                    let uses: Vec<Vec<usize>> = textures
                        .of_shader
                        .iter()
                        .zip(&textures.of_table)
                        .map(|(own, table)| own.iter().chain(table).copied().collect())
                        .collect();
                    let spans: Vec<_> = textures.uploads.iter().map(|u| u.spans.clone()).collect();
                    p.refreshes(&uses, &spans)
                }
                _ => Vec::new(),
            };
            let mut sampled: Made = Vec::new();
            let mut held: Vec<DeviceImage<MadeImage>> = Vec::new();
            let mut samplers = Vec::new();
            let mut bg_samplers = Vec::new();
            let plan = plan.filter(|p| !p.draws.is_empty());
            // GD28 of GZ31y: each thread of the draws may take a kernel
            // thread's most, and the render's count alone bounds the steps
            // of the render (#1908), whatever the pixels its draws cover.
            let thread_steps = self.draw_thread_steps;
            // GZ9b: the depth and stencil attachment, its values from guest
            // memory where the job loads them.
            let zs = plan.and_then(|p| p.zs).map(|z| (z, ZsHost::of(&z)));
            let mut zs_buffer: Option<Allocation> = None;
            let local_read = self.local_read;
            let slots = targets.iter().map(|t| t.index + 1).max().unwrap_or(0) as usize;
            let checked = host_attachments(
                &self.name,
                slots,
                plan.iter()
                    .flat_map(|p| p.draws.iter().map(|d| p.shaders[d.fs].attachments.len())),
                self.features.colour_attachments,
                self.features.input_attachments,
            );
            // GZ26b2c: what a multisampled render pass does not take.
            let checked =
                checked.and_then(|()| self.multisampled(targets, samples, program, zs.as_ref()));
            // GZ31d C4: a host format that is not core's colour attachment.
            let checked = checked.and_then(|()| self.colour_attachments(targets));
            // GZ31k, GZ33t (K6 of GZ33n), GZ34a: the width of the lines.
            let gpu = &*self;
            let checked = checked.and_then(|()| {
                plan.iter()
                    .flat_map(|p| p.draws.iter().map(move |d| gpu.draw_lines(p, d)))
                    .try_for_each(|r| r.map(drop))
            });
            let layered = layers > 1
                || plan.is_some_and(|p| {
                    p.draws
                        .iter()
                        .any(|d| p.shaders[d.vs].layer || p.shaders[d.fs].layer)
                });
            let result = match plan {
                _ if checked.is_err() => checked.map(|()| DrawBuffers::default()),
                _ if layered && !self.features.output_layer => Err(format!(
                    "a layered render pass, which needs shaderOutputLayer, which {} lacks (GZ26b2b)",
                    self.name
                )),
                Some(plan)
                    if plan.draws.iter().any(|d| {
                        (d.raster.depth_clamp && !self.features.depth_clamp)
                            || (d.raster.depth_clip == d.raster.depth_clamp
                                && !self.features.depth_clip_enable)
                    }) =>
                {
                    Err(format!(
                        "a draw that clamps its depth or does not clip it, which needs depthClamp and VK_EXT_depth_clip_enable, which {} lacks (GZ31k)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.bresenham && plan.draws.iter().any(|d| d.raster.bresenham) =>
                {
                    Err(format!(
                        "a draw of Bresenham lines, which needs VK_EXT_line_rasterization's bresenhamLines, which {} lacks (GZ31k)",
                        self.name
                    ))
                }
                Some(plan)
                    if plan
                        .draws
                        .iter()
                        .any(|d| d.raster.polygon != draw::PolygonMode::Fill)
                        && !self.features.fill_non_solid =>
                {
                    Err(format!(
                        "a draw in the polygon mode Line or Point, which needs fillModeNonSolid, which {} lacks (GZ31k)",
                        self.name
                    ))
                }
                Some(plan)
                    if plan
                        .draws
                        .iter()
                        .any(|d| plan.shaders[d.vs].clip_distances > self.features.clip_distances) =>
                {
                    Err(format!(
                        "a draw of {} user clip distances, which needs shaderClipDistance and as many maxClipDistances, which {} lacks (GZ31k)",
                        plan.draws
                            .iter()
                            .map(|d| plan.shaders[d.vs].clip_distances)
                            .max()
                            .unwrap_or(0),
                        self.name
                    ))
                }
                Some(plan)
                    if plan.draws.iter().any(|d| {
                        d.viewports.len() > 1
                            && self
                                .features
                                .multi_viewport
                                .is_none_or(|most| d.viewports.len() > most as usize)
                    }) =>
                {
                    Err(format!(
                        "a draw of {} viewports, which needs multiViewport and as many maxViewports, which {} lacks (GZ28d)",
                        plan.draws.iter().map(|d| d.viewports.len()).max().unwrap_or(0),
                        self.name
                    ))
                }
                Some(plan) if !local_read && plan.draws.iter().any(|d| plan.reads_tile(d)) => {
                    Err(format!(
                        "a fragment shader reads the tile, which needs VK_KHR_dynamic_rendering_local_read, which {} lacks",
                        self.name
                    ))
                }
                // GZ33c: and one that runs its zs_emit's tests reads the
                // depth and stencil attachment so.
                Some(plan) if !local_read && plan.reads_zs() => {
                    Err(format!(
                        "a fragment shader runs the depth or stencil test before it writes guest memory, which needs VK_KHR_dynamic_rendering_local_read, which {} lacks (GZ33c)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.provoking_last
                        && plan.draws.iter().any(|d| d.provoking_last) =>
                {
                    Err(format!(
                        "a flat varying of the last vertex, which needs VK_EXT_provoking_vertex, which {} lacks",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.depth_bias_clamp
                        && plan
                            .draws
                            .iter()
                            .any(|d| d.depth_bias.is_some_and(|b| b.clamp != 0.0)) =>
                {
                    Err(format!(
                        "a clamped depth bias, which needs depthBiasClamp, which {} lacks",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.depth_bias_float
                        && plan
                            .draws
                            .iter()
                            .any(|d| d.depth_bias.is_some_and(|b| b.integer)) =>
                {
                    Err(format!(
                        "a depth bias under DBIAS_IS_INT, an offset in depth units, which needs VK_EXT_depth_bias_control's floatRepresentation, which {} lacks",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.computed
                        && plan.draws.iter().any(|d| plan.computed(d)) =>
                {
                    Err(format!(
                        "a texture at an offset the thread computes, which needs fragmentStoresAndAtomics, shaderBufferInt64Atomics and shaderSampledImageArrayNonUniformIndexing, which {} lacks (GZ24)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.computed
                        && plan
                            .draws
                            .iter()
                            .any(|d| plan.shaders[d.fs].sampler_per_thread) =>
                {
                    Err(format!(
                        "a sampler that a register names, which needs shaderSampledImageArrayNonUniformIndexing, which {} lacks (G2559)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.occlusion_precise
                        && plan
                            .draws
                            .iter()
                            .any(|d| d.occlusion.is_some_and(|o| o.counting)) =>
                {
                    Err(format!(
                        "a counting occlusion query, which needs occlusionQueryPrecise, which {} lacks (GZ25)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.sample_offsets
                        && plan.draws.iter().any(|d| {
                            plan.shaders[d.vs].sample_offsets || plan.shaders[d.fs].sample_offsets
                        }) =>
                {
                    Err(format!(
                        "a sample at a texel offset the shader computes, outside a gather, which needs VK_KHR_maintenance8 and shaderImageGatherExtended, which {} lacks (GZ28c)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.quad_swaps
                        && plan.draws.iter().any(|d| plan.shaders[d.fs].quad_swaps) =>
                {
                    Err(format!(
                        "a fragment shader that swaps values in its quad, which needs the quad operations of a subgroup in the fragment stage, which {} lacks (G377)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.primitive_id
                        && plan.draws.iter().any(|d| plan.shaders[d.fs].primitive_id) =>
                {
                    Err(format!(
                        "a fragment shader that reads the primitive ID, which needs geometryShader, which {} lacks (GZ30e)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.primitive_id
                        && plan.draws.iter().any(|d| plan.shaders[d.fs].planes.is_some()) =>
                {
                    Err(format!(
                        "a draw of triangles whose varyings are planes, which need geometryShader, which {} lacks (G1180)",
                        self.name
                    ))
                }
                Some(plan)
                    if let Some(why) = plan.draws.iter().find_map(|d| {
                        let vs = &plan.shaders[d.vs];
                        // The position, and the layer beside the varyings.
                        let gives = 4 + vs.varyings.len() + usize::from(vs.layer);
                        let most = self.features.geometry_components;
                        if d.topology != Topology::Rectangles {
                            None
                        } else if gives as u32 > most {
                            Some(format!("gives out {gives} components, past the {most} of a geometry shader"))
                        } else if vs.layer && vs.layer_varying.is_none() {
                            Some("writes the layer at no place a geometry shader reads".into())
                        } else {
                            None
                        }
                    }) =>
                {
                    Err(format!(
                        "a draw of rectangles whose vertex shader {why}, on {} (G61)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.stencil_export
                        && plan.draws.iter().any(|d| plan.shaders[d.fs].stencil_ref) =>
                {
                    Err(format!(
                        "a fragment shader that writes the stencil reference, which needs VK_EXT_shader_stencil_export, which {} lacks (GZ31e)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.vertex_stores
                        && plan.draws.iter().any(|d| plan.shaders[d.vs].computed_push) =>
                {
                    Err(format!(
                        "a texture at an offset a vertex shader computes, which needs vertexPipelineStoresAndAtomics, which {} lacks (GZ24)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.fragment_stores
                        && plan.draws.iter().any(|d| plan.shaders[d.fs].stores) =>
                {
                    Err(format!(
                        "a spilled render target, which a fragment shader writes by address and which needs fragmentStoresAndAtomics, which {} lacks (GZ26b3)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.vertex_stores
                        && plan.draws.iter().any(|d| plan.shaders[d.vs].steps) =>
                {
                    Err(format!(
                        "a loop in a vertex shader, whose bound of steps needs vertexPipelineStoresAndAtomics, which {} lacks (#1889)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.fragment_stores
                        && plan.draws.iter().any(|d| plan.shaders[d.fs].steps) =>
                {
                    Err(format!(
                        "a loop in a fragment shader, whose bound of steps needs fragmentStoresAndAtomics, which {} lacks (#1889)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.vertex_stores
                        && plan.draws.iter().any(|d| plan.checks_points(d)) =>
                {
                    Err(format!(
                        "a draw of points whose size the host checks against its largest point, which needs vertexPipelineStoresAndAtomics, which {} lacks (N3 of GZ33o)",
                        self.name
                    ))
                }
                Some(plan)
                    if plan.draws.iter().any(|d| {
                        !self.features.vertex_stores && plan.shaders[d.vs].texture_check
                            || !self.features.fragment_stores && plan.shaders[d.fs].texture_check
                    }) =>
                {
                    Err(format!(
                        "a texture whose number is in a register, which the shader checks, and which needs vertexPipelineStoresAndAtomics or fragmentStoresAndAtomics, which {} lacks (G2031)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.fragment_stores
                        && plan.draws.iter().any(|d| plan.checks_calls(d)) =>
                {
                    Err(format!(
                        "a call through a register in a fragment shader, which needs fragmentStoresAndAtomics, which {} lacks (G2210)",
                        self.name
                    ))
                }
                Some(plan)
                    if !self.features.vertex_stores
                        && plan.draws.iter().any(|d| plan.shaders[d.vs].stores) =>
                {
                    Err(format!(
                        "a vertex shader that stores to memory (transform feedback), which needs vertexPipelineStoresAndAtomics, which {} lacks (GZ18b)",
                        self.name
                    ))
                }
                Some(plan) => self.draw_buffers(
                    plan,
                    tables.as_ref().map(|t| {
                        (t.table.address, t.zero.as_ref().map_or(0, |z| z.address))
                    }),
                    textures,
                    probe,
                    thread_steps,
                    &mut extra,
                    &refreshes,
                    &mut sampled,
                    &mut held,
                    &mut samplers,
                ),
                None => Ok(DrawBuffers::default()),
            }
            .and_then(|buffers| {
                self.costs.end_of(Part::Textures);
                if let Some((z, host)) = &zs {
                    let buffer = self.read_back_buffer(host.size.max(16) as u64)?;
                    let map = buffer.map;
                    zs_buffer = Some(buffer);
                    zs_load(users, slot, z, host, map)?;
                }
                // G41 (card #2929): the background program's samplers.
                for s in bg.iter().flat_map(|b| &b.samplers) {
                    bg_samplers.push((s.binding, self.sampler(&s.sampler)?));
                }
                Ok(buffers)
            })
            .and_then(|buffers| {
                // GD30 of GZ32l: how the render runs past its budget.
                let refreshed = refreshes.iter().any(|r| !r.is_empty());
                let mode = plan.map(|p| match refreshed {
                    true => draw::RenderParts::Never(
                        "a draw of the render samples what an earlier draw stored, which a later part has not stored yet (G448)",
                    ),
                    false => {
                        p.render_parts(u64::from(extent.0) * u64::from(extent.1), probe)
                    }
                });
                let forced = self.forced_parts().is_some() && plan.is_some();
                let from_start = forced || matches!(mode, Some(draw::RenderParts::FromTheStart));
                // The runs of the render's draws so far, and GD33 of GS1 the
                // starts in parts among them.
                let mut runs = 0u32;
                let mut starts = 0u32;
                let rendered = loop {
                    let again = runs > 0;
                    runs += 1;
                    #[cfg(test)]
                    {
                        self.last_runs = runs;
                        self.last_submissions = 0;
                    }
                    if again {
                        // GD32: the run in parts is a submission after
                        // the job's first.
                        self.deadline_checked("the render's run in parts")?;
                        // The run in parts after the whole render or a part
                        // of it was refused (GD33 of GS1): every
                        // attachment, the depth and stencil and the host
                        // images as they were before it, and the host's
                        // queries made again.
                        self.destroy_images(&mut images, staged);
                        if pool != vk::DescriptorPool::null() {
                            self.device.destroy_descriptor_pool(pool, None);
                            pool = vk::DescriptorPool::null();
                        }
                        if queries != vk::QueryPool::null() {
                            self.device.destroy_query_pool(queries, None);
                            queries = vk::QueryPool::null();
                        }
                        for (target, s) in stored.iter().zip(&mut *staged) {
                            s.fill(target);
                            // The run before drew into the attachment.
                            s.reload_attachment();
                        }
                        if let (Some((z, host)), Some(buffer)) = (&zs, &zs_buffer) {
                            zs_load(users, slot, z, host, buffer.map)?;
                        }
                        if let Some(status) = buffers.steps_status {
                            set_steps_limit(status, self.render_steps);
                        }
                    }
                    let run = std::time::Instant::now();
                    let mut convert = |uploads: &[usize]| {
                        // The stores in the copies of pages that are not
                        // imported, first.
                        if let Some(t) = &tables {
                            write_back_copies(users, t, &mut before)?;
                        }
                        for &u in uploads {
                            let host = convert_again(users, slot, &textures.uploads[u])?;
                            std::ptr::copy_nonoverlapping(
                                host.as_ptr(),
                                buffers.texture_maps[u],
                                host.len(),
                            );
                        }
                        Ok(())
                    };
                    let rendered = self.record_and_wait(
                    targets,
                    &staging,
                    // A probe draws into images of its own.
                    if probe { &mut [] } else { &mut *staged },
                    extent,
                    samples,
                    layers,
                    program,
                    // The background program's push constants: the
                    // test shader's, or a clear of a spilled target's.
                    tables
                        .as_ref()
                        .filter(|_| {
                            matches!(program, Program::Test { .. }) || bg.is_some_and(|b| b.push)
                        })
                        .map(|t| {
                        (
                            t.table.address,
                            match program {
                                Program::Test { word } => word,
                                _ => t.zero.as_ref().map_or(0, |z| z.address),
                            },
                        )
                    }),
                    bg.zip(uniforms.as_ref()).map(|(b, u)| (b, u, &bg_samplers[..])),
                    plan.map(|p| (p, &buffers)),
                    ahead,
                    zs.zip(zs_buffer.as_ref())
                        .map(|((z, host), buffer)| (z, host, buffer)),
                    &mut images,
                    &mut pool,
                    &mut queries,
                    (from_start || again).then(|| PartsRun {
                        thread_steps,
                        start: starts,
                        // GD33 of GS1: the most of one thread so far, kept
                        // in the status buffer across the runs.
                        most: if starts == 0 {
                            0
                        } else {
                            buffers.steps_status.map_or(0, |status| {
                                super::cdm::thread_most_steps(steps_most(status))
                            })
                        },
                    }),
                    refreshed.then_some(Refresh {
                        before: &refreshes,
                        convert: &mut convert,
                    }),
                )?;
                    self.run_ns += run.elapsed().as_nanos() as u64;
                    // N3 of GZ33o (#2254): a point the host would have
                    // clamped to its largest is refused by name.
                    if let (Some(plan), Some(status)) = (plan, buffers.point_status) {
                        // The host-coherent status buffer, written by the
                        // submission waited for (`point_status_bits`).
                        let bits = point_status_bits(status);
                        point_refusal(plan, bits, self.features.point_size_max, &self.name)?;
                    }
                    // G2031: a number of a texture that names none.
                    if let (Some(plan), Some(status)) = (plan, buffers.texture_status) {
                        let at = vmlab_hv_agx::translate::DRAW_STATUS_TEXTURE as usize;
                        // As above, and the buffer has the word.
                        let word = std::ptr::read_volatile(status.add(at).cast::<u32>());
                        texture_number_refusal(plan, word)?;
                    }
                    // G2210: a function that the probe did not find.
                    if let (Some(plan), Some(status)) = (plan, buffers.call_status) {
                        let at = vmlab_hv_agx::translate::DRAW_STATUS_CALL as usize;
                        // As above, and the buffer has the word.
                        let word = std::ptr::read_volatile(status.add(at).cast::<u32>());
                        call_refusal(plan, word)?;
                    }
                    let in_parts = from_start || again;
                    // #1889: the budget of the next render from this one's
                    // rate, and the refusal of a job a thread of whose draws
                    // ran past its budget.
                    let refused = match rendered.refused.clone() {
                        Some(why) => Some(why),
                        None => self.render_steps_checked(
                            plan,
                            &buffers,
                            thread_steps,
                            rendered.took,
                            rendered.part,
                        )?,
                    };
                    if in_parts {
                        starts += 1;
                    }
                    match (refused, mode) {
                        (None, _) => break rendered,
                        // GD30 of GZ32l: no fragment program stores, and
                        // nothing of the render has reached guest RAM. GD33
                        // of GS1: a part refused starts it again in smaller
                        // parts, at most `MAX_RENDER_STARTS` starts.
                        (Some(why), Some(draw::RenderParts::AfterRefusal))
                            if starts < super::cdm::MAX_RENDER_STARTS =>
                        {
                            log::debug!(
                                "apple/agx: {why}; the render starts again in parts, start {} of at most {} (GD33)",
                                starts + 1,
                                super::cdm::MAX_RENDER_STARTS
                            );
                        }
                        (Some(why), Some(draw::RenderParts::AfterRefusal)) => {
                            return Err(format!(
                                "{why}, at the last of its {} starts in parts (MAX_RENDER_STARTS, GD33)",
                                super::cdm::MAX_RENDER_STARTS
                            ));
                        }
                        (Some(why), Some(draw::RenderParts::Never(reason))) => {
                            return Err(format!("{why}: {reason}"));
                        }
                        // GD34 of GS1: a render that stores keeps the
                        // refusal, and names the parts that stored.
                        (Some(why), Some(draw::RenderParts::FromTheStart)) => {
                            return Err(format!("{why}{}", stored_parts(rendered.part)));
                        }
                        (Some(why), None) => return Err(why),
                    }
                };
                // GZ24: the probe's sets, or the real draws' misses.
                let read_back = std::time::Instant::now();
                for (n, mapped) in buffers.probes.iter().enumerate() {
                    let Some((map, len)) = *mapped else { continue };
                    let bytes = std::slice::from_raw_parts(map as *const u8, len);
                    match pass {
                        Pass::Probe(out, _) => {
                            let (keys, lost) = super::probe_set::read_set(bytes)
                                .map_err(|e| format!("draw {n}: {e}"))?;
                            out.push(draw::Probed { draw: n, keys, lost });
                        }
                        Pass::Real(missed) => {
                            let at = PROBE_MISSES as usize;
                            let misses =
                                u32::from_le_bytes(bytes[at..at + 4].try_into().expect("4 bytes"));
                            if misses == 0 {
                                continue;
                            }
                            // G2395: for a pass with a fuller table.
                            if let Some(missed) = missed {
                                // A set past a table's size gives no key: the
                                // misses stay.
                                let (keys, lost) =
                                    super::probe_set::read_set(bytes).unwrap_or_default();
                                missed.push(draw::Probed { draw: n, keys, lost });
                            } else {
                                // GD38 (GZ33w): with the name of rung 3 and
                                // the places of a dependent draw.
                                let note = plan
                                    .and_then(|p| p.draws.get(n).map(|d| p.dependence(d)))
                                    .map(draw::dependent_note)
                                    .unwrap_or_default();
                                log::warn!(
                                    "apple/agx: GX16: draw {n} took {misses} sample(s) of textures at computed offsets its probe did not see (rung 3 of GD18{note}): they gave zero"
                                );
                            }
                        }
                    }
                }
                self.read_back_ns = read_back.elapsed().as_nanos() as u64;
                #[cfg(test)]
                {
                    self.copied_sets += usize::from(buffers.sets.is_some());
                }
                if pass.runs_again() {
                    return Ok(());
                }
                // GD21: each draw's host query into its slot, GD29 of GZ32l
                // with the parts' before the last added.
                if let Some(plan) = plan
                    && queries != vk::QueryPool::null()
                {
                    self.occlusion_write_back(users, slot, plan, queries, &rendered.queries)?;
                }
                Ok(())
            })
            .and_then(|()| match (&zs, &zs_buffer) {
                // GZ24: a probe writes nothing back, G2395: nor does a pass
                // that runs again.
                _ if probe || pass.runs_again() => Ok(()),
                (Some((z, host)), Some(buffer)) => zs_store(users, slot, z, host, buffer.map),
                _ => Ok(()),
            });
            self.costs.end_of(Part::ReadBack);
            if let Some(buffer) = &zs_buffer {
                self.free(buffer);
            }
            if pool != vk::DescriptorPool::null() {
                self.device.destroy_descriptor_pool(pool, None);
            }
            if queries != vk::QueryPool::null() {
                self.device.destroy_query_pool(queries, None);
            }
            for allocation in &extra {
                self.free(allocation);
            }
            samplers.extend(bg_samplers.into_iter().map(|(_, s)| s));
            for sampler in samplers {
                self.device.destroy_sampler(sampler, None);
            }
            for made in sampled {
                self.destroy_made(made);
            }
            for image in held {
                // After a job that failed the images hold no state.
                let gone = match &result {
                    Ok(()) => self.kept_textures.keep(image),
                    Err(_) => vec![image.made],
                };
                for made in gone {
                    self.destroy_made(made);
                }
            }
            if let Some(uniforms) = &uniforms {
                self.free(uniforms);
            }
            self.destroy_images(&mut images, staged);
            // GZ26b4: what the stores by address changed in the copies of
            // pages that are not imported (GD4's fallback), back in guest
            // RAM; a probe writes nothing back.
            let result = match &tables {
                Some(t) if !probe => result.and_then(|()| write_back_copies(users, t, &mut before)),
                _ => result,
            };
            if let Some(tables) = tables {
                if result.is_ok() {
                    self.stored = tables.stored();
                }
                self.free_table(tables);
            }
            self.costs.end_of(Part::Free);
            result
        }
    }

    /// GD21: after the job's command buffer finished, each draw's host
    /// query, in the order of the draws, into the 64-bit slot of the job's
    /// result buffer that it names ([`draw::Occlusion::apply`]).
    unsafe fn occlusion_write_back(
        &self,
        users: &mut UserVm,
        slot: u32,
        plan: &Plan,
        queries: vk::QueryPool,
        before: &[u64],
    ) -> VkResult<()> {
        // N1 of #2228: the host queries' sum, bounded by name.
        let queried: Vec<(draw::Occlusion, u32)> = plan
            .draws
            .iter()
            .zip(plan.host_query_ranges()?)
            .filter_map(|(d, range)| Some((d.occlusion?, range?.1)))
            .collect();
        let mut host = vec![0u64; queried.iter().map(|(_, k)| *k as usize).sum()];
        // SAFETY: the function's contract: a pool of this device of the
        // draws' host queries, each ended in a command buffer that has
        // finished.
        unsafe { self.query_results(queries, 0, &mut host, "the draws of a render")? };
        // GD29 of GZ32l: the parts of a render before the last, added.
        for (n, b) in host.iter_mut().zip(before) {
            *n += b;
        }
        // GZ33i: a draw's host queries, one for each of its primitives
        // where it is drawn in renderings of their own, summed.
        let mut at = 0usize;
        let samples: Vec<u64> = queried
            .iter()
            .map(|(_, k)| {
                let sum = host[at..at + *k as usize].iter().sum();
                at += *k as usize;
                sum
            })
            .collect();
        let queried: Vec<draw::Occlusion> = queried.iter().map(|(o, _)| *o).collect();
        let mut slots: Vec<(u32, u64)> = Vec::new();
        for (o, n) in queried.iter().zip(&samples) {
            let at = match slots.iter().position(|(index, _)| *index == o.index) {
                Some(at) => at,
                None => {
                    let va = plan.occlusion_base + 8 * u64::from(o.index);
                    let mut bytes = [0u8; 8];
                    users
                        .read(slot, va, &mut bytes)
                        .map_err(|f| format!("occlusion query {} at {va:#x}: {f}", o.index))?;
                    slots.push((o.index, u64::from_le_bytes(bytes)));
                    slots.len() - 1
                }
            };
            slots[at].1 = o.apply(slots[at].1, *n);
        }
        for (index, value) in slots {
            let va = plan.occlusion_base + 8 * u64::from(index);
            users
                .write(slot, va, &value.to_le_bytes())
                .map_err(|f| format!("occlusion query {index} at {va:#x}: {f}"))?;
        }
        Ok(())
    }

    /// `Err` when the firmware stops the job that runs, before `next`, one of
    /// its submissions.
    pub(super) fn stop_checked(&self, next: &str) -> Result<(), String> {
        if self.stop.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(format!("{STOPPED}: before {next}"));
        }
        Ok(())
    }

    /// GD32: `Err` naming the deadline when the job that runs has passed
    /// it, before `next`, a submission after the job's first: the renderer
    /// runs no further submission of a late job, nor of a stopped one.
    pub(super) fn deadline_checked(&self, next: &str) -> Result<(), String> {
        self.stop_checked(next)?;
        let ns = u64::try_from(self.job_started.elapsed().as_nanos()).unwrap_or(u64::MAX);
        if ns >= self.job_deadline_ns {
            return Err(format!(
                "{LATE}: {ns} ns of {} ns, before {next}",
                self.job_deadline_ns
            ));
        }
        Ok(())
    }

    /// GZ32l: the pixels of every part of a render that a test forces into
    /// parts, `None` outside tests.
    fn forced_parts(&self) -> Option<u64> {
        #[cfg(test)]
        {
            self.forced_part_pixels
        }
        #[cfg(not(test))]
        {
            None
        }
    }

    /// After a render whose submission took `took` (#1889): the budget of
    /// the next render's steps from this one's rate on the device (#1928,
    /// `cdm::next_budget`), and the refusal of the job by name when a
    /// thread of its draws ran past its `thread_steps`, as for a kernel
    /// (#1882). A render with no draw that counts its steps leaves the
    /// budget. `part` is the last part's number of a render in parts
    /// (GD29 of GZ32l).
    ///
    /// GZ32l: `Ok(Some(why))` is a refusal by the render's count, which
    /// the caller may answer with a render in parts (GD30); `Err` is a
    /// thread past its own budget, which no part repeats (GD31).
    ///
    /// # Safety
    ///
    /// The submission that wrote the status word has been waited for.
    unsafe fn render_steps_checked(
        &mut self,
        plan: Option<&Plan>,
        buffers: &DrawBuffers,
        thread_steps: u64,
        took: super::cdm::SubmissionTime,
        part: Option<u32>,
    ) -> Result<Option<String>, String> {
        // #1908: the host time of every render's submission, as a kernel's
        // is traced (#1882), and #1928 the device's.
        #[cfg(test)]
        {
            self.last_render = Some(took);
            self.last_parts = part.map(|n| n + 1);
        }
        if let Some(p) = plan
            && p.draws.iter().any(|d| p.shaders[d.fs].general.is_some())
        {
            self.general_times.push(took);
        }
        let Some((plan, status)) = plan.zip(buffers.steps_status) else {
            log::debug!(
                "apple/agx: a render of {} draws took {} us on the host{}",
                plan.map_or(0, |p| p.draws.len()),
                took.host_ns / 1000,
                on_device(took)
            );
            return Ok(None);
        };
        // SAFETY: the function's contract: the host-coherent words are
        // written by the submission waited for.
        let words = unsafe { take_steps_status(status) };
        log_render_steps(plan, took, &words, part.map(|n| (n, 1, 0)));
        let budget = self.render_steps;
        if !self.render_pinned {
            self.render_steps = super::cdm::next_budget(
                budget,
                super::cdm::MAX_RENDER_STEPS,
                took.budget_ns(),
                words.over,
            );
        }
        if self.render_steps != budget {
            log::debug!(
                "apple/agx: the budget of a render's steps is now {}, after a submission of {} us",
                self.render_steps,
                took.budget_ns() / 1000
            );
        }
        steps_refusal(plan, &words, thread_steps, part)
    }

    /// Submit the render's command buffer `cb` and wait for the device
    /// ([`Self::wait_for_device`]): a job is done when the call returns
    /// (queue.rs). The host time of the submission (#1889) and the
    /// device's (#1928), which size the budget of the draws' steps.
    ///
    /// # Safety
    ///
    /// `cb` is a command buffer of this device that records outside a
    /// rendering, and its [`RENDER_TIMESTAMPS`] start was written.
    unsafe fn submit_and_wait(
        &self,
        cb: vk::CommandBuffer,
    ) -> VkResult<super::cdm::SubmissionTime> {
        let d = &self.device;
        // SAFETY: the function's contract.
        unsafe {
            self.time_to(cb, RENDER_TIMESTAMPS);
            d.end_command_buffer(cb)
                .map_err(vkerr("vkEndCommandBuffer"))?;
            self.costs.end_of(Part::Record);
            let started = std::time::Instant::now();
            d.queue_submit(
                self.queue,
                &[vk::SubmitInfo::default().command_buffers(&[cb])],
                self.fence,
            )
            .map_err(vkerr("vkQueueSubmit"))?;
            self.wait_for_device("a render")?;
            self.costs.end_of(Part::Wait);
            let host_ns = u64::try_from(started.elapsed().as_nanos()).unwrap_or(u64::MAX);
            Ok(super::cdm::SubmissionTime {
                host_ns,
                device_ns: self.timed(RENDER_TIMESTAMPS)?,
            })
        }
    }

    /// G2120 (card #3561): between two parts of a render in one submission, the
    /// check of the part before by the device (`next-part.comp`). What is
    /// recorded after this runs only while no thread took more than `most`
    /// chunks of steps, and the parts before no more than `held` in all. `first`
    /// says that no check was recorded before in `cb`. The render's stores of
    /// the part before are visible to the shaders of the next one.
    ///
    /// # Safety
    ///
    /// `cb` is a command buffer of this device that records outside a
    /// rendering, [`Features::conditional`] is there, and `status` is a buffer
    /// of [`STATUS_BYTES`] and its address, which live until the device is
    /// done.
    unsafe fn next_part(
        &self,
        cb: vk::CommandBuffer,
        (buffer, address): (vk::Buffer, u64),
        most: u32,
        held: u32,
        first: bool,
    ) {
        use vk::{AccessFlags as A, PipelineStageFlags as S};
        let d = &self.device;
        let conditional = self.conditional.as_ref().expect("the function's contract");
        let draws = S::VERTEX_SHADER | S::FRAGMENT_SHADER;
        let words = A::SHADER_READ | A::SHADER_WRITE;
        let mut push = [0u8; ROWS_PUSH_BYTES];
        push[..8].copy_from_slice(&address.to_le_bytes());
        push[8..12].copy_from_slice(&most.to_le_bytes());
        push[12..16].copy_from_slice(&held.to_le_bytes());
        // SAFETY: the function's contract.
        unsafe {
            if !first {
                (conditional.fp().cmd_end_conditional_rendering_ext)(cb);
            }
            let barrier = |from, to, src, dst| {
                let made = vk::MemoryBarrier::default()
                    .src_access_mask(src)
                    .dst_access_mask(dst);
                d.cmd_pipeline_barrier(
                    cb,
                    from,
                    to,
                    vk::DependencyFlags::empty(),
                    &[made],
                    &[],
                    &[],
                );
            };
            // Every write of the part before, its attachments' too, and then the
            // words that the check reads.
            self.store_barrier(cb);
            barrier(draws, S::COMPUTE_SHADER, A::SHADER_WRITE, words);
            let bind = vk::PipelineBindPoint::COMPUTE;
            d.cmd_bind_pipeline(cb, bind, self.next_part_pipeline);
            let stage = vk::ShaderStageFlags::COMPUTE;
            d.cmd_push_constants(cb, self.rows_layout, stage, 0, &push);
            d.cmd_dispatch(cb, 1, 1, 1);
            barrier(
                S::COMPUTE_SHADER | draws,
                S::CONDITIONAL_RENDERING_EXT | draws,
                A::SHADER_WRITE,
                A::CONDITIONAL_RENDERING_READ_EXT | words,
            );
            (conditional.fp().cmd_begin_conditional_rendering_ext)(
                cb,
                &vk::ConditionalRenderingBeginInfoEXT::default()
                    .buffer(buffer)
                    .offset(STATUS_GO_ON),
            );
        }
    }

    /// Find the texels of the attachments `kept` that the pass changed (card
    /// #3205): every word of each against its buffer, which then holds the
    /// attachment as a copy of all of it would leave it.
    ///
    /// # Safety
    ///
    /// `cb` is a command buffer of this device that records outside a
    /// rendering, the attachments are in the layout of a sampled image, and
    /// the draws are waited for.
    unsafe fn find_rows(&self, cb: vk::CommandBuffer, targets: &[Target], kept: &[Staged]) {
        use vk::{AccessFlags as A, PipelineStageFlags as S};
        let d = &self.device;
        let passes = || {
            targets.iter().zip(kept).filter_map(|(target, s)| {
                let images = s.buffers.images.as_ref()?;
                let raw = images.attachment.as_ref()?.raw.as_ref()?;
                Some((target, &s.buffers.held, &images.spans, raw))
            })
        };
        // SAFETY: the function's contract; the buffers are the job's.
        unsafe {
            for (_, _, spans, _) in passes() {
                d.cmd_fill_buffer(cb, spans.buffer, 0, vk::WHOLE_SIZE, 0);
            }
            // And the copy of the target out of the buffer before the draws.
            let before = vk::MemoryBarrier::default()
                .src_access_mask(A::TRANSFER_WRITE | A::TRANSFER_READ)
                .dst_access_mask(A::SHADER_READ | A::SHADER_WRITE);
            d.cmd_pipeline_barrier(
                cb,
                S::TRANSFER,
                S::COMPUTE_SHADER,
                vk::DependencyFlags::empty(),
                &[before],
                &[],
                &[],
            );
            let (bind, stage) = (
                vk::PipelineBindPoint::COMPUTE,
                vk::ShaderStageFlags::COMPUTE,
            );
            d.cmd_bind_pipeline(cb, bind, self.rows_pipeline);
            for (target, held, spans, raw) in passes() {
                let (width, height, layers) = (target.width, target.height, target.view.layers);
                let texels = width as usize * height as usize * layers as usize;
                let words = (target.packed_size() / texels / 4) as u32;
                let mut push = [0u8; ROWS_PUSH_BYTES];
                push[..8].copy_from_slice(&held.address.to_le_bytes());
                push[8..16].copy_from_slice(&spans.address.to_le_bytes());
                push[16..20].copy_from_slice(&width.to_le_bytes());
                push[20..24].copy_from_slice(&height.to_le_bytes());
                push[24..28].copy_from_slice(&words.to_le_bytes());
                d.cmd_bind_descriptor_sets(cb, bind, self.rows_layout, 0, &[raw.set], &[]);
                d.cmd_push_constants(cb, self.rows_layout, stage, 0, &push);
                let groups = |texels: u32| texels.div_ceil(ROWS_GROUP);
                d.cmd_dispatch(cb, groups(width), groups(height), layers);
            }
        }
    }

    /// G448: copy the textures `uploads` of the job from its texture buffer
    /// into their host images again, which the draws before this one
    /// sampled.
    ///
    /// # Safety
    ///
    /// `cb` is a command buffer of this device that records outside a
    /// rendering, and the images were filled by an earlier one.
    unsafe fn upload_again(&self, cb: vk::CommandBuffer, buffers: &DrawBuffers, uploads: &[usize]) {
        let shaders =
            vk::PipelineStageFlags::VERTEX_SHADER | vk::PipelineStageFlags::FRAGMENT_SHADER;
        let sampled = (
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            vk::AccessFlags::SHADER_READ,
            shaders,
        );
        let filled = (
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::AccessFlags::TRANSFER_WRITE,
            vk::PipelineStageFlags::TRANSFER,
        );
        for u in uploads {
            let t = &buffers.textures[*u];
            // SAFETY: the function's contract.
            unsafe {
                let to = |from: (_, _, _), to: (_, _, _)| {
                    let barrier = vk::ImageMemoryBarrier::default()
                        .image(t.image)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: t.aspect,
                            base_mip_level: 0,
                            level_count: t.levels,
                            base_array_layer: 0,
                            layer_count: t.layers,
                        })
                        .old_layout(from.0)
                        .new_layout(to.0)
                        .src_access_mask(from.1)
                        .dst_access_mask(to.1)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED);
                    self.device.cmd_pipeline_barrier(
                        cb,
                        from.2,
                        to.2,
                        vk::DependencyFlags::empty(),
                        &[],
                        &[],
                        &[barrier],
                    );
                };
                to(sampled, filled);
                self.device.cmd_copy_buffer_to_image(
                    cb,
                    buffers.texture_staging,
                    t.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &t.copies,
                );
                to(filled, sampled);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn record_and_wait(
        &mut self,
        targets: &[Target],
        staging: &[vk::Buffer],
        staged: &mut [Staged],
        extent: (u32, u32),
        samples: u32,
        layers: u32,
        program: Program,
        table: Option<(u64, u64)>,
        bg: Option<BoundBackground>,
        draws: Option<(&Plan, &DrawBuffers)>,
        ahead: Option<&Plan>,
        zs: Option<(ZsPlan, ZsHost, &Allocation)>,
        images: &mut Vec<(vk::Image, vk::ImageView, vk::DeviceMemory)>,
        pool: &mut vk::DescriptorPool,
        queries: &mut vk::QueryPool,
        parts: Option<PartsRun>,
        mut refresh: Option<Refresh<'_>>,
    ) -> VkResult<Rendered> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let n = targets.len();
            // GZ26b2c: the samples of the render pass, one count for every
            // target (`target::job_samples`), or with no target those of
            // its sample locations.
            let ms = samples > 1;
            // GZ9b: a fragment shader that reads the tile reads the colour
            // attachments as input attachments, in the layout of local read.
            let reads_tile = draws.is_some_and(|(plan, _)| plan.attachment_count() != 0);
            let draw_layout = if reads_tile {
                vk::ImageLayout::RENDERING_LOCAL_READ_KHR
            } else {
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL
            };
            let mut usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST;
            if reads_tile {
                usage |= vk::ImageUsageFlags::INPUT_ATTACHMENT;
            }
            // GZ33c (R6 of GZ32r): a fragment shader that runs its
            // `zs_emit`'s tests reads the depth and stencil attachment as
            // input attachments, in the layout of local read, while the
            // draws run.
            let reads_zs = draws.is_some_and(|(plan, _)| plan.reads_zs());
            let zs_draw_layout = if reads_zs {
                vk::ImageLayout::RENDERING_LOCAL_READ_KHR
            } else {
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL
            };
            for (i, target) in targets.iter().enumerate() {
                let kept = staged
                    .get_mut(i)
                    .and_then(|s| s.buffers.images.as_mut())
                    .map(|images| &mut images.attachment);
                images.push(self.target_image(target, usage, kept, true)?);
            }
            // The textures of a background program that loads: a copy of
            // each render target it loads, as guest RAM holds it.
            let mut textures = Vec::new();
            if let Some((bg, _, _)) = bg {
                for (binding, rt) in &bg.textures {
                    let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
                    let Some(at) = targets.iter().position(|t| t.index == *rt) else {
                        // F3 of GZ26b: the load of an attachment the job
                        // does not store, whose writes are discarded: an
                        // image of no contents of the class it samples.
                        let class = bg
                            .discarded
                            .iter()
                            .find(|(r, _)| r == rt)
                            .map(|(_, c)| *c)
                            .ok_or_else(|| format!("no render target {rt} to load"))?;
                        let format = match class {
                            Class::Uint => vk::Format::R8G8B8A8_UINT,
                            Class::Sint => vk::Format::R8G8B8A8_SINT,
                            _ => vk::Format::R8G8B8A8_UNORM,
                        };
                        let usage = if ms {
                            usage | vk::ImageUsageFlags::COLOR_ATTACHMENT
                        } else {
                            usage
                        };
                        // Nothing writes it, so it is never one of an
                        // earlier job.
                        let (made, _) = self.new_image(&ImageKey {
                            format,
                            width: 1,
                            height: 1,
                            layers: 1,
                            array: layers > 1,
                            usage,
                            aspects: vk::ImageAspectFlags::COLOR,
                            samples,
                            words: None,
                        })?;
                        images.push(made);
                        textures.push((*binding, None, images.len() - 1));
                        continue;
                    };
                    let first = !textures.iter().any(|(_, of, _)| *of == Some(at));
                    let kept = staged
                        .get_mut(at)
                        .filter(|_| first)
                        .and_then(|s| s.buffers.images.as_mut())
                        .map(|images| &mut images.before);
                    images.push(self.target_image(&targets[at], usage, kept, false)?);
                    textures.push((*binding, Some(at), images.len() - 1));
                }
            }
            let ntex = textures.len();
            // The depth and stencil attachment, last of the images.
            let zs_image = match &zs {
                Some((z, host, _)) => {
                    // GZ26b2d: of the render pass's samples, and sampled
                    // by the read-back of a multisampled one.
                    let mut usage = vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
                        | vk::ImageUsageFlags::TRANSFER_SRC
                        | vk::ImageUsageFlags::TRANSFER_DST;
                    if reads_zs {
                        usage |= vk::ImageUsageFlags::INPUT_ATTACHMENT;
                    }
                    // GZ32q: a layer for each layer of the render.
                    let made = self.image_of(
                        host.format,
                        z.width,
                        z.height,
                        host.layers,
                        host.layers > 1,
                        if ms {
                            usage | vk::ImageUsageFlags::SAMPLED
                        } else {
                            usage
                        },
                        host.aspects(),
                        samples,
                        None,
                    )?;
                    images.push(made);
                    Some(made)
                }
                None => None,
            };
            // GZ26b2c: for each multisampled target the one-sample image of
            // its packed form, a pixel's samples side by side, in its raw
            // format; then the raw views of the attachments and of the
            // loads' copies, which the passes write and read. A raw view
            // is an entry of no image and no memory.
            let wide_at = images.len();
            let mut ms_sets = Vec::new();
            if ms {
                for target in targets {
                    let raw = raw_format(target.format.host_bytes())
                        .ok_or_else(|| format!("render target {}: no raw format", target.index))?;
                    let made = self.image_of(
                        raw,
                        target.width * samples,
                        target.height,
                        target.view.layers,
                        target.view.layers > 1,
                        vk::ImageUsageFlags::COLOR_ATTACHMENT
                            | vk::ImageUsageFlags::SAMPLED
                            | vk::ImageUsageFlags::TRANSFER_SRC
                            | vk::ImageUsageFlags::TRANSFER_DST,
                        vk::ImageAspectFlags::COLOR,
                        1,
                        None,
                    )?;
                    images.push(made);
                }
                // The upload of each attachment, then of each load's copy,
                // and the read-back of each attachment: (the image written,
                // the target, the read-back).
                let filled = (0..n).map(|i| (i, i)).chain(
                    textures
                        .iter()
                        .filter_map(|(_, at, image)| at.map(|a| (*image, a))),
                );
                let mut passes: Vec<(usize, usize, bool)> =
                    filled.map(|(image, at)| (image, at, false)).collect();
                passes.extend((0..n).map(|i| (i, i, true)));
                // GZ26b2d: a pass for each layer of a layered target, through
                // a view of that layer of both images.
                for (image, at, back) in passes {
                    let raw = raw_format(targets[at].format.host_bytes()).expect("checked above");
                    for layer in 0..targets[at].view.layers {
                        for of in [images[image].0, images[wide_at + at].0] {
                            let view = self
                                .device
                                .create_image_view(
                                    &vk::ImageViewCreateInfo::default()
                                        .image(of)
                                        .view_type(vk::ImageViewType::TYPE_2D)
                                        .format(raw)
                                        .subresource_range(vk::ImageSubresourceRange {
                                            base_array_layer: layer,
                                            layer_count: 1,
                                            ..Self::RANGE
                                        }),
                                    None,
                                )
                                .map_err(vkerr("vkCreateImageView of a raw view"))?;
                            images.push((vk::Image::null(), view, vk::DeviceMemory::null()));
                        }
                        ms_sets.push((images.len() - 2, images.len() - 1, at, back));
                    }
                }
            }
            let raw_at = wide_at + if ms { n } else { 0 };
            // GZ26b2d: each aspect of a multisampled depth and stencil
            // attachment, its one-sample image and the view of the aspect.
            let mut zs_ms: Vec<ZsMsAspect> = Vec::new();
            if ms && let (Some((z, host, _)), Some((zs_made, _, _))) = (&zs, zs_image) {
                for stencil in [false, true] {
                    let (on, buffer, at, aspect) = if stencil {
                        (
                            host.stencil,
                            z.buffers.stencil,
                            host.stencil_at,
                            vk::ImageAspectFlags::STENCIL,
                        )
                    } else {
                        (host.depth, z.buffers.depth, 0, vk::ImageAspectFlags::DEPTH)
                    };
                    if !on {
                        continue;
                    }
                    let format = zs_wide_format(host, stencil);
                    let wide = self.image_of(
                        format,
                        z.width * samples,
                        z.height,
                        1,
                        false,
                        vk::ImageUsageFlags::COLOR_ATTACHMENT
                            | vk::ImageUsageFlags::SAMPLED
                            | vk::ImageUsageFlags::TRANSFER_SRC
                            | vk::ImageUsageFlags::TRANSFER_DST,
                        vk::ImageAspectFlags::COLOR,
                        1,
                        None,
                    )?;
                    images.push(wide);
                    let view = self
                        .device
                        .create_image_view(
                            &vk::ImageViewCreateInfo::default()
                                .image(zs_made)
                                .view_type(vk::ImageViewType::TYPE_2D)
                                .format(host.format)
                                .subresource_range(vk::ImageSubresourceRange {
                                    aspect_mask: aspect,
                                    base_mip_level: 0,
                                    level_count: 1,
                                    base_array_layer: 0,
                                    layer_count: 1,
                                }),
                            None,
                        )
                        .map_err(vkerr("vkCreateImageView of an aspect of a multisampled depth and stencil attachment"))?;
                    images.push((vk::Image::null(), view, vk::DeviceMemory::null()));
                    zs_ms.push(ZsMsAspect {
                        stencil,
                        wide: wide.0,
                        wide_view: wide.1,
                        width: z.width * samples,
                        height: z.height,
                        format,
                        view,
                        at,
                        load: buffer.is_some_and(|b| b.load.is_some()),
                        store: buffer.is_some_and(|b| b.store.is_some()),
                    });
                }
            }
            // GZ33c: the view of each aspect of the depth and stencil
            // attachment that a fragment shader reads as an input
            // attachment, depth then stencil.
            let mut zs_inputs = [vk::ImageView::null(); 2];
            if reads_zs && let (Some((_, host, _)), Some((zs_made, _, _))) = (&zs, zs_image) {
                for (slot, (on, aspect)) in zs_inputs.iter_mut().zip([
                    (host.depth, vk::ImageAspectFlags::DEPTH),
                    (host.stencil, vk::ImageAspectFlags::STENCIL),
                ]) {
                    if !on {
                        continue;
                    }
                    let view = self
                        .device
                        .create_image_view(
                            &vk::ImageViewCreateInfo::default()
                                .image(zs_made)
                                .view_type(if host.layers > 1 {
                                    vk::ImageViewType::TYPE_2D_ARRAY
                                } else {
                                    vk::ImageViewType::TYPE_2D
                                })
                                .format(host.format)
                                .subresource_range(vk::ImageSubresourceRange {
                                    aspect_mask: aspect,
                                    base_mip_level: 0,
                                    level_count: 1,
                                    base_array_layer: 0,
                                    layer_count: host.layers,
                                }),
                            None,
                        )
                        .map_err(vkerr(
                            "vkCreateImageView of an aspect of the depth and stencil attachment a fragment shader reads",
                        ))?;
                    images.push((vk::Image::null(), view, vk::DeviceMemory::null()));
                    *slot = view;
                }
            }
            // G86: the copy of each render target that a draw reads at
            // places of the tile, made before each such draw.
            let copies: Vec<(u32, usize)> = draws
                .map_or_else(Vec::new, |(plan, _)| plan.tile_copies())
                .into_iter()
                .map(|rt| {
                    let at = targets.iter().position(|t| t.index == rt);
                    at.map(|at| (rt, at))
                        .ok_or_else(|| format!("no render target {rt} to copy (G86)"))
                })
                .collect::<Result<_, String>>()?;
            if !copies.is_empty() && (ms || layers > 1) {
                return Err(
                    "a read at places of the tile, of a multisampled or layered render pass (G86)"
                        .into(),
                );
            }
            let copies_at = images.len();
            for (_, at) in &copies {
                let usage = vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST;
                let made = self.image(&targets[*at], usage, None)?;
                images.push(made);
            }
            // GZ25d: an attachment for each render target a draw reads
            // that the job does not store (blending into an attachment of
            // `storeOp` DONT_CARE), of the render area, cleared to zero,
            // and never written back; the last of the images.
            let unstored = draws.map_or_else(Vec::new, |(plan, _)| plan.unstored_reads());
            let unstored_at = images.len();
            for (_, kind) in &unstored {
                let made = self.image_of(
                    unstored_format(*kind),
                    extent.0,
                    extent.1,
                    layers,
                    layers > 1,
                    vk::ImageUsageFlags::COLOR_ATTACHMENT
                        | vk::ImageUsageFlags::INPUT_ATTACHMENT
                        | vk::ImageUsageFlags::TRANSFER_DST,
                    vk::ImageAspectFlags::COLOR,
                    samples,
                    None,
                )?;
                images.push(made);
            }
            // The attachments by render target: the output at location
            // `rt` is attachment `rt`, and a render target the job does
            // not store is no attachment, unless a draw reads it.
            let slots = targets
                .iter()
                .map(|t| t.index + 1)
                .chain(unstored.iter().map(|(rt, _)| rt + 1))
                .max()
                .unwrap_or(0) as usize;
            let mut formats = vec![vk::Format::UNDEFINED; slots];
            let mut views = vec![vk::ImageView::null(); slots];
            for (target, (_, view, _)) in targets.iter().zip(images.iter()) {
                formats[target.index as usize] = vk_format(target.format);
                views[target.index as usize] = *view;
            }
            for ((rt, kind), (_, view, _)) in unstored.iter().zip(&images[unstored_at..]) {
                formats[*rt as usize] = unstored_format(*kind);
                views[*rt as usize] = *view;
            }
            // One pool for the job's sets: the background program's, and two
            // for each draw.
            let draw_count = draws.map_or(0, |(plan, _)| plan.draws.len()) as u32;
            // GZ26b2c: and one set of one sampled image for each pass of a
            // multisampled target.
            // GZ26b2d: and one for each layer of a draw's multisampled
            // texture.
            let ms_textures: Vec<&MsTexture> = draws
                .map(|(_, buffers)| {
                    buffers
                        .textures
                        .iter()
                        .filter_map(|t| t.ms.as_ref())
                        .collect()
                })
                .unwrap_or_default();
            // GZ26b2d: and an upload and a read-back of each aspect of a
            // multisampled depth and stencil attachment.
            // N1 of #2228: the counts of the pool's sizes come from the
            // guest's draws, so they are added in 64 bits and refused by
            // name past what a pool size holds.
            let descriptors = |what: &str, n: u64| {
                u32::try_from(n).map_err(|_| {
                    format!("{n} {what} in one job, more than one descriptor pool holds")
                })
            };
            let ms_count = descriptors(
                "multisampled pass descriptors",
                ms_sets.len() as u64
                    + 2 * zs_ms.len() as u64
                    + ms_textures
                        .iter()
                        .map(|t| t.layers.len() as u64)
                        .sum::<u64>(),
            )?;
            if bg.is_some() || draw_count != 0 || ms_count != 0 {
                let mut sizes = vec![
                    vk::DescriptorPoolSize::default()
                        .ty(vk::DescriptorType::UNIFORM_BUFFER)
                        .descriptor_count(1 + 2 * draw_count),
                ];
                let general = draws.map_or(0, |(plan, _)| {
                    let general = |n: &usize| plan.shaders[*n].general.is_some();
                    let ends = plan.draws.iter().flat_map(|d| [d.fs, d.vs]);
                    ends.filter(general).count()
                });
                if general != 0 {
                    sizes.push(
                        vk::DescriptorPoolSize::default()
                            .ty(vk::DescriptorType::STORAGE_BUFFER)
                            .descriptor_count(general as u32),
                    );
                }
                // GZ10d: the textures and samplers of each draw's two sets.
                let (mut images_n, mut samplers_n) = (
                    textures.len() as u64 + u64::from(ms_count),
                    bg.map_or(0, |(_, _, s)| s.len() as u64),
                );
                if let Some((plan, _)) = draws {
                    for d in &plan.draws {
                        images_n += plan.shaders[d.fs].tile_copies.len() as u64;
                        for sh in [d.vs, d.fs] {
                            images_n += plan.shaders[sh].textures.len() as u64;
                            samplers_n += plan.shaders[sh].samplers.len() as u64;
                            samplers_n += plan.shaders[sh].heap.len() as u64;
                        }
                        for sh in [d.vs, d.fs] {
                            images_n += u64::from(plan.shaders[sh].table_images());
                            samplers_n += plan.shaders[sh].table_samplers.len() as u64;
                        }
                    }
                }
                let images_n = descriptors("sampled image descriptors", images_n)?;
                let samplers_n = descriptors("sampler descriptors", samplers_n)?;
                if images_n != 0 {
                    sizes.push(
                        vk::DescriptorPoolSize::default()
                            .ty(vk::DescriptorType::SAMPLED_IMAGE)
                            .descriptor_count(images_n),
                    );
                }
                if samplers_n != 0 {
                    sizes.push(
                        vk::DescriptorPoolSize::default()
                            .ty(vk::DescriptorType::SAMPLER)
                            .descriptor_count(samplers_n),
                    );
                }
                if reads_tile || reads_zs {
                    let count = draws.map_or(0, |(plan, _)| {
                        plan.attachment_count() + plan.zs_input_count()
                    });
                    sizes.push(
                        vk::DescriptorPoolSize::default()
                            .ty(vk::DescriptorType::INPUT_ATTACHMENT)
                            .descriptor_count(count as u32),
                    );
                }
                let sets = descriptors(
                    "descriptor sets",
                    1 + 2 * u64::from(draw_count) + u64::from(ms_count),
                )?;
                *pool = self
                    .device
                    .create_descriptor_pool(
                        &vk::DescriptorPoolCreateInfo::default()
                            .max_sets(sets)
                            .pool_sizes(&sizes),
                        None,
                    )
                    .map_err(vkerr("vkCreateDescriptorPool"))?;
            }
            self.costs.end_of(Part::Images);
            let mut set = vk::DescriptorSet::null();
            let pipeline = match (program, bg) {
                (Program::Test { .. }, _) => Some((self.pipeline(&formats)?, self.layout)),
                (Program::Guest, Some((bg, uniforms, samplers))) => {
                    let guest = self.guest_pipeline(bg, &formats, layers > 1, samples)?;
                    set = self.descriptors(&guest, uniforms, &textures, images, samplers, *pool)?;
                    Some((guest.pipeline, guest.layout))
                }
                _ => None,
            };
            // GZ7c: each draw's pipeline and its two sets.
            let mut recorded = Vec::new();
            if let Some((plan, buffers)) = draws {
                let zs_formats = zs.as_ref().map_or(
                    (vk::Format::UNDEFINED, vk::Format::UNDEFINED),
                    |(_, host, _)| host.formats(),
                );
                let made = std::time::Instant::now();
                let pipelines =
                    self.draw_pipelines(plan, ahead, &formats, zs_formats, buffers.probe, samples)?;
                self.pipeline_ns += made.elapsed().as_nanos() as u64;
                self.costs.end_of(Part::Pipelines);
                for (d, p) in plan.draws.iter().zip(&pipelines) {
                    let sets = self
                        .device
                        .allocate_descriptor_sets(
                            &vk::DescriptorSetAllocateInfo::default()
                                .descriptor_pool(*pool)
                                .set_layouts(&p.sets),
                        )
                        .map_err(vkerr("vkAllocateDescriptorSets"))?;
                    let infos: Vec<[vk::DescriptorBufferInfo; 1]> = [d.fs, d.vs]
                        .iter()
                        .map(|shader| {
                            [vk::DescriptorBufferInfo::default()
                                .buffer(buffers.uniforms)
                                .offset(buffers.uniform_offsets[*shader] as u64)
                                .range(plan.shaders[*shader].uniforms.len() as u64)]
                        })
                        .collect();
                    let mut writes: Vec<_> = sets
                        .iter()
                        .zip(&infos)
                        .map(|(set, info)| {
                            vk::WriteDescriptorSet::default()
                                .dst_set(*set)
                                .dst_binding(vmlab_hv_agx::translate::UNIFORM_BINDING)
                                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                                .buffer_info(info)
                        })
                        .collect();
                    let records = [d.fs, d.vs].map(|n| {
                        [vk::DescriptorBufferInfo::default()
                            .buffer(buffers.uniforms)
                            .offset(buffers.record_offsets[n] as u64)
                            .range(4 * records_of(&plan.shaders[n]).len() as u64)]
                    });
                    for ((n, set), records) in [d.fs, d.vs].iter().zip(&sets).zip(&records) {
                        if plan.shaders[*n].general.is_some() {
                            writes.push(
                                vk::WriteDescriptorSet::default()
                                    .dst_set(*set)
                                    .dst_binding(forms::RECORDS_BINDING)
                                    .descriptor_type(vk::DescriptorType::STORAGE_BUFFER)
                                    .buffer_info(records),
                            );
                        }
                    }
                    // The fragment shader's input attachments: the colour
                    // attachments it reads, in set 0.
                    let inputs: Vec<(u32, [vk::DescriptorImageInfo; 1])> = plan.shaders[d.fs]
                        .attachments
                        .iter()
                        .map(|rt| {
                            (
                                *rt,
                                [vk::DescriptorImageInfo::default()
                                    .image_view(views[*rt as usize])
                                    .image_layout(draw_layout)],
                            )
                        })
                        .collect();
                    for (rt, info) in &inputs {
                        writes.push(
                            vk::WriteDescriptorSet::default()
                                .dst_set(sets[0])
                                .dst_binding(vmlab_hv_agx::translate::INPUT_ATTACHMENT_BINDING + rt)
                                .descriptor_type(vk::DescriptorType::INPUT_ATTACHMENT)
                                .image_info(info),
                        );
                    }
                    // G86: and the copies of those it reads at places of
                    // the tile.
                    let copied: Vec<(u32, [vk::DescriptorImageInfo; 1])> = copies
                        .iter()
                        .zip(&images[copies_at..])
                        .filter(|((rt, _), _)| plan.shaders[d.fs].tile_copies.contains(rt))
                        .map(|((rt, _), (_, view, _))| {
                            (
                                *rt,
                                [vk::DescriptorImageInfo::default()
                                    .image_view(*view)
                                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)],
                            )
                        })
                        .collect();
                    for (rt, info) in &copied {
                        writes.push(
                            vk::WriteDescriptorSet::default()
                                .dst_set(sets[0])
                                .dst_binding(vmlab_hv_agx::translate::TILE_COPY_BINDING + rt)
                                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                                .image_info(info),
                        );
                    }
                    // GZ33c: and the aspects of the depth and stencil
                    // attachment it reads for its tests.
                    let fs = &plan.shaders[d.fs];
                    let zs_infos: Vec<(u32, [vk::DescriptorImageInfo; 1])> = [
                        (
                            fs.depth_input,
                            vmlab_hv_agx::translate::DEPTH_INPUT_BINDING,
                            zs_inputs[0],
                        ),
                        (
                            fs.stencil_input,
                            vmlab_hv_agx::translate::STENCIL_INPUT_BINDING,
                            zs_inputs[1],
                        ),
                    ]
                    .into_iter()
                    .filter(|(on, _, _)| *on)
                    .map(|(_, binding, view)| {
                        (
                            binding,
                            [vk::DescriptorImageInfo::default()
                                .image_view(view)
                                .image_layout(zs_draw_layout)],
                        )
                    })
                    .collect();
                    if zs_infos
                        .iter()
                        .any(|(_, [i])| i.image_view == vk::ImageView::null())
                    {
                        return Err(
                            "a fragment shader tests an aspect of the depth and stencil attachment that the job has not (GZ33c)".into(),
                        );
                    }
                    for (binding, info) in &zs_infos {
                        writes.push(
                            vk::WriteDescriptorSet::default()
                                .dst_set(sets[0])
                                .dst_binding(*binding)
                                .descriptor_type(vk::DescriptorType::INPUT_ATTACHMENT)
                                .image_info(info),
                        );
                    }
                    // GZ10d: each shader's textures and samplers in its set.
                    let mut image_infos: Vec<[vk::DescriptorImageInfo; 1]> = Vec::new();
                    let mut targets_of: Vec<(vk::DescriptorSet, u32, vk::DescriptorType)> =
                        Vec::new();
                    for (set, sh) in sets.iter().zip([d.fs, d.vs]) {
                        let shader = &plan.shaders[sh];
                        for (t, view) in shader.textures.iter().zip(&buffers.shader_views[sh]) {
                            image_infos.push([vk::DescriptorImageInfo::default()
                                .image_view(*view)
                                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]);
                            targets_of.push((*set, t.binding, vk::DescriptorType::SAMPLED_IMAGE));
                        }
                        for (u, sampler) in shader.samplers.iter().zip(&buffers.shader_samplers[sh])
                        {
                            image_infos
                                .push([vk::DescriptorImageInfo::default().sampler(*sampler)]);
                            targets_of.push((*set, u.binding, vk::DescriptorType::SAMPLER));
                        }
                    }
                    // GZ23: the array of the sampler heap, at its binding.
                    let mut heap_infos: Vec<(vk::DescriptorSet, Vec<vk::DescriptorImageInfo>)> =
                        Vec::new();
                    for (set, sh) in sets.iter().zip([d.fs, d.vs]) {
                        let heap = &buffers.shader_heaps[sh];
                        if !heap.is_empty() {
                            heap_infos.push((
                                *set,
                                heap.iter()
                                    .map(|s| vk::DescriptorImageInfo::default().sampler(*s))
                                    .collect(),
                            ));
                        }
                    }
                    for (set, infos) in &heap_infos {
                        writes.push(
                            vk::WriteDescriptorSet::default()
                                .dst_set(*set)
                                .dst_binding(vmlab_hv_agx::translate::HEAP_BINDING)
                                .descriptor_type(vk::DescriptorType::SAMPLER)
                                .image_info(infos),
                        );
                    }
                    // GZ24: the array of the table of computed textures.
                    let mut table_infos: Vec<(vk::DescriptorSet, Vec<vk::DescriptorImageInfo>)> =
                        Vec::new();
                    for (set, sh) in sets.iter().zip([d.fs, d.vs]) {
                        let table = &buffers.shader_tables[sh];
                        if !table.is_empty() {
                            table_infos.push((
                                *set,
                                table
                                    .iter()
                                    .map(|v| {
                                        vk::DescriptorImageInfo::default()
                                            .image_view(*v)
                                            .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                                    })
                                    .collect(),
                            ));
                        }
                    }
                    for (set, infos) in &table_infos {
                        writes.push(
                            vk::WriteDescriptorSet::default()
                                .dst_set(*set)
                                .dst_binding(vmlab_hv_agx::translate::TABLE_BINDING)
                                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                                .image_info(infos),
                        );
                    }
                    // GZ28v: the array of the table's samplers.
                    let mut table_sampler_infos: Vec<(
                        vk::DescriptorSet,
                        Vec<vk::DescriptorImageInfo>,
                    )> = Vec::new();
                    for (set, sh) in sets.iter().zip([d.fs, d.vs]) {
                        let table = &buffers.shader_table_samplers[sh];
                        if !table.is_empty() {
                            table_sampler_infos.push((
                                *set,
                                table
                                    .iter()
                                    .map(|s| vk::DescriptorImageInfo::default().sampler(*s))
                                    .collect(),
                            ));
                        }
                    }
                    for (set, infos) in &table_sampler_infos {
                        writes.push(
                            vk::WriteDescriptorSet::default()
                                .dst_set(*set)
                                .dst_binding(vmlab_hv_agx::translate::SAMPLER_TABLE_BINDING)
                                .descriptor_type(vk::DescriptorType::SAMPLER)
                                .image_info(infos),
                        );
                    }
                    for ((set, binding, ty), info) in targets_of.iter().zip(&image_infos) {
                        writes.push(
                            vk::WriteDescriptorSet::default()
                                .dst_set(*set)
                                .dst_binding(*binding)
                                .descriptor_type(*ty)
                                .image_info(info),
                        );
                    }
                    self.device.update_descriptor_sets(&writes, &[]);
                    recorded.push((p.clone(), sets));
                }
            }
            self.costs.end_of(Part::Descriptors);
            // GZ26b2c: each pass of a multisampled target, its pipeline
            // and its set: an upload reads the target's one-sample image
            // and writes the raw view, a read-back the other way.
            let mut ms_passes = Vec::with_capacity(ms_sets.len());
            for &(raw_view, wide_view, at, back) in &ms_sets {
                let target = &targets[at];
                let raw = raw_format(target.format.host_bytes()).expect("checked above");
                let pipeline = self.ms_pipeline(raw, samples, back)?;
                let layouts = [self.ms_set_layout];
                let set = self
                    .device
                    .allocate_descriptor_sets(
                        &vk::DescriptorSetAllocateInfo::default()
                            .descriptor_pool(*pool)
                            .set_layouts(&layouts),
                    )
                    .map_err(vkerr("vkAllocateDescriptorSets"))?[0];
                let wide = images[wide_view].1;
                let (read, write, width) = if back {
                    (images[raw_view].1, wide, target.width * samples)
                } else {
                    (wide, images[raw_view].1, target.width)
                };
                let info = [vk::DescriptorImageInfo::default()
                    .image_view(read)
                    .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
                self.device.update_descriptor_sets(
                    &[vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(0)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(&info)],
                    &[],
                );
                ms_passes.push(MsPass {
                    pipeline,
                    set,
                    view: write,
                    width,
                    height: target.height,
                    back,
                    samples,
                });
            }
            // GZ26b2d: the upload pass of each layer of a draw's
            // multisampled texture, from the layer of its one-sample image.
            let mut texture_passes = Vec::new();
            for t in &ms_textures {
                let pipeline = self.ms_pipeline(t.raw, t.samples, false)?;
                for &(write, read) in &t.layers {
                    let layouts = [self.ms_set_layout];
                    let set = self
                        .device
                        .allocate_descriptor_sets(
                            &vk::DescriptorSetAllocateInfo::default()
                                .descriptor_pool(*pool)
                                .set_layouts(&layouts),
                        )
                        .map_err(vkerr("vkAllocateDescriptorSets"))?[0];
                    let info = [vk::DescriptorImageInfo::default()
                        .image_view(read)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
                    self.device.update_descriptor_sets(
                        &[vk::WriteDescriptorSet::default()
                            .dst_set(set)
                            .dst_binding(0)
                            .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                            .image_info(&info)],
                        &[],
                    );
                    texture_passes.push(MsPass {
                        pipeline,
                        set,
                        view: write,
                        width: t.width,
                        height: t.height,
                        back: false,
                        samples: t.samples,
                    });
                }
            }
            // GZ26b2d: the upload of each aspect of a multisampled depth and
            // stencil attachment that the job loads, from its one-sample
            // image, and the read-back of each it stores, into that image.
            let mut zs_spreads = Vec::new();
            let mut zs_gathers = Vec::new();
            if let Some((z, host, _)) = &zs {
                for a in &zs_ms {
                    for back in [false, true] {
                        if !(if back { a.store } else { a.load }) {
                            continue;
                        }
                        let (pipeline, read, layout) = if back {
                            let pass = if a.stencil {
                                ZsPass::GatherStencil
                            } else {
                                ZsPass::GatherDepth
                            };
                            (
                                self.zs_pipeline((a.format, vk::Format::UNDEFINED), samples, pass)?,
                                a.view,
                                vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL,
                            )
                        } else {
                            let pass = if a.stencil {
                                ZsPass::SpreadStencil
                            } else {
                                ZsPass::SpreadDepth
                            };
                            (
                                self.zs_pipeline(host.formats(), samples, pass)?,
                                a.wide_view,
                                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                            )
                        };
                        let layouts = [self.ms_set_layout];
                        let set = self
                            .device
                            .allocate_descriptor_sets(
                                &vk::DescriptorSetAllocateInfo::default()
                                    .descriptor_pool(*pool)
                                    .set_layouts(&layouts),
                            )
                            .map_err(vkerr("vkAllocateDescriptorSets"))?[0];
                        let info = [vk::DescriptorImageInfo::default()
                            .image_view(read)
                            .image_layout(layout)];
                        self.device.update_descriptor_sets(
                            &[vk::WriteDescriptorSet::default()
                                .dst_set(set)
                                .dst_binding(0)
                                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                                .image_info(&info)],
                            &[],
                        );
                        if back {
                            zs_gathers.push(MsPass {
                                pipeline,
                                set,
                                view: a.wide_view,
                                width: z.width * samples,
                                height: z.height,
                                back: true,
                                samples,
                            });
                        } else {
                            zs_spreads.push((pipeline, set, a.stencil));
                        }
                    }
                }
            }
            // GD21: the host queries of each draw with an occlusion query,
            // the first and how many, in the order of the draws, GZ33i one
            // for each primitive of a draw drawn in renderings of their own
            // (`Plan::host_queries`); a probe counts nothing (GZ24). N1 of
            // #2228: their sum is bounded by name before the pool is made.
            let query_of: Vec<Option<(u32, u32)>> = match draws {
                Some((plan, buffers)) if !buffers.probe => plan.host_query_ranges()?,
                _ => Vec::new(),
            };
            let query_count: u32 = query_of
                .iter()
                .flatten()
                .last()
                .map_or(0, |(first, k)| first + k);
            if query_count != 0 {
                *queries = self
                    .device
                    .create_query_pool(
                        &vk::QueryPoolCreateInfo::default()
                            .query_type(vk::QueryType::OCCLUSION)
                            .query_count(query_count),
                        None,
                    )
                    .map_err(vkerr("vkCreateQueryPool"))?;
            }
            let cb = self
                .device
                .allocate_command_buffers(
                    &vk::CommandBufferAllocateInfo::default()
                        .command_pool(self.pool)
                        .level(vk::CommandBufferLevel::PRIMARY)
                        .command_buffer_count(1),
                )
                .map_err(vkerr("vkAllocateCommandBuffers"))?[0];
            let uploaded = std::cell::Cell::new(0);
            // Whether the device finds the rows of the attachment.
            let on_device = |staged: &[Staged], at: usize| {
                staged.get(at).is_some_and(|s| s.buffers.images.is_some())
            };
            // G2654: what a probe captures of its draws.
            let mut captured: Option<(super::apart::Captures, Captured)> = None;
            // Card #3851: the vertices of the draws that have theirs already.
            let mut vertices: Option<Allocation> = None;
            let result = (|| -> VkResult<Rendered> {
                let d = &self.device;
                d.begin_command_buffer(
                    cb,
                    &vk::CommandBufferBeginInfo::default()
                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                )
                .map_err(vkerr("vkBeginCommandBuffer"))?;
                // #1928: the device's time of the render starts here.
                self.time_from(cb, RENDER_TIMESTAMPS);
                // G2654: where the triangles are: from the job's probe, or in a
                // submission of its own.
                let still = draws.filter(|_| !bg.is_some_and(|(b, _, _)| b.push));
                let ready = |n: usize| recorded[n].0.capture != vk::Pipeline::null();
                let mut measured_in = None;
                match still {
                    Some((plan, buffers)) if buffers.probe => {
                        if let Some(c) = super::apart::captures(plan, true, 0, ready) {
                            let held = self.capture(cb, plan, buffers, &recorded, &c)?;
                            captured = Some((c, held));
                        }
                    }
                    Some((plan, buffers)) if self.places.is_empty() => {
                        let few = self.few_triangles;
                        if let Some(c) = super::apart::captures(plan, false, few, ready) {
                            let held = self.capture(cb, plan, buffers, &recorded, &c)?;
                            captured = Some((c, held));
                            measured_in = Some(self.submit_and_wait(cb)?);
                            if let Some((c, held)) = captured.take() {
                                self.places = self.places(plan, &c, held);
                            }
                            d.begin_command_buffer(
                                cb,
                                &vk::CommandBufferBeginInfo::default()
                                    .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                            )
                            .map_err(vkerr("vkBeginCommandBuffer"))?;
                            self.time_from(cb, RENDER_TIMESTAMPS);
                        }
                    }
                    _ => {}
                }
                let measured = still
                    .filter(|(_, buffers)| !buffers.probe)
                    .map(|(plan, _)| super::apart::in_groups(plan, &self.places))
                    .unwrap_or_default();
                // Where those of each measured draw are, 0 for none.
                let mut kept_at = vec![0; measured.len()];
                let bytes = |n: usize| {
                    let m = measured[n].as_ref();
                    m.filter(|_| recorded[n].0.kept != vk::Pipeline::null())
                        .map_or(&[][..], |m| &m.vertices[..])
                };
                let all: usize = (0..measured.len()).map(|n| bytes(n).len()).sum();
                if all != 0 {
                    let made = vertices.insert(self.shader_buffer(all as u64)?);
                    let mut at = 0;
                    for (n, address) in kept_at.iter_mut().enumerate() {
                        let from = bytes(n);
                        if !from.is_empty() {
                            std::ptr::copy_nonoverlapping(
                                from.as_ptr(),
                                made.map.add(at),
                                from.len(),
                            );
                            *address = made.address + at as u64;
                            at += from.len();
                        }
                    }
                }
                #[cfg(test)]
                if measured.iter().any(Option::is_some) {
                    let groups = || measured.iter().flatten().flat_map(|m| &m.groups);
                    self.last_groups = Some((groups().count(), groups().map(Vec::len).sum()));
                }
                if query_count != 0 {
                    d.cmd_reset_query_pool(cb, *queries, 0, query_count);
                }
                // GZ26b2b: every layer of the view, one after the other in
                // the packed form (`Target::packed_size`).
                let copy = |target: &Target| {
                    vk::BufferImageCopy::default()
                        .image_subresource(vk::ImageSubresourceLayers {
                            aspect_mask: vk::ImageAspectFlags::COLOR,
                            mip_level: 0,
                            base_array_layer: 0,
                            layer_count: target.view.layers,
                        })
                        .image_extent(vk::Extent3D {
                            width: target.width,
                            height: target.height,
                            depth: 1,
                        })
                };
                // GZ10d: each texture of the draws, every level and layer,
                // from the job's texture buffer.
                if let Some((_, buffers)) = draws
                    && buffers.textures.iter().any(|t| !t.copies.is_empty())
                {
                    let range = |t: &SampledImage| vk::ImageSubresourceRange {
                        aspect_mask: t.aspect,
                        base_mip_level: 0,
                        level_count: t.levels,
                        base_array_layer: 0,
                        layer_count: t.layers,
                    };
                    let barrier = |image: vk::Image,
                                   t: &SampledImage,
                                   old: vk::ImageLayout,
                                   new: vk::ImageLayout,
                                   src: vk::AccessFlags,
                                   dst: vk::AccessFlags| {
                        vk::ImageMemoryBarrier::default()
                            .image(image)
                            .subresource_range(range(t))
                            .old_layout(old)
                            .new_layout(new)
                            .src_access_mask(src)
                            .dst_access_mask(dst)
                            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    };
                    // GZ26b2d: a multisampled texture's copies fill its
                    // one-sample image, and its host image waits for the
                    // passes as a colour attachment.
                    let copied = |t: &SampledImage| t.ms.as_ref().map_or(t.image, |m| m.wide);
                    // Card #3169: an image that has a copy.
                    let filled = || buffers.textures.iter().filter(|t| !t.copies.is_empty());
                    let mut to_dst: Vec<_> = filled()
                        .map(|t| {
                            barrier(
                                copied(t),
                                t,
                                match t.keeps {
                                    true => vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                                    false => vk::ImageLayout::UNDEFINED,
                                },
                                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                                vk::AccessFlags::empty(),
                                vk::AccessFlags::TRANSFER_WRITE,
                            )
                        })
                        .collect();
                    to_dst.extend(buffers.textures.iter().filter(|t| t.ms.is_some()).map(|t| {
                        barrier(
                            t.image,
                            t,
                            vk::ImageLayout::UNDEFINED,
                            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                            vk::AccessFlags::empty(),
                            vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                        )
                    }));
                    d.cmd_pipeline_barrier(
                        cb,
                        vk::PipelineStageFlags::TOP_OF_PIPE,
                        vk::PipelineStageFlags::TRANSFER
                            | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                        vk::DependencyFlags::empty(),
                        &[],
                        &[],
                        &to_dst,
                    );
                    for t in filled() {
                        d.cmd_copy_buffer_to_image(
                            cb,
                            buffers.texture_staging,
                            copied(t),
                            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                            &t.copies,
                        );
                    }
                    let to_read: Vec<_> = filled()
                        .map(|t| {
                            barrier(
                                copied(t),
                                t,
                                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                                vk::AccessFlags::TRANSFER_WRITE,
                                vk::AccessFlags::SHADER_READ,
                            )
                        })
                        .collect();
                    d.cmd_pipeline_barrier(
                        cb,
                        vk::PipelineStageFlags::TRANSFER,
                        vk::PipelineStageFlags::VERTEX_SHADER
                            | vk::PipelineStageFlags::FRAGMENT_SHADER,
                        vk::DependencyFlags::empty(),
                        &[],
                        &[],
                        &to_read,
                    );
                    if !texture_passes.is_empty() {
                        for pass in &texture_passes {
                            self.ms_pass(cb, pass);
                        }
                        let to_sampled: Vec<_> = buffers
                            .textures
                            .iter()
                            .filter(|t| t.ms.is_some())
                            .map(|t| {
                                barrier(
                                    t.image,
                                    t,
                                    vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                                    vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                                    vk::AccessFlags::SHADER_READ,
                                )
                            })
                            .collect();
                        d.cmd_pipeline_barrier(
                            cb,
                            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                            vk::PipelineStageFlags::VERTEX_SHADER
                                | vk::PipelineStageFlags::FRAGMENT_SHADER,
                            vk::DependencyFlags::empty(),
                            &[],
                            &[],
                            &to_sampled,
                        );
                    }
                }
                // GZ26b2c: the packed form of a multisampled target is one
                // row of `samples` texels a pixel, its one-sample image's.
                let copy_wide = |target: &Target| {
                    copy(target).image_extent(vk::Extent3D {
                        width: target.width * samples,
                        height: target.height,
                        depth: 1,
                    })
                };
                // The load: the attachment as guest RAM holds it.
                if ms {
                    self.barrier(
                        cb,
                        &images_of(images, &colour_copies(n + ntex, wide_at, raw_at)),
                        vk::ImageLayout::UNDEFINED,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        vk::AccessFlags::empty(),
                        vk::AccessFlags::TRANSFER_WRITE,
                        vk::PipelineStageFlags::TOP_OF_PIPE,
                        vk::PipelineStageFlags::TRANSFER,
                    );
                    self.ms_upload(
                        cb, targets, staging, images, &textures, wide_at, &ms_passes, copy_wide,
                    );
                } else {
                    let attachments = (0..n).map(|at| (at, Some(at)));
                    let sampled = textures.iter().map(|(_, at, image)| (*image, *at));
                    for (image, at) in attachments.chain(sampled) {
                        let kept = at
                            .and_then(|at| staged.get_mut(at))
                            .and_then(|s| s.buffers.images.as_mut())
                            .and_then(|i| i.kept_mut().find(|k| k.made == images[image]));
                        let (load, bytes, old) = match (kept, at) {
                            (Some(kept), Some(at)) => {
                                let (load, bytes) = kept.copies(&targets[at]);
                                let old = kept.layout;
                                // What the job leaves it in.
                                kept.layout = vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL;
                                (load, bytes, old)
                            }
                            (None, Some(at)) => {
                                (vec![copy(&targets[at])], 0, vk::ImageLayout::UNDEFINED)
                            }
                            (_, None) => (Vec::new(), 0, vk::ImageLayout::UNDEFINED),
                        };
                        uploaded.set(uploaded.get() + bytes);
                        let (used, access, stage) = match image < n {
                            true => (
                                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                                vk::AccessFlags::COLOR_ATTACHMENT_READ
                                    | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                            ),
                            false => (
                                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                                vk::AccessFlags::SHADER_READ,
                                vk::PipelineStageFlags::FRAGMENT_SHADER,
                            ),
                        };
                        let one = &images[image..image + 1];
                        // The jobs before are waited for: nothing to wait for
                        // but the layout.
                        let (none, top) = (
                            vk::AccessFlags::empty(),
                            vk::PipelineStageFlags::TOP_OF_PIPE,
                        );
                        let Some(at) = at.filter(|_| !load.is_empty()) else {
                            self.barrier(cb, one, old, used, none, access, top, stage);
                            continue;
                        };
                        let (to, write, transfer) = (
                            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                            vk::AccessFlags::TRANSFER_WRITE,
                            vk::PipelineStageFlags::TRANSFER,
                        );
                        self.barrier(cb, one, old, to, none, write, top, transfer);
                        d.cmd_copy_buffer_to_image(cb, staging[at], one[0].0, to, &load);
                        self.barrier(cb, one, to, used, write, access, transfer, stage);
                    }
                }
                // GZ9b: the depth and stencil attachment, with the aspects
                // the job loads copied in from their buffer; GZ26b2d: of a
                // multisampled one through each aspect's one-sample image.
                if let (Some((z, host, buffer)), Some((image, view, _))) = (&zs, zs_image)
                    && ms
                {
                    self.zs_ms_upload(
                        cb,
                        z,
                        host,
                        buffer,
                        image,
                        view,
                        &zs_ms,
                        &zs_spreads,
                        samples,
                    );
                } else if let (Some((z, host, buffer)), Some((image, _, _))) = (&zs, zs_image) {
                    let loads = [
                        (
                            host.depth && z.buffers.depth.is_some_and(|b| b.load.is_some()),
                            vk::ImageAspectFlags::DEPTH,
                            0,
                        ),
                        (
                            host.stencil && z.buffers.stencil.is_some_and(|b| b.load.is_some()),
                            vk::ImageAspectFlags::STENCIL,
                            host.stencil_at,
                        ),
                    ];
                    let loaded = loads.iter().any(|(on, _, _)| *on);
                    if loaded {
                        self.zs_barrier(
                            cb,
                            image,
                            host.aspects(),
                            vk::ImageLayout::UNDEFINED,
                            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                            vk::AccessFlags::empty(),
                            vk::AccessFlags::TRANSFER_WRITE,
                            vk::PipelineStageFlags::TOP_OF_PIPE,
                            vk::PipelineStageFlags::TRANSFER,
                        );
                        for (_, aspect, at) in loads.iter().filter(|(on, _, _)| *on) {
                            d.cmd_copy_buffer_to_image(
                                cb,
                                buffer.buffer,
                                image,
                                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                                &zs_copies(z, host, *aspect, *at),
                            );
                        }
                    }
                    self.zs_barrier(
                        cb,
                        image,
                        host.aspects(),
                        if loaded {
                            vk::ImageLayout::TRANSFER_DST_OPTIMAL
                        } else {
                            vk::ImageLayout::UNDEFINED
                        },
                        vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                        vk::AccessFlags::TRANSFER_WRITE,
                        vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ
                            | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                        vk::PipelineStageFlags::TRANSFER,
                        vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                            | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                    );
                }
                // GZ25d: the attachments that are not written back, cleared
                // to zero: what the hardware's tile holds there is what the
                // background program writes, which reaches the same
                // attachment (G376).
                let unstored_images = &images[unstored_at..unstored_at + unstored.len()];
                if !unstored_images.is_empty() {
                    self.barrier(
                        cb,
                        unstored_images,
                        vk::ImageLayout::UNDEFINED,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        vk::AccessFlags::empty(),
                        vk::AccessFlags::TRANSFER_WRITE,
                        vk::PipelineStageFlags::TOP_OF_PIPE,
                        vk::PipelineStageFlags::TRANSFER,
                    );
                    for (image, _, _) in unstored_images {
                        d.cmd_clear_color_image(
                            cb,
                            *image,
                            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                            &vk::ClearColorValue::default(),
                            &[Self::RANGE],
                        );
                    }
                    self.barrier(
                        cb,
                        unstored_images,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                        vk::AccessFlags::TRANSFER_WRITE,
                        vk::AccessFlags::COLOR_ATTACHMENT_READ
                            | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                        vk::PipelineStageFlags::TRANSFER,
                        vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                    );
                }
                let attachments: Vec<_> = views
                    .iter()
                    .map(|view| {
                        vk::RenderingAttachmentInfo::default()
                            .image_view(*view)
                            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
                            .load_op(vk::AttachmentLoadOp::LOAD)
                            .store_op(vk::AttachmentStoreOp::STORE)
                    })
                    .collect();
                let whole = vk::Rect2D {
                    offset: vk::Offset2D { x: 0, y: 0 },
                    extent: vk::Extent2D {
                        width: extent.0,
                        height: extent.1,
                    },
                };
                // GD3: the draws, in the order of the stream, between the
                // background program and the store: a second rendering of
                // the colour attachments, with the depth and stencil
                // attachment and in the layout of local read when a
                // fragment shader reads the tile (GZ9b), which the
                // background program's pipeline does not name. GZ32l: the
                // layout each part leaves the colour attachments in.
                let mut last_layout;
                // GZ33c: the layout the draws leave the depth and stencil
                // attachment in.
                let mut zs_now = vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL;
                // GZ26b3: the stores of a spilled render target by address,
                // the background program's before the draws', and all of
                // them before the host reads guest memory.
                // GZ30a: a vertex shader's stores, the transform feedback,
                // too.
                let shader_writes = |src: vk::AccessFlags, dst: vk::PipelineStageFlags| {
                    d.cmd_pipeline_barrier(
                        cb,
                        vk::PipelineStageFlags::VERTEX_SHADER
                            | vk::PipelineStageFlags::FRAGMENT_SHADER,
                        dst,
                        vk::DependencyFlags::empty(),
                        &[vk::MemoryBarrier::default()
                            .src_access_mask(vk::AccessFlags::SHADER_WRITE)
                            .dst_access_mask(src)],
                        &[],
                        &[],
                    );
                };
                let bg_stores = bg.is_some_and(|(b, _, _)| b.push);
                let draw_stores = draws.is_some_and(|(plan, _)| plan.stores());
                let barriers = std::cell::Cell::new(0u32);
                // GD29 of GZ32l: a render in parts runs the renderings below
                // once for each region of the render area, one part or many in
                // a submission (G2120), the host images kept between them; the
                // write-back's read runs once, after the last part.
                let mut budget = self.render_steps;
                let mut before_refresh: Option<super::cdm::SubmissionTime> = measured_in;
                let pixels_all = u64::from(extent.0) * u64::from(extent.1);
                let forced = self.forced_parts().or(draws
                    .filter(|(_, buffers)| buffers.probe)
                    .map(|_| super::cdm::MAX_PROBE_PART_PIXELS));
                let mut left = super::cdm::Area::new(extent);
                let mut region = parts.and_then(|run| {
                    let pixels = forced.unwrap_or(super::cdm::first_render_part_of(
                        budget, run.most, run.start,
                    ));
                    left.take(pixels)
                });
                // G2120 (card #3561): the parts of the submission that is
                // recorded, `region` is the one at `at`. More than one where
                // the device can check between them: not with the host's
                // queries, which each part resets, and not with a texture
                // that the host converts between two draws.
                let checked = draws
                    .and_then(|(_, buffers)| buffers.parts_status)
                    .filter(|_| {
                        self.conditional.is_some() && query_count == 0 && refresh.is_none()
                    });
                #[cfg(test)]
                let checked = checked.filter(|_| !self.parts_alone);
                let mut together: Vec<super::cdm::Region> = region.into_iter().collect();
                let mut at = 0usize;
                // The most chunks of a thread that sized them.
                let mut sized_for = 0u32;
                let mut start = 0u64;
                let mut part = 0u32;
                let mut submissions = 0u32;
                let mut sums = vec![0u64; query_count as usize];
                loop {
                    let clip = region;
                    let area = region.map_or(whole, |r| vk::Rect2D {
                        offset: vk::Offset2D {
                            x: r.x as i32,
                            y: r.y as i32,
                        },
                        extent: vk::Extent2D {
                            width: r.width,
                            height: r.height,
                        },
                    });
                    d.cmd_begin_rendering(
                        cb,
                        &vk::RenderingInfo::default()
                            .render_area(area)
                            .layer_count(layers)
                            .color_attachments(&attachments),
                    );
                    if let Some((pipeline, layout)) = pipeline {
                        d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
                        d.cmd_set_viewport_with_count(
                            cb,
                            &[vk::Viewport {
                                x: 0.0,
                                y: 0.0,
                                width: extent.0 as f32,
                                height: extent.1 as f32,
                                min_depth: 0.0,
                                max_depth: 1.0,
                            }],
                        );
                        d.cmd_set_scissor_with_count(cb, &[area]);
                        // The test shader's table and word; a translated
                        // background program's table and zero page (GZ26b3).
                        if let Some((table, second)) = table {
                            let mut push = [0u8; 16];
                            push[..8].copy_from_slice(&table.to_le_bytes());
                            push[8..].copy_from_slice(&second.to_le_bytes());
                            d.cmd_push_constants(
                                cb,
                                layout,
                                vk::ShaderStageFlags::FRAGMENT,
                                0,
                                &push,
                            );
                        }
                        if set != vk::DescriptorSet::null() {
                            d.cmd_bind_descriptor_sets(
                                cb,
                                vk::PipelineBindPoint::GRAPHICS,
                                layout,
                                0,
                                &[set],
                                &[],
                            );
                        }
                        // GZ26b2b: once for each layer, the instance's layer.
                        let instances = if program == Program::Guest { layers } else { 1 };
                        d.cmd_draw(cb, 3, instances, 0, 0);
                    }
                    last_layout = vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL;
                    if let Some((plan, buffers)) = draws {
                        d.cmd_end_rendering(cb);
                        if bg_stores {
                            shader_writes(
                                vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE,
                                vk::PipelineStageFlags::FRAGMENT_SHADER,
                            );
                        }
                        self.barrier(
                            cb,
                            &images[..n],
                            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                            draw_layout,
                            vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                            vk::AccessFlags::COLOR_ATTACHMENT_READ
                                | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                                | vk::AccessFlags::INPUT_ATTACHMENT_READ,
                            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                                | vk::PipelineStageFlags::FRAGMENT_SHADER,
                        );
                        self.barrier(
                            cb,
                            unstored_images,
                            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                            draw_layout,
                            vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                            vk::AccessFlags::COLOR_ATTACHMENT_READ
                                | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                                | vk::AccessFlags::INPUT_ATTACHMENT_READ,
                            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT
                                | vk::PipelineStageFlags::FRAGMENT_SHADER,
                        );
                        last_layout = draw_layout;
                        // GZ33c: the depth and stencil attachment in the
                        // layout of local read for a shader that reads it.
                        if reads_zs
                            && let (Some((_, host, _)), Some((image, _, _))) = (&zs, zs_image)
                        {
                            self.zs_barrier(
                                cb,
                                image,
                                host.aspects(),
                                zs_now,
                                zs_draw_layout,
                                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ
                                    | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE
                                    | vk::AccessFlags::INPUT_ATTACHMENT_READ,
                                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                                    | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                                    | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS
                                    | vk::PipelineStageFlags::FRAGMENT_SHADER,
                            );
                            zs_now = zs_draw_layout;
                        }
                        let colour: Vec<_> = views
                            .iter()
                            .map(|view| {
                                vk::RenderingAttachmentInfo::default()
                                    .image_view(*view)
                                    .image_layout(draw_layout)
                                    .load_op(vk::AttachmentLoadOp::LOAD)
                                    .store_op(vk::AttachmentStoreOp::STORE)
                            })
                            .collect();
                        let zs_attachment = |load: bool| {
                            let (z, _, _) = zs.as_ref().unwrap();
                            vk::RenderingAttachmentInfo::default()
                                .image_view(zs_image.unwrap().1)
                                .image_layout(zs_draw_layout)
                                .load_op(if load {
                                    vk::AttachmentLoadOp::LOAD
                                } else {
                                    vk::AttachmentLoadOp::CLEAR
                                })
                                .store_op(vk::AttachmentStoreOp::STORE)
                                .clear_value(vk::ClearValue {
                                    depth_stencil: vk::ClearDepthStencilValue {
                                        depth: z.buffers.clear_depth,
                                        stencil: z.buffers.clear_stencil.into(),
                                    },
                                })
                        };
                        let mut info = vk::RenderingInfo::default()
                            .render_area(area)
                            .layer_count(layers)
                            .color_attachments(&colour);
                        let depth_info;
                        let stencil_info;
                        if let Some((z, host, _)) = &zs {
                            if host.depth {
                                depth_info = zs_attachment(
                                    z.buffers.depth.is_some_and(|b| b.load.is_some()),
                                );
                                info = info.depth_attachment(&depth_info);
                            }
                            if host.stencil {
                                stencil_info = zs_attachment(
                                    z.buffers.stencil.is_some_and(|b| b.load.is_some()),
                                );
                                info = info.stencil_attachment(&stencil_info);
                            }
                        }
                        d.cmd_begin_rendering(cb, &info);
                        // GZ26b4: the order of the stores by address of a
                        // spilled render target, which Mesa keeps with the
                        // pixel interlock: the host orders the fragment shader
                        // writes of a draw after the rendering's earlier draws
                        // only, so a draw that stores is drawn a primitive at a
                        // time, and between two primitives that store the
                        // rendering ends, a barrier makes the first one's stores
                        // and attachment writes visible, and a rendering that
                        // loads every attachment begins.
                        let mut again = info;
                        let depth_again;
                        let stencil_again;
                        if let Some((_, host, _)) = &zs {
                            if host.depth {
                                depth_again = zs_attachment(true);
                                again = again.depth_attachment(&depth_again);
                            }
                            if host.stencil {
                                stencil_again = zs_attachment(true);
                                again = again.stencil_attachment(&stencil_again);
                            }
                        }
                        let stored = std::cell::Cell::new(false);
                        let restart = || {
                            if stored.replace(true) {
                                d.cmd_end_rendering(cb);
                                self.store_barrier(cb);
                                d.cmd_begin_rendering(cb, &again);
                            }
                        };
                        // GZ33c: a draw that reads the depth and stencil
                        // attachment for its tests begins a rendering before
                        // each primitive, the first too, so it reads what
                        // every draw before it wrote.
                        let restart_always = || {
                            stored.set(true);
                            d.cmd_end_rendering(cb);
                            self.store_barrier(cb);
                            d.cmd_begin_rendering(cb, &again);
                        };
                        let tile = || self.tile_barrier(cb);
                        let mut drawn = super::apart::Drawn::default();
                        // Card #3574: a draw that stores and reads the tile
                        // reads what the draws before it wrote there, for
                        // its first primitive too, before which `restart`
                        // ends no rendering when nothing has stored yet.
                        let restart_tile = || match stored.get() {
                            true => restart(),
                            false => {
                                stored.set(true);
                                tile();
                            }
                        };
                        for ((draw, (p, sets)), n) in plan.draws.iter().zip(&recorded).zip(0..) {
                            let push = plan.push_bytes(draw);
                            // G2653 (card #3641): a probe writes no attachment
                            // and no guest memory, so its draws need no order.
                            let split: Option<&dyn Fn()> = if buffers.probe {
                                None
                            } else if plan.reads_zs_of(draw) {
                                Some(&restart_always)
                            } else if plan.shaders[draw.fs].writes_memory {
                                match plan.reads_tile(draw) {
                                    true => Some(&restart_tile),
                                    false => Some(&restart),
                                }
                            } else if plan.reads_tile(draw) {
                                Some(&tile)
                            } else {
                                None
                            };
                            // GZ30a: a draw after one whose vertex shader
                            // stores, Mesa's transform feedback, which the
                            // GL driver may draw again from the captured
                            // buffer in the same job.
                            let copied = &plan.shaders[draw.fs].tile_copies;
                            // G448: the textures that an earlier draw wrote
                            // by address, from guest memory again.
                            if let Some(r) = &mut refresh
                                && !r.before[n].is_empty()
                            {
                                d.cmd_end_rendering(cb);
                                self.store_barrier(cb);
                                shader_writes(
                                    vk::AccessFlags::HOST_READ,
                                    vk::PipelineStageFlags::HOST,
                                );
                                let took = self.submit_and_wait(cb)?;
                                before_refresh = Some(match before_refresh {
                                    Some(sum) => took.after(sum),
                                    None => took,
                                });
                                self.deadline_checked(&format!(
                                    "draw {n}, which samples what an earlier draw stored (G448)"
                                ))?;
                                (r.convert)(&r.before[n])?;
                                d.begin_command_buffer(
                                    cb,
                                    &vk::CommandBufferBeginInfo::default()
                                        .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                                )
                                .map_err(vkerr("vkBeginCommandBuffer"))?;
                                self.time_from(cb, RENDER_TIMESTAMPS);
                                self.upload_again(cb, buffers, &r.before[n]);
                                d.cmd_begin_rendering(cb, &again);
                            }
                            if plan.resumes_before(n) || !copied.is_empty() {
                                d.cmd_end_rendering(cb);
                                self.store_barrier(cb);
                                // G86: what the attachments hold now, for
                                // a draw that reads places of the tile.
                                for ((_, at), copy) in copies
                                    .iter()
                                    .zip(&images[copies_at..])
                                    .filter(|((rt, _), _)| copied.contains(rt))
                                {
                                    self.copy_attachment(
                                        cb,
                                        &images[*at],
                                        copy,
                                        draw_layout,
                                        (targets[*at].width, targets[*at].height),
                                    );
                                }
                                d.cmd_begin_rendering(cb, &again);
                            }
                            let query = query_of.get(n).copied().flatten();
                            let flags = if draw.occlusion.is_some_and(|o| o.counting) {
                                vk::QueryControlFlags::PRECISE
                            } else {
                                vk::QueryControlFlags::empty()
                            };
                            // GZ33i (C9 of GZ33d): a host query does not
                            // span two renderings, so a draw drawn in
                            // renderings of their own has a query for each
                            // primitive, ended before the rendering ends and
                            // the next begun after the next one begins.
                            let apart = query.is_some() && plan.renders_apart(draw);
                            let begun = std::cell::Cell::new(0u32);
                            let each_query = || {
                                let (first, _) = query.expect("a draw with host queries");
                                if begun.get() != 0 {
                                    d.cmd_end_query(cb, *queries, first + begun.get() - 1);
                                }
                                if let Some(split) = split {
                                    split();
                                }
                                d.cmd_begin_query(cb, *queries, first + begun.get(), flags);
                                begun.set(begun.get() + 1);
                            };
                            let split: Option<&dyn Fn()> =
                                if apart { Some(&each_query) } else { split };
                            if let (Some((first, _)), false) = (query, apart) {
                                d.cmd_begin_query(cb, *queries, first, flags);
                            }
                            let views = draw::host_views(
                                draw,
                                plan.shaders[draw.vs].layer,
                                self.features.multi_viewport,
                            );
                            // G2654: a barrier only between triangles that
                            // may touch.
                            let reads = split.is_some() && !apart;
                            let boxes = measured.get(n).and_then(Option::as_ref);
                            let mut in_groups = |issue: &dyn Fn(u32)| {
                                for group in boxes.into_iter().flat_map(|m| &m.groups) {
                                    if drawn.next(group.iter().map(|(_, b)| *b)) {
                                        barriers.set(barriers.get() + 1);
                                        tile();
                                    }
                                    group.iter().for_each(|(n, _)| issue(*n));
                                }
                            };
                            let groups: Option<&mut InGroups<'_>> = match reads && boxes.is_some() {
                                true => Some(&mut in_groups),
                                false => None,
                            };
                            let known = groups.is_some();
                            self.record_draw(
                                cb,
                                draw,
                                &views,
                                p,
                                sets,
                                buffers,
                                n,
                                push,
                                split,
                                groups,
                                kept_at.get(n).copied().filter(|at| *at != 0),
                                clip,
                            );
                            if !known {
                                drawn.unknown();
                            }
                            if let Some((first, count)) = query {
                                if !apart {
                                    d.cmd_end_query(cb, *queries, first);
                                } else {
                                    if begun.get() != 0 {
                                        d.cmd_end_query(cb, *queries, first + begun.get() - 1);
                                    }
                                    // A query of no primitive counts nothing,
                                    // and its result is available.
                                    for q in begun.get()..count {
                                        d.cmd_begin_query(cb, *queries, first + q, flags);
                                        d.cmd_end_query(cb, *queries, first + q);
                                    }
                                }
                            }
                        }
                    }
                    if barriers.get() != 0 {
                        log::debug!(
                            "apple/agx: G2654: {} barriers between groups of triangles",
                            barriers.take()
                        );
                    }
                    d.cmd_end_rendering(cb);
                    // GD29 of GZ32l: after a part that is not the last, its
                    // submission, its status and queries, and the next part.
                    if region.is_none() {
                        break;
                    }
                    // The attachments back in the layout the background
                    // program draws in, with the part before's writes visible.
                    let attachments_again = |gpu: &Self| {
                        for set in [&images[..n], unstored_images] {
                            gpu.barrier(
                                cb,
                                set,
                                last_layout,
                                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                                vk::AccessFlags::COLOR_ATTACHMENT_READ
                                    | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                            );
                        }
                    };
                    if let (Some(status), true) = (checked, at + 1 < together.len()) {
                        let held = super::cdm::submission_chunks(budget);
                        self.next_part(cb, status, sized_for, held, at == 0);
                        attachments_again(self);
                        at += 1;
                        region = Some(together[at]);
                        continue;
                    }
                    if at != 0
                        && let Some(conditional) = &self.conditional
                    {
                        (conditional.fp().cmd_end_conditional_rendering_ext)(cb);
                    }
                    // The last part of a render is in a submission of its own,
                    // with the write-back's read.
                    let pixels = |parts: &[super::cdm::Region]| -> u64 {
                        parts.iter().map(|r| r.pixels()).sum()
                    };
                    if start + pixels(&together) >= pixels_all {
                        break;
                    }
                    let run = parts.expect("a region is a part of a render in parts");
                    let (plan, buffers) = draws.expect("a render in parts has draws");
                    shader_writes(vk::AccessFlags::HOST_READ, vk::PipelineStageFlags::HOST);
                    if let Some(status) = buffers.steps_status {
                        set_parts_status(status);
                    }
                    let took = self.submit_and_wait(cb)?;
                    #[cfg(test)]
                    {
                        self.last_submissions += 1;
                    }
                    // G2120: the parts that ran, up to one that the device
                    // stopped at.
                    let (ran, chunks) = match (buffers.steps_status, together.len()) {
                        (Some(status), 2..) => parts_run(status, together.len()),
                        _ => (1, 0),
                    };
                    let done = together[ran - 1];
                    start += pixels(&together[..ran]);
                    left.give_back(&together[ran..]);
                    part += ran as u32 - 1;
                    // The host's queries of the part, added (GD29).
                    if query_count != 0 {
                        let mut got = vec![0u64; query_count as usize];
                        self.query_results(*queries, 0, &mut got, "a part of a render")?;
                        for (sum, n) in sums.iter_mut().zip(got) {
                            *sum += n;
                        }
                    }
                    // A render that a test forces into parts may count no steps.
                    let mut most = 0;
                    if let Some(status) = buffers.steps_status {
                        let words = take_steps_status(status);
                        log_render_steps(plan, took, &words, Some((part, ran, chunks)));
                        if let Some(why) =
                            steps_refusal(plan, &words, run.thread_steps, Some(part))?
                        {
                            // GD33 of GS1: the caller decides whether the
                            // render starts again; the budget is sized from
                            // the refused part, as any refused render's is.
                            if !self.render_pinned {
                                budget = super::cdm::next_budget(
                                    budget,
                                    super::cdm::MAX_RENDER_STEPS,
                                    took.budget_ns(),
                                    true,
                                );
                            }
                            #[cfg(test)]
                            {
                                self.last_render = Some(took);
                                self.last_parts = Some(part + 1);
                            }
                            return Ok(Rendered {
                                took,
                                queries: sums,
                                part: Some(part),
                                render_steps: budget,
                                refused: Some(why),
                            });
                        }
                        // Each part's device time sizes the next budget, as
                        // any render's does.
                        if !self.render_pinned {
                            budget = super::cdm::next_budget(
                                budget,
                                super::cdm::MAX_RENDER_STEPS,
                                took.budget_ns(),
                                false,
                            );
                        }
                        set_steps_limit(status, budget);
                        most = words.most;
                    }
                    part += 1;
                    // G2211 (card #3561): the submissions, of which each part
                    // had its own when the limit was set.
                    submissions += 1;
                    if submissions >= super::cdm::MAX_RENDER_PARTS {
                        return Err(format!(
                            "a render whose draws need more than {} submissions of parts (MAX_RENDER_PARTS, GQ14 of GZ32l): {} of its {pixels_all} pixels are not drawn",
                            super::cdm::MAX_RENDER_PARTS,
                            pixels_all - start
                        ));
                    }
                    // GD32: no part after the first past the deadline.
                    self.deadline_checked(&format!(
                        "part {part} of the render, {} of its {pixels_all} pixels not drawn",
                        pixels_all - start
                    ))?;
                    let count = match checked {
                        Some(_) => super::cdm::next_parts(ran, took),
                        None => 1,
                    };
                    sized_for = most;
                    together = super::cdm::parts_together(&mut left, count, done, |before| {
                        forced.unwrap_or(super::cdm::next_render_part_after(
                            pixels_all,
                            before.pixels(),
                            budget,
                            most,
                            run.start,
                        ))
                    });
                    at = 0;
                    region = Some(together[0]);
                    d.begin_command_buffer(
                        cb,
                        &vk::CommandBufferBeginInfo::default()
                            .flags(vk::CommandBufferUsageFlags::ONE_TIME_SUBMIT),
                    )
                    .map_err(vkerr("vkBeginCommandBuffer"))?;
                    self.time_from(cb, RENDER_TIMESTAMPS);
                    if query_count != 0 {
                        d.cmd_reset_query_pool(cb, *queries, 0, query_count);
                    }
                    attachments_again(self);
                    shader_writes(
                        vk::AccessFlags::SHADER_READ | vk::AccessFlags::SHADER_WRITE,
                        vk::PipelineStageFlags::VERTEX_SHADER
                            | vk::PipelineStageFlags::FRAGMENT_SHADER,
                    );
                }
                if bg_stores || draw_stores {
                    shader_writes(vk::AccessFlags::HOST_READ, vk::PipelineStageFlags::HOST);
                }
                // G2676: the sets of a probe, for the CPU.
                if let Some((set, read, bytes)) = draws.and_then(|(_, b)| b.sets) {
                    shader_writes(
                        vk::AccessFlags::TRANSFER_READ,
                        vk::PipelineStageFlags::TRANSFER,
                    );
                    let whole = [vk::BufferCopy::default().size(bytes)];
                    d.cmd_copy_buffer(cb, set, read, &whole);
                }
                // GZ33c: the depth and stencil attachment back in the layout
                // its store and read-back take it from.
                if zs_now != vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL
                    && let (Some((_, host, _)), Some((image, _, _))) = (&zs, zs_image)
                {
                    self.zs_barrier(
                        cb,
                        image,
                        host.aspects(),
                        zs_now,
                        vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                        vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                        vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ
                            | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                        vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                            | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                        vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                            | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                    );
                }
                // The store, then the write-back's read.
                if ms {
                    // GZ26b2c: each sample into the one-sample image.
                    self.ms_read_back(cb, images, n, wide_at, last_layout, &ms_passes);
                } else {
                    for (i, image) in images[..n].iter().enumerate() {
                        let (layout, access, stage) = match on_device(staged, i) {
                            true => (
                                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                                vk::AccessFlags::SHADER_READ,
                                vk::PipelineStageFlags::COMPUTE_SHADER,
                            ),
                            false => (
                                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                                vk::AccessFlags::TRANSFER_READ,
                                vk::PipelineStageFlags::TRANSFER,
                            ),
                        };
                        self.barrier(
                            cb,
                            std::slice::from_ref(image),
                            last_layout,
                            layout,
                            vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                            access,
                            vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                            stage,
                        );
                    }
                }
                // GZ9b: the aspects of the depth and stencil attachment the
                // job stores, into their buffer; GZ26b2d: of a multisampled
                // one through each aspect's one-sample image.
                if let (Some((_, host, buffer)), Some((image, _, _))) = (&zs, zs_image)
                    && ms
                {
                    self.zs_ms_read_back(cb, host, buffer, image, &zs_ms, &zs_gathers);
                } else if let (Some((z, host, buffer)), Some((image, _, _))) = (&zs, zs_image) {
                    let stores = [
                        (
                            host.depth && z.buffers.depth.is_some_and(|b| b.store.is_some()),
                            vk::ImageAspectFlags::DEPTH,
                            0,
                        ),
                        (
                            host.stencil && z.buffers.stencil.is_some_and(|b| b.store.is_some()),
                            vk::ImageAspectFlags::STENCIL,
                            host.stencil_at,
                        ),
                    ];
                    if stores.iter().any(|(on, _, _)| *on) {
                        self.zs_barrier(
                            cb,
                            image,
                            host.aspects(),
                            vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                            vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                            vk::AccessFlags::TRANSFER_READ,
                            vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                            vk::PipelineStageFlags::TRANSFER,
                        );
                        for (_, aspect, at) in stores.iter().filter(|(on, _, _)| *on) {
                            d.cmd_copy_image_to_buffer(
                                cb,
                                image,
                                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                                buffer.buffer,
                                &zs_copies(z, host, *aspect, *at),
                            );
                        }
                    }
                }
                for (i, (target, into)) in targets.iter().zip(staging).enumerate() {
                    if on_device(staged, i) {
                        continue;
                    }
                    let (image, region) = if ms {
                        (images[wide_at + i].0, copy_wide(target))
                    } else {
                        (images[i].0, copy(target))
                    };
                    d.cmd_copy_image_to_buffer(
                        cb,
                        image,
                        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                        *into,
                        &[region],
                    );
                }
                self.find_rows(cb, targets, staged);
                // GZ24: and the probe's buffers, which the draws' shaders
                // write.
                d.cmd_pipeline_barrier(
                    cb,
                    vk::PipelineStageFlags::TRANSFER
                        | vk::PipelineStageFlags::COMPUTE_SHADER
                        | vk::PipelineStageFlags::VERTEX_SHADER
                        | vk::PipelineStageFlags::FRAGMENT_SHADER,
                    vk::PipelineStageFlags::HOST,
                    vk::DependencyFlags::empty(),
                    &[vk::MemoryBarrier::default()
                        .src_access_mask(
                            vk::AccessFlags::TRANSFER_WRITE | vk::AccessFlags::SHADER_WRITE,
                        )
                        .dst_access_mask(vk::AccessFlags::HOST_READ)],
                    &[],
                    &[],
                );
                let took = self.submit_and_wait(cb)?;
                Ok(Rendered {
                    // G448: with the submissions before a refresh.
                    took: match before_refresh {
                        Some(sum) => took.after(sum),
                        None => took,
                    },
                    queries: sums,
                    part: parts.map(|_| part),
                    render_steps: budget,
                    refused: None,
                })
            })();
            self.device.free_command_buffers(self.pool, &[cb]);
            if let Some(vertices) = &vertices {
                self.free(vertices);
            }
            self.kept_targets.counts.uploaded += uploaded.get();
            if let Ok(rendered) = &result {
                self.render_steps = rendered.render_steps;
                if let (Some((plan, _)), Some((captures, held))) = (draws, &captured) {
                    self.places = self.places(plan, captures, *held);
                }
            } else if let Some((_, held)) = &captured {
                self.free_captured(held);
            }
            result
        }
    }

    /// [`Gpu::image`] of `target`, for a kept one the image that `kept` has,
    /// or a new one that stays there, of which every row is to be copied in.
    unsafe fn target_image(
        &mut self,
        target: &Target,
        mut usage: vk::ImageUsageFlags,
        kept: Option<&mut Option<TargetImage>>,
        attachment: bool,
    ) -> VkResult<MadeImage> {
        let words = words_format(target).filter(|_| attachment && kept.is_some());
        if words.is_some() {
            usage |= vk::ImageUsageFlags::SAMPLED;
        }
        if let Some(Some(had)) = &kept {
            if had.usage.contains(usage) {
                return Ok(had.made);
            }
            // The next job may use it as this one or as the one before.
            usage |= had.usage;
        }
        // SAFETY: the function's contract; no command uses a kept image.
        let made = unsafe {
            match self.image(target, usage, words) {
                Err(_) if self.drop_kept() => self.image(target, usage, words)?,
                made => made?,
            }
        };
        let Some(kept) = kept else { return Ok(made) };
        self.kept_targets.counts.images += 1;
        // SAFETY: as above, and the image is of this format too.
        let raw = match words.map(|words| unsafe { self.raw_view(made.0, words) }) {
            Some(Err(why)) => {
                // SAFETY: no command uses the image.
                unsafe { self.destroy_made(made) };
                return Err(why);
            }
            Some(Ok(raw)) => Some(raw),
            None => None,
        };
        let image = TargetImage {
            raw,
            made,
            usage,
            layout: vk::ImageLayout::UNDEFINED,
            stale: vec![true; target.height as usize * target.view.layers as usize],
        };
        if let Some(had) = kept.replace(image) {
            // SAFETY: as above.
            unsafe { self.destroy_target_image(&had) };
        }
        Ok(made)
    }

    /// The view of `image` in the format `words`, in a set for
    /// [`Self::find_rows`].
    ///
    /// # Safety
    ///
    /// The image is a sampled one of a list of formats with this one.
    unsafe fn raw_view(&self, image: vk::Image, words: vk::Format) -> VkResult<RawView> {
        let d = &self.device;
        let mut usage = vk::ImageViewUsageCreateInfo::default().usage(vk::ImageUsageFlags::SAMPLED);
        let sizes = [vk::DescriptorPoolSize::default()
            .ty(vk::DescriptorType::SAMPLED_IMAGE)
            .descriptor_count(1)];
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let view = d
                .create_image_view(
                    &vk::ImageViewCreateInfo::default()
                        .image(image)
                        .view_type(vk::ImageViewType::TYPE_2D_ARRAY)
                        .format(words)
                        .subresource_range(Self::RANGE)
                        .push_next(&mut usage),
                    None,
                )
                .map_err(vkerr("vkCreateImageView"))?;
            let pool = d
                .create_descriptor_pool(
                    &vk::DescriptorPoolCreateInfo::default()
                        .max_sets(1)
                        .pool_sizes(&sizes),
                    None,
                )
                .inspect_err(|_| d.destroy_image_view(view, None))
                .map_err(vkerr("vkCreateDescriptorPool"))?;
            let layouts = [self.rows_set_layout];
            let set = d
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(pool)
                        .set_layouts(&layouts),
                )
                .inspect_err(|_| {
                    d.destroy_descriptor_pool(pool, None);
                    d.destroy_image_view(view, None);
                })
                .map_err(vkerr("vkAllocateDescriptorSets"))?[0];
            let after = [vk::DescriptorImageInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)];
            let write = vk::WriteDescriptorSet::default()
                .dst_set(set)
                .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                .image_info(&after);
            d.update_descriptor_sets(&[write], &[]);
            Ok(RawView { view, pool, set })
        }
    }

    /// Destroy the images of a job but those that its targets `staged` keep.
    unsafe fn destroy_images(&self, images: &mut Vec<MadeImage>, staged: &[Staged]) {
        let keeps = |made: &MadeImage| {
            let mut kept = staged.iter().filter_map(|s| s.buffers.images.as_ref());
            kept.any(|images| images.kept().any(|k| k.made == *made))
        };
        for made in images.drain(..).filter(|made| !keeps(made)) {
            // SAFETY: the function's contract: no command uses the image.
            unsafe { self.destroy_made(made) };
        }
    }

    /// Give back the images that are only kept, for a host with no memory
    /// left: whether there were any. No command is pending.
    unsafe fn drop_kept(&mut self) -> bool {
        let any = !self.kept_textures.is_empty() || !self.kept_targets.is_empty();
        // SAFETY: the function's contract.
        unsafe {
            self.drop_kept_textures();
            self.drop_kept_targets();
            self.drop_kept_tables() | self.drop_spares() | any
        }
    }

    /// A 2D image of `target`'s format, size, layers and samples, with its
    /// memory and view: a 2D array view of a view of layers (GZ26b2b). A
    /// multisampled one is filled and read by the passes of GZ26b2c, as a
    /// colour attachment and a sampled image of its raw format.
    unsafe fn image(
        &self,
        target: &Target,
        mut usage: vk::ImageUsageFlags,
        words: Option<vk::Format>,
    ) -> VkResult<(vk::Image, vk::ImageView, vk::DeviceMemory)> {
        let samples = target.view.samples;
        if samples > 1 {
            usage |= vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED;
        }
        // SAFETY: the function's contract.
        unsafe {
            self.image_of(
                vk_format(target.format),
                target.width,
                target.height,
                target.view.layers,
                target.view.layers > 1,
                usage,
                vk::ImageAspectFlags::COLOR,
                samples,
                words,
            )
        }
    }

    /// A 2D image of `format`, size, `layers` and `samples`, with its
    /// memory and a view of `aspects`, of type 2D array when `array`. A
    /// multisampled one may be viewed in its raw format too (GZ26b2c), and one
    /// with `words` in that format. It is one of an earlier job where one
    /// waits: the caller writes all of it before anything reads it, from the
    /// undefined layout, as it does with a new one.
    #[allow(clippy::too_many_arguments)]
    unsafe fn image_of(
        &self,
        format: vk::Format,
        width: u32,
        height: u32,
        layers: u32,
        array: bool,
        usage: vk::ImageUsageFlags,
        aspects: vk::ImageAspectFlags,
        samples: u32,
        words: Option<vk::Format>,
    ) -> VkResult<MadeImage> {
        let key = ImageKey {
            format,
            width,
            height,
            layers,
            array,
            usage,
            aspects,
            samples,
            words,
        };
        // SAFETY: the function's contract.
        unsafe { self.spare_or(SpareImage::Made(key), || self.new_image(&key)) }
    }

    /// The image of `key` that waits for a job, or the one that `new` makes,
    /// with its bytes on the device. On a refusal what waits is given up, and
    /// the host asked again.
    ///
    /// # Safety
    ///
    /// No command uses what an earlier job gave back.
    unsafe fn spare_or(
        &self,
        key: SpareImage,
        new: impl Fn() -> VkResult<(MadeImage, u64)>,
    ) -> VkResult<MadeImage> {
        let had = self.spare_images.borrow_mut().take(&key);
        let new = || {
            let from = std::time::Instant::now();
            let made = new();
            let mut calls = self.costs.made.get();
            calls.n += 1;
            calls.bytes += made.as_ref().map_or(0, |(_, bytes)| *bytes);
            calls.time += from.elapsed();
            self.costs.made.set(calls);
            made
        };
        let (made, bytes) = match had {
            Some(had) => had,
            None => match new() {
                // SAFETY: the function's contract.
                Err(_) if unsafe { self.drop_spares() } => new()?,
                made => made?,
            },
        };
        self.lent_images.borrow_mut().insert(made.0, (key, bytes));
        Ok(made)
    }

    /// A new image of `key`, and its bytes on the device.
    unsafe fn new_image(&self, key: &ImageKey) -> VkResult<(MadeImage, u64)> {
        let ImageKey {
            format,
            width,
            height,
            layers,
            array,
            usage,
            aspects,
            samples,
            words,
        } = *key;
        let formats = [format, words.unwrap_or(format)];
        let mut formats = vk::ImageFormatListCreateInfo::default().view_formats(&formats);
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let mut info = vk::ImageCreateInfo::default()
                .image_type(vk::ImageType::TYPE_2D)
                .format(format)
                .extent(vk::Extent3D {
                    width,
                    height,
                    depth: 1,
                })
                .mip_levels(1)
                .array_layers(layers)
                .samples(sample_count(samples))
                .flags(if samples > 1 || words.is_some() {
                    vk::ImageCreateFlags::MUTABLE_FORMAT
                } else {
                    vk::ImageCreateFlags::empty()
                })
                .tiling(vk::ImageTiling::OPTIMAL)
                .usage(usage);
            if words.is_some() {
                info = info.push_next(&mut formats);
            }
            let image = self
                .device
                .create_image(&info, None)
                .map_err(vkerr("vkCreateImage"))?;
            let req = self.device.get_image_memory_requirements(image);
            let Some(index) =
                self.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            else {
                self.device.destroy_image(image, None);
                return Err("no device-local memory type for an image".into());
            };
            let memory = match self.device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size)
                    .memory_type_index(index),
                None,
            ) {
                Ok(memory) => memory,
                Err(e) => {
                    self.device.destroy_image(image, None);
                    return Err(format!("vkAllocateMemory of an image: {e}"));
                }
            };
            if let Err(e) = self.device.bind_image_memory(image, memory, 0) {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
                return Err(format!("vkBindImageMemory: {e}"));
            }
            match self.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(if array {
                        vk::ImageViewType::TYPE_2D_ARRAY
                    } else {
                        vk::ImageViewType::TYPE_2D
                    })
                    .format(format)
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: aspects,
                        ..Self::RANGE
                    }),
                None,
            ) {
                Ok(view) => Ok(((image, view, memory), req.size)),
                Err(e) => {
                    self.device.destroy_image(image, None);
                    self.device.free_memory(memory, None);
                    Err(format!("vkCreateImageView: {e}"))
                }
            }
        }
    }

    /// [`Gpu::sampled_image`], which on a refusal gives back the images that
    /// are only kept, and asks again.
    unsafe fn new_texture(&mut self, h: &HostImage) -> VkResult<MadeImage> {
        // SAFETY: the function's contract; no command uses a kept image.
        unsafe {
            match self.sampled_image(h) {
                Err(_) if self.drop_kept() => self.sampled_image(h),
                made => made,
            }
        }
    }

    /// Drop the textures' images kept between jobs. No command is pending.
    unsafe fn drop_kept_textures(&mut self) {
        for made in self.kept_textures.clear() {
            // SAFETY: the function's contract.
            unsafe { self.destroy_made(made) };
        }
    }

    /// Give an image up, for a later job. No command uses it.
    unsafe fn destroy_made(&self, made: MadeImage) {
        let lent = self.lent_images.borrow_mut().remove(&made.0);
        let gone = match lent {
            Some((key, bytes)) if bytes <= spares::MAX_SPARE_IMAGE => {
                let mut spares = self.spare_images.borrow_mut();
                spares.keep(key, (made, bytes), bytes)
            }
            _ => vec![(made, lent.map_or(0, |(_, bytes)| bytes))],
        };
        for (made, bytes) in gone {
            // SAFETY: the function's contract.
            unsafe { self.destroy_image_of(made, bytes) };
        }
    }

    /// [`VulkanRenderer::fill_spare_images`].
    #[cfg(test)]
    unsafe fn fill_spare_images(&self) -> VkResult<()> {
        let d = &self.device;
        let colour = vk::ClearColorValue { float32: [0.7; 4] };
        let zs = vk::ClearDepthStencilValue {
            depth: 0.7,
            stencil: 0x5a,
        };
        // SAFETY: the function's contract: handles of this live device; the
        // command buffer is waited for before it is freed.
        unsafe {
            let info = vk::CommandBufferAllocateInfo::default()
                .command_pool(self.pool)
                .command_buffer_count(1);
            let cb = d
                .allocate_command_buffers(&info)
                .map_err(vkerr("vkAllocateCommandBuffers"))?[0];
            d.begin_command_buffer(cb, &vk::CommandBufferBeginInfo::default())
                .map_err(vkerr("vkBeginCommandBuffer"))?;
            self.time_from(cb, RENDER_TIMESTAMPS);
            let (to, all) = (
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::PipelineStageFlags::ALL_COMMANDS,
            );
            let spares = self.spare_images.borrow();
            for (key, ((image, _, _), _), _) in spares.entries() {
                let (none, write) = (vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE);
                let from = vk::ImageLayout::UNDEFINED;
                let aspects = key.aspects();
                // One of blocks takes no clear.
                if let SpareImage::Sampled(h) = key
                    && (vk::Format::BC1_RGB_UNORM_BLOCK..=vk::Format::ASTC_12X12_SRGB_BLOCK)
                        .contains(&h.format.format)
                {
                    continue;
                }
                let range = vk::ImageSubresourceRange {
                    aspect_mask: aspects,
                    level_count: vk::REMAINING_MIP_LEVELS,
                    ..Self::RANGE
                };
                let barrier = vk::ImageMemoryBarrier::default()
                    .old_layout(from)
                    .new_layout(to)
                    .src_access_mask(none)
                    .dst_access_mask(write)
                    .image(*image)
                    .subresource_range(range);
                let flags = vk::DependencyFlags::empty();
                d.cmd_pipeline_barrier(cb, all, all, flags, &[], &[], &[barrier]);
                if aspects == vk::ImageAspectFlags::COLOR {
                    d.cmd_clear_color_image(cb, *image, to, &colour, &[range]);
                } else {
                    d.cmd_clear_depth_stencil_image(cb, *image, to, &zs, &[range]);
                }
            }
            let ran = self.submit_and_wait(cb).map(drop);
            d.free_command_buffers(self.pool, &[cb]);
            ran
        }
    }

    /// `bytes`: what its memory takes.
    unsafe fn destroy_image_of(&self, (image, view, memory): MadeImage, bytes: u64) {
        // SAFETY: handles of this live device that no command uses.
        unsafe {
            Costs::count(&self.costs.freed, bytes, || {
                self.device.destroy_image_view(view, None);
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
            });
        }
    }

    /// The host image of a texture with its memory and view (GZ10d): every
    /// level and layer, the view the descriptor's levels and swizzle.
    /// It is one of an earlier job where one waits, as in [`Gpu::image_of`].
    unsafe fn sampled_image(&self, h: &HostImage) -> VkResult<MadeImage> {
        // SAFETY: the function's contract.
        unsafe { self.spare_or(SpareImage::Sampled(*h), || self.new_sampled_image(h)) }
    }

    unsafe fn new_sampled_image(&self, h: &HostImage) -> VkResult<(MadeImage, u64)> {
        let format = h.format.format;
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let props = self
                .instance
                .get_physical_device_format_properties(self.physical, format);
            // GZ26b2d: a multisampled texture is written by the pass of its
            // upload as a colour attachment of its raw format.
            let ms = h.samples > 1;
            let need = if ms {
                vk::FormatFeatureFlags::SAMPLED_IMAGE | vk::FormatFeatureFlags::COLOR_ATTACHMENT
            } else {
                vk::FormatFeatureFlags::SAMPLED_IMAGE | vk::FormatFeatureFlags::TRANSFER_DST
            };
            if !props.optimal_tiling_features.contains(need) {
                return Err(sampling::not_sampled(&self.name, format));
            }
            let (usage, flags) = if ms {
                (
                    vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::COLOR_ATTACHMENT,
                    h.flags | vk::ImageCreateFlags::MUTABLE_FORMAT,
                )
            } else {
                (
                    vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
                    h.flags,
                )
            };
            if ms {
                if !self.features.sample_rate_shading {
                    return Err(format!(
                        "a multisampled texture, whose upload needs sampleRateShading, which {} lacks (GZ26b2d)",
                        self.name
                    ));
                }
                let props = self.instance.get_physical_device_image_format_properties(
                    self.physical,
                    format,
                    h.image_type,
                    vk::ImageTiling::OPTIMAL,
                    usage,
                    flags,
                );
                if !props.is_ok_and(|p| p.sample_counts.contains(sample_count(h.samples))) {
                    return Err(format!(
                        "a texture of {format:?} of {} samples, which {} has no host image of ({props:?}) (GZ26b2d)",
                        h.samples, self.name
                    ));
                }
            }
            if h.view_type == vk::ImageViewType::CUBE_ARRAY && !self.features.cube_array {
                return Err(format!("{} has no cube arrays (imageCubeArray)", self.name));
            }
            let image = self
                .device
                .create_image(
                    &vk::ImageCreateInfo::default()
                        .flags(flags)
                        .image_type(h.image_type)
                        .format(format)
                        .extent(vk::Extent3D {
                            width: h.extent.0,
                            height: h.extent.1,
                            depth: h.extent.2,
                        })
                        .mip_levels(h.levels)
                        .array_layers(h.layers)
                        .samples(sample_count(h.samples))
                        .tiling(vk::ImageTiling::OPTIMAL)
                        .usage(usage),
                    None,
                )
                .map_err(vkerr("vkCreateImage of a texture"))?;
            let req = self.device.get_image_memory_requirements(image);
            let Some(index) =
                self.memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            else {
                self.device.destroy_image(image, None);
                return Err("no device-local memory type for a texture".into());
            };
            let memory = match self.device.allocate_memory(
                &vk::MemoryAllocateInfo::default()
                    .allocation_size(req.size)
                    .memory_type_index(index),
                None,
            ) {
                Ok(memory) => memory,
                Err(e) => {
                    self.device.destroy_image(image, None);
                    return Err(format!("vkAllocateMemory of a texture: {e}"));
                }
            };
            if let Err(e) = self.device.bind_image_memory(image, memory, 0) {
                self.device.destroy_image(image, None);
                self.device.free_memory(memory, None);
                return Err(format!("vkBindImageMemory of a texture: {e}"));
            }
            let [r, g, b, a] = h.components;
            match self.device.create_image_view(
                &vk::ImageViewCreateInfo::default()
                    .image(image)
                    .view_type(h.view_type)
                    .format(format)
                    .components(vk::ComponentMapping { r, g, b, a })
                    .subresource_range(vk::ImageSubresourceRange {
                        aspect_mask: h.aspect(),
                        base_mip_level: h.first_level,
                        level_count: h.view_levels,
                        base_array_layer: 0,
                        layer_count: h.layers,
                    }),
                None,
            ) {
                Ok(view) => Ok(((image, view, memory), req.size)),
                Err(e) => {
                    self.device.destroy_image(image, None);
                    self.device.free_memory(memory, None);
                    Err(format!("vkCreateImageView of a texture: {e}"))
                }
            }
        }
    }

    /// The host sampler of a decoded one (GZ10d).
    unsafe fn sampler(&self, h: &sampling::HostSampler) -> VkResult<vk::Sampler> {
        if h.mirror_clamp && !self.features.mirror_clamp {
            return Err(format!(
                "{} has no mirrored clamp to edge (samplerMirrorClampToEdge)",
                self.name
            ));
        }
        if h.non_seamless && !self.features.non_seamless {
            return Err(format!(
                "{} has no cube sampled without seamless filtering (VK_EXT_non_seamless_cube_map)",
                self.name
            ));
        }
        let mut info = vk::SamplerCreateInfo::default()
            .flags(sampling::sampler_flags(h))
            .mag_filter(h.mag)
            .min_filter(h.min)
            .mipmap_mode(h.mipmap)
            .address_mode_u(h.address[0])
            .address_mode_v(h.address[1])
            .address_mode_w(h.address[2])
            .min_lod(h.min_lod)
            .max_lod(h.max_lod)
            // GZ28r: a sampler of `Pixel coordinates`.
            .unnormalized_coordinates(h.unnormalised);
        // GZ28k: the depth comparison of a `Dref` sample.
        if let Some(op) = h.compare {
            info = info.compare_enable(true).compare_op(op);
        }
        if let (Some(want), Some(max)) = (h.anisotropy, self.features.anisotropy) {
            info = info.anisotropy_enable(true).max_anisotropy(want.min(max));
        }
        let mut custom = vk::SamplerCustomBorderColorCreateInfoEXT::default();
        match h.border {
            HostBorder::Fixed(colour) => info = info.border_color(colour),
            HostBorder::Float(_) | HostBorder::Int(_) => {
                if !self.features.custom_border {
                    return Err(format!(
                        "{} has no custom border colours (VK_EXT_custom_border_color)",
                        self.name
                    ));
                }
                let (colour, value) = match h.border {
                    HostBorder::Float(f) => (
                        vk::BorderColor::FLOAT_CUSTOM_EXT,
                        vk::ClearColorValue { float32: f },
                    ),
                    HostBorder::Int(i) => (
                        vk::BorderColor::INT_CUSTOM_EXT,
                        vk::ClearColorValue { int32: i },
                    ),
                    HostBorder::Fixed(_) => unreachable!(),
                };
                custom = custom
                    .custom_border_color(value)
                    .format(vk::Format::UNDEFINED);
                info = info.border_color(colour).push_next(&mut custom);
            }
        }
        // SAFETY: a structure that ash builds, for this live device.
        unsafe {
            self.device
                .create_sampler(&info, None)
                .map_err(vkerr("vkCreateSampler"))
        }
    }

    /// The pipeline of a translated background program for these
    /// attachment formats (by render target), with its layout: the uniform
    /// buffer, each texture the program samples and each sampler it samples
    /// them through (G41, card #2929).
    unsafe fn guest_pipeline(
        &mut self,
        bg: &Background,
        formats: &[vk::Format],
        layered: bool,
        samples: u32,
    ) -> VkResult<GuestPipeline> {
        let key = (
            ModuleKey(bg.spirv.clone()),
            formats.to_vec(),
            layered,
            samples,
        );
        if let Some(guest) = self.guest.get(&key) {
            return Ok(*guest);
        }
        let mut bindings = vec![
            vk::DescriptorSetLayoutBinding::default()
                .binding(vmlab_hv_agx::translate::UNIFORM_BINDING)
                .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                .descriptor_count(1)
                .stage_flags(vk::ShaderStageFlags::FRAGMENT),
        ];
        for (binding, _) in &bg.textures {
            bindings.push(
                vk::DescriptorSetLayoutBinding::default()
                    .binding(*binding)
                    .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            );
        }
        for s in &bg.samplers {
            bindings.push(
                vk::DescriptorSetLayoutBinding::default()
                    .binding(s.binding)
                    .descriptor_type(vk::DescriptorType::SAMPLER)
                    .descriptor_count(1)
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT),
            );
        }
        // #1958, G41: as for a draw, a module that reads a descriptor this
        // set does not hold is refused before the host compiles it.
        let declared: Vec<u32> = bindings.iter().map(|b| b.binding).collect();
        super::draw::check_layout(&bg.spirv, "background", 0, &declared)?;
        let limit = self.features.stage_samplers;
        super::draw::check_sampler_count("background", bg.samplers.len(), limit)?;
        let mut guest = GuestPipeline {
            module: vk::ShaderModule::null(),
            set_layout: vk::DescriptorSetLayout::null(),
            layout: vk::PipelineLayout::null(),
            pipeline: vk::Pipeline::null(),
        };
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        let made = unsafe {
            (|| -> VkResult<()> {
                guest.module = self
                    .device
                    .create_shader_module(
                        &vk::ShaderModuleCreateInfo::default().code(&self.host_module(&bg.spirv)?),
                        None,
                    )
                    .map_err(vkerr("vkCreateShaderModule of a translated program"))?;
                guest.set_layout = self
                    .device
                    .create_descriptor_set_layout(
                        &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                        None,
                    )
                    .map_err(vkerr("vkCreateDescriptorSetLayout"))?;
                let sets = [guest.set_layout];
                // GZ26b3: the address table of a program that clears a
                // spilled render target.
                let ranges = [vk::PushConstantRange::default()
                    .stage_flags(vk::ShaderStageFlags::FRAGMENT)
                    .offset(0)
                    .size(vmlab_hv_agx::translate::PUSH_BYTES)];
                let mut info = vk::PipelineLayoutCreateInfo::default().set_layouts(&sets);
                if bg.push {
                    info = info.push_constant_ranges(&ranges);
                }
                guest.layout = self
                    .device
                    .create_pipeline_layout(&info, None)
                    .map_err(vkerr("vkCreatePipelineLayout"))?;
                guest.pipeline = if layered {
                    self.graphics_of(
                        self.vert_layered,
                        guest.module,
                        guest.layout,
                        formats,
                        samples,
                    )?
                } else {
                    self.graphics(guest.module, guest.layout, formats, samples)?
                };
                Ok(())
            })()
        };
        match made {
            Ok(()) => {
                // GR8: a guest can make every job's program differ, so the
                // cache has a limit. At it the cache is dropped (GD7): no
                // command is pending, as each job waits for its fence.
                if self.guest.len() >= MAX_GUEST_PIPELINES {
                    for old in std::mem::take(&mut self.guest).into_values() {
                        // SAFETY: handles of this device that no pending
                        // command uses.
                        unsafe { self.destroy_guest(&old) };
                    }
                }
                self.guest.insert(key, guest);
                Ok(guest)
            }
            Err(why) => {
                // SAFETY: the handles are this device's, or null.
                unsafe { self.destroy_guest(&guest) };
                Err(why)
            }
        }
    }

    /// The descriptor set of a job's background program, from the job's
    /// pool, which the caller destroys after the job.
    unsafe fn descriptors(
        &self,
        guest: &GuestPipeline,
        uniforms: &Allocation,
        textures: &[(u32, Option<usize>, usize)],
        images: &[(vk::Image, vk::ImageView, vk::DeviceMemory)],
        samplers: &[(u32, vk::Sampler)],
        pool: vk::DescriptorPool,
    ) -> VkResult<vk::DescriptorSet> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let layouts = [guest.set_layout];
            let set = self
                .device
                .allocate_descriptor_sets(
                    &vk::DescriptorSetAllocateInfo::default()
                        .descriptor_pool(pool)
                        .set_layouts(&layouts),
                )
                .map_err(vkerr("vkAllocateDescriptorSets"))?[0];
            let buffer = [vk::DescriptorBufferInfo::default()
                .buffer(uniforms.buffer)
                .offset(0)
                .range(vk::WHOLE_SIZE)];
            let infos: Vec<[vk::DescriptorImageInfo; 1]> = textures
                .iter()
                .map(|(_, _, image)| {
                    [vk::DescriptorImageInfo::default()
                        .image_view(images[*image].1)
                        .image_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)]
                })
                .collect();
            let mut writes = vec![
                vk::WriteDescriptorSet::default()
                    .dst_set(set)
                    .dst_binding(vmlab_hv_agx::translate::UNIFORM_BINDING)
                    .descriptor_type(vk::DescriptorType::UNIFORM_BUFFER)
                    .buffer_info(&buffer),
            ];
            for ((binding, _, _), info) in textures.iter().zip(&infos) {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(*binding)
                        .descriptor_type(vk::DescriptorType::SAMPLED_IMAGE)
                        .image_info(info),
                );
            }
            let sampler_infos: Vec<[vk::DescriptorImageInfo; 1]> = samplers
                .iter()
                .map(|(_, s)| [vk::DescriptorImageInfo::default().sampler(*s)])
                .collect();
            for ((binding, _), info) in samplers.iter().zip(&sampler_infos) {
                writes.push(
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(*binding)
                        .descriptor_type(vk::DescriptorType::SAMPLER)
                        .image_info(info),
                );
            }
            self.device.update_descriptor_sets(&writes, &[]);
            Ok(set)
        }
    }

    /// The buffers of `plan`'s draws, each allocation added to `extra`, which
    /// the caller frees after the job.
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_buffers(
        &mut self,
        plan: &Plan,
        table: Option<(u64, u64)>,
        textures: &Textures,
        probe: bool,
        thread_steps: u64,
        extra: &mut Vec<Allocation>,
        refreshes: &[Vec<usize>],
        sampled: &mut Made,
        held: &mut Vec<DeviceImage<MadeImage>>,
        samplers: &mut Vec<vk::Sampler>,
    ) -> VkResult<DrawBuffers> {
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds; every write stays inside its mapping.
        unsafe {
            let mut out = DrawBuffers::default();
            let mut size = 0usize;
            for shader in &plan.shaders {
                out.uniform_offsets.push(size);
                size += shader.uniforms.len().next_multiple_of(UNIFORM_ALIGN);
                out.record_offsets.push(size);
                size += (4 * records_of(shader).len()).next_multiple_of(UNIFORM_ALIGN);
            }
            let uniforms = self.shader_buffer(size.max(16) as u64)?;
            for (shader, at) in plan.shaders.iter().zip(&out.uniform_offsets) {
                std::ptr::copy_nonoverlapping(
                    shader.uniforms.as_ptr(),
                    uniforms.map.add(*at),
                    shader.uniforms.len(),
                );
            }
            for (shader, at) in plan.shaders.iter().zip(&out.record_offsets) {
                let (words, _) = std::slice::from_raw_parts_mut(
                    uniforms.map.add(*at),
                    4 * records_of(shader).len(),
                )
                .as_chunks_mut::<4>();
                for (to, word) in words.iter_mut().zip(records_of(shader)) {
                    *to = word.to_le_bytes();
                }
            }
            out.uniforms = uniforms.buffer;
            extra.push(uniforms);
            let mut size = 0u64;
            for d in &plan.draws {
                out.index_offsets.push(size);
                if let Some(i) = &d.indices {
                    size += (i.bytes.len() as u64).next_multiple_of(4);
                }
            }
            if size != 0 {
                let indices = self.host_buffer(size)?;
                for (d, at) in plan.draws.iter().zip(&out.index_offsets) {
                    if let Some(i) = &d.indices {
                        std::ptr::copy_nonoverlapping(
                            i.bytes.as_ptr(),
                            indices.map.add(*at as usize),
                            i.bytes.len(),
                        );
                    }
                }
                out.indices = indices.buffer;
                extra.push(indices);
            }
            if plan.needs_table() {
                let (table, zero) =
                    table.ok_or("the draws read guest memory and the job has no address table")?;
                out.push[..8].copy_from_slice(&table.to_le_bytes());
                out.push[8..].copy_from_slice(&zero.to_le_bytes());
            }
            // GZ24: each draw's push constants, with the buffers of a draw
            // with a computed texture: a probe's set, or a real draw's
            // miss count and the sorted keys of its table.
            out.probe = probe;
            // #1889: the status word of the draws that count their steps,
            // and N3 of GZ33o that of the draws of points that check
            // their point size.
            let steps = plan.draws.iter().any(|d| plan.counts_steps(d));
            let points = plan.draws.iter().any(|d| plan.checks_points(d));
            // G2031: and that of the draws that check a texture number.
            let numbers = plan.draws.iter().any(|d| plan.checks_textures(d));
            // G2210: and that of the draws that check a called function.
            let calls = plan.draws.iter().any(|d| plan.checks_calls(d));
            let status = if steps || points || numbers || calls {
                let bytes = STATUS_BYTES;
                let word = self.shader_buffer(bytes)?;
                std::ptr::write_bytes(word.map, 0, bytes as usize);
                // #1908: the limit of the render's count of steps, which
                // every thread of the draws adds to, so that overdraw is
                // bounded too.
                let limit = super::cdm::render_chunk_limit(self.render_steps);
                std::ptr::copy_nonoverlapping(
                    limit.to_le_bytes().as_ptr(),
                    word.map
                        .add(vmlab_hv_agx::translate::DRAW_STATUS_LIMIT as usize),
                    4,
                );
                // N3 of GZ33o: the host's largest point, which a vertex
                // thread compares its point size with.
                std::ptr::copy_nonoverlapping(
                    self.features.point_size_max.to_le_bytes().as_ptr(),
                    word.map
                        .add(vmlab_hv_agx::translate::DRAW_STATUS_POINT_LIMIT as usize),
                    4,
                );
                out.steps_status = steps.then_some(word.map);
                out.parts_status = steps.then_some((word.buffer, word.address));
                out.point_status = points.then_some(word.map);
                out.texture_status = numbers.then_some(word.map);
                out.call_status = calls.then_some(word.map);
                let address = word.address;
                extra.push(word);
                address
            } else {
                0
            };
            // G3080 (card #3729): the sets of all draws in one buffer, and the
            // keys of their tables in one. A buffer or two for each of 289 draws
            // were more than what waits for a job, so nearly each was made anew.
            let computed = plan.draws.iter().filter(|d| plan.computed(d)).count() as u64;
            let own = probe && self.features.own_memory;
            let mut sets = None;
            if computed != 0 {
                let bytes = computed * PROBE_STRIDE;
                let buffer = match own {
                    true => self.shader_buffer(bytes)?,
                    false => self.host_buffer(bytes)?,
                };
                let (address, mut map) = (buffer.address, buffer.map);
                let set = buffer.buffer;
                extra.push(buffer);
                std::ptr::write_bytes(map, 0, bytes as usize);
                if own {
                    let read = self.read_back_buffer(bytes)?;
                    map = read.map;
                    out.sets = Some((set, read.buffer, bytes));
                    extra.push(read);
                }
                sets = Some((address, map));
            }
            // G2470 (card #3638): the ranges of a bicubic sample stand before
            // the keys, the first next to them, with one for each entry of the
            // padding.
            let mut words: Vec<u64> = Vec::new();
            let mut lookups = Vec::new();
            for d in plan.draws.iter().filter(|d| !probe && plan.computed(d)) {
                if d.keys.is_empty() {
                    return Err(
                        "a draw with a computed texture and no table: its probe did not run".into(),
                    );
                }
                let ranges = [d.fs, d.vs].map(|s| &plan.shaders[s].cubic_words);
                let ranges = ranges.into_iter().find(|r| !r.is_empty());
                let ranges = ranges.map_or(&[][..], |r| r);
                let (table, first) = translate::cubic::table_words(ranges, &d.keys);
                lookups.push(8 * words.len() as u64 + first);
                words.extend(table);
            }
            let mut tables = 0;
            if !words.is_empty() {
                let keys = self.shader_buffer(8 * words.len() as u64)?;
                let bytes: Vec<u8> = words.iter().flat_map(|k| k.to_le_bytes()).collect();
                std::ptr::copy_nonoverlapping(bytes.as_ptr(), keys.map, bytes.len());
                tables = keys.address;
                extra.push(keys);
            }
            let mut lookups = lookups.into_iter();
            let mut set_at = 0;
            for d in &plan.draws {
                let mut push = [0u8; GENERAL_PUSH_BYTES as usize];
                push[..16].copy_from_slice(&out.push);
                let fs = &plan.shaders[d.fs];
                if let Some(planes) = fs.planes.as_ref().filter(|_| fs.general.is_some()) {
                    let of = |n: usize| planes.of.get(n).map_or(forms::INPUTS, |p| 4 * p.0 + p.1);
                    for (n, to) in push[PUSH_PLANES as usize..forms::PUSH_VERTICES as usize]
                        .iter_mut()
                        .enumerate()
                    {
                        *to = of(n) as u8;
                    }
                }
                let view = plan.planes_viewport(d);
                let (words, _) = push[PUSH_VIEWPORT as usize..].as_chunks_mut::<4>();
                for (to, v) in words.iter_mut().zip(view) {
                    *to = v.to_le_bytes();
                }
                if plan.counts_steps(d) {
                    push[PUSH_DRAW_BUDGET as usize..PUSH_DRAW_BUDGET as usize + 8]
                        .copy_from_slice(&thread_steps.to_le_bytes());
                }
                if plan.counts_steps(d)
                    || plan.checks_points(d)
                    || plan.checks_textures(d)
                    || plan.checks_calls(d)
                {
                    push[PUSH_DRAW_STATUS as usize..PUSH_DRAW_STATUS as usize + 8]
                        .copy_from_slice(&status.to_le_bytes());
                }
                let mut mapped = None;
                if let Some((address, map)) = sets.filter(|_| plan.computed(d)) {
                    // G2395: the real draw's has the set too, for its misses.
                    push[PUSH_PROBE as usize..PUSH_PROBE as usize + 8]
                        .copy_from_slice(&(address + set_at).to_le_bytes());
                    mapped = Some((map.add(set_at as usize), PROBE_BYTES as usize));
                    set_at += PROBE_STRIDE;
                    if let Some(at) = lookups.next() {
                        push[PUSH_LOOKUP as usize..PUSH_LOOKUP as usize + 8]
                            .copy_from_slice(&(tables + at).to_le_bytes());
                    }
                }
                out.draw_push.push(push);
                out.probes.push(mapped);
            }
            // GZ10d: each texture's image, the bytes that it takes in one
            // buffer, and the samplers of each shader. Card #3169: an image
            // of an earlier job takes the rows that changed since. One that is
            // converted again inside the job (G448) or that a pass fills
            // (GZ26b2d) is not kept.
            self.costs.end_of(Part::Buffers);
            let mut views = Vec::with_capacity(textures.uploads.len());
            let mut fills = Vec::with_capacity(textures.uploads.len());
            let mut size = 0u64;
            for (n, u) in textures.uploads.iter().enumerate() {
                let state = u
                    .state
                    .as_ref()
                    .filter(|_| u.image.samples == 1 && !refreshes.iter().any(|r| r.contains(&n)))
                    .and_then(|(key, found)| Some((*key, found, found.version?)));
                let bytes = u.host.len() as u64;
                let mut rows = None;
                let made = match state {
                    None => {
                        let made = self.new_texture(&u.image)?;
                        sampled.push(made);
                        made
                    }
                    Some((key, found, version)) => {
                        let had = self.kept_textures.take(&key, &u.image);
                        let made = match had {
                            Some(had) => {
                                rows = found.rows_since(had.version);
                                had.made
                            }
                            None => self.new_texture(&u.image)?,
                        };
                        held.push(DeviceImage {
                            key,
                            image: u.image,
                            version,
                            bytes,
                            made,
                        });
                        made
                    }
                };
                views.push(made.1);
                let row = u.host.len() / u.image.extent.1.max(1) as usize;
                let mut parts: Vec<(Range<usize>, u64)> = Vec::new();
                let mut place = |part: Range<usize>| {
                    let at = size;
                    size += (part.len() as u64).next_multiple_of(16);
                    parts.push((part, at));
                };
                match &rows {
                    None => place(0..u.host.len()),
                    Some(rows) => rows
                        .iter()
                        .for_each(|r| place(r.start as usize * row..r.end as usize * row)),
                }
                let counts = &mut self.kept_textures.counts;
                counts.uploaded += parts.iter().map(|(p, _)| p.len() as u64).sum::<u64>();
                match &rows {
                    None => counts.whole += 1,
                    Some(rows) if rows.is_empty() => counts.same += 1,
                    Some(_) => counts.rows += 1,
                }
                fills.push((made, rows, parts));
            }
            if size != 0 {
                // The device copies the parts alone, and each is written here.
                let staging = self.overwritten_buffer(size, Reads::Device)?;
                for (u, (_, _, parts)) in textures.uploads.iter().zip(&fills) {
                    for (part, at) in parts {
                        std::ptr::copy_nonoverlapping(
                            u.host[part.clone()].as_ptr(),
                            staging.map.add(*at as usize),
                            part.len(),
                        );
                    }
                    // G448 writes only into the bytes of a texture taken whole.
                    out.texture_maps.push(match parts.first() {
                        Some((_, at)) => staging.map.add(*at as usize),
                        None => std::ptr::null_mut(),
                    });
                }
                out.texture_staging = staging.buffer;
                extra.push(staging);
            }
            for (u, (made, rows, parts)) in textures.uploads.iter().zip(&fills) {
                let ms = if u.image.samples > 1 {
                    Some(self.ms_texture(&u.image, made.0, u.host.len(), sampled)?)
                } else {
                    None
                };
                let copy = |at: u64, level, layers, y, (width, height, depth)| {
                    vk::BufferImageCopy::default()
                        .buffer_offset(at)
                        .image_subresource(vk::ImageSubresourceLayers {
                            aspect_mask: u.image.aspect(),
                            mip_level: level,
                            base_array_layer: 0,
                            layer_count: layers,
                        })
                        .image_offset(vk::Offset3D { x: 0, y, z: 0 })
                        .image_extent(vk::Extent3D {
                            width,
                            height,
                            depth,
                        })
                };
                out.textures.push(SampledImage {
                    ms,
                    image: made.0,
                    aspect: u.image.aspect(),
                    levels: u.image.levels,
                    layers: u.image.layers,
                    keeps: rows.is_some(),
                    copies: match rows {
                        None => u
                            .copies
                            .iter()
                            .map(|c| copy(parts[0].1 + c.offset, c.level, c.layers, 0, c.extent))
                            .collect(),
                        Some(rows) => rows
                            .iter()
                            .zip(parts)
                            .map(|(r, (_, at))| {
                                let extent = (u.image.extent.0, r.len() as u32, 1);
                                copy(*at, 0, 1, r.start as i32, extent)
                            })
                            .collect(),
                    },
                });
            }
            for table in &textures.of_table {
                out.shader_tables
                    .push(table.iter().map(|u| views[*u]).collect());
            }
            for (shader, uses) in plan.shaders.iter().zip(&textures.of_shader) {
                out.shader_views
                    .push(uses.iter().map(|u| views[*u]).collect());
                let mut mine = Vec::with_capacity(shader.samplers.len());
                for s in &shader.samplers {
                    let made = self.sampler(&s.sampler)?;
                    samplers.push(made);
                    mine.push(made);
                }
                out.shader_samplers.push(mine);
                // GZ23: the heap, one host sampler for each distinct entry
                // (GD19), shared by the entries that hold it.
                let mut heap = Vec::with_capacity(shader.heap.len());
                let mut distinct: Vec<(&sampling::HostSampler, vk::Sampler)> = Vec::new();
                for h in &shader.heap {
                    let made = match distinct.iter().find(|(d, _)| *d == h) {
                        Some((_, s)) => *s,
                        None => {
                            let s = self.sampler(h)?;
                            samplers.push(s);
                            distinct.push((h, s));
                            s
                        }
                    };
                    heap.push(made);
                }
                out.shader_heaps.push(heap);
                // GZ28v: the samplers of its table of computed samplers.
                let mut table = Vec::with_capacity(shader.table_samplers.len());
                for h in &shader.table_samplers {
                    let made = self.sampler(h)?;
                    samplers.push(made);
                    table.push(made);
                }
                out.shader_table_samplers.push(table);
            }
            Ok(out)
        }
    }

    /// How the host draws the lines of draw `d` of `plan` ([`host_lines`],
    /// GZ34a): whole, in parts, or refused.
    fn draw_lines(&self, plan: &Plan, d: &draw::Draw) -> Result<Option<LineParts>, String> {
        let vs = &plan.shaders[d.vs];
        let sizes: Vec<(f32, f32)> = d.viewports.iter().map(|v| (v.width, v.height)).collect();
        host_lines(
            &self.name,
            d.draws_lines().then(|| HostLines {
                width: d.raster.line_width,
                bresenham: d.raster.bresenham,
                viewports: &sizes,
                layer: vs.layer.then_some(vs.layer_varying.is_some()),
                components: 4
                    + vs.varyings.len() as u32
                    + vs.clip_distances
                    + u32::from(vs.layer_varying.is_some()),
            }),
            self.features.wide_lines,
            self.features.geometry_components,
            self.features.multi_viewport,
        )
    }

    /// Start the builds of the pipelines in `fresh` that have a shader of
    /// `most` words or more, each on a thread, where none builds it yet. What
    /// the job is to wait for, or `None` when it needs none of them now.
    fn build_beside(
        &mut self,
        fresh: &[Build],
        most: usize,
        formats: &[vk::Format],
        zs: (vk::Format, vk::Format),
        samples: u32,
    ) -> Option<Built> {
        let mut waits = None;
        for b in fresh {
            // The general shader is there already.
            let words = |s: &Shader| s.general.as_ref().map_or(s.spirv.len(), |_| 0);
            let words = words(b.vs).max(words(b.fs));
            let mut built = self.builds.of(&b.key);
            if built.is_none() {
                if words < most || self.builds.was_refused(&b.key) {
                    continue;
                }
                let maker = self.maker();
                let (key, vs, fs) = (b.key.clone(), b.vs.clone(), b.fs.clone());
                let (topology, ahead, formats) = (b.topology, b.ahead, formats.to_vec());
                let slots = b.slots.clone();
                let listing = self.draw_listing(b, &formats, zs, samples);
                let waited = self.waited();
                let make = move || {
                    let _waited = waited;
                    let build = Build {
                        key,
                        vs: &vs,
                        fs: &fs,
                        slots,
                        topology,
                        ahead,
                    };
                    // SAFETY: the device outlives the thread: its drop waits
                    // for the builds first.
                    let made = unsafe { maker.build_draw(&build, &formats, zs, samples) };
                    if let (Ok(_), Some(listing)) = (&made, listing) {
                        listing.built();
                    }
                    made
                };
                let threads = kernels::BUILD_THREADS;
                built = self
                    .builds
                    .start(&b.key, threads, kernels::BUILD_STACK, make);
                match &built {
                    Some(_) => log::info!(
                        "apple/agx: G2670: the host builds a pipeline beside the jobs: {words} words{}",
                        if ahead { ", ahead of the draw" } else { "" }
                    ),
                    // No room: when another one is there, the job looks again.
                    None => built = self.builds.first(),
                }
            }
            if !b.ahead && waits.is_none() {
                waits = built;
            }
        }
        waits
    }

    /// Keep the pipelines that were built beside the jobs; with `all` wait for
    /// each of them.
    ///
    /// # Safety
    ///
    /// No command is pending.
    unsafe fn take_built(&mut self, all: bool) {
        for (key, made, took) in self.builds.take(all) {
            log::info!(
                "apple/agx: G2670: a pipeline was built beside the jobs in {} ms: {} words of the fragment shader",
                took.as_millis(),
                key.1.0.len()
            );
            if let Some(old) = self.draws.insert(key, made) {
                // SAFETY: the function's contract.
                unsafe { self.maker().destroy_draw(&old) };
            }
        }
    }

    /// The pipeline of each of `plan`'s draws, for attachments of
    /// `formats`, from the cache or made (GP-b step 4). Those that are missing
    /// are made side by side, with those of `ahead`, a plan of real draws that
    /// may come after this one: the host takes seconds for a long shader, and
    /// the guest waits for the job (G1613, card #3598).
    unsafe fn draw_pipelines(
        &mut self,
        plan: &Plan,
        ahead: Option<&Plan>,
        formats: &[vk::Format],
        zs: (vk::Format, vk::Format),
        probe: bool,
        samples: u32,
    ) -> VkResult<Vec<DrawPipeline>> {
        // SAFETY: the function's contract.
        unsafe { self.take_built(false) };
        let key = |plan: &Plan, d: &draw::Draw, probe: bool| -> DrawKey {
            (
                ModuleKey(plan.shaders[d.vs].spirv.clone()),
                ModuleKey(plan.shaders[d.fs].spirv.clone()),
                formats.to_vec(),
                zs,
                d.topology,
                d.indices.as_ref().is_some_and(|i| i.restart),
                plan.push_bytes(d),
                d.provoking_last,
                probe,
                samples,
                HostRaster {
                    lines: self.draw_lines(plan, d).ok().flatten(),
                    ..HostRaster::of(&d.raster)
                },
                general_draw(&plan.shaders[d.fs]),
            )
        };
        let keys: Vec<DrawKey> = plan.draws.iter().map(|d| key(plan, d, probe)).collect();
        let mut seen = std::collections::HashSet::new();
        let mut fresh: Vec<Build> = Vec::new();
        let ours = keys.iter().cloned().zip(&plan.draws);
        let ours = ours.map(|(k, d)| (k, plan, d));
        let next = ahead
            .into_iter()
            .flat_map(|a| a.draws.iter().map(move |d| (a, d)));
        let next = next.map(|(a, d)| (key(a, d, false), a, d));
        for (n, (key, plan, draw)) in ours.chain(next).enumerate() {
            if !self.draws.contains_key(&key) && seen.insert(key.clone()) {
                fresh.push(Build {
                    key,
                    vs: &plan.shaders[draw.vs],
                    fs: &plan.shaders[draw.fs],
                    slots: [draw.fs, draw.vs].map(|n| plan.shaders[n].slots()),
                    topology: draw.topology,
                    ahead: n >= keys.len(),
                });
            }
        }
        if let Some(most) = self.beside {
            if let Some(built) = self.build_beside(&fresh, most, formats, zs, samples) {
                self.waits = Some(built);
                return Err(BUILDS.into());
            }
            fresh.retain(|b| self.builds.of(&b.key).is_none());
        }
        let needed = fresh.iter().filter(|b| !b.ahead).count();
        if needed > MAX_DRAW_PIPELINES {
            return Err(format!(
                "a job of {needed} distinct draw pipelines, past the {MAX_DRAW_PIPELINES} the renderer keeps",
            ));
        }
        fresh.truncate(MAX_DRAW_PIPELINES);
        if self.draws.len() + fresh.len() > MAX_DRAW_PIPELINES {
            // GR8: drop the cache (GD7); no command is pending, as each job
            // waits for its fence. What this job takes of it is made again.
            for old in std::mem::take(&mut self.draws).into_values() {
                // SAFETY: handles of this device that no pending command
                // uses.
                unsafe { self.maker().destroy_draw(&old) };
            }
        }
        let words = |b: &Build| b.fs.spirv.len();
        if let Some(most) = fresh.iter().map(words).max().filter(|w| *w > LONG_SHADER) {
            log::info!(
                "apple/agx: the host builds the pipelines of {} draws: {most} words of the longest fragment shader",
                fresh.len(),
            );
        }
        // SAFETY: the function's contract.
        let made = unsafe {
            let _waited = (!fresh.is_empty()).then(|| self.waited());
            self.maker().build_draws(&fresh, formats, zs, samples)
        };
        let mut refused = None;
        for (build, (made, took)) in fresh.into_iter().zip(made) {
            if took > kernels::SLOW_BUILD {
                log::info!(
                    "apple/agx: the host built the pipeline of a draw{} in {} ms: {} words of the fragment shader{}",
                    if build.key.8 { "'s probe" } else { "" },
                    took.as_millis(),
                    build.fs.spirv.len(),
                    if build.ahead {
                        ", ahead of the draw"
                    } else {
                        ""
                    },
                );
            }
            match made {
                Ok(p) => {
                    if let Some(listing) = self.draw_listing(&build, formats, zs, samples) {
                        listing.built();
                    }
                    self.draws.insert(build.key, p);
                }
                // The draw builds it again, and gives the refusal.
                Err(why) if build.ahead => {
                    log::debug!("apple/agx: a draw's pipeline is not built ahead: {why}");
                }
                Err(why) => refused = refused.or(Some(why)),
            }
        }
        if let Some(why) = refused {
            return Err(why);
        }
        let mut out = Vec::with_capacity(keys.len());
        for (k, d) in keys.into_iter().zip(&plan.draws) {
            if let Some(p) = self.draws.get(&k) {
                out.push(p.clone());
                continue;
            }
            // The cache was dropped with it above.
            let build = Build {
                key: k,
                vs: &plan.shaders[d.vs],
                fs: &plan.shaders[d.fs],
                slots: [d.fs, d.vs].map(|n| plan.shaders[n].slots()),
                topology: d.topology,
                ahead: false,
            };
            // SAFETY: the function's contract.
            let p = unsafe { self.maker().build_draw(&build, formats, zs, samples)? };
            self.draws.insert(build.key, p.clone());
            out.push(p);
        }
        Ok(out)
    }
}

impl Maker {
    /// The pipeline of `build`.
    unsafe fn build_draw(
        &self,
        build: &Build,
        formats: &[vk::Format],
        zs: (vk::Format, vk::Format),
        samples: u32,
    ) -> VkResult<DrawPipeline> {
        let k = &build.key;
        // SAFETY: the function's contract.
        unsafe {
            self.draw_pipeline(
                build.vs,
                build.fs,
                &build.slots,
                formats,
                zs,
                build.topology,
                k.5,
                k.6,
                k.7,
                !k.8,
                samples,
                k.10,
            )
        }
    }

    /// The descriptors of the set of `shader` in `stage`, with its `slots`.
    fn set_bindings(
        &self,
        shader: &Shader,
        slots: &Slots,
        stage: vk::ShaderStageFlags,
    ) -> Vec<vk::DescriptorSetLayoutBinding<'static>> {
        let binding = |n: u32, ty: vk::DescriptorType| {
            vk::DescriptorSetLayoutBinding::default()
                .binding(n)
                .descriptor_type(ty)
                .descriptor_count(1)
                .stage_flags(stage)
        };
        let mut bindings = vec![binding(
            vmlab_hv_agx::translate::UNIFORM_BINDING,
            vk::DescriptorType::UNIFORM_BUFFER,
        )];
        bindings.extend(
            slots
                .textures
                .iter()
                .map(|t| binding(*t, vk::DescriptorType::SAMPLED_IMAGE)),
        );
        bindings.extend(
            slots
                .samplers
                .iter()
                .map(|t| binding(*t, vk::DescriptorType::SAMPLER)),
        );
        if slots.heap != 0 {
            bindings.push(
                binding(
                    vmlab_hv_agx::translate::HEAP_BINDING,
                    vk::DescriptorType::SAMPLER,
                )
                .descriptor_count(slots.heap),
            );
        }
        // GZ24: the table of computed textures, one array.
        if slots.table_images != 0 {
            bindings.push(
                binding(
                    vmlab_hv_agx::translate::TABLE_BINDING,
                    vk::DescriptorType::SAMPLED_IMAGE,
                )
                .descriptor_count(slots.table_images),
            );
        }
        // GZ28v: and of computed samplers.
        if slots.table_samplers != 0 {
            bindings.push(
                binding(
                    vmlab_hv_agx::translate::SAMPLER_TABLE_BINDING,
                    vk::DescriptorType::SAMPLER,
                )
                .descriptor_count(slots.table_samplers),
            );
        }
        if stage == vk::ShaderStageFlags::FRAGMENT {
            bindings.extend(shader.attachments.iter().map(|rt| {
                binding(
                    vmlab_hv_agx::translate::INPUT_ATTACHMENT_BINDING + rt,
                    vk::DescriptorType::INPUT_ATTACHMENT,
                )
            }));
            // G86: the copies it reads at places of the tile.
            bindings.extend(shader.tile_copies.iter().map(|rt| {
                binding(
                    vmlab_hv_agx::translate::TILE_COPY_BINDING + rt,
                    vk::DescriptorType::SAMPLED_IMAGE,
                )
            }));
            // GZ33c: the depth and stencil it tests against.
            for (on, at) in [
                (
                    shader.depth_input,
                    vmlab_hv_agx::translate::DEPTH_INPUT_BINDING,
                ),
                (
                    shader.stencil_input,
                    vmlab_hv_agx::translate::STENCIL_INPUT_BINDING,
                ),
            ] {
                if on {
                    bindings.push(binding(at, vk::DescriptorType::INPUT_ATTACHMENT));
                }
            }
        }
        if shader.general.is_some() {
            bindings.push(binding(
                forms::RECORDS_BINDING,
                vk::DescriptorType::STORAGE_BUFFER,
            ));
        }
        bindings
    }

    /// The pipelines of `builds` in their order, each with the time it took: on
    /// threads of their own when two or more have a long shader
    /// ([`LONG_SHADER`]), which each take one thread of the host for seconds.
    unsafe fn build_draws(
        &self,
        builds: &[Build],
        formats: &[vk::Format],
        zs: (vk::Format, vk::Format),
        samples: u32,
    ) -> Vec<(VkResult<DrawPipeline>, std::time::Duration)> {
        let one = |b: &Build| {
            let started = std::time::Instant::now();
            // SAFETY: the function's contract.
            let made = unsafe { self.build_draw(b, formats, zs, samples) };
            (made, started.elapsed())
        };
        let long = |b: &&Build| b.vs.spirv.len().max(b.fs.spirv.len()) >= self.beside_from;
        if builds.iter().filter(long).count() < 2 {
            return builds.iter().map(one).collect();
        }
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        let threads = builds.len().min(kernels::BUILD_THREADS).min(cpus);
        let next = std::sync::atomic::AtomicUsize::new(0);
        let work = || {
            let mut built = Vec::new();
            loop {
                let n = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                match builds.get(n) {
                    Some(b) => built.push((n, one(b))),
                    None => return built,
                }
            }
        };
        let mut out: Vec<_> = builds.iter().map(|_| None).collect();
        let built: Vec<_> = std::thread::scope(|s| {
            let threads: Vec<_> = (0..threads)
                .filter_map(|_| {
                    let named = std::thread::Builder::new().name("agx-build".into());
                    named
                        .stack_size(kernels::BUILD_STACK)
                        .spawn_scoped(s, work)
                        .ok()
                })
                .collect();
            let ended = threads.into_iter().map(|t| t.join().unwrap_or_default());
            ended.flatten().collect()
        });
        for (n, made) in built {
            out[n] = Some(made);
        }
        // One that no thread took is made here.
        let out = out.into_iter().zip(builds);
        out.map(|(made, b)| made.unwrap_or_else(|| one(b)))
            .collect()
    }

    /// A draw pipeline of the vertex shader `vs` and the fragment shader
    /// `fs`: each set its shader's uniform buffer, sampled images and
    /// samplers, and the fragment shader's input attachments, the render
    /// targets it reads (GZ9b).
    #[allow(clippy::too_many_arguments)]
    unsafe fn draw_pipeline(
        &self,
        vs: &Shader,
        fs: &Shader,
        slots: &[Slots; 2],
        formats: &[vk::Format],
        zs: (vk::Format, vk::Format),
        topology: Topology,
        restart: bool,
        push: u32,
        provoking_last: bool,
        colour_writes: bool,
        samples: u32,
        rasterize: HostRaster,
    ) -> VkResult<DrawPipeline> {
        let mut p = DrawPipeline {
            vs: vk::ShaderModule::null(),
            fs: vk::ShaderModule::null(),
            gs: vk::ShaderModule::null(),
            lines: rasterize.lines,
            push_stages: match fs.planes {
                Some(_) => PUSH_STAGES | vk::ShaderStageFlags::GEOMETRY,
                None => PUSH_STAGES,
            },
            sets: [vk::DescriptorSetLayout::null(); 2],
            layout: vk::PipelineLayout::null(),
            rest: vk::Pipeline::null(),
            part: None,
            stages: Vec::new(),
            pipeline: vk::Pipeline::null(),
            capture: vk::Pipeline::null(),
            kept: vk::Pipeline::null(),
        };
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        let made = unsafe {
            (|| -> VkResult<()> {
                let Features {
                    fused_fma,
                    float_preserve,
                    ..
                } = self.features;
                let module = |code: &[u32]| {
                    self.device
                        .create_shader_module(
                            &vk::ShaderModuleCreateInfo::default().code(&host_module(
                                code,
                                fused_fma,
                                float_preserve,
                            )?),
                            None,
                        )
                        .map_err(vkerr("vkCreateShaderModule of a translated shader"))
                };
                // Card #3851: the general vertex shader is there as a part.
                let ready = vs.general.is_some();
                if !ready {
                    p.vs = module(&vs.spirv)?;
                }
                // GZ25d: a draw with no fragment shader is the vertex
                // stage alone.
                if !fs.is_none() {
                    p.fs = module(&fs.spirv)?;
                }
                if ready && fs.general.is_none() {
                    return Err(
                        "the general vertex shader with a translated fragment shader".into(),
                    );
                }
                for (n, ((set, stage), (shader, slots))) in p
                    .sets
                    .iter_mut()
                    .zip([vk::ShaderStageFlags::FRAGMENT, vk::ShaderStageFlags::VERTEX])
                    .zip([fs, vs].into_iter().zip(slots))
                    .enumerate()
                {
                    let bindings = self.set_bindings(shader, slots, stage);
                    // #1958: a module that reads a descriptor this set does
                    // not hold is refused before the host compiles it.
                    let layout: Vec<u32> = bindings.iter().map(|b| b.binding).collect();
                    let what = if n == 0 { "fragment" } else { "vertex" };
                    super::draw::check_layout(&shader.spirv, what, n as u32, &layout)?;
                    let limit = self.features.stage_samplers;
                    super::draw::check_sampler_count(what, slots.samplers.len(), limit)?;
                    *set = self
                        .device
                        .create_descriptor_set_layout(
                            &vk::DescriptorSetLayoutCreateInfo::default().bindings(&bindings),
                            None,
                        )
                        .map_err(vkerr("vkCreateDescriptorSetLayout"))?;
                }
                let alone = self.features.pipeline_parts
                    && !fs.is_none()
                    && (fs.general.is_some() || fs.spirv.len() >= self.part_from);
                let layout = |sets: &[vk::DescriptorSetLayout]| {
                    let ranges = [vk::PushConstantRange::default()
                        .stage_flags(p.push_stages)
                        .size(push)];
                    let mut info = vk::PipelineLayoutCreateInfo::default().set_layouts(sets);
                    if push != 0 {
                        info = info.push_constant_ranges(&ranges);
                    }
                    if alone {
                        info = info.flags(vk::PipelineLayoutCreateFlags::INDEPENDENT_SETS_EXT);
                    }
                    self.device
                        .create_pipeline_layout(&info, None)
                        .map_err(vkerr("vkCreatePipelineLayout"))
                };
                p.layout = layout(&p.sets)?;
                // G2711: the fragment shader, compiled one time for all draws.
                p.part = if alone {
                    let key = (
                        ModuleKey(fs.spirv.clone()),
                        push,
                        p.push_stages,
                        samples,
                        None,
                    );
                    // The set of the vertex shader is not the part's.
                    let sets = [p.sets[0], vk::DescriptorSetLayout::null()];
                    let make = || self.fragment_part(p.fs, layout(&sets)?, samples);
                    Some(self.parts.of(key, make, |old| self.destroy_part(&old))?)
                } else {
                    None
                };
                let rectangles = topology == Topology::Rectangles;
                let lines = matches!(topology, Topology::Lines | Topology::LineStrip);
                if rasterize.lines.is_some() && fs.general.is_some() {
                    return Err("lines in parts with the general shader".into());
                }
                let given = topology;
                let topology = match topology {
                    Topology::Points => vk::PrimitiveTopology::POINT_LIST,
                    Topology::Lines => vk::PrimitiveTopology::LINE_LIST,
                    Topology::LineStrip => vk::PrimitiveTopology::LINE_STRIP,
                    Topology::Triangles | Topology::Rectangles => {
                        vk::PrimitiveTopology::TRIANGLE_LIST
                    }
                    Topology::TriangleStrip => vk::PrimitiveTopology::TRIANGLE_STRIP,
                    Topology::TriangleFan => vk::PrimitiveTopology::TRIANGLE_FAN,
                };
                // GZ34a: wide Bresenham lines in parts.
                let words = if ready {
                    None
                } else if let Some(parts) = rasterize.lines {
                    Some(vmlab_hv_agx::translate::wide_lines(
                        &LineStage {
                            varyings: &vs.varyings,
                            clip_distances: vs.clip_distances,
                            primitive_id: fs.primitive_id,
                            layer: vs.layer_varying,
                        },
                        &parts,
                    ))
                } else if lines && fs.general.is_some() {
                    // Card #3864: what its module takes beside the varyings.
                    Some(vmlab_hv_agx::translate::general_lines(&vs.varyings))
                } else if let Some(planes) = fs.planes.as_ref().filter(|_| !rectangles) {
                    // G1180: the planes of the varyings.
                    Some(vmlab_hv_agx::translate::flat_triangles(&PlaneStage {
                        varyings: &vs.varyings,
                        planes,
                        clip_distances: vs.clip_distances,
                        primitive_id: fs.primitive_id,
                        layer: vs.layer_varying,
                        every_place: fs.general.is_some(),
                        by_draw: fs.general.is_some(),
                        wide: self.features.float64,
                    }))
                } else {
                    // G61: the fourth corner of each rectangle.
                    rectangles.then(|| {
                        vmlab_hv_agx::translate::rectangles(&RectStage {
                            varyings: &vs.varyings,
                            flat: &fs.flat,
                            provoking_last,
                            primitive_id: fs.primitive_id,
                            layer: vs.layer_varying,
                            every_place: fs.general.is_some(),
                        })
                    })
                };
                if let Some(words) = words {
                    p.gs = self
                        .device
                        .create_shader_module(
                            &vk::ShaderModuleCreateInfo::default().code(&words),
                            None,
                        )
                        .map_err(vkerr("vkCreateShaderModule of a draw's geometry shader"))?;
                }
                let part = p.part.as_ref().and_then(Held::get);
                let mut stages = None;
                if ready {
                    let of = match given {
                        Topology::Rectangles => Stages::Rectangles,
                        Topology::Lines | Topology::LineStrip => Stages::Lines,
                        _ => Stages::Triangles,
                    };
                    let made = self.general_stages(of, rasterize)?;
                    stages = made.get().map(|s| s.pipeline);
                    p.stages.push(made);
                }
                let started = std::time::Instant::now();
                let made = self.pipeline_of(
                    p.vs,
                    p.gs,
                    p.fs,
                    p.layout,
                    formats,
                    topology,
                    restart,
                    true,
                    Some(zs),
                    provoking_last,
                    colour_writes && !fs.is_none(),
                    &fs.writes,
                    samples,
                    rasterize,
                    match (part, stages) {
                        (None, _) => Share::Whole,
                        (Some(_), None) => Share::Rest,
                        (Some(_), Some(_)) => Share::Ends,
                    },
                )?;
                if part.is_some() && !ready {
                    slow_vertex("a pipeline without its fragment shader", vs, started);
                }
                if let Some(part) = part {
                    p.rest = made;
                    let parts: Vec<_> = [part.pipeline, made].into_iter().chain(stages).collect();
                    p.pipeline = self.link(p.layout, &parts)?;
                } else {
                    p.pipeline = made;
                }
                let in_groups = colour_writes && super::apart::reads_own_pixel(fs);
                let known = self.features.capture
                    && !restart
                    && super::apart::has_places(vs, given)
                    && rasterize.polygon == vk::PolygonMode::FILL
                    && !rasterize.discard;
                if let Some(part) = part.filter(|_| ready && known && in_groups) {
                    let made = self.general_stages(
                        match rectangles {
                            true => Stages::KeptRectangles,
                            false => Stages::KeptTriangles,
                        },
                        rasterize,
                    )?;
                    let parts: Vec<_> = ([part.pipeline, p.rest].into_iter())
                        .chain(made.get().map(|s| s.pipeline))
                        .collect();
                    p.stages.push(made);
                    p.kept = self.link(p.layout, &parts)?;
                }
                // A draw that has a probe is measured in it.
                let measured = !colour_writes || in_groups && !fs.computed_push;
                if known && measured {
                    let started = std::time::Instant::now();
                    let made = if ready {
                        self.general_stages(Stages::Capture, HostRaster::FILL)
                            .and_then(|made| {
                                let part = made.get().map(|s| s.pipeline);
                                p.stages.push(made);
                                self.link(p.layout, part.as_slice())
                            })
                    } else if let Some(words) = vmlab_hv_agx::spirv::capturing_position(&vs.spirv) {
                        self.capture_pipeline(module(&words)?, p.layout)
                    } else {
                        Ok(vk::Pipeline::null())
                    };
                    // Without it the draw keeps a barrier before each triangle.
                    p.capture = made
                        .inspect_err(|why| {
                            log::debug!("apple/agx: G2654: positions are not captured: {why}")
                        })
                        .unwrap_or_default();
                    slow_vertex("the capture of positions", vs, started);
                }
                Ok(())
            })()
        };
        match made {
            Ok(()) => Ok(p),
            Err(why) => {
                // SAFETY: the handles are this device's, or null.
                unsafe { self.destroy_draw(&p) };
                Err(why)
            }
        }
    }
}

impl Gpu {
    /// Record draw `n` of a job into `cb`, inside the render pass, with the
    /// host's viewports and scissors `views` (`draw::host_views`); `push`
    /// when its shaders take the address table, `split` when its fragment
    /// shader reads the tile: each primitive is a draw of its own, after a
    /// barrier by region that makes the writes before it visible to its
    /// reads of the input attachments (GZ9b). GD29 of GZ32l: in a part of
    /// a render, every scissor cut to the part's region `clip`. G2654: `apart`,
    /// in place of `split`, records the triangles that it gives its function,
    /// with the vertices at the address `kept` where they are there (card #3851).
    #[allow(clippy::too_many_arguments)]
    unsafe fn record_draw(
        &self,
        cb: vk::CommandBuffer,
        draw: &draw::Draw,
        views: &draw::Views,
        p: &DrawPipeline,
        sets: &[vk::DescriptorSet],
        buffers: &DrawBuffers,
        n: usize,
        push: u32,
        split: Option<&dyn Fn()>,
        apart: Option<&mut InGroups<'_>>,
        kept: Option<u64>,
        clip: Option<super::cdm::Region>,
    ) {
        let d = &self.device;
        // GZ34a: a draw of lines in parts takes a viewport for each.
        let spread;
        let views = match &p.lines {
            Some(parts) => {
                spread = line_views(parts, views);
                &spread
            }
            None => views,
        };
        // GZ28d: every viewport of the draw, and the scissor of each, as
        // the host takes them (GZ28l, `draw::host_views`).
        let viewports: Vec<vk::Viewport> = views
            .0
            .iter()
            .map(|v| vk::Viewport {
                x: v.x,
                y: v.y,
                width: v.width,
                height: v.height,
                min_depth: v.min_depth,
                max_depth: v.max_depth,
            })
            .collect();
        let scissors: Vec<vk::Rect2D> = views
            .1
            .iter()
            .map(|&(x, y, w, h)| {
                let (x, y, w, h) = match clip {
                    Some(region) => region.clip((x as i32, y as i32, w, h)),
                    None => (x as i32, y as i32, w, h),
                };
                vk::Rect2D {
                    offset: vk::Offset2D { x, y },
                    extent: vk::Extent2D {
                        width: w,
                        height: h,
                    },
                }
            })
            .collect();
        // SAFETY: the function's contract: a command buffer of this device
        // that is recording inside a render pass, and handles of it.
        unsafe {
            let kept = kept.filter(|_| apart.is_some());
            let pipeline = kept.map_or(p.pipeline, |_| p.kept);
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
            d.cmd_set_viewport_with_count(cb, &viewports);
            d.cmd_set_scissor_with_count(cb, &scissors);
            let mut cull = vk::CullModeFlags::NONE;
            if draw.cull.front {
                cull |= vk::CullModeFlags::FRONT;
            }
            if draw.cull.back {
                cull |= vk::CullModeFlags::BACK;
            }
            d.cmd_set_cull_mode(cb, cull);
            // GZ31k: the width of the draw's lines, at most the host's
            // widest; 1 on a host without `wideLines`. The plan's check
            // (`host_lines`) refuses a draw of lines wider than either,
            // or draws them in parts, each as wide as a part (GZ34a).
            d.cmd_set_line_width(
                cb,
                match p.lines {
                    Some(parts) => parts.part as f32,
                    None => self
                        .features
                        .wide_lines
                        .map_or(1.0, |most| draw.raster.line_width.min(most)),
                },
            );
            // `Front face CCW` is gallium's counter-clockwise, rows counted
            // down as the host counts them, under a viewport that gives the
            // host the guest's framebuffer coordinates (`draw.rs`).
            d.cmd_set_front_face(
                cb,
                if draw.cull.front_ccw {
                    vk::FrontFace::COUNTER_CLOCKWISE
                } else {
                    vk::FrontFace::CLOCKWISE
                },
            );
            // GZ9b: the depth and stencil state. The host writes depth only
            // under a depth test, so a write with an `Always` compare is a
            // test that always passes.
            let z = &draw.zs;
            d.cmd_set_depth_test_enable(cb, draw.uses_depth());
            // GZ24: a probe writes no depth and no stencil.
            d.cmd_set_depth_write_enable(cb, z.depth_write && !buffers.probe);
            d.cmd_set_depth_compare_op(cb, vk_compare(z.depth_compare));
            d.cmd_set_stencil_test_enable(cb, z.stencil.is_some());
            let (front, back) = z.stencil.unwrap_or((NO_STENCIL, NO_STENCIL));
            for (face, s) in [
                (vk::StencilFaceFlags::FRONT, front),
                (vk::StencilFaceFlags::BACK, back),
            ] {
                d.cmd_set_stencil_op(
                    cb,
                    face,
                    vk_stencil_op(s.fail),
                    vk_stencil_op(s.pass),
                    vk_stencil_op(s.depth_fail),
                    vk_compare(s.compare),
                );
                d.cmd_set_stencil_compare_mask(cb, face, s.read_mask.into());
                let write_mask = if buffers.probe {
                    0
                } else {
                    s.write_mask.into()
                };
                d.cmd_set_stencil_write_mask(cb, face, write_mask);
                d.cmd_set_stencil_reference(cb, face, s.reference.into());
            }
            // GZ9c: the depth bias, the entry of the job's array as the
            // host's factors (`draw.rs`); GZ25d: the hardware's integer
            // formula as an offset in depth units, the float
            // representation, whose r is 1. Where the device has it, every
            // draw names its representation, so none inherits another's.
            d.cmd_set_depth_bias_enable(cb, draw.depth_bias.is_some());
            let b = draw.depth_bias.unwrap_or(zs::DepthBias {
                constant: 0.0,
                slope: 0.0,
                clamp: 0.0,
                integer: false,
            });
            match &self.depth_bias2 {
                Some(ext) => {
                    let mut representation = vk::DepthBiasRepresentationInfoEXT::default()
                        .depth_bias_representation(if b.integer {
                            vk::DepthBiasRepresentationEXT::FLOAT
                        } else {
                            vk::DepthBiasRepresentationEXT::LEAST_REPRESENTABLE_VALUE_FORMAT
                        })
                        .depth_bias_exact(b.integer && self.features.depth_bias_exact);
                    let info = vk::DepthBiasInfoEXT::default()
                        .depth_bias_constant_factor(b.constant)
                        .depth_bias_clamp(b.clamp)
                        .depth_bias_slope_factor(b.slope)
                        .push_next(&mut representation);
                    (ext.fp().cmd_set_depth_bias2_ext)(cb, &info);
                }
                None => d.cmd_set_depth_bias(cb, b.constant, b.clamp, b.slope),
            }
            d.cmd_bind_descriptor_sets(cb, vk::PipelineBindPoint::GRAPHICS, p.layout, 0, sets, &[]);
            if push != 0 {
                let mut words = buffers.draw_push[n];
                if let Some(at) = kept {
                    words[forms::PUSH_VERTICES as usize..].copy_from_slice(&at.to_le_bytes());
                }
                let words = &words[..push as usize];
                d.cmd_push_constants(cb, p.layout, p.push_stages, 0, words);
            }
            if let Some(i) = &draw.indices {
                d.cmd_bind_index_buffer(
                    cb,
                    buffers.indices,
                    buffers.index_offsets[n],
                    if i.wide {
                        vk::IndexType::UINT32
                    } else {
                        vk::IndexType::UINT16
                    },
                );
            }
            let issue = |count: u32, instances: u32, first: u32, instance: u32| match &draw.indices
            {
                Some(_) => {
                    d.cmd_draw_indexed(cb, count, instances, first, draw.start as i32, instance)
                }
                None => d.cmd_draw(cb, count, instances, draw.start + first, instance),
            };
            let each = split.zip(draw::primitive_vertices(draw.topology));
            // G2654: the triangles in the order and with the barriers of
            // `apart`, by their number over all instances.
            if let Some(apart) = apart
                && let Some(each) = draw::primitive_vertices(draw.topology)
            {
                let of_instance = draw.count / each;
                if kept.is_some() {
                    apart(&|n| d.cmd_draw(cb, each, 1, n * each, 0));
                    return;
                }
                apart(&|n| issue(each, 1, n % of_instance * each, n / of_instance));
                return;
            }
            match each {
                None => issue(draw.count, draw.instances, 0, 0),
                Some((before, each)) => {
                    for instance in 0..draw.instances {
                        for primitive in 0..draw.count / each {
                            before();
                            issue(each, 1, primitive * each, instance);
                        }
                    }
                }
            }
        }
    }

    /// G2654 (card #3682): record into `cb`, outside a rendering, what writes
    /// the positions of the vertices of `captures`' draws into the buffer that
    /// it gives, for [`Gpu::places`] once the device is done. The steps of the
    /// shaders are counted apart from those of the render.
    unsafe fn capture(
        &self,
        cb: vk::CommandBuffer,
        plan: &Plan,
        buffers: &DrawBuffers,
        recorded: &[(DrawPipeline, Vec<vk::DescriptorSet>)],
        captures: &super::apart::Captures,
    ) -> VkResult<Captured> {
        let d = &self.device;
        let xfb = self.capture.as_ref().ok_or("no transform feedback")?;
        // SAFETY: the function's contract: handles of this live device, and
        // each draw writes inside its range of the buffer, whose mapping holds
        // `captures.bytes`. The status buffer has its own size.
        unsafe {
            let counts = |c: &super::apart::Capture| plan.shaders[plan.draws[c.draw].vs].steps;
            let Captured {
                positions: held,
                status,
            } = self.captured_buffers(captures.draws.iter().any(counts), captures.bytes)?;
            // A position that is not written has a w of 0: it is not known.
            std::ptr::write_bytes(held.map, 0, captures.bytes as usize);
            let area = vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent: vk::Extent2D {
                    width: 1,
                    height: 1,
                },
            };
            let nothing = vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1);
            d.cmd_begin_rendering(cb, &nothing);
            let viewport = vk::Viewport {
                width: 1.0,
                height: 1.0,
                ..Default::default()
            };
            d.cmd_set_viewport_with_count(cb, &[viewport]);
            d.cmd_set_scissor_with_count(cb, &[area]);
            for c in &captures.draws {
                let (draw, (p, sets)) = (&plan.draws[c.draw], &recorded[c.draw]);
                let graphics = vk::PipelineBindPoint::GRAPHICS;
                d.cmd_bind_pipeline(cb, graphics, p.capture);
                d.cmd_bind_descriptor_sets(cb, graphics, p.layout, 0, sets, &[]);
                let push = plan.push_bytes(draw) as usize;
                if push != 0 {
                    let mut words = buffers.draw_push[c.draw];
                    if let Some(status) = status.filter(|_| counts(c)) {
                        let at = PUSH_DRAW_STATUS as usize;
                        words[at..at + 8].copy_from_slice(&status.address.to_le_bytes());
                    }
                    d.cmd_push_constants(cb, p.layout, p.push_stages, 0, &words[..push]);
                }
                let (buffer, at, bytes) = ([held.buffer], [c.at], [c.bytes]);
                (xfb.fp().cmd_bind_transform_feedback_buffers_ext)(
                    cb,
                    0,
                    1,
                    buffer.as_ptr(),
                    at.as_ptr(),
                    bytes.as_ptr(),
                );
                let (counters, offsets) = (std::ptr::null(), std::ptr::null());
                (xfb.fp().cmd_begin_transform_feedback_ext)(cb, 0, 0, counters, offsets);
                match &draw.indices {
                    Some(i) => {
                        let kind = match i.wide {
                            true => vk::IndexType::UINT32,
                            false => vk::IndexType::UINT16,
                        };
                        let at = buffers.index_offsets[c.draw];
                        d.cmd_bind_index_buffer(cb, buffers.indices, at, kind);
                        let start = draw.start as i32;
                        d.cmd_draw_indexed(cb, draw.count, draw.instances, 0, start, 0);
                    }
                    None => d.cmd_draw(cb, draw.count, draw.instances, draw.start, 0),
                }
                (xfb.fp().cmd_end_transform_feedback_ext)(cb, 0, 0, counters, offsets);
            }
            d.cmd_end_rendering(cb);
            let written = vk::MemoryBarrier::default()
                .src_access_mask(
                    vk::AccessFlags::TRANSFORM_FEEDBACK_WRITE_EXT | vk::AccessFlags::SHADER_WRITE,
                )
                .dst_access_mask(vk::AccessFlags::HOST_READ);
            d.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::TRANSFORM_FEEDBACK_EXT
                    | vk::PipelineStageFlags::VERTEX_SHADER,
                vk::PipelineStageFlags::HOST,
                vk::DependencyFlags::empty(),
                &[written],
                &[],
                &[],
            );
            Ok(Captured {
                positions: held,
                status,
            })
        }
    }

    /// The buffers of [`Gpu::capture`]: `bytes` of positions, and the status of
    /// the steps when a draw counts them. A refusal of the host keeps neither.
    unsafe fn captured_buffers(&self, counts: bool, bytes: u64) -> VkResult<Captured> {
        // SAFETY: handles of this live device; the mapping of the status holds
        // its bytes, and no command uses the buffer that is given back.
        unsafe {
            let status = match counts {
                true => {
                    let made = self.shader_buffer(STATUS_BYTES)?;
                    std::ptr::write_bytes(made.map, 0, STATUS_BYTES as usize);
                    set_steps_limit(made.map, self.render_steps);
                    Some(made)
                }
                false => None,
            };
            match self.read_back_buffer(bytes) {
                Ok(positions) => Ok(Captured { positions, status }),
                Err(why) => {
                    status.iter().for_each(|status| self.free(status));
                    Err(why)
                }
            }
        }
    }

    /// The groups of the triangles of `captures`, whose positions the device
    /// wrote into `held`, which it does not use any more. None when a thread
    /// ran past its steps, because its position is not the one of the draw.
    unsafe fn places(
        &self,
        plan: &Plan,
        captures: &super::apart::Captures,
        held: Captured,
    ) -> super::apart::Places {
        // SAFETY: the function's contract: the mapping holds the bytes that
        // `Gpu::capture` asked for.
        let places = unsafe {
            let bytes = std::slice::from_raw_parts(held.positions.map, captures.bytes as usize);
            let over = held.status.is_some_and(|s| take_steps_status(s.map).over);
            let places = match over {
                true => plan.draws.iter().map(|_| None).collect(),
                false => captures.measure(plan, bytes),
            };
            self.free_captured(&held);
            places
        };
        let groups = || places.iter().flatten().flat_map(|m| &m.groups);
        log::debug!(
            "apple/agx: G2654: {} triangles of {} draws in {} groups",
            groups().map(Vec::len).sum::<usize>(),
            captures.draws.len(),
            groups().count()
        );
        places
    }

    /// Free what [`Gpu::capture`] made, which the device does not use any more.
    unsafe fn free_captured(&self, held: &Captured) {
        // SAFETY: the function's contract.
        unsafe {
            self.free(&held.positions);
            if let Some(status) = &held.status {
                self.free(status);
            }
        }
    }

    /// The barrier between two renderings of the draws when the first
    /// stores a spilled render target by address (GZ26b4), or its last
    /// draw's vertex shader stores (GZ30a): its stores and its attachment
    /// writes before the second's reads and writes of both, its vertex
    /// stage's reads among them.
    unsafe fn store_barrier(&self, cb: vk::CommandBuffer) {
        let fragment = vk::PipelineStageFlags::FRAGMENT_SHADER
            | vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
            | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS
            | vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT;
        let vertex = vk::PipelineStageFlags::DRAW_INDIRECT
            | vk::PipelineStageFlags::VERTEX_INPUT
            | vk::PipelineStageFlags::VERTEX_SHADER;
        // SAFETY: the function's contract: a command buffer of this device
        // recording outside a rendering.
        unsafe {
            self.device.cmd_pipeline_barrier(
                cb,
                fragment | vk::PipelineStageFlags::VERTEX_SHADER,
                fragment | vertex,
                vk::DependencyFlags::empty(),
                &[vk::MemoryBarrier::default()
                    .src_access_mask(
                        vk::AccessFlags::SHADER_WRITE
                            | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                            | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                    )
                    .dst_access_mask(
                        vk::AccessFlags::INDIRECT_COMMAND_READ
                            | vk::AccessFlags::INDEX_READ
                            | vk::AccessFlags::VERTEX_ATTRIBUTE_READ
                            | vk::AccessFlags::SHADER_READ
                            | vk::AccessFlags::SHADER_WRITE
                            | vk::AccessFlags::COLOR_ATTACHMENT_READ
                            | vk::AccessFlags::COLOR_ATTACHMENT_WRITE
                            | vk::AccessFlags::INPUT_ATTACHMENT_READ
                            | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ
                            | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                    )],
                &[],
                &[],
            );
        }
    }

    /// The barrier by region between two draws of the same pixels when the
    /// second reads the tile (`VK_KHR_dynamic_rendering_local_read`).
    unsafe fn tile_barrier(&self, cb: vk::CommandBuffer) {
        // SAFETY: the function's contract: a command buffer of this device
        // recording inside a rendering with local read.
        unsafe {
            self.device.cmd_pipeline_barrier(
                cb,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
                vk::DependencyFlags::BY_REGION,
                &[vk::MemoryBarrier::default()
                    .src_access_mask(vk::AccessFlags::COLOR_ATTACHMENT_WRITE)
                    .dst_access_mask(vk::AccessFlags::INPUT_ATTACHMENT_READ)],
                &[],
                &[],
            );
        }
    }
}

impl Maker {
    /// The fragment shader `fs` of `layout`, compiled for attachments of
    /// `samples` samples, for each pipeline that links it. The layout is the
    /// part's, also when it is refused.
    unsafe fn fragment_part(
        &self,
        fs: vk::ShaderModule,
        layout: vk::PipelineLayout,
        samples: u32,
    ) -> VkResult<ShaderPart> {
        // SAFETY: the function's contract: handles of this live device.
        let made = unsafe {
            self.pipeline_of(
                vk::ShaderModule::null(),
                vk::ShaderModule::null(),
                fs,
                layout,
                &[],
                vk::PrimitiveTopology::TRIANGLE_LIST,
                false,
                true,
                Some((vk::Format::UNDEFINED, vk::Format::UNDEFINED)),
                false,
                true,
                &[],
                samples,
                HostRaster::FILL,
                Share::Fragment,
            )
        };
        let pipeline = made.inspect_err(|_| {
            // SAFETY: nothing was made of the layout.
            unsafe { self.device.destroy_pipeline_layout(layout, None) };
        })?;
        Ok(ShaderPart { pipeline, layout })
    }

    /// The pipeline that captures the positions of the vertex shader `vs`,
    /// a module with transform feedback, which it takes. It draws no pixel.
    unsafe fn capture_pipeline(
        &self,
        vs: vk::ShaderModule,
        layout: vk::PipelineLayout,
    ) -> VkResult<vk::Pipeline> {
        // SAFETY: the function's contract: handles of this live device; a
        // pipeline does not need its module once it is made.
        unsafe {
            let made = self.pipeline_of(
                vs,
                vk::ShaderModule::null(),
                vk::ShaderModule::null(),
                layout,
                &[],
                vk::PrimitiveTopology::TRIANGLE_LIST,
                false,
                false,
                None,
                false,
                false,
                &[],
                1,
                HostRaster {
                    discard: true,
                    ..HostRaster::FILL
                },
                Share::Whole,
            );
            self.device.destroy_shader_module(vs, None);
            made
        }
    }

    /// The pipelines that link `part` do not need it any more.
    unsafe fn destroy_part(&self, part: &ShaderPart) {
        // SAFETY: the function's contract: handles of this device, and a
        // library is in no command.
        unsafe {
            self.device.destroy_pipeline(part.pipeline, None);
            self.device.destroy_pipeline_layout(part.layout, None);
        }
    }

    /// A pipeline of the `parts`, which has no state of its own: RADV draws
    /// nothing with one that has the state of its outputs beside a linked
    /// fragment shader.
    unsafe fn link(
        &self,
        layout: vk::PipelineLayout,
        parts: &[vk::Pipeline],
    ) -> VkResult<vk::Pipeline> {
        let mut links = vk::PipelineLibraryCreateInfoKHR::default().libraries(parts);
        let info = vk::GraphicsPipelineCreateInfo::default()
            .layout(layout)
            .push_next(&mut links);
        // SAFETY: the function's contract: handles of this live device.
        let made = unsafe {
            self.device
                .create_graphics_pipelines(vk::PipelineCache::null(), &[info], None)
        };
        Ok(made.map_err(|(_, e)| format!("vkCreateGraphicsPipelines of parts: {e}"))?[0])
    }

    unsafe fn destroy_draw(&self, p: &DrawPipeline) {
        // SAFETY: the function's contract: handles of this device, or null,
        // that no pending command uses.
        unsafe {
            self.device.destroy_pipeline(p.pipeline, None);
            self.device.destroy_pipeline(p.rest, None);
            self.device.destroy_pipeline(p.capture, None);
            self.device.destroy_pipeline(p.kept, None);
            self.device.destroy_pipeline_layout(p.layout, None);
            for set in p.sets {
                self.device.destroy_descriptor_set_layout(set, None);
            }
            self.device.destroy_shader_module(p.vs, None);
            self.device.destroy_shader_module(p.fs, None);
            self.device.destroy_shader_module(p.gs, None);
        }
    }
}

impl Gpu {
    unsafe fn destroy_guest(&self, guest: &GuestPipeline) {
        // SAFETY: the function's contract: handles of this device, or null,
        // that no pending command uses.
        unsafe {
            self.device.destroy_pipeline(guest.pipeline, None);
            self.device.destroy_pipeline_layout(guest.layout, None);
            self.device
                .destroy_descriptor_set_layout(guest.set_layout, None);
            self.device.destroy_shader_module(guest.module, None);
        }
    }

    /// A barrier of the depth and stencil attachment's `aspects`.
    #[allow(clippy::too_many_arguments)]
    unsafe fn zs_barrier(
        &self,
        cb: vk::CommandBuffer,
        image: vk::Image,
        aspects: vk::ImageAspectFlags,
        old: vk::ImageLayout,
        new: vk::ImageLayout,
        src: vk::AccessFlags,
        dst: vk::AccessFlags,
        from: vk::PipelineStageFlags,
        to: vk::PipelineStageFlags,
    ) {
        let barrier = vk::ImageMemoryBarrier::default()
            .old_layout(old)
            .new_layout(new)
            .src_access_mask(src)
            .dst_access_mask(dst)
            .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
            .image(image)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: aspects,
                ..Self::RANGE
            });
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            self.device.cmd_pipeline_barrier(
                cb,
                from,
                to,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
        }
    }

    /// The one level of an image, every layer (GZ26b2b).
    const RANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        base_mip_level: 0,
        level_count: 1,
        base_array_layer: 0,
        layer_count: vk::REMAINING_ARRAY_LAYERS,
    };

    /// What a multisampled render pass needs that the renderer or the
    /// device does not have, refused by name before anything is recorded
    /// (GZ26b2c): the test shader's program, `sampleRateShading`, the
    /// device's sample counts of colour attachments and sampled images,
    /// the width of the one-sample image a target's samples move through,
    /// and a host image of the target's format and samples; and what a
    /// depth and stencil buffer needs ([`Gpu::multisampled_zs`], GZ26b2d).
    fn multisampled(
        &self,
        targets: &[Target],
        samples: u32,
        program: Program,
        zs: Option<&(ZsPlan, ZsHost)>,
    ) -> Result<(), String> {
        if samples <= 1 {
            return Ok(());
        }
        let name = &self.name;
        if matches!(program, Program::Test { .. }) {
            return Err("the test shader draws no multisampled target".into());
        }
        if !self.features.sample_rate_shading {
            return Err(format!(
                "a multisampled render pass, which needs sampleRateShading, which {name} lacks (GZ26b2c)"
            ));
        }
        if !self.features.ms_counts.contains(sample_count(samples)) {
            return Err(format!(
                "a render pass of {samples} samples, which {name} does not give every colour framebuffer ({:?}) (GZ26b2c)",
                self.features.ms_counts
            ));
        }
        if let Some((z, host)) = zs {
            self.multisampled_zs(z, host, samples)?;
        }
        for t in targets {
            if u64::from(t.width) * u64::from(samples) > u64::from(self.features.max_width) {
                return Err(format!(
                    "render target {}: {} pixels of {samples} samples, past the {} texels of the one-sample image its samples move through on {name} (GZ26b2c)",
                    t.index, t.width, self.features.max_width
                ));
            }
            // The attachment of the target's format, and its raw view's
            // format, which the passes render to and sample (GZ26b2c).
            let raw = raw_format(t.format.host_bytes()).ok_or_else(|| {
                format!("render target {}: no raw format of {:?}", t.index, t.format)
            })?;
            let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::SAMPLED;
            for (format, usage, flags) in [
                (
                    vk_format(t.format),
                    usage
                        | vk::ImageUsageFlags::INPUT_ATTACHMENT
                        | vk::ImageUsageFlags::TRANSFER_SRC
                        | vk::ImageUsageFlags::TRANSFER_DST,
                    vk::ImageCreateFlags::MUTABLE_FORMAT,
                ),
                (raw, usage, vk::ImageCreateFlags::empty()),
            ] {
                // SAFETY: the physical device belongs to the live instance.
                let props = unsafe {
                    self.instance.get_physical_device_image_format_properties(
                        self.physical,
                        format,
                        vk::ImageType::TYPE_2D,
                        vk::ImageTiling::OPTIMAL,
                        usage,
                        flags,
                    )
                };
                if !props.is_ok_and(|p| p.sample_counts.contains(sample_count(samples))) {
                    return Err(format!(
                        "render target {}: {format:?} of {samples} samples, which {name} has no host image of ({props:?}) (GZ26b2c)",
                        t.index
                    ));
                }
            }
        }
        Ok(())
    }

    /// Whether the device renders to, copies to and from each target's
    /// host format (GZ31d C4): the packed 16-bit formats and the shared
    /// exponent are colour attachments only where the device says so.
    fn colour_attachments(&self, targets: &[Target]) -> Result<(), String> {
        let need = vk::FormatFeatureFlags::COLOR_ATTACHMENT
            | vk::FormatFeatureFlags::TRANSFER_SRC
            | vk::FormatFeatureFlags::TRANSFER_DST;
        for t in targets {
            let format = vk_format(t.format);
            // SAFETY: the physical device belongs to the live instance.
            let props = unsafe {
                self.instance
                    .get_physical_device_format_properties(self.physical, format)
            };
            if !props.optimal_tiling_features.contains(need) {
                return Err(format!(
                    "render target {}: {format:?}, which {} does not render to ({:?})",
                    t.index, self.name, props.optimal_tiling_features
                ));
            }
        }
        Ok(())
    }

    /// What a multisampled depth and stencil attachment needs (GZ26b2d):
    /// its upload and read-back move each aspect through a one-sample
    /// image of its samples side by side ([`zs_wide_format`]), which the
    /// read-back renders and the upload samples, and sample the
    /// attachment through a view of each aspect; the upload of a stencil
    /// writes it from a shader (`VK_EXT_shader_stencil_export`).
    fn multisampled_zs(&self, z: &ZsPlan, host: &ZsHost, samples: u32) -> Result<(), String> {
        let name = &self.name;
        if host.stencil && !self.features.stencil_export {
            return Err(format!(
                "a multisampled render pass with a stencil buffer, whose upload needs VK_EXT_shader_stencil_export, which {name} lacks (GZ26b2d)"
            ));
        }
        if u64::from(z.width) * u64::from(samples) > u64::from(self.features.max_width) {
            return Err(format!(
                "the depth and stencil buffer: {} pixels of {samples} samples, past the {} texels of the one-sample image its samples move through on {name} (GZ26b2d)",
                z.width, self.features.max_width
            ));
        }
        let mut wanted = vec![(
            host.format,
            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            vk::ImageCreateFlags::MUTABLE_FORMAT,
            samples,
        )];
        for (on, stencil) in [(host.depth, false), (host.stencil, true)] {
            if on {
                wanted.push((
                    zs_wide_format(host, stencil),
                    vk::ImageUsageFlags::COLOR_ATTACHMENT
                        | vk::ImageUsageFlags::SAMPLED
                        | vk::ImageUsageFlags::TRANSFER_SRC
                        | vk::ImageUsageFlags::TRANSFER_DST,
                    vk::ImageCreateFlags::empty(),
                    1,
                ));
            }
        }
        for (format, usage, flags, n) in wanted {
            // SAFETY: the physical device belongs to the live instance.
            let props = unsafe {
                self.instance.get_physical_device_image_format_properties(
                    self.physical,
                    format,
                    vk::ImageType::TYPE_2D,
                    vk::ImageTiling::OPTIMAL,
                    usage,
                    flags,
                )
            };
            if !props.is_ok_and(|p| p.sample_counts.contains(sample_count(n))) {
                return Err(format!(
                    "the depth and stencil buffer: {format:?} of {n} samples, which {name} has no host image of ({props:?}) (GZ26b2d)"
                ));
            }
        }
        Ok(())
    }

    /// The one-sample image of the packed form of the multisampled texture
    /// `h`, whose host image is `image` and whose packed form is `bytes`
    /// long, and the views of each layer's upload pass (GZ26b2d). What it
    /// makes is pushed to `made`, a view alone as an entry of no image
    /// and no memory.
    unsafe fn ms_texture(
        &self,
        h: &HostImage,
        image: vk::Image,
        bytes: usize,
        made: &mut Made,
    ) -> VkResult<MsTexture> {
        let (width, height, _) = h.extent;
        let texels =
            u64::from(width) * u64::from(h.samples) * u64::from(height) * u64::from(h.layers);
        let texel = (bytes as u64)
            .checked_div(texels)
            .filter(|t| t * texels == bytes as u64)
            .ok_or_else(|| {
                format!("a multisampled texture of {bytes} bytes, not {texels} texels")
            })?;
        let raw = raw_format(texel as usize).ok_or_else(|| {
            format!("a multisampled texture of texels of {texel} bytes, which has no raw format")
        })?;
        let wide_width = width * h.samples;
        if wide_width > self.features.max_width {
            return Err(format!(
                "a multisampled texture of {width} pixels of {} samples, past the {} texels of the one-sample image its samples move through on {} (GZ26b2d)",
                h.samples, self.features.max_width, self.name
            ));
        }
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            let wide = self.image_of(
                raw,
                wide_width,
                height,
                h.layers,
                h.layers > 1,
                vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
                vk::ImageAspectFlags::COLOR,
                1,
                None,
            )?;
            made.push(wide);
            let mut layers = Vec::with_capacity(h.layers as usize);
            for layer in 0..h.layers {
                let mut pair = [vk::ImageView::null(); 2];
                for (out, of) in pair.iter_mut().zip([image, wide.0]) {
                    let view = self
                        .device
                        .create_image_view(
                            &vk::ImageViewCreateInfo::default()
                                .image(of)
                                .view_type(vk::ImageViewType::TYPE_2D)
                                .format(raw)
                                .subresource_range(vk::ImageSubresourceRange {
                                    base_array_layer: layer,
                                    layer_count: 1,
                                    ..Self::RANGE
                                }),
                            None,
                        )
                        .map_err(vkerr(
                            "vkCreateImageView of a layer of a multisampled texture",
                        ))?;
                    made.push((vk::Image::null(), view, vk::DeviceMemory::null()));
                    *out = view;
                }
                layers.push((pair[0], pair[1]));
            }
            Ok(MsTexture {
                wide: wide.0,
                raw,
                width,
                height,
                samples: h.samples,
                layers,
            })
        }
    }

    /// The pipeline of a pass of a multisampled depth and stencil
    /// attachment (GZ26b2d): an upload into the attachment of the depth and
    /// stencil formats `formats` of `samples` samples, or a read-back into
    /// the one-sample image of the colour format `formats.0`.
    unsafe fn zs_pipeline(
        &mut self,
        formats: (vk::Format, vk::Format),
        samples: u32,
        pass: ZsPass,
    ) -> VkResult<vk::Pipeline> {
        let key = (formats.0, formats.1, samples, pass);
        if let Some(p) = self.zs_pipelines.get(&key) {
            return Ok(*p);
        }
        // SAFETY: the function's contract.
        let p = unsafe {
            match pass {
                ZsPass::SpreadDepth | ZsPass::SpreadStencil => self.maker().pipeline_of(
                    self.vert,
                    vk::ShaderModule::null(),
                    if pass == ZsPass::SpreadDepth {
                        self.zs_spread_depth
                    } else {
                        self.zs_spread_stencil
                    },
                    self.ms_layout,
                    &[],
                    vk::PrimitiveTopology::TRIANGLE_LIST,
                    false,
                    false,
                    Some(formats),
                    false,
                    true,
                    &[],
                    samples,
                    HostRaster::FILL,
                    Share::Whole,
                )?,
                ZsPass::GatherDepth => {
                    self.graphics(self.zs_gather_depth, self.ms_layout, &[formats.0], 1)?
                }
                ZsPass::GatherStencil => {
                    self.graphics(self.zs_gather_stencil, self.ms_layout, &[formats.0], 1)?
                }
            }
        };
        self.zs_pipelines.insert(key, p);
        Ok(p)
    }

    /// The upload of a multisampled depth and stencil attachment (GZ26b2d):
    /// each aspect the job loads is copied from its buffer into its
    /// one-sample image, and a rendering of the attachment alone writes
    /// every sample of it from there, the depth through `FragDepth` under
    /// a depth test that always passes and writes, the stencil through the
    /// shader's stencil reference under a stencil test that always passes
    /// and replaces. The attachment is left as a depth and stencil
    /// attachment, for the render pass that loads it.
    #[allow(clippy::too_many_arguments)]
    unsafe fn zs_ms_upload(
        &self,
        cb: vk::CommandBuffer,
        z: &ZsPlan,
        host: &ZsHost,
        buffer: &Allocation,
        image: vk::Image,
        view: vk::ImageView,
        aspects: &[ZsMsAspect],
        spreads: &[(vk::Pipeline, vk::DescriptorSet, bool)],
        samples: u32,
    ) {
        let d = &self.device;
        let loaded: Vec<(vk::Image, vk::ImageView, vk::DeviceMemory)> = aspects
            .iter()
            .filter(|a| a.load)
            .map(|a| (a.wide, a.wide_view, vk::DeviceMemory::null()))
            .collect();
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            if !loaded.is_empty() {
                self.barrier(
                    cb,
                    &loaded,
                    vk::ImageLayout::UNDEFINED,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::AccessFlags::empty(),
                    vk::AccessFlags::TRANSFER_WRITE,
                    vk::PipelineStageFlags::TOP_OF_PIPE,
                    vk::PipelineStageFlags::TRANSFER,
                );
                for a in aspects.iter().filter(|a| a.load) {
                    d.cmd_copy_buffer_to_image(
                        cb,
                        buffer.buffer,
                        a.wide,
                        vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                        &[zs_wide_copy(a)],
                    );
                }
                self.barrier(
                    cb,
                    &loaded,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    vk::AccessFlags::TRANSFER_WRITE,
                    vk::AccessFlags::SHADER_READ,
                    vk::PipelineStageFlags::TRANSFER,
                    vk::PipelineStageFlags::FRAGMENT_SHADER,
                );
            }
            self.zs_barrier(
                cb,
                image,
                host.aspects(),
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                vk::AccessFlags::empty(),
                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ
                    | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                    | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
            );
            if spreads.is_empty() {
                return;
            }
            let attachment = vk::RenderingAttachmentInfo::default()
                .image_view(view)
                .image_layout(vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL)
                .load_op(vk::AttachmentLoadOp::DONT_CARE)
                .store_op(vk::AttachmentStoreOp::STORE);
            let area = vk::Rect2D {
                offset: vk::Offset2D { x: 0, y: 0 },
                extent: vk::Extent2D {
                    width: z.width,
                    height: z.height,
                },
            };
            let mut info = vk::RenderingInfo::default()
                .render_area(area)
                .layer_count(1);
            if host.depth {
                info = info.depth_attachment(&attachment);
            }
            if host.stencil {
                info = info.stencil_attachment(&attachment);
            }
            d.cmd_begin_rendering(cb, &info);
            d.cmd_set_viewport_with_count(
                cb,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: z.width as f32,
                    height: z.height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            d.cmd_set_scissor_with_count(cb, &[area]);
            let both = vk::StencilFaceFlags::FRONT_AND_BACK;
            for &(pipeline, set, stencil) in spreads {
                d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
                d.cmd_set_depth_test_enable(cb, !stencil);
                d.cmd_set_depth_write_enable(cb, !stencil);
                d.cmd_set_depth_compare_op(cb, vk::CompareOp::ALWAYS);
                d.cmd_set_stencil_test_enable(cb, stencil);
                d.cmd_set_stencil_op(
                    cb,
                    both,
                    vk::StencilOp::KEEP,
                    vk::StencilOp::REPLACE,
                    vk::StencilOp::KEEP,
                    vk::CompareOp::ALWAYS,
                );
                d.cmd_set_stencil_compare_mask(cb, both, 0xff);
                d.cmd_set_stencil_write_mask(cb, both, 0xff);
                d.cmd_set_stencil_reference(cb, both, 0);
                d.cmd_set_depth_bias_enable(cb, false);
                d.cmd_set_depth_bias(cb, 0.0, 0.0, 0.0);
                d.cmd_bind_descriptor_sets(
                    cb,
                    vk::PipelineBindPoint::GRAPHICS,
                    self.ms_layout,
                    0,
                    &[set],
                    &[],
                );
                d.cmd_push_constants(
                    cb,
                    self.ms_layout,
                    vk::ShaderStageFlags::FRAGMENT,
                    0,
                    &(samples as i32).to_le_bytes(),
                );
                d.cmd_draw(cb, 3, 1, 0, 0);
            }
            d.cmd_end_rendering(cb);
            self.zs_barrier(
                cb,
                image,
                host.aspects(),
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_READ
                    | vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                    | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                    | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
            );
        }
    }

    /// The read-back of a multisampled depth and stencil attachment
    /// (GZ26b2d): the attachment becomes a sampled image, each aspect the
    /// job stores is drawn into its one-sample image a sample a texel, and
    /// that image is copied into the job's buffer of the values.
    unsafe fn zs_ms_read_back(
        &self,
        cb: vk::CommandBuffer,
        host: &ZsHost,
        buffer: &Allocation,
        image: vk::Image,
        aspects: &[ZsMsAspect],
        gathers: &[MsPass],
    ) {
        let stored: Vec<(vk::Image, vk::ImageView, vk::DeviceMemory)> = aspects
            .iter()
            .filter(|a| a.store)
            .map(|a| (a.wide, a.wide_view, vk::DeviceMemory::null()))
            .collect();
        if stored.is_empty() {
            return;
        }
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            self.zs_barrier(
                cb,
                image,
                host.aspects(),
                vk::ImageLayout::DEPTH_STENCIL_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::DEPTH_STENCIL_READ_ONLY_OPTIMAL,
                vk::AccessFlags::DEPTH_STENCIL_ATTACHMENT_WRITE,
                vk::AccessFlags::SHADER_READ,
                vk::PipelineStageFlags::EARLY_FRAGMENT_TESTS
                    | vk::PipelineStageFlags::LATE_FRAGMENT_TESTS,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
            );
            self.barrier(
                cb,
                &stored,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags::empty(),
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags::TOP_OF_PIPE,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            );
            for pass in gathers {
                self.ms_pass(cb, pass);
            }
            self.barrier(
                cb,
                &stored,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::AccessFlags::TRANSFER_READ,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::TRANSFER,
            );
            for a in aspects.iter().filter(|a| a.store) {
                self.device.cmd_copy_image_to_buffer(
                    cb,
                    a.wide,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    buffer.buffer,
                    &[zs_wide_copy(a)],
                );
            }
        }
    }

    /// The pipeline of a pass of a multisampled target (GZ26b2c): the
    /// upload into `samples` samples of the raw format `raw`, or with
    /// `back` the read-back into the one-sample image.
    unsafe fn ms_pipeline(
        &mut self,
        raw: vk::Format,
        samples: u32,
        back: bool,
    ) -> VkResult<vk::Pipeline> {
        let key = (raw, samples, back);
        if let Some(p) = self.ms_pipelines.get(&key) {
            return Ok(*p);
        }
        let (frag, written) = if back {
            (self.gather, 1)
        } else {
            (self.spread, samples)
        };
        // SAFETY: the function's contract.
        let p = unsafe { self.graphics(frag, self.ms_layout, &[raw], written)? };
        self.ms_pipelines.insert(key, p);
        Ok(p)
    }

    /// Record one pass of a multisampled target (GZ26b2c): a rendering of
    /// its one attachment, the triangle over it, every sample written.
    unsafe fn ms_pass(&self, cb: vk::CommandBuffer, pass: &MsPass) {
        let MsPass {
            pipeline,
            set,
            view,
            width,
            height,
            samples,
            ..
        } = *pass;
        let d = &self.device;
        let attachment = [vk::RenderingAttachmentInfo::default()
            .image_view(view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(vk::AttachmentLoadOp::DONT_CARE)
            .store_op(vk::AttachmentStoreOp::STORE)];
        let area = vk::Rect2D {
            offset: vk::Offset2D { x: 0, y: 0 },
            extent: vk::Extent2D { width, height },
        };
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            d.cmd_begin_rendering(
                cb,
                &vk::RenderingInfo::default()
                    .render_area(area)
                    .layer_count(1)
                    .color_attachments(&attachment),
            );
            d.cmd_bind_pipeline(cb, vk::PipelineBindPoint::GRAPHICS, pipeline);
            d.cmd_set_viewport_with_count(
                cb,
                &[vk::Viewport {
                    x: 0.0,
                    y: 0.0,
                    width: width as f32,
                    height: height as f32,
                    min_depth: 0.0,
                    max_depth: 1.0,
                }],
            );
            d.cmd_set_scissor_with_count(cb, &[area]);
            d.cmd_bind_descriptor_sets(
                cb,
                vk::PipelineBindPoint::GRAPHICS,
                self.ms_layout,
                0,
                &[set],
                &[],
            );
            d.cmd_push_constants(
                cb,
                self.ms_layout,
                vk::ShaderStageFlags::FRAGMENT,
                0,
                &(samples as i32).to_le_bytes(),
            );
            d.cmd_draw(cb, 3, 1, 0, 0);
            d.cmd_end_rendering(cb);
        }
    }

    /// The upload of a multisampled job (GZ26b2c), with every image in
    /// `TRANSFER_DST_OPTIMAL`: each target's packed form into its
    /// one-sample image, then every sample of its attachment and of each
    /// load's copy of it from that. The attachments are left as colour
    /// attachments, the copies and the images of no contents as sampled
    /// images.
    #[allow(clippy::too_many_arguments)]
    unsafe fn ms_upload(
        &self,
        cb: vk::CommandBuffer,
        targets: &[Target],
        staging: &[vk::Buffer],
        images: &[(vk::Image, vk::ImageView, vk::DeviceMemory)],
        textures: &[(u32, Option<usize>, usize)],
        wide_at: usize,
        passes: &[MsPass],
        copy_wide: impl Fn(&Target) -> vk::BufferImageCopy,
    ) {
        let n = targets.len();
        let wides = &images[wide_at..wide_at + n];
        let copies: Vec<_> = textures
            .iter()
            .filter(|(_, at, _)| at.is_some())
            .map(|(_, _, image)| images[*image])
            .collect();
        let empty: Vec<_> = textures
            .iter()
            .filter(|(_, at, _)| at.is_none())
            .map(|(_, _, image)| images[*image])
            .collect();
        let mut written = images[..n].to_vec();
        written.extend_from_slice(&copies);
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            for (i, (target, from)) in targets.iter().zip(staging).enumerate() {
                self.device.cmd_copy_buffer_to_image(
                    cb,
                    *from,
                    wides[i].0,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[copy_wide(target)],
                );
            }
            self.barrier(
                cb,
                wides,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags::TRANSFER_WRITE,
                vk::AccessFlags::SHADER_READ,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
            );
            self.barrier(
                cb,
                &written,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags::empty(),
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            );
            for pass in passes.iter().filter(|p| !p.back) {
                self.ms_pass(cb, pass);
            }
            self.barrier(
                cb,
                &images[..n],
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::AccessFlags::COLOR_ATTACHMENT_READ | vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            );
            self.barrier(
                cb,
                &copies,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::AccessFlags::SHADER_READ,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
            );
            self.barrier(
                cb,
                &empty,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags::empty(),
                vk::AccessFlags::SHADER_READ,
                vk::PipelineStageFlags::TRANSFER,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
            );
        }
    }

    /// The read-back of a multisampled job (GZ26b2c), the attachments in
    /// `last`: every sample of each into its one-sample image, which is
    /// left as the source of the copy to the packed form.
    unsafe fn ms_read_back(
        &self,
        cb: vk::CommandBuffer,
        images: &[(vk::Image, vk::ImageView, vk::DeviceMemory)],
        n: usize,
        wide_at: usize,
        last: vk::ImageLayout,
        passes: &[MsPass],
    ) {
        let wides = &images[wide_at..wide_at + n];
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            self.barrier(
                cb,
                &images[..n],
                last,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::AccessFlags::SHADER_READ,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
            );
            self.barrier(
                cb,
                wides,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::AccessFlags::SHADER_READ,
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::PipelineStageFlags::FRAGMENT_SHADER,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
            );
            for pass in passes.iter().filter(|p| p.back) {
                self.ms_pass(cb, pass);
            }
            self.barrier(
                cb,
                wides,
                vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                vk::AccessFlags::COLOR_ATTACHMENT_WRITE,
                vk::AccessFlags::TRANSFER_READ,
                vk::PipelineStageFlags::COLOR_ATTACHMENT_OUTPUT,
                vk::PipelineStageFlags::TRANSFER,
            );
        }
    }

    /// G86: copies what the attachment `from` holds, in `layout` outside a
    /// rendering, into the sampled image `to`, and puts `from` back.
    unsafe fn copy_attachment(
        &self,
        cb: vk::CommandBuffer,
        from: &(vk::Image, vk::ImageView, vk::DeviceMemory),
        to: &(vk::Image, vk::ImageView, vk::DeviceMemory),
        layout: vk::ImageLayout,
        extent: (u32, u32),
    ) {
        use vk::{AccessFlags as A, ImageLayout as L, PipelineStageFlags as S};
        let (from, to) = (std::slice::from_ref(from), std::slice::from_ref(to));
        let drawn = A::COLOR_ATTACHMENT_READ | A::COLOR_ATTACHMENT_WRITE;
        let draws = S::COLOR_ATTACHMENT_OUTPUT | S::FRAGMENT_SHADER;
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            self.barrier(
                cb,
                from,
                layout,
                L::TRANSFER_SRC_OPTIMAL,
                A::COLOR_ATTACHMENT_WRITE,
                A::TRANSFER_READ,
                S::COLOR_ATTACHMENT_OUTPUT,
                S::TRANSFER,
            );
            // An earlier draw may have read what an earlier copy wrote.
            self.barrier(
                cb,
                to,
                L::UNDEFINED,
                L::TRANSFER_DST_OPTIMAL,
                A::SHADER_READ,
                A::TRANSFER_WRITE,
                S::FRAGMENT_SHADER,
                S::TRANSFER,
            );
            let layers = vk::ImageSubresourceLayers::default()
                .aspect_mask(vk::ImageAspectFlags::COLOR)
                .layer_count(1);
            self.device.cmd_copy_image(
                cb,
                from[0].0,
                L::TRANSFER_SRC_OPTIMAL,
                to[0].0,
                L::TRANSFER_DST_OPTIMAL,
                &[vk::ImageCopy::default()
                    .src_subresource(layers)
                    .dst_subresource(layers)
                    .extent(vk::Extent3D {
                        width: extent.0,
                        height: extent.1,
                        depth: 1,
                    })],
            );
            self.barrier(
                cb,
                to,
                L::TRANSFER_DST_OPTIMAL,
                L::SHADER_READ_ONLY_OPTIMAL,
                A::TRANSFER_WRITE,
                A::SHADER_READ,
                S::TRANSFER,
                S::FRAGMENT_SHADER,
            );
            self.barrier(
                cb,
                from,
                L::TRANSFER_SRC_OPTIMAL,
                layout,
                A::TRANSFER_READ,
                drawn | A::INPUT_ATTACHMENT_READ,
                S::TRANSFER,
                draws,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    unsafe fn barrier(
        &self,
        cb: vk::CommandBuffer,
        images: &[(vk::Image, vk::ImageView, vk::DeviceMemory)],
        old: vk::ImageLayout,
        new: vk::ImageLayout,
        src: vk::AccessFlags,
        dst: vk::AccessFlags,
        from: vk::PipelineStageFlags,
        to: vk::PipelineStageFlags,
    ) {
        let barriers: Vec<_> = images
            .iter()
            .map(|(image, _, _)| {
                vk::ImageMemoryBarrier::default()
                    .old_layout(old)
                    .new_layout(new)
                    .src_access_mask(src)
                    .dst_access_mask(dst)
                    .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                    .image(*image)
                    .subresource_range(Self::RANGE)
            })
            .collect();
        // SAFETY: the function's contract: handles of this live device and
        // structures that ash builds.
        unsafe {
            self.device.cmd_pipeline_barrier(
                cb,
                from,
                to,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &barriers,
            );
        }
    }
}

#[path = "vulkan_general.rs"]
mod compiling;
#[path = "vulkan_fill.rs"]
mod fill;
#[path = "vulkan_device.rs"]
mod host_device;
#[path = "vulkan_kernels.rs"]
mod kernels;
use host_device::HostDevice;
pub use kernels::{
    MAX_COPY_PAGES, MAX_KEPT_IMAGES, MAX_KERNEL_PIPELINES, Parts as KernelParts, RECORD_FROM_BYTES,
};

impl Drop for Gpu {
    fn drop(&mut self) {
        // G2511: work that did not end uses the driver, which goes with the
        // entry, and guest RAM.
        if self.device.was_left() {
            std::mem::forget((self.entry.clone(), self._memory.clone()));
            return;
        }
        // SAFETY: no command is pending (each job waits for its fence), and
        // every handle is of this device and instance.
        unsafe {
            // The builds use the device.
            drop(self.fill.take());
            drop(self.compiling.take());
            self.take_built(true);
            self.end_kernel_builds();
            let _ = self.device.device_wait_idle();
            self.drop_kept_images();
            self.drop_kept_targets();
            self.drop_kept_textures();
            self.drop_kept_tables();
            self.drop_spares();
            for pipeline in self
                .pipelines
                .values()
                .chain(self.ms_pipelines.values())
                .chain(self.zs_pipelines.values())
            {
                self.device.destroy_pipeline(*pipeline, None);
            }
            self.device.destroy_pipeline(self.rows_pipeline, None);
            self.device.destroy_pipeline(self.next_part_pipeline, None);
            self.device.destroy_pipeline_layout(self.rows_layout, None);
            self.device
                .destroy_descriptor_set_layout(self.rows_set_layout, None);
            self.device.destroy_pipeline_layout(self.ms_layout, None);
            self.device
                .destroy_descriptor_set_layout(self.ms_set_layout, None);
            self.device.destroy_shader_module(self.spread, None);
            self.device.destroy_shader_module(self.gather, None);
            for module in [
                self.zs_spread_depth,
                self.zs_spread_stencil,
                self.zs_gather_depth,
                self.zs_gather_stencil,
            ] {
                self.device.destroy_shader_module(module, None);
            }
            for guest in self.guest.values() {
                self.destroy_guest(guest);
            }
            let maker = self.maker();
            for p in self.draws.values() {
                maker.destroy_draw(p);
            }
            for part in maker.parts.take() {
                maker.destroy_part(&part);
            }
            for k in self.kernels.values().chain(self.resuming.values()) {
                self.destroy_kernel(k);
            }
            for window in &self.windows {
                self.device.destroy_buffer(window.buffer, None);
            }
            for memory in &self.memories {
                self.device.free_memory(*memory, None);
            }
            self.device.destroy_pipeline_layout(self.layout, None);
            self.device.destroy_shader_module(self.vert, None);
            self.device.destroy_shader_module(self.vert_layered, None);
            self.device.destroy_shader_module(self.frag, None);
            self.device.destroy_fence(self.fence, None);
            self.device.destroy_query_pool(self.timestamps, None);
            self.device.destroy_command_pool(self.pool, None);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}
