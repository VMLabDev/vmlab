//! Filling the cache of the host's driver beside the jobs (card #3698).
//!
//! The list of the pipelines that guests needed on this machine
//! ([`shader_list`](super::super::shader_list)) says what a macOS desktop will
//! ask for. When the device opens, which for macOS is before the guest runs, a
//! few threads decode and translate each entry again and build its pipeline. A
//! pipeline that the driver's own cache has takes milliseconds. One that it
//! lacks, after a new GPU, a new driver or a new version of our translator,
//! takes seconds, which the guest then does not wait for.
//!
//! - The threads are of low priority ([`NICE`]) and few ([`threads`]), so that
//!   the virtual CPUs and the builds that a job waits for go first. While a job
//!   waits for a build they start none ([`Pause`]).
//! - What they build is destroyed at once. Only the driver's cache keeps it, and
//!   a job never takes a pipeline that was made from the list: what an entry
//!   holds cannot change a picture.
//! - The translation of a long shader is kept for the first job with a program
//!   and bindings that are equal to it ([`Ahead`], card #3729). It is made here,
//!   by the translator, and not read from the entry, so that also this cannot
//!   change a picture.
//! - An entry goes the way of a program of the guest: the decoder, the
//!   translator and the checks of the renderer ([`Host::takes`]). One that they
//!   refuse is thrown away.
//! - An entry has a mark while it is read and built ([`List::mark`]). If the
//!   driver ends the process on it, the next VM throws it away.
//! - A pipeline that a job has built, with a shader of [`FROM_WORDS`] or more, is
//!   written into the list by the same threads.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Condvar, Mutex, OnceLock, PoisonError};
use std::thread::JoinHandle;
use std::time::Instant;

use ash::vk;
use sha2::{Digest, Sha256};
use vmlab_hv_agx::translate::{
    DEPTH_INPUT_BINDING, HEAP_BINDING, INPUT_ATTACHMENT_BINDING, SAMPLER_TABLE_BINDING,
    STENCIL_INPUT_BINDING, TABLE_BINDING, TILE_COPY_BINDING, UNIFORM_BINDING,
};

use super::super::draw::{self, PolygonMode, Shader, Topology};
use super::super::shader_cache::{Ahead, Shared};
use super::super::shader_list::{DrawState, Entry, Guest, HostHalves, List, Mark, Recipe, Slots};
use super::kernels::{BUILD_STACK, Builder, SLOW_BUILD};
use super::{Build, ComputeLimits, Gpu, HostRaster, Maker, Parts, VkResult};

/// From how many words of its longest shader on a pipeline is in the list. The
/// host builds a shorter one in a few milliseconds.
pub(super) const FROM_WORDS: usize = 4096;
/// The threads that fill the cache have this priority: below every virtual CPU
/// and every build of a job, which have 0. Not the idle class, because a thread
/// that holds a lock of the driver has to get on.
pub(super) const NICE: i32 = 10;
/// The highest number of a format of core Vulkan 1.0, the ones that the renderer
/// draws into. A driver may take a number that no version defines for anything.
const LAST_FORMAT: i32 = vk::Format::ASTC_12X12_SRGB_BLOCK.as_raw();

/// How many threads build: one for eight of the host's, and at most four.
pub(super) fn threads() -> usize {
    let cpus = std::thread::available_parallelism().map_or(1, usize::from);
    (cpus / 8).clamp(1, 4)
}

/// What a pipeline is found by: a hash of all of its modules and its state.
type Key = [u8; 32];

fn hash_words(hash: &mut Sha256, words: &[u32]) {
    hash.update((words.len() as u64).to_le_bytes());
    let mut bytes = [0u8; 4096];
    for chunk in words.chunks(bytes.len() / 4) {
        for (to, word) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(chunk) {
            *to = word.to_le_bytes();
        }
        hash.update(&bytes[..4 * chunk.len()]);
    }
}

fn hash_value(hash: &mut Sha256, value: &impl serde::Serialize) {
    let json = serde_json::to_vec(value).expect("numbers have a form in JSON");
    hash.update((json.len() as u64).to_le_bytes());
    hash.update(json);
}

