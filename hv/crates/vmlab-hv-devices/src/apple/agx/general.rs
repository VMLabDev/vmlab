//! The general shader in the place of long fragment programs (card #3736).
//!
//! Its modules ([`MODULES`]) are made by `build.rs`. When the device opens, the
//! renderer compiles them in the background (`vulkan_general.rs`), and from then
//! on a long program of a form that they have runs as data in one of them
//! ([`forms`]): the host's compiler, which takes seconds for a long module, has
//! nothing to do for it. A program that the general shader does not run is named
//! in the log, and keeps its translated module.
//!
//! The switch is [`GENERAL_ENV`], for tests. Without it nothing of this runs and
//! no module is compiled.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use vmlab_hv_agx::translate::general::{General, forms};
use vmlab_hv_agx::translate::{self, Class};

use super::draw::Shader;
use super::sampling;
use super::shader_list::Slots;
use super::texture::{self, SAMPLER_SIZE};

/// `1` takes the general shader for each long program that it has. Any other
/// value is the path of a file that says for which ([`Only`]).
pub const GENERAL_ENV: &str = "VMLAB_HV_AGX_GENERAL";

/// From how many instructions on a program is long. The host's compiler takes a
/// tenth of a second for a shorter one.
pub const LONG_PROGRAM: usize = 1500;

macro_rules! module {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/general-", $name, ".spv"))
    };
}

/// The module of each form for a draw and for its probe.
static MODULES: [[&[u8]; 2]; forms::FORMS.len()] = [
    [module!("0-draw"), module!("0-probe")],
    [module!("1-draw"), module!("1-probe")],
    [module!("2-draw"), module!("2-probe")],
];

/// How many modules there are.
pub const COUNT: usize = 2 * forms::FORMS.len();

/// The words of module `n`: of form `n / 2`, for its probe when `n` is odd.
pub fn module(n: usize) -> Arc<Vec<u32>> {
    static WORDS: OnceLock<Vec<Arc<Vec<u32>>>> = OnceLock::new();
    let words = |bytes: &&[u8]| {
        let words = bytes.as_chunks::<4>().0.iter();
        Arc::new(words.map(|b| u32::from_le_bytes(*b)).collect())
    };
    WORDS.get_or_init(|| MODULES.iter().flatten().map(words).collect())[n].clone()
}

/// The number of the module of `form`.
pub fn number(form: usize, probe: bool) -> usize {
    2 * form + usize::from(probe)
}

/// A render pass, as [`Only`] looks at it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassSize {
    pub width: u32,
    pub height: u32,
    pub draws: usize,
}

/// The passes and programs that a measurement gives to the general shader: those
/// whose work is known before. The file has numbers alone: the largest width and
/// height of a pass and the most draws in its first line, then for each program
/// its instructions and its backward jumps.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Only {
    most: PassSize,
    programs: HashSet<(usize, usize)>,
}

impl Only {
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut lines = text.lines().map(|line| {
            line.split_whitespace()
                .map(|n| n.parse::<usize>().map_err(|e| format!("{n:?}: {e}")))
                .collect::<Result<Vec<_>, _>>()
        });
        let first = lines.next().ok_or("no line")??;
        let [width, height, draws] = first[..] else {
            return Err("the first line is not a width, a height and draws".into());
        };
        let size = |n: usize| u32::try_from(n).map_err(|e| e.to_string());
        let programs = lines.filter(|l| l.as_ref().is_ok_and(|l| !l.is_empty()) || l.is_err());
        Ok(Self {
            most: PassSize {
                width: size(width)?,
                height: size(height)?,
                draws,
            },
            programs: programs
                .map(|l| match l?[..] {
                    [instructions, loops] => Ok((instructions, loops)),
                    _ => Err("a program is its instructions and its backward jumps".to_string()),
                })
                .collect::<Result<_, _>>()?,
        })
    }

    fn takes(&self, pass: PassSize, instructions: usize, loops: usize) -> bool {
        pass.width <= self.most.width
            && pass.height <= self.most.height
            && pass.draws <= self.most.draws
            && self.programs.contains(&(instructions, loops))
    }
}

