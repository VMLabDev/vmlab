//! A decoded program with what each job asks of it (card #3215).
//!
//! A large fragment job of the window server draws with about 16 shaders, the
//! same ones in each picture, and each job asked the same of them again: the
//! descriptors that the program takes from memory, its images, its state slots
//! and whether a texture offset depends on a pixel. Each answer follows from
//! the program alone, which nothing can change behind this type, so the first
//! one is kept with the program. What follows from the guest's memory (the
//! descriptors' bytes, the uniforms) is not here: each job reads it.

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use vmlab_hv_agx::isa::Kind;
use vmlab_hv_agx::program::Program;
use vmlab_hv_agx::translate::{self, Dependence, Descriptor, HeapImage, TranslateError};

use super::eot::{self, Loads};
use super::{background, compute, draw};

type Fact<T, E = TranslateError> = OnceLock<Result<T, E>>;

/// Takes flags off a program, and says of how many instructions.
type Edit = fn(&mut Program) -> usize;

/// What takes a program: each clears the flags that it takes no notice of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Taker {
    Background,
    Draw,
}

impl Taker {
    fn edits(self) -> &'static [(Edit, &'static str)] {
        match self {
            Taker::Background => &[(
                background::smpf_kill_unread,
                "smpf with kill taken without it (G24, TR)",
            )],
            Taker::Draw => &[
                (
                    draw::iterproj_kill_unread,
                    "iterproj with kill taken without it (G25, TR)",
                ),
                (
                    draw::iter_kill_unread,
                    "iter with kill taken without it (G469, TR)",
                ),
                (
                    draw::derivative_kill_unread,
                    "dfdx or dfdy with kill taken without it (G370, TR)",
                ),
                (
                    draw::ldimm32_kill_unread,
                    "ldimm32 with kill taken without it (G2397, TR)",
                ),
                (
                    background::smpf_kill_unread,
                    "smpf with kill taken without it (G33, TR)",
                ),
                (
                    draw::elide_unread,
                    "iter or iterproj with elide taken without it (G28, G80, TR)",
                ),
                (
                    translate::own_pixel,
                    "accesses of the tile at the invocation's own place taken without it (G2556)",
                ),
            ],
        }
    }
}

/// What a program was decoded from (card #3698): it gives the program again,
/// without the guest's memory.
#[derive(Clone, Debug)]
pub struct Origin {
    pub code: Arc<background::Code>,
    /// Where the main part was, and the functions that its calls through a
    /// register may reach, from the USC base.
    pub shader: u32,
    pub chosen: Vec<u32>,
    pub taker: Option<Taker>,
    /// For the case that a job reaches of a long program: what the run of the
    /// program took from the job.
    pub reached: Option<Arc<Reached>>,
}

impl Origin {
    /// What it takes on the host, about.
    pub fn host_bytes(&self) -> usize {
        let run = self.reached.as_ref().map_or(0, |run| {
            let reads = run.reads.iter().map(|(_, b)| size_of_val(b) + b.len());
            4 * run.uniforms.len() + reads.sum::<usize>()
        });
        self.code.host_bytes() + run
    }
}

/// What `eot::dispatch` took from a job, in the order in which it read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reached {
    pub uniforms: HashMap<u16, u16>,
    pub loads: Loads,
    /// No bytes: nothing was mapped there.
    pub reads: Vec<(u64, Vec<u8>)>,
}

impl Reached {
    /// The case of `long` again.
    pub fn case(&self, long: &Program) -> Result<Program, String> {
        let (mut reads, mut same) = (self.reads.iter(), true);
        let case = eot::dispatch(
            long,
            &self.uniforms,
            self.loads,
            &mut |va, buf| match reads.next() {
                Some((at, bytes)) if *at == va && bytes.len() == buf.len() => {
                    buf.copy_from_slice(bytes);
                    Ok(())
                }
                Some((at, bytes)) if *at == va && bytes.is_empty() => Err("not mapped".into()),
                _ => {
                    same = false;
                    Err("another read".into())
                }
            },
        );
        if !same || reads.next().is_some() {
            return Err("the run does not read what is given with it".into());
        }
        case.map(|(case, _)| case)
    }
}

/// A program, and the answers about it that were asked for so far.
#[derive(Debug, Default)]
pub struct Prepared {
    program: Program,
    /// `None` for a program that bytes alone do not give.
    origin: Option<Origin>,
    /// The edits that made the program, with how many instructions each
    /// changed.
    edits: Vec<(usize, &'static str)>,
    /// The program as each [`Taker`] takes it; `None`: as it is.
    taken: [OnceLock<Option<Arc<Prepared>>>; 2],
    descriptors: Fact<Vec<Descriptor>>,
    heap_images: Fact<Vec<HeapImage>>,
    memory_image_loads: Fact<Vec<u32>>,
    computed_samples: Fact<usize>,
    dependent_keys: Fact<Dependence>,
    image_slots: Fact<(Vec<u32>, Vec<u32>), String>,
    texture_slots: OnceLock<Vec<u32>>,
    sampler_slots: OnceLock<Vec<u32>>,
    texture_in_register: OnceLock<bool>,
    sampler_in_register: OnceLock<bool>,
    copies_apart: AtomicBool,
    printed: AtomicBool,
}

impl From<Program> for Prepared {
    fn from(program: Program) -> Self {
        Self {
            program,
            ..Self::default()
        }
    }
}

impl Deref for Prepared {
    type Target = Program;