/// The key of a draw's pipeline. `alone`: its fragment shader is compiled alone
/// (G2711), and that part is all that takes the host long, so the key is the
/// part's.
fn draw_key(
    [fs, vs]: [&[u32]; 2],
    slots: &[Slots; 2],
    push: u32,
    state: &DrawState,
    alone: bool,
) -> Key {
    let mut hash = Sha256::new();
    hash.update([u8::from(alone)]);
    hash.update(push.to_le_bytes());
    hash_words(&mut hash, fs);
    hash_value(&mut hash, &slots[0]);
    if alone {
        hash.update(state.samples.to_le_bytes());
    } else {
        hash_words(&mut hash, vs);
        hash_value(&mut hash, &slots[1]);
        hash_value(&mut hash, state);
    }
    hash.finalize().into()
}

fn kernel_key(words: &[u32], slots: &Slots) -> Key {
    let mut hash = Sha256::new();
    hash.update([2]);
    hash_words(&mut hash, words);
    hash_value(&mut hash, slots);
    hash.finalize().into()
}

/// A pipeline of a job.
enum Note {
    Draw {
        /// Of the fragment shader, where there is one, and of the vertex shader.
        recipes: (Option<Arc<Recipe>>, Arc<Recipe>),
        words: [Arc<Vec<u32>>; 2],
        slots: [Slots; 2],
        push: u32,
        state: DrawState,
        alone: bool,
    },
    Kernel {
        recipe: Arc<Recipe>,
        words: Vec<u32>,
        slots: Slots,
    },
}

impl Note {
    fn key(&self) -> Key {
        match self {
            Note::Draw {
                words: [fs, vs],
                slots,
                push,
                state,
                alone,
                ..
            } => draw_key([fs, vs], slots, *push, state, *alone),
            Note::Kernel { words, slots, .. } => kernel_key(words, slots),
        }
    }

    /// `None` where a program is not given by its bytes alone.
    fn entry(self) -> Option<Entry> {
        Some(match self {
            Note::Draw {
                recipes: (fragment, vertex),
                slots: [fs, vs],
                state,
                ..
            } => Entry::Draw {
                vertex: Guest::of(&vertex, vs)?,
                fragment: match fragment {
                    Some(recipe) => Some(Guest::of(&recipe, fs)?),
                    None => None,
                },
                state,
            },
            Note::Kernel { recipe, slots, .. } => Entry::Kernel(Guest::of(&recipe, slots)?),
        })
    }
}

/// A pipeline of a job, for the list once the driver has built it. Dropped, it
/// leaves nothing.
#[must_use]
pub(super) struct Listing {
    notes: Sender<Note>,
    note: Note,
}

impl Listing {
    /// The driver has built it.
    pub(super) fn built(self) {
        let _ = self.notes.send(self.note);
    }
}

/// An entry, translated for this device.
#[expect(clippy::large_enum_variant, reason = "one at a time is in memory")]
enum Made {
    Draw {
        vs: Shader,
        fs: Shader,
        slots: [Slots; 2],
        state: DrawState,
    },
    Kernel {
        words: Vec<u32>,
        slots: Slots,
    },
}

/// Why an entry is not built.
enum Refused {
    /// Its bytes are no program that we take: it goes.
    Bad(String),
    /// This device does not have what it needs. Another one can.
    Device,
}

impl From<String> for Refused {
    fn from(why: String) -> Self {
        Refused::Bad(why)
    }
}

/// The device, for the threads.
struct Host {
    maker: Maker,
    limits: ComputeLimits,
    local_read: bool,
    halves: HostHalves,
    /// The numbers of the formats that it draws into.
    colours: HashSet<i32>,
}