/// The modules of one device.
#[derive(Debug)]
pub struct Set {
    /// Which are compiled, bit `n` for module `n`.
    ready: AtomicU32,
    only: Option<Only>,
    /// [`LONG_PROGRAM`], less in a test.
    from: usize,
}

impl Set {
    pub fn new(only: Option<Only>, from: usize) -> Self {
        Self {
            ready: AtomicU32::new(0),
            only,
            from,
        }
    }

    /// What [`GENERAL_ENV`] says; `None` without it.
    pub fn from_env() -> Option<Self> {
        let value = std::env::var(GENERAL_ENV).ok().filter(|v| !v.is_empty())?;
        let only = match value.as_str() {
            "0" => return None,
            "1" => None,
            path => {
                let read = std::fs::read_to_string(path).map_err(|e| e.to_string());
                match read.and_then(|text| Only::parse(&text)) {
                    Ok(only) => Some(only),
                    Err(why) => {
                        log::warn!("apple/agx: {GENERAL_ENV} is not taken: {path}: {why}");
                        return None;
                    }
                }
            }
        };
        Some(Self::new(only, LONG_PROGRAM))
    }

    /// Module `n` is compiled.
    pub fn is_built(&self, n: usize) {
        self.ready.fetch_or(1 << n, Ordering::Release);
    }

    pub fn ready(&self, n: usize) -> bool {
        self.ready.load(Ordering::Acquire) & 1 << n != 0
    }

    pub fn all_ready(&self) -> bool {
        (0..COUNT).all(|n| self.ready(n))
    }

    /// Whether a program of `instructions` in its main part is long enough.
    pub fn is_long(&self, instructions: usize) -> bool {
        instructions >= self.from
    }

    /// Whether the general shader is to run `g`, a program of `instructions`, in a
    /// pass of `pass`.
    pub fn takes(&self, g: &General, pass: PassSize, instructions: usize, probe: bool) -> bool {
        self.ready(number(g.form, probe))
            && (self.only.as_ref()).is_none_or(|o| o.takes(pass, instructions, g.loops))
    }
}

/// Whether a renderer has the general shader: as [`GENERAL_ENV`] says, or in a
/// test from so many instructions on.
#[derive(Clone, Copy, Debug, Default)]
pub struct Switch(pub Option<usize>);

impl Switch {
    /// The modules for a device that opened, none of them compiled yet.
    pub fn make(self) -> Option<Set> {
        match self.0 {
            Some(from) => Some(Set::new(None, from)),
            None => Set::from_env(),
        }
    }
}

/// What a pipeline layout takes of module `n`, whatever it runs.
pub fn blank(n: usize) -> Shader {
    let form = &forms::FORMS[n / 2];
    let loads = |rts: &[u32]| match form.loads {
        true => rts.to_vec(),
        false => Vec::new(),
    };
    let targets: Vec<u32> = form.targets.iter().map(|t| t.0).collect();
    Shader {
        spirv: module(n),
        attachments: loads(&targets),
        tile_copies: loads(&[0]),
        planes: Some(translate::Planes {
            base: forms::PLANES_BASE,
            of: Vec::new(),
        }),
        general: Some(Arc::default()),
        ..Shader::none()
    }
}

/// The descriptors that the layout of module `n` has beside those of its render
/// targets. The layout of a draw has the same ones ([`fit`]).
pub fn slots(n: usize) -> Slots {
    let draws = n.is_multiple_of(2);
    Slots {
        heap: if draws { forms::SAMPLERS } else { 0 },
        table_images: if draws { forms::IMAGES } else { 0 },
        ..blank(n).slots()
    }
}

