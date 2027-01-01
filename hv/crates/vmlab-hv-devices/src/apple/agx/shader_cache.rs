//! The decoded programs and the translations of the shaders of fragment
//! jobs, kept from one job to the next (card #2998), as
//! [`compute::KernelCache`](super::compute::KernelCache) keeps those of the
//! kernels (GZ19b). A program is found by its bytes, wherever they are: the
//! same bytes decode to the same program, and a process's copy of a program
//! is at an address of its own. A translation is found by all that it
//! depends on: the program, the stage and the bindings.
//!
//! What a job reads from its memory besides the code (its uniforms, its
//! descriptors, the run of a program past
//! [`MAX_CODE`](super::background::MAX_CODE)) is read again at every job.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, PoisonError};

use vmlab_hv_agx::isa::Instr;
use vmlab_hv_agx::program::Program;
use vmlab_hv_agx::translate::general::{General, forms, lower};
use vmlab_hv_agx::translate::{
    self, Bindings, Computed, Interface, Stage, TilePlace, TranslateError, Translation, ZsTests,
};

use super::background::{self, Code};
use super::general;
use super::prepared::{Origin, Prepared};
use super::shader_list::{HostHalves, Recipe};
use super::target::UscList;
use super::uat::{self, UserVm};

/// The most programs, and the most translations, that are kept (GR8).
pub const MAX_KEPT: usize = 1024;
/// The most translations of end-of-tile programs that are kept: apart from the
/// others, as their bindings hold the values of the uniforms.
pub const MAX_KEPT_STORES: usize = 16;
/// The most host memory that the programs take, and the translations
/// (GR8). A long shader of 27.3.1 takes about 6 MiB with its module, and its
/// desktop has more than 60 of them: with 128 MiB one in six was translated
/// again (G2674, card #3645).
pub const MAX_KEPT_BYTES: usize = 768 << 20;
/// The most host memory that the translations take that are made ahead of the
/// jobs, and from how many words of its module on one is kept: the translator
/// makes a shorter one in about 4 ms (card #3729).
pub const MAX_AHEAD_BYTES: usize = 384 << 20;
pub const AHEAD_FROM_WORDS: usize = 16 << 10;
/// What a decoded instruction takes on the host with its lists, about.
const INSTR_BYTES: usize = 512;

fn program_bytes(p: &Program) -> usize {
    let count = |code: &Vec<Instr>| code.len();
    (p.main.len() + p.preamble.as_ref().map_or(0, count)) * INSTR_BYTES
}

/// A program with what it was decoded from, which goes only with it.
fn kept_bytes(p: &Prepared) -> usize {
    program_bytes(p) + p.origin().map_or(0, Origin::host_bytes)
}

/// Items with their sizes, the one used last at the back; past a bound the
/// front goes.
struct Kept<T> {
    items: VecDeque<(usize, T)>,
    bytes: usize,
}

impl<T> Default for Kept<T> {
    fn default() -> Self {
        Self {
            items: VecDeque::new(),
            bytes: 0,
        }
    }
}

impl<T> Kept<T> {
    /// The one used last of those that `is` takes.
    fn find(&mut self, is: impl FnMut(&(usize, T)) -> bool) -> Option<&T> {
        let at = self.items.iter().rposition(is)?;
        let item = self.items.remove(at)?;
        self.items.push_back(item);
        self.items.back().map(|(_, item)| item)
    }

    fn keep(&mut self, most: usize, bytes: usize, item: T) {
        if bytes > MAX_KEPT_BYTES {
            return;
        }
        self.items.push_back((bytes, item));
        self.bytes += bytes;
        while self.items.len() > most || self.bytes > MAX_KEPT_BYTES {
            let Some((gone, _)) = self.items.pop_front() else {
                break;
            };
            self.bytes -= gone;
        }
    }
}

struct Decoded {
    code: Arc<Code>,
    /// G2210: the functions that its calls through a register may reach, by
    /// their addresses from the USC base, and where the program was, from
    /// which the places of its functions in `code` count.
    chosen: Vec<u32>,
    shader: Option<u32>,
    program: Arc<Prepared>,
    long: bool,
}