impl Host {
    /// With `ahead` its shaders are kept there for the jobs.
    fn translate(&self, entry: Entry, ahead: Option<&Ahead>) -> Result<Made, Refused> {
        let shader = |guest: &Guest| -> Result<Shader, String> {
            let (program, bindings, made) = guest.translate_program(self.halves)?;
            let shared = Shared {
                spirv: Arc::new(made.spirv),
                interface: Arc::new(made.interface),
                recipe: None,
            };
            if let Some(ahead) = ahead {
                ahead.put(&program, guest.stage(), &bindings, &shared);
            }
            Ok(Shader::translated(&shared, guest.stage(), guest.bindings()))
        };
        match entry {
            Entry::Draw {
                vertex,
                fragment,
                state,
            } => {
                let vs = shader(&vertex)?;
                let mut fs = match &fragment {
                    Some(fragment) => shader(fragment)?,
                    None => Shader::none(),
                };
                fs.writes.clone_from(&state.writes);
                check_state(&state)?;
                let slots = [
                    fragment.map_or_else(Slots::default, |f| f.slots),
                    vertex.slots,
                ];
                slots[0].check_beside(&input_bindings(&fs))?;
                let heap = slots.iter().any(|s| s.heap != 0);
                if !self.takes(&vs, &fs, &state) || heap && !self.maker.features.dynamic_indexing {
                    return Err(Refused::Device);
                }
                Ok(Made::Draw {
                    vs,
                    fs,
                    slots,
                    state,
                })
            }
            Entry::Kernel(kernel) => {
                let t = kernel.translate(self.halves)?;
                let (i, b, limits) = (&t.interface, kernel.bindings(), &self.limits);
                let slots = kernel.slots.clone();
                let mut layout = vec![UNIFORM_BINDING];
                layout.extend(slots.images.iter().chain(&slots.textures));
                layout.extend(&slots.samplers);
                for (count, binding) in [
                    (slots.heap, HEAP_BINDING),
                    (slots.table_images, TABLE_BINDING),
                    (slots.table_samplers, SAMPLER_TABLE_BINDING),
                ] {
                    layout.extend((count != 0).then_some(binding));
                }
                draw::check_layout(&t.spirv, "kernel", 0, &layout)?;
                // As `Dispatches::record` checks a launch.
                let features = &self.maker.features;
                let threads = b.local_size.iter().map(|n| u64::from(*n)).product::<u64>();
                let block = b
                    .imageblock
                    .as_ref()
                    .map_or(0, |i| 16 * u64::from(i.size[0]) * u64::from(i.size[1]));
                let shared = u64::from(b.local_bytes).next_multiple_of(4)
                    + block
                    + u64::from(i.exchange_bytes);
                let group = vmlab_hv_agx::translate::host_group(b.local_size);
                let fits = (0..3).all(|d| group[d] <= limits.size[d])
                    && threads <= u64::from(limits.invocations)
                    && shared <= u64::from(limits.shared);
                if !fits
                    || (i.computed || i.sampler_per_thread) && !features.computed
                    || i.sample_offsets && !features.sample_offsets
                    || !slots.images.is_empty() && !features.storage_without_format
                    || slots.heap != 0 && !features.dynamic_indexing
                {
                    return Err(Refused::Device);
                }
                Ok(Made::Kernel {
                    words: t.spirv,
                    slots,
                })
            }
        }
    }

    /// Whether the renderer draws such a draw on this device and does not refuse
    /// it by name (`Gpu::render`): a module that asks for what the device lacks
    /// does not go to the driver.
    fn takes(&self, vs: &Shader, fs: &Shader, state: &DrawState) -> bool {
        let f = &self.maker.features;
        let either = |of: fn(&Shader) -> bool| of(vs) || of(fs);
        let rectangles = state.topology == Topology::Rectangles;
        let geometry = 4 + vs.varyings.len() + usize::from(vs.layer);
        let needs = [
            (state.depth_clamp, f.depth_clamp),
            (state.depth_clip == state.depth_clamp, f.depth_clip_enable),
            (state.bresenham, f.bresenham),
            (state.polygon != PolygonMode::Fill, f.fill_non_solid),
            (state.provoking_last, f.provoking_last),
            (either(|s| s.layer), f.output_layer),
            (
                !fs.attachments.is_empty() || fs.depth_input || fs.stencil_input,
                self.local_read,
            ),
            (
                either(|s| s.computed_push || s.sampler_per_thread),
                f.computed,
            ),
            (either(|s| s.sample_offsets), f.sample_offsets),
            (fs.quad_swaps, f.quad_swaps),
            (
                fs.primitive_id || fs.planes.is_some() || rectangles,
                f.primitive_id,
            ),
            (fs.stencil_ref, f.stencil_export),
            (stores(vs) || vs.point_check, f.vertex_stores),
            (stores(fs) || fs.call_check, f.fragment_stores),
        ];
        needs.iter().all(|(needed, there)| !needed || *there)
            && vs.clip_distances <= f.clip_distances
            && (!rectangles
                || geometry as u32 <= f.geometry_components
                    && (!vs.layer || vs.layer_varying.is_some()))
            && state.formats.iter().all(|c| self.colours.contains(c))
    }