/// Give `shader`, made of the interface of `g`, the descriptors and the uniform
/// buffer that the modules of the general shader have.
pub fn fit(shader: &mut Shader, g: &Arc<General>, probe: bool) -> Result<(), String> {
    let head = g.head.iter().flat_map(|w| w.to_le_bytes());
    let mut uniforms: Vec<u8> = head.chain(shader.uniforms.iter().copied()).collect();
    let bytes = 4 * forms::UNIFORM_WORDS as usize;
    if uniforms.len() > bytes {
        return Err(format!("a uniform buffer of {} bytes", uniforms.len()));
    }
    uniforms.resize(bytes, 0);
    shader.uniforms = uniforms;
    shader.probe_word = shader.probe_word.map(|w| w + forms::HEAD as u32);
    shader.general = Some(g.clone());
    if probe {
        return Ok(());
    }
    let own = std::mem::take(&mut shader.samplers);
    shader.heap.extend(own.into_iter().map(|s| s.sampler));
    let filler = match shader.heap.first() {
        Some(first) => *first,
        None => {
            let sampler = texture::decode_sampler(&[0; SAMPLER_SIZE])?;
            sampling::host_sampler(&sampler, None, Class::Float, None)?
        }
    };
    if shader.heap.len() > forms::SAMPLERS as usize {
        return Err(format!("{} samplers", shader.heap.len()));
    }
    shader.heap.resize(forms::SAMPLERS as usize, filler);
    let left = forms::IMAGES.saturating_sub(shader.table.len() as u32);
    if shader.table_blank.is_none() && left != 0 {
        let image = g.interface.table_image.ok_or("no image of a table")?;
        shader.table_blank = Some((sampling::blank_image(&image)?, left));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_measurement_names_its_passes_and_programs() {
        let only = Only::parse("256 256 10\n2000 1\n\n3000 0\n").unwrap();
        let pass = |width, height, draws| PassSize {
            width,
            height,
            draws,
        };
        assert!(only.takes(pass(256, 128, 10), 2000, 1));
        assert!(only.takes(pass(1, 1, 1), 3000, 0));
        assert!(!only.takes(pass(257, 1, 1), 2000, 1));
        assert!(!only.takes(pass(1, 257, 1), 2000, 1));
        assert!(!only.takes(pass(1, 1, 11), 2000, 1));
        assert!(!only.takes(pass(1, 1, 1), 2000, 0));
        for refused in ["", "256 256", "256 256 10\n2000", "256 256 10\n2000 x"] {
            assert!(Only::parse(refused).is_err(), "{refused:?}");
        }
    }

    #[test]
    fn a_module_that_is_not_compiled_runs_nothing() {
        let set = Set::new(None, 10);
        let g = General {
            form: 1,
            ..General::default()
        };
        let pass = PassSize::default();
        assert!(set.is_long(10) && !set.is_long(9));
        assert!(!set.takes(&g, pass, 10, false));
        set.is_built(number(1, false));
        assert!(set.takes(&g, pass, 10, false));
        assert!(!set.takes(&g, pass, 10, true));
        (0..COUNT).for_each(|n| set.is_built(n));
        assert!(set.all_ready());
    }

    /// A draw binds the descriptors of the layout that its module was compiled with.
    #[test]
    fn the_layout_of_a_draw_is_that_of_its_module() {
        for n in 0..COUNT {
            let probe = n % 2 == 1;
            let g = Arc::new(General {
                interface: translate::Interface {
                    table_image: Some(translate::Image {
                        slot: 0,
                        binding: forms::TABLE,
                        class: Class::Float,
                        ms: false,
                        dim: 1,
                        arrayed: false,
                        depth: false,
                    }),
                    ..translate::Interface::default()
                },
                ..General::default()
            });
            let mut shader = blank(n);
            fit(&mut shader, &g, probe).unwrap();
            assert_eq!(shader.slots(), slots(n), "module {n}");
        }
    }

    /// The modules declare what the translator's numbers say.
    #[test]
    fn the_modules_have_the_numbers_of_the_translator() {
        assert_eq!(forms::HEAP, translate::HEAP_BINDING);
        assert_eq!(forms::TABLE, translate::TABLE_BINDING);
        assert_eq!(forms::ATTACHMENT, translate::INPUT_ATTACHMENT_BINDING);
        assert_eq!(forms::TILE_COPY, translate::TILE_COPY_BINDING);
        for n in 0..COUNT {
            assert_eq!(module(n)[0], 0x0723_0203, "module {n}");
        }
    }
}