struct Translated<T> {
    program: Arc<Prepared>,
    stage: Stage,
    /// Without the two of [`Self::read`].
    bindings: Bindings,
    read: Read,
    made: T,
}

/// The bindings that change from one pass to the next and that few programs
/// read: the values with which a translation was made, `None` where it did not
/// read them, so that every value gives the same one (G2674, card #3645).
struct Read {
    tile_place: Option<Option<TilePlace>>,
    zs_tests: Option<Option<ZsTests>>,
}

/// `bindings` without those of [`Read`].
fn without_read(bindings: &Bindings) -> Bindings {
    Bindings {
        tile_place: None,
        zs_tests: None,
        ..bindings.clone()
    }
}

impl<T> Translated<T> {
    /// Whether it was made of the same: mostly the very program, which is
    /// then not read.
    /// `rest`: `bindings` [`without_read`].
    fn is(
        &self,
        program: &Arc<Prepared>,
        stage: Stage,
        bindings: &Bindings,
        rest: &Bindings,
    ) -> bool {
        let Read {
            tile_place,
            zs_tests,
        } = self.read;
        self.stage == stage
            && tile_place.is_none_or(|p| p == bindings.tile_place)
            && zs_tests.is_none_or(|t| t == bindings.zs_tests)
            && self.bindings == *rest
            && (Arc::ptr_eq(&self.program, program) || **self.program == ***program)
    }
}

/// A translation, shared with the cache.
#[derive(Clone, Debug)]
pub struct Shared {
    pub spirv: Arc<Vec<u32>>,
    pub interface: Arc<Interface>,
    /// What it was made of, for the list of pipelines (card #3698).
    pub recipe: Option<Arc<Recipe>>,
}

/// What a translation read of the bindings that change from pass to pass.
fn read_of(interface: &Interface, bindings: &Bindings) -> Read {
    Read {
        tile_place: interface.reads_tile_place.then_some(bindings.tile_place),
        zs_tests: interface.reads_zs_tests.then_some(bindings.zs_tests),
    }
}

/// Translations that no job asked for yet (card #3729): the threads that fill
/// the cache of the host's driver translate the shaders that guests needed
/// before, and the first job with a long one took about 125 ms to do it again,
/// with the guest waiting.
///
/// A job takes one only for a program, a stage and bindings that are equal to
/// its own, as it takes one of [`ShaderCache`]. The translator made it here from
/// these, so it is what the job would make.
pub struct Ahead {
    kept: Mutex<Vec<Translated<Shared>>>,
    from: usize,
}

impl Default for Ahead {
    fn default() -> Self {
        Self::of_words(AHEAD_FROM_WORDS)
    }
}

impl Ahead {
    /// For modules of `from` words or more, [`AHEAD_FROM_WORDS`] but for a test.
    pub fn of_words(from: usize) -> Self {
        Self {
            kept: Mutex::default(),
            from,
        }
    }

    /// Keep the translation of `program`, unless it is short, there already or
    /// there is no room.
    pub fn put(&self, program: &Arc<Prepared>, stage: Stage, bindings: &Bindings, made: &Shared) {
        if made.spirv.len() < self.from {
            return;
        }
        let rest = without_read(bindings);
        let bytes = |p: &Prepared, words: &[u32]| kept_bytes(p) + words.len() * 4;
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let had: usize = kept.iter().map(|t| bytes(&t.program, &t.made.spirv)).sum();
        if had + bytes(program, &made.spirv) > MAX_AHEAD_BYTES
            || kept.iter().any(|t| t.is(program, stage, bindings, &rest))
        {
            return;
        }
        kept.push(Translated {
            program: program.clone(),
            stage,
            bindings: rest,
            read: read_of(&made.interface, bindings),
            made: made.clone(),
        });
    }

    /// The translation of the same, which is then a job's.
    fn take(
        &self,
        program: &Arc<Prepared>,
        stage: Stage,
        bindings: &Bindings,
        rest: &Bindings,
    ) -> Option<Shared> {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let at = kept
            .iter()
            .position(|t| t.is(program, stage, bindings, rest))?;
        Some(kept.swap_remove(at).made)
    }