    fn alone(&self, fs: &Shader) -> bool {
        let Maker {
            features,
            part_from,
            ..
        } = &self.maker;
        features.pipeline_parts && !fs.is_none() && fs.spirv.len() >= *part_from
    }

    fn key(&self, made: &Made) -> Key {
        match made {
            Made::Draw {
                vs,
                fs,
                slots,
                state,
            } => {
                let push = draw::push_bytes(vs, fs);
                draw_key([&fs.spirv, &vs.spirv], slots, push, state, self.alone(fs))
            }
            Made::Kernel { words, slots } => kernel_key(words, slots),
        }
    }

    /// Build the pipeline and throw it away.
    ///
    /// # Safety
    ///
    /// The device lives until the call is over.
    unsafe fn build(&self, made: &Made) -> VkResult<()> {
        match made {
            Made::Draw {
                vs,
                fs,
                slots,
                state,
            } => {
                // Its shared part is its own: no draw may link one that was made
                // from the list.
                let maker = Maker {
                    parts: Arc::new(Parts::new(1)),
                    ..self.maker.clone()
                };
                let raster = HostRaster {
                    depth_clip: state.depth_clip,
                    depth_clamp: state.depth_clamp,
                    bresenham: state.bresenham,
                    discard: state.discard,
                    polygon: match state.polygon {
                        PolygonMode::Fill => vk::PolygonMode::FILL,
                        PolygonMode::Line => vk::PolygonMode::LINE,
                        PolygonMode::Point => vk::PolygonMode::POINT,
                    },
                    lines: None,
                };
                let formats: Vec<_> = state
                    .formats
                    .iter()
                    .map(|f| vk::Format::from_raw(*f))
                    .collect();
                // SAFETY: the function's contract; no command names the pipeline.
                unsafe {
                    let made = maker.draw_pipeline(
                        vs,
                        fs,
                        slots,
                        &formats,
                        (
                            vk::Format::from_raw(state.depth),
                            vk::Format::from_raw(state.stencil),
                        ),
                        state.topology,
                        state.restart,
                        draw::push_bytes(vs, fs),
                        state.provoking_last,
                        !state.probe,
                        state.samples,
                        raster,
                    );
                    let made = made.map(|p| maker.destroy_draw(&p));
                    for part in maker.parts.take() {
                        maker.destroy_part(&part);
                    }
                    made
                }
            }
            Made::Kernel { words, slots } => {
                let builder = Builder {
                    device: &self.maker.device,
                    fused_fma: self.maker.features.fused_fma,
                    float_preserve: self.maker.features.float_preserve,
                    stage_samplers: self.maker.features.stage_samplers,
                };
                // SAFETY: as above.
                unsafe { builder.build(words, slots).map(|k| builder.destroy(&k)) }
            }
        }
    }

    /// Read and translate the entry at `path`; one that is refused goes. Its mark
    /// stays until the caller is done with it.
    fn read(&self, list: &List, path: &Path, ahead: Option<&Ahead>) -> Option<(Made, Mark)> {
        let mark = list
            .mark(path)
            .inspect_err(|why| {
                log::debug!("apple/agx: an entry of the pipeline list has no mark: {why}");
            })
            .ok()?;
        let entry = list.read(path)?;
        let made = catch_unwind(AssertUnwindSafe(|| self.translate(entry, ahead)));
        match made.unwrap_or_else(|_| Err(Refused::Bad("the translator panicked".into()))) {
            Ok(made) => Some((made, mark)),
            Err(Refused::Device) => None,
            Err(Refused::Bad(why)) => {
                log::warn!("apple/agx: an entry of the pipeline list is thrown away: {why}");
                list.drop_entry(path);
                None
            }
        }
    }
}

/// Whether `s` stores, as the renderer's checks take it.
fn stores(s: &Shader) -> bool {
    s.stores || s.writes_memory || s.steps || s.computed_push || s.texture_check
}

/// The bindings of what the fragment shader `fs` reads of its render pass.
fn input_bindings(fs: &Shader) -> Vec<u32> {
    let inputs = fs
        .attachments
        .iter()
        .map(|rt| INPUT_ATTACHMENT_BINDING + rt);
    let copies = fs.tile_copies.iter().map(|rt| TILE_COPY_BINDING + rt);
    let tests = [
        (fs.depth_input, DEPTH_INPUT_BINDING),
        (fs.stencil_input, STENCIL_INPUT_BINDING),
    ];
    let tests = tests.into_iter().filter_map(|(on, at)| on.then_some(at));
    inputs.chain(copies).chain(tests).collect()
}

