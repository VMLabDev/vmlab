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
use std::sync::Arc;

use vmlab_hv_agx::isa::Instr;
use vmlab_hv_agx::program::Program;
use vmlab_hv_agx::translate::{self, Bindings, Stage, TranslateError, Translation};

use super::background::{self, Code};
use super::target::UscList;
use super::uat::{self, UserVm};

/// The most programs, and the most translations, that are kept (GR8).
pub const MAX_KEPT: usize = 256;
/// The most host memory that the programs take, and the translations
/// (GR8): five programs of the length of the generic background program.
pub const MAX_KEPT_BYTES: usize = 128 << 20;
/// What a decoded instruction takes on the host with its lists, about.
const INSTR_BYTES: usize = 512;

fn program_bytes(p: &Program) -> usize {
    let count = |code: &Vec<Instr>| code.len();
    (p.main.len() + p.preamble.as_ref().map_or(0, count)) * INSTR_BYTES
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
    fn find(&mut self, is: impl FnMut(&(usize, T)) -> bool) -> Option<&T> {
        let at = self.items.iter().position(is)?;
        let item = self.items.remove(at)?;
        self.items.push_back(item);
        self.items.back().map(|(_, item)| item)
    }

    fn keep(&mut self, bytes: usize, item: T) {
        if bytes > MAX_KEPT_BYTES {
            return;
        }
        self.items.push_back((bytes, item));
        self.bytes += bytes;
        while self.items.len() > MAX_KEPT || self.bytes > MAX_KEPT_BYTES {
            let Some((gone, _)) = self.items.pop_front() else {
                break;
            };
            self.bytes -= gone;
        }
    }
}

struct Decoded {
    code: Code,
    program: Arc<Program>,
    long: bool,
}

struct Translated {
    program: Program,
    stage: Stage,
    bindings: Bindings,
    translation: Translation,
}

/// What the cache did, for the tests.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Programs decoded, and programs taken from the cache.
    pub decoded: u64,
    pub programs: u64,
    /// Shaders translated, and translations taken from the cache.
    pub translated: u64,
    pub translations: u64,
}

/// The shaders of the fragment jobs so far.
#[derive(Default)]
pub struct ShaderCache {
    programs: Kept<Decoded>,
    translations: Kept<Translated>,
    counts: Counts,
}

impl ShaderCache {
    /// The program that `list` names at the USC base `base`, when one of
    /// the same bytes is kept, and whether it is past
    /// [`MAX_CODE`](background::MAX_CODE).
    pub fn program(
        &mut self,
        users: &mut UserVm,
        slot: u32,
        base: u64,
        list: &UscList,
    ) -> Option<(Arc<Program>, bool)> {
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
        })?;
        self.counts.programs += 1;
        Some((found.program.clone(), found.long))
    }

    /// Keep `program`, decoded from `code`; `long`: it is past
    /// [`MAX_CODE`](background::MAX_CODE).
    pub fn keep(&mut self, program: Program, code: Code, long: bool) -> Arc<Program> {
        self.counts.decoded += 1;
        let program = Arc::new(program);
        let bytes =
            program_bytes(&program) + code.main.len() + code.preamble.as_ref().map_or(0, Vec::len);
        self.programs.keep(
            bytes,
            Decoded {
                code,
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
        program: &Program,
        stage: Stage,
        bindings: &Bindings,
    ) -> Result<Translation, TranslateError> {
        let found = self
            .translations
            .find(|(_, t)| t.stage == stage && t.bindings == *bindings && t.program == *program);
        if let Some(t) = found {
            self.counts.translations += 1;
            return Ok(t.translation.clone());
        }
        let translation = translate::translate(program, stage, bindings)?;
        self.counts.translated += 1;
        self.translations.keep(
            program_bytes(program) + translation.spirv.len() * 4,
            Translated {
                program: program.clone(),
                stage,
                bindings: bindings.clone(),
                translation: translation.clone(),
            },
        );
        Ok(translation)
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
    }
}