    /// How many wait, and the bytes of their modules.
    pub fn len(&self) -> (usize, usize) {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        let words: usize = kept.iter().map(|t| t.made.spirv.len()).sum();
        (kept.len(), words * 4)
    }
}

/// What the translation of an end-of-tile program gives, also a refusal: the
/// generic one of Apple's driver is refused at each job and run instead.
pub type StoreMade = Arc<Result<Translation, TranslateError>>;

/// What the cache did, for the tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Programs decoded, and programs taken from the cache.
    pub decoded: u64,
    pub programs: u64,
    /// Shaders translated, and translations taken from the cache.
    pub translated: u64,
    pub translations: u64,
    /// Of those translated, the ones that were made ahead ([`Ahead`]).
    pub ahead: u64,
    /// Shaders that the general one ran in the place of a translation (card
    /// #3736).
    pub general: u64,
    /// End-of-tile programs translated or refused, and those taken from the
    /// cache.
    pub stores_made: u64,
    pub stores: u64,
}

/// The shaders of the fragment jobs so far.
#[derive(Default)]
pub struct ShaderCache {
    programs: Kept<Decoded>,
    translations: Kept<Translated<Shared>>,
    stores: Kept<Translated<StoreMade>>,
    /// The programs as data of the general shader, `None` for a refusal.
    lowered: Kept<Translated<Option<Arc<General>>>>,
    /// The general shader of the open device (card #3736): `None` without its
    /// switch.
    pub general: Option<Arc<general::Set>>,
    /// The instructions of the long fragment programs that were refused for the
    /// kind of their draw, each named once.
    other_kinds: std::collections::BTreeSet<usize>,
    /// The pass whose draws are planned.
    pub pass: general::PassSize,
    /// The time of the job for the records of programs.
    pub records_ns: u64,
    /// What the threads of the shader list made ahead.
    pub ahead: Arc<Ahead>,
    /// The host's device converts halves itself
    /// ([`Bindings::native_halves`]): false until the device is open.
    pub native_halves: bool,
    /// And has a fused multiply-add of them ([`Bindings::native_half_fma`]).
    pub native_half_fma: bool,
    /// The host's device exchanges values in a quad ([`Bindings::quads`]):
    /// false until the device is open.
    pub quads: bool,
    /// G2551 (card #3640): the render targets that the fragment shader refused
    /// last holds as sRGB in the tile, where nothing before it said so.
    pub srgb: Vec<u32>,
    /// A program was refused whose copies of a function are named apart from
    /// now on ([`Prepared::take_copies_apart`]): the job can start again.
    pub again: bool,
    counts: Counts,
}

impl ShaderCache {
    /// What the bindings of a draw's shader take of the device.
    pub fn host(&self) -> HostHalves {
        HostHalves {
            halves: self.native_halves,
            half_fma: self.native_half_fma,
            quads: self.quads,
        }
    }

    /// The program that `list` names at the USC base `base`, when one of
    /// the same bytes is kept, and whether it is past
    /// [`MAX_CODE`](background::MAX_CODE). `chosen`: the functions that its
    /// calls through a register may reach (G2210), or `None` for those that it
    /// was kept with last. They are given back with it.
    pub fn program(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        base: u64,
        list: &UscList,
        chosen: Option<&[u32]>,
    ) -> Option<(Arc<Prepared>, bool, Vec<u32>)> {
        let main = base.wrapping_add(u64::from(list.shader?));
        let preamble = list.preshader.map(|at| base.wrapping_add(u64::from(at)));
        // The first bytes rule out most of the others with one read.
        let mut head = [0u8; 16];
        let room = (uat::PAGE - (main & (uat::PAGE - 1))) as usize;
        let head = &mut head[..room.min(16)];
        users.read(slot, main, head).ok()?;
        let head = &*head;
        let found = self.programs.find(|(_, d)| {
            let n = head.len().min(d.code.main.len());
            d.code.main[..n] == head[..n]
                && background::same_bytes(users, slot, main, &d.code.main)
                && match (preamble, &d.code.preamble) {
                    (Some(va), Some(bytes)) => background::same_bytes(users, slot, va, bytes),
                    (None, None) => true,
                    _ => false,
                }
                && (d.chosen.is_empty() || d.shader == list.shader)
                && chosen.is_none_or(|c| c == d.chosen)
                && d.code.same_functions(users, slot, main)
        })?;
        self.counts.programs += 1;
        Some((found.program.clone(), found.long, found.chosen.clone()))
    }