/// The numbers of an entry that go to the driver as they are.
fn check_state(state: &DrawState) -> Result<(), String> {
    let zs = |f: i32, none_or: [vk::Format; 2]| {
        f == 0 || none_or.map(vk::Format::as_raw).contains(&f) || {
            f == vk::Format::D32_SFLOAT_S8_UINT.as_raw()
        }
    };
    let depth = zs(state.depth, [vk::Format::D32_SFLOAT, vk::Format::D16_UNORM]);
    let stencil = zs(state.stencil, [vk::Format::S8_UINT; 2]);
    if state.formats.len() > 8
        || !depth
        || !stencil
        || ![1, 2, 4].contains(&state.samples)
        || state.writes.len() > 64
    {
        return Err("a state that no draw has".into());
    }
    Ok(())
}

/// The threads of a device, until it goes.
pub(super) struct Fill {
    stop: Arc<AtomicBool>,
    notes: Option<Sender<Note>>,
    keeper: Option<JoinHandle<()>>,
    pause: Arc<Pause>,
    /// [`FROM_WORDS`], less in a test.
    from: usize,
    /// How many pipelines of the list were built, once all are, for a test.
    #[cfg(test)]
    filled: Arc<OnceLock<usize>>,
}

impl Drop for Fill {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.notes = None;
        if let Some(keeper) = self.keeper.take() {
            let _ = keeper.join();
        }
    }
}

/// The builds that jobs wait for now. The filler starts none beside them: on one
/// GPU four builds of the filler made one of a job take twice its time.
#[derive(Default)]
struct Pause {
    waited: Mutex<usize>,
    over: Condvar,
}