    fn deref(&self) -> &Program {
        &self.program
    }
}

impl Prepared {
    /// The program that was decoded from `origin`.
    pub fn decoded(program: Program, origin: Origin) -> Self {
        Self {
            origin: Some(origin),
            ..Self::from(program)
        }
    }

    pub fn origin(&self) -> Option<&Origin> {
        self.origin.as_ref()
    }

    /// The program as `taker` takes it: this one where it has none of the
    /// flags.
    pub fn taken_by(self: &Arc<Self>, taker: Taker) -> Arc<Prepared> {
        let taken = self.taken[taker as usize].get_or_init(|| {
            let mut program = self.program.clone();
            let mut edits = Vec::new();
            for (edit, what) in taker.edits() {
                let n = edit(&mut program);
                if n > 0 {
                    edits.push((n, *what));
                }
            }
            (!edits.is_empty()).then(|| {
                let origin = self.origin.clone().map(|origin| Origin {
                    taker: Some(taker),
                    ..origin
                });
                Arc::new(Prepared {
                    edits,
                    origin,
                    ..Self::from(program)
                })
            })
        });
        taken.clone().unwrap_or_else(|| self.clone())
    }

    /// Whether nobody asked this before: the log takes a program once.
    pub fn first_print(&self) -> bool {
        !self.printed.swap(true, Ordering::Relaxed)
    }

    /// Say in the log what [`Prepared::taken_by`] changed.
    pub fn log_edits(&self, what: &str) {
        for (n, edit) in &self.edits {
            log::debug!("apple/agx: {what}: {n} {edit}");
        }
    }

    /// [`translate::descriptors`].
    pub fn descriptors(&self) -> Result<&[Descriptor], &TranslateError> {
        let found = || translate::descriptors(&self.program);
        self.descriptors.get_or_init(found).as_deref()
    }

    /// [`translate::heap_images`].
    pub fn heap_images(&self) -> Result<&[HeapImage], &TranslateError> {
        let found = || translate::heap_images(&self.program);
        self.heap_images.get_or_init(found).as_deref()
    }

    /// [`translate::memory_image_loads`].
    pub fn memory_image_loads(&self) -> Result<&[u32], &TranslateError> {
        let found = || translate::memory_image_loads(&self.program);
        self.memory_image_loads.get_or_init(found).as_deref()
    }

    /// [`translate::computed_samples`].
    pub fn computed_samples(&self) -> Result<usize, &TranslateError> {
        let found = || translate::computed_samples(&self.program);
        self.computed_samples.get_or_init(found).as_ref().copied()
    }

    /// [`translate::dependent_keys`].
    pub fn dependent_keys(&self) -> Result<Dependence, &TranslateError> {
        let found = || translate::dependent_keys(&self.program);
        self.dependent_keys.get_or_init(found).as_ref().copied()
    }

    /// The slots of the images it writes and of those it loads
    /// ([`compute::image_slots`]).
    pub fn image_slots(&self) -> Result<&(Vec<u32>, Vec<u32>), &String> {
        let found = || compute::image_slots(&self.program);
        self.image_slots.get_or_init(found).as_ref()
    }

    /// The texture state slots that it names, in order.
    pub fn texture_slots(&self) -> &[u32] {
        self.texture_slots.get_or_init(|| self.slots(Kind::Ts))
    }

    /// Whether it takes the number of a texture from a register, so that it
    /// can sample any slot that the draw binds (G2031).
    pub fn texture_in_register(&self) -> bool {
        *self
            .texture_in_register
            .get_or_init(|| translate::in_register(&self.program))
    }

    /// Whether it takes the number of a sampler from a register (G2470).
    pub fn sampler_in_register(&self) -> bool {
        *self
            .sampler_in_register
            .get_or_init(|| translate::sampler_in_register(&self.program))
    }

    /// Whether each copy of a function names its samples by itself
    /// (`Bindings::copies_apart`).
    pub fn copies_apart(&self) -> bool {
        self.copies_apart.load(Ordering::Relaxed)
    }

    /// From now on they do, because one name had textures of two classes. The
    /// probe must then run again, as it gives the names. False where that
    /// changes nothing.
    pub fn take_copies_apart(&self) -> bool {
        !self.copies_apart()
            && translate::has_copies(&self.program)
            && !self.copies_apart.swap(true, Ordering::Relaxed)
    }

    /// The sampler state slots that it names, in order.
    pub fn sampler_slots(&self) -> &[u32] {
        self.sampler_slots.get_or_init(|| self.slots(Kind::Ss))
    }

    fn slots(&self, kind: Kind) -> Vec<u32> {
        let code = self.program.preamble.iter().flatten();
        let mut slots: Vec<u32> = code
            .chain(&self.program.main)
            .flat_map(|i| i.srcs.iter())
            .filter(|o| o.kind == kind)
            .map(|o| o.value as u32)
            .collect();
        slots.sort_unstable();
        slots.dedup();
        slots
    }
}