    /// Keep `program`, decoded from `code`; `long`: it is past
    /// [`MAX_CODE`](background::MAX_CODE).
    pub fn keep(&mut self, program: Program, code: Code, long: bool) -> Arc<Prepared> {
        self.keep_chosen(program, code, long, &[], None)
    }

    /// [`ShaderCache::keep`] of the program at `shader` from the USC base whose
    /// calls through a register may reach the functions `chosen` (G2210).
    pub fn keep_chosen(
        &mut self,
        program: Program,
        code: Code,
        long: bool,
        chosen: &[u32],
        shader: Option<u32>,
    ) -> Arc<Prepared> {
        self.counts.decoded += 1;
        // The program as a draw takes it is kept with it; of a long one only
        // the case that a job reaches is taken.
        let copies = if long { 1 } else { 2 };
        let bytes = copies * program_bytes(&program) + code.host_bytes();
        let code = Arc::new(code);
        let program = Arc::new(match shader {
            Some(shader) => Prepared::decoded(
                program,
                Origin {
                    code: code.clone(),
                    shader,
                    chosen: chosen.to_vec(),
                    taker: None,
                    reached: None,
                },
            ),
            None => Prepared::from(program),
        });
        self.programs.keep(
            MAX_KEPT,
            bytes,
            Decoded {
                code,
                chosen: chosen.to_vec(),
                shader,
                program: program.clone(),
                long,
            },
        );
        program
    }

    /// The translation of `program` for `stage` with `bindings`, which
    /// depends on nothing else: the one kept, or made and kept. A refusal is
    /// not kept.
    pub fn translate(
        &mut self,
        program: &Arc<Prepared>,
        stage: Stage,
        bindings: &Bindings,
    ) -> Result<Shared, TranslateError> {
        let rest = without_read(bindings);
        let found = self
            .translations
            .find(|(_, t)| t.is(program, stage, bindings, &rest));
        if let Some(t) = found {
            self.counts.translations += 1;
            return Ok(t.made.clone());
        }
        let recipe = program.origin().map(|_| {
            Arc::new(Recipe {
                program: program.clone(),
                stage,
                bindings: bindings.clone(),
            })
        });
        let made = match self.ahead.take(program, stage, bindings, &rest) {
            Some(ahead) => {
                self.counts.ahead += 1;
                Shared { recipe, ..ahead }
            }
            None => {
                let started = std::time::Instant::now();
                let made = translate::translate(program, stage, bindings)?;
                if made.spirv.len() >= AHEAD_FROM_WORDS {
                    log::debug!(
                        "apple/agx: a job translated a {stage:?} shader of {} words in {} ms",
                        made.spirv.len(),
                        started.elapsed().as_millis()
                    );
                }
                Shared {
                    spirv: Arc::new(made.spirv),
                    interface: Arc::new(made.interface),
                    recipe,
                }
            }
        };
        self.counts.translated += 1;
        let read = read_of(&made.interface, bindings);
        self.translations.keep(
            MAX_KEPT,
            kept_bytes(program) + made.spirv.len() * 4,
            Translated {
                program: program.clone(),
                stage,
                bindings: rest,
                read,
                made: made.clone(),
            },
        );
        Ok(made)
    }

    /// Name a long fragment program of `instructions` whose draw the general shader
    /// has no geometry shader for: points, outlines of triangles, and what
    /// `draw::general_lines` leaves out.
    pub fn of_another_kind(&mut self, instructions: usize) {
        let long = (self.general.as_ref()).is_some_and(|set| set.is_long(instructions, false));
        if long && self.other_kinds.insert(instructions) {
            log::info!(
                "apple/agx: the general shader does not run a program of {instructions} instructions: its draw is not of filled triangles, rectangles or plain lines"
            );
        }
    }