impl Pause {
    /// Return once no job waits for a build, or `stop` is set.
    fn wait(&self, stop: &AtomicBool) {
        let mut waited = locked(&self.waited);
        while *waited != 0 && !stop.load(Ordering::Relaxed) {
            let again = std::time::Duration::from_millis(100);
            waited = self
                .over
                .wait_timeout(waited, again)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }
}

/// A build that a job waits for, until it is dropped.
pub(super) struct Waited(Arc<Pause>);

impl Waited {
    fn new(pause: &Arc<Pause>) -> Self {
        *locked(&pause.waited) += 1;
        Self(pause.clone())
    }
}

impl Drop for Waited {
    fn drop(&mut self) {
        let mut waited = locked(&self.0.waited);
        *waited -= 1;
        if *waited == 0 {
            self.0.over.notify_all();
        }
    }
}

/// An entry that is to be built.
struct Task {
    path: PathBuf,
    key: Key,
    words: usize,
}

/// What the builders share.
struct Filling {
    host: Host,
    list: List,
    stop: Arc<AtomicBool>,
    pause: Arc<Pause>,
    tasks: Vec<Task>,
    next: AtomicUsize,
    /// The pipelines that jobs built themselves by now.
    taken: Mutex<HashSet<Key>>,
    started: Instant,
    /// The builders that are not done, and what they did: the pipelines, those
    /// that took longer than [`SLOW_BUILD`], and the time of these in ms.
    left: AtomicUsize,
    built: AtomicUsize,
    slow: AtomicUsize,
    slow_ms: AtomicUsize,
    filled: Arc<OnceLock<usize>>,
}

fn locked<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Filling {
    /// Build one entry after the other.
    fn work(&self) {
        while !self.stop.load(Ordering::Relaxed)
            && let Some(task) = self.tasks.get(self.next.fetch_add(1, Ordering::Relaxed))
        {
            if locked(&self.taken).contains(&task.key) {
                continue;
            }
            let Some((made, _mark)) = self.host.read(&self.list, &task.path, None) else {
                continue;
            };
            self.pause.wait(&self.stop);
            let started = Instant::now();
            // SAFETY: the device's drop waits for this thread first.
            let result = unsafe { self.host.build(&made) };
            let took = started.elapsed();
            if let Err(why) = result {
                log::debug!("apple/agx: an entry of the pipeline list is not built: {why}");
                continue;
            }
            self.built.fetch_add(1, Ordering::Relaxed);
            if took > SLOW_BUILD {
                self.slow.fetch_add(1, Ordering::Relaxed);
                self.slow_ms
                    .fetch_add(took.as_millis() as usize, Ordering::Relaxed);
                log::debug!(
                    "apple/agx: a pipeline of the list was built in {} ms: {} words",
                    took.as_millis(),
                    task.words
                );
            }
        }
        if self.left.fetch_sub(1, Ordering::AcqRel) == 1 && !self.stop.load(Ordering::Relaxed) {
            log::info!(
                "apple/agx: the host's shader cache is filled after {:.1} s: {} pipelines of the list, {} of them were not in it ({} ms of builds)",
                self.started.elapsed().as_secs_f32(),
                self.built.load(Ordering::Relaxed),
                self.slow.load(Ordering::Relaxed),
                self.slow_ms.load(Ordering::Relaxed),
            );
            let _ = self.filled.set(self.built.load(Ordering::Relaxed));
        }
    }
}

/// Translate every entry of the list for its key, build them all, and write what
/// the jobs build into the list, until the device goes.
fn keep(
    host: Host,
    list: List,
    (stop, pause): (Arc<AtomicBool>, Arc<Pause>),
    notes: Receiver<Note>,
    filled: Arc<OnceLock<usize>>,
    ahead: Arc<Ahead>,
) {
    // SAFETY: a plain call; 0 is this thread, whose threads take its priority.
    unsafe { libc::setpriority(libc::PRIO_PROCESS, 0, NICE) };
    let started = Instant::now();
    let mut known: HashMap<Key, Option<PathBuf>> = HashMap::new();
    let mut tasks = Vec::new();
    for path in list.paths() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        let Some((made, _mark)) = host.read(&list, &path, Some(&ahead)) else {
            continue;
        };
        let words = match &made {
            Made::Draw { vs, fs, .. } => vs.spirv.len().max(fs.spirv.len()),
            Made::Kernel { words, .. } => words.len(),
        };
        let key = host.key(&made);
        if known.insert(key, Some(path.clone())).is_some() {
            // The same pipeline from two VMs, or from two places of one program:
            // the list goes from the newest to the oldest.
            known.insert(key, None);
            list.drop_entry(&path);
            continue;
        }
        tasks.push(Task { path, key, words });
    }
    // The longest first, as they take the host longest.
    tasks.sort_by_key(|t| std::cmp::Reverse(t.words));
    let count = threads().min(tasks.len().max(1));
    log::info!(
        "apple/agx: {} pipelines in the list, read in {} ms: {count} threads fill the host's shader cache",
        tasks.len(),
        started.elapsed().as_millis()
    );
    let (waiting, bytes) = ahead.len();
    log::info!(
        "apple/agx: {waiting} translations of {} MiB wait for the first job with their shader",
        bytes >> 20
    );
    drop(ahead);
    let shared = Arc::new(Filling {
        host,
        list,
        stop,
        pause,
        tasks,
        next: AtomicUsize::new(0),
        taken: Mutex::default(),
        started,
        left: AtomicUsize::new(count),
        built: AtomicUsize::new(0),
        slow: AtomicUsize::new(0),
        slow_ms: AtomicUsize::new(0),
        filled,
    });
    let builders: Vec<_> = (0..count)
        .filter_map(|_| {
            let shared = shared.clone();
            let named = std::thread::Builder::new().name("agx-fill".into());
            let started = named.stack_size(BUILD_STACK).spawn(move || shared.work());
            started.ok()
        })
        .collect();
    for note in notes {
        let key = note.key();
        locked(&shared.taken).insert(key);
        match known.get(&key) {
            Some(Some(path)) => {
                shared.list.used(path);
                known.insert(key, None);
            }
            Some(None) => {}
            None => {
                known.insert(key, None);
                let Some(entry) = note.entry() else { continue };
                if let Err(why) = shared.list.write(&entry) {
                    log::debug!("apple/agx: a pipeline is not in the list: {why}");
                }
            }
        }
    }
    for builder in builders {
        let _ = builder.join();
    }
}

impl Gpu {
    /// Fill the driver's cache from the list in `dir`, and keep the list. The
    /// long translations go to `ahead`.
    pub(super) fn fill_from(&mut self, dir: &Path, from: usize, ahead: Arc<Ahead>) {
        let list = match List::open(dir) {
            Ok(list) => list,
            Err(why) => {
                log::warn!(
                    "apple/agx: no list of pipelines in {}: {why}",
                    dir.display()
                );
                return;
            }
        };
        let colours = (1..=LAST_FORMAT).filter(|f| {
            // SAFETY: a query of this live instance's physical device.
            let props = unsafe {
                self.instance
                    .get_physical_device_format_properties(self.physical, vk::Format::from_raw(*f))
            };
            let drawn = vk::FormatFeatureFlags::COLOR_ATTACHMENT;
            props.optimal_tiling_features.contains(drawn)
        });
        let features = self.features;
        let host = Host {
            maker: self.maker(),
            limits: self.limits,
            local_read: self.local_read,
            halves: HostHalves {
                halves: features.native_halves,
                half_fma: features.native_half_fma,
                quads: features.quad_swaps,
            },
            // A pass has no attachment at an index that no draw writes.
            colours: colours.chain([0]).collect(),
        };
        let (notes, taken) = channel();
        let (stop, filled) = (Arc::new(AtomicBool::new(false)), Arc::default());
        let pause = Arc::<Pause>::default();
        let (stopped, counted) = ((stop.clone(), pause.clone()), Arc::clone(&filled));
        let keeper = std::thread::Builder::new()
            .name("agx-list".into())
            .stack_size(BUILD_STACK)
            .spawn(move || keep(host, list, stopped, taken, counted, ahead));
        self.fill = keeper.ok().map(|keeper| Fill {
            stop,
            notes: Some(notes),
            keeper: Some(keeper),
            pause,
            from,
            #[cfg(test)]
            filled,
        });
    }

    /// What tells the threads of a pipeline whose longest shader has `words`,
    /// `None` when it is not for the list.
    fn listing(&self, words: usize, note: impl FnOnce() -> Option<Note>) -> Option<Listing> {
        let fill = self.fill.as_ref().filter(|fill| words >= fill.from)?;
        Some(Listing {
            notes: fill.notes.clone()?,
            note: note()?,
        })
    }

    /// A job waits for a build until this is dropped.
    pub(super) fn waited(&self) -> Option<Waited> {
        self.fill.as_ref().map(|fill| Waited::new(&fill.pause))
    }

    /// The pipeline of `build`, which a job needs.
    pub(super) fn draw_listing(
        &self,
        build: &Build,
        formats: &[vk::Format],
        zs: (vk::Format, vk::Format),
        samples: u32,
    ) -> Option<Listing> {
        let (vs, fs, k) = (build.vs, build.fs, &build.key);
        let raster = &k.10;
        if raster.lines.is_some() {
            return None;
        }
        self.listing(vs.spirv.len().max(fs.spirv.len()), || {
            Some(Note::Draw {
                recipes: (
                    match fs.is_none() {
                        true => None,
                        false => Some(fs.recipe.clone()?),
                    },
                    vs.recipe.clone()?,
                ),
                words: [fs.spirv.clone(), vs.spirv.clone()],
                slots: build.slots.clone(),
                push: k.6,
                state: DrawState {
                    formats: formats.iter().map(|f| f.as_raw()).collect(),
                    depth: zs.0.as_raw(),
                    stencil: zs.1.as_raw(),
                    topology: build.topology,
                    restart: k.5,
                    provoking_last: k.7,
                    probe: k.8,
                    samples,
                    polygon: match raster.polygon {
                        vk::PolygonMode::LINE => PolygonMode::Line,
                        vk::PolygonMode::POINT => PolygonMode::Point,
                        _ => PolygonMode::Fill,
                    },
                    depth_clip: raster.depth_clip,
                    depth_clamp: raster.depth_clamp,
                    bresenham: raster.bresenham,
                    discard: raster.discard,
                    writes: fs.writes.clone(),
                },
                alone: self.features.pipeline_parts
                    && !fs.is_none()
                    && fs.spirv.len() >= self.part_from,
            })
        })
    }

    /// The driver has built the kernel `words` for a job.
    pub(super) fn kernel_built(&self, recipe: &Arc<Recipe>, words: &[u32], slots: Slots) {
        let listing = self.listing(words.len(), || {
            Some(Note::Kernel {
                recipe: recipe.clone(),
                words: words.to_vec(),
                slots,
            })
        });
        if let Some(listing) = listing {
            listing.built();
        }
    }
}