    /// The program `program` of `stage` with `bindings` for the general shader, and
    /// the module that runs it: a long one that the general shader has, once the
    /// module is compiled. The first refusal of a program names it.
    pub fn general(
        &mut self,
        program: &Arc<Prepared>,
        stage: Stage,
        bindings: &Bindings,
    ) -> Option<(Arc<General>, Shared)> {
        let set = self.general.clone()?;
        let instructions = program.main.len();
        if !set.is_long(instructions, stage == Stage::Vertex) {
            return None;
        }
        let rest = without_read(bindings);
        let is = |t: &Translated<_>| t.is(program, stage, bindings, &rest);
        let g = match self.lowered.find(|(_, t)| is(t)) {
            Some(t) => t.made.clone(),
            None => {
                let started = std::time::Instant::now();
                let made = lower(program, stage, bindings);
                let took = started.elapsed();
                self.records_ns += took.as_nanos() as u64;
                let made = match made {
                    Ok(g) => {
                        log::debug!(
                            "apple/agx: a program of {instructions} instructions and {} jumps back is {} records of the general shader, form {}, made in {} us",
                            g.loops,
                            g.records.len() / forms::WORDS,
                            g.form,
                            took.as_micros()
                        );
                        Some(Arc::new(g))
                    }
                    Err(why) => {
                        log::info!(
                            "apple/agx: the general shader does not run a program of {instructions} instructions: {why}"
                        );
                        None
                    }
                };
                let words = made.as_ref().map_or(0, |g| g.records.len());
                self.lowered.keep(
                    MAX_KEPT,
                    kept_bytes(program) + words * 4,
                    Translated {
                        program: program.clone(),
                        stage,
                        bindings: rest,
                        // It reads neither.
                        read: Read {
                            tile_place: None,
                            zs_tests: None,
                        },
                        made: made.clone(),
                    },
                );
                made
            }
        }?;
        let probe = bindings.computed == Computed::Probe;
        if !set.takes(&g, self.pass, probe) {
            return None;
        }
        self.counts.general += 1;
        let shared = Shared {
            spirv: match g.vertex {
                true => general::Stages::Triangles.vertex(),
                false => general::module(general::number(g.form, probe)),
            },
            interface: Arc::new(g.interface.clone()),
            recipe: None,
        };
        Some((g, shared))
    }

    /// The translation of the end-of-tile `program` with `bindings`, or its
    /// refusal, which depends on nothing else either.
    pub fn translate_store(&mut self, program: &Arc<Prepared>, bindings: &Bindings) -> StoreMade {
        let stage = Stage::Compute;
        let rest = without_read(bindings);
        let is = |t: &Translated<StoreMade>| t.is(program, stage, bindings, &rest);
        if let Some(t) = self.stores.find(|(_, t)| is(t)) {
            self.counts.stores += 1;
            return t.made.clone();
        }
        let made: StoreMade = Arc::new(translate::translate(program, stage, bindings));
        self.counts.stores_made += 1;
        let words = made.as_ref().as_ref().map_or(0, |t| t.spirv.len());
        self.stores.keep(
            MAX_KEPT_STORES,
            kept_bytes(program) + words * 4,
            Translated {
                program: program.clone(),
                stage,
                bindings: rest,
                // A refusal does not say what it read.
                read: Read {
                    tile_place: Some(bindings.tile_place),
                    zs_tests: Some(bindings.zs_tests),
                },
                made: made.clone(),
            },
        );
        made
    }

    /// How many programs and how many translations are kept.
    pub fn len(&self) -> (usize, usize) {
        (self.programs.items.len(), self.translations.items.len())
    }

    pub fn counts(&self) -> Counts {
        self.counts
    }

    /// Drop every program and translation (GD7: the GPU keeps nothing
    /// across a reset).
    pub fn clear(&mut self) {
        self.programs = Kept::default();
        self.translations = Kept::default();
        self.stores = Kept::default();
        self.lowered = Kept::default();
    }
}