#[cfg(test)]
impl Fill {
    /// Wait until the list is built: how many pipelines were.
    pub(super) fn wait(&self) -> usize {
        let until = Instant::now() + std::time::Duration::from_secs(300);
        loop {
            if let Some(built) = self.filled.get() {
                return *built;
            }
            assert!(Instant::now() < until, "the cache is not filled");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use vmlab_hv_agx::translate::{Bindings, Stage};

    /// The filler goes on when the last build that a job waits for is over, or
    /// when the device goes.
    #[test]
    fn the_filler_waits_for_the_builds_of_the_jobs() {
        let (pause, stop) = (Arc::<Pause>::default(), Arc::new(AtomicBool::new(false)));
        pause.wait(&stop);
        let builds = [Waited::new(&pause), Waited::new(&pause)];
        let (done, over) = channel();
        let filler = {
            let (pause, stop) = (pause.clone(), stop.clone());
            std::thread::spawn(move || {
                pause.wait(&stop);
                done.send(()).unwrap();
            })
        };
        let [one, two] = builds;
        drop(one);
        assert!(over.recv_timeout(Duration::from_millis(250)).is_err());
        drop(two);
        over.recv_timeout(Duration::from_secs(30)).unwrap();
        filler.join().unwrap();
        let _never_over = Waited::new(&pause);
        stop.store(true, Ordering::Relaxed);
        pause.wait(&stop);
    }

    /// Only a pipeline that the driver has built comes into the list. One whose
    /// build failed, or ended its thread, leaves nothing.
    #[test]
    fn a_pipeline_is_listed_after_its_build() {
        let (notes, taken) = channel();
        let listing = |word| Listing {
            notes: notes.clone(),
            note: Note::Kernel {
                recipe: Arc::new(Recipe {
                    program: Arc::default(),
                    stage: Stage::Kernel,
                    bindings: Bindings::default(),
                }),
                words: vec![word],
                slots: Slots::default(),
            },
        };
        drop(listing(1));
        let ends = listing(2);
        let ended = std::thread::spawn(move || {
            let _ends = ends;
            panic!("a test ends the thread");
        });
        assert!(ended.join().is_err());
        listing(3).built();
        drop(notes);
        let told: Vec<_> = taken.iter().map(|n| n.key()).collect();
        assert_eq!(told, [kernel_key(&[3], &Slots::default())]);
    }

    /// Two modules that differ in one word, wherever it is, and two pipelines
    /// that differ in their descriptors or their state alone have keys of their
    /// own.
    #[test]
    fn a_word_or_the_state_makes_another_key() {
        let state = DrawState {
            formats: vec![37],
            depth: 0,
            stencil: 0,
            topology: Topology::Rectangles,
            restart: false,
            provoking_last: false,
            probe: false,
            samples: 1,
            polygon: PolygonMode::Fill,
            depth_clip: true,
            depth_clamp: false,
            bresenham: false,
            discard: false,
            writes: Vec::new(),
        };
        let words = vec![7u32; 3000];
        let slots = [Slots::default(), Slots::default()];
        let key = |fs: &[u32], vs: &[u32], slots: &[Slots; 2], push, state: &DrawState| {
            draw_key([fs, vs], slots, push, state, false)
        };
        let mut keys = vec![
            key(&words, &words, &slots, 0, &state),
            key(&words, &words, &slots, 16, &state),
            // The same words, cut at another place.
            key(&words[1..], &[&words[..], &[7]].concat(), &slots, 0, &state),
            kernel_key(&words, &slots[0]),
        ];
        for at in [0, 1023, 1024, 2999] {
            let mut other = words.clone();
            other[at] ^= 1;
            keys.push(key(&other, &words, &slots, 0, &state));
            keys.push(key(&words, &other, &slots, 0, &state));
            keys.push(kernel_key(&other, &slots[0]));
        }
        let heap = Slots {
            heap: 1,
            ..Slots::default()
        };
        keys.push(kernel_key(&words, &heap));
        keys.push(key(&words, &words, &[heap, Slots::default()], 0, &state));
        for change in [
            |s: &mut DrawState| s.samples = 4,
            |s: &mut DrawState| s.probe = true,
            |s: &mut DrawState| s.formats = vec![44],
            |s: &mut DrawState| s.writes = vec![(0, 1)],
            |s: &mut DrawState| s.discard = true,
        ] {
            let mut other = state.clone();
            change(&mut other);
            keys.push(key(&words, &words, &slots, 0, &other));
        }
        let all: HashSet<Key> = keys.iter().copied().collect();
        assert_eq!(all.len(), keys.len());
    }
}
