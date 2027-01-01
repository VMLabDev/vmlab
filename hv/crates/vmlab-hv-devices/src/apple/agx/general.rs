//! The general shader in the place of long fragment programs (card #3736).
//!
//! Its modules ([`MODULES`]) are made by `build.rs`. When the device opens, the
//! renderer compiles them in the background (`vulkan_general.rs`), and from then
//! on a long program of a form that they have runs as data in one of them
//! ([`forms`]): the host's compiler, which takes seconds for a long module, has
//! nothing to do for it. A program that the general shader does not run is named
//! in the log, and keeps its translated module.
//!
//! Card #3851: a long vertex program of such a draw runs in the same way, in a
//! module of its own ([`VERTEX`]), as the host's compiler takes over a second for
//! one too. A draw takes it only beside the general fragment shader, whose
//! geometry shaders are the same for every program ([`Stages`]).
//!
//! The switch is [`GENERAL_ENV`], for tests. Without it nothing of this runs and
//! no module is compiled.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};

use vmlab_hv_agx::translate::general::{General, forms, run_preamble};
use vmlab_hv_agx::translate::{self, Class, PlaneStage, RectStage};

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
/// And a vertex program, which each pipeline and each capture compiles again.
pub const LONG_VERTEX: usize = 1000;

macro_rules! module {
    ($name:literal) => {
        include_bytes!(concat!(env!("OUT_DIR"), "/general-", $name, ".spv"))
    };
}

/// How many of the forms a device compiles: the last is for tests alone.
const USED: usize = forms::FORMS.len() - if cfg!(test) { 0 } else { 1 };

/// The module of each form for a draw and for its probe.
static MODULES: [[&[u8]; 2]; USED] = [
    [module!("0-draw"), module!("0-probe")],
    [module!("1-draw"), module!("1-probe")],
    [module!("2-draw"), module!("2-probe")],
    #[cfg(test)]
    [module!("3-draw"), module!("3-probe")],
];

/// The vertex shader, the one that captures its vertices, and the one that draws
/// those again.
static VERTEX: [&[u8]; 3] = [module!("vertex"), module!("capture"), module!("kept")];

/// How many fragment modules there are.
pub const COUNT: usize = 2 * USED;
/// What is compiled in advance: those, and each of [`Stages`] after them.
pub const PARTS: usize = COUNT + Stages::ALL.len();

/// What a draw with the general vertex shader does ahead of its pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stages {
    Triangles,
    Rectangles,
    /// Card #3864: lines, one by one or in a strip.
    Lines,
    /// It captures the vertices and draws nothing.
    Capture,
    /// Those of a capture, which no thread computes again.
    KeptTriangles,
    KeptRectangles,
}

impl Stages {
    pub const ALL: [Stages; 6] = [
        Stages::Triangles,
        Stages::Rectangles,
        Stages::Lines,
        Stages::Capture,
        Stages::KeptTriangles,
        Stages::KeptRectangles,
    ];

    /// The words of the vertex shader.
    pub fn vertex(self) -> Arc<Vec<u32>> {
        static WORDS: OnceLock<[Arc<Vec<u32>>; 3]> = OnceLock::new();
        let all = WORDS.get_or_init(|| VERTEX.map(|m| words(&m)));
        let n = match self {
            Stages::Triangles | Stages::Rectangles | Stages::Lines => 0,
            Stages::Capture => 1,
            Stages::KeptTriangles | Stages::KeptRectangles => 2,
        };
        all[n].clone()
    }

    /// The words of the geometry shader for a host with 64-bit floats (`wide`).
    pub fn geometry(self, wide: bool) -> Option<Vec<u32>> {
        let places: Vec<(u32, u32)> = (0..forms::INPUTS).map(|n| (n / 4, n % 4)).collect();
        match self {
            Stages::Triangles | Stages::KeptTriangles => {
                Some(translate::flat_triangles(&PlaneStage {
                    varyings: &places,
                    planes: &translate::Planes {
                        base: forms::PLANES_BASE,
                        of: Vec::new(),
                    },
                    clip_distances: 0,
                    primitive_id: false,
                    layer: None,
                    every_place: true,
                    by_draw: true,
                    wide,
                }))
            }
            Stages::Rectangles | Stages::KeptRectangles => {
                Some(translate::rectangles(&RectStage {
                    varyings: &places,
                    every_place: true,
                    ..RectStage::default()
                }))
            }
            Stages::Lines => Some(translate::general_lines(&places)),
            Stages::Capture => None,
        }
    }
}

/// Whether this process may use the general shader.
pub fn is_wanted() -> bool {
    cfg!(test) || std::env::var_os(GENERAL_ENV).is_some()
}

/// The words of a module.
fn words(bytes: &&[u8]) -> Arc<Vec<u32>> {
    let words = bytes.as_chunks::<4>().0.iter();
    Arc::new(words.map(|b| u32::from_le_bytes(*b)).collect())
}

/// The words of module `n`: of form `n / 2`, for its probe when `n` is odd.
pub fn module(n: usize) -> Arc<Vec<u32>> {
    static WORDS: OnceLock<Vec<Arc<Vec<u32>>>> = OnceLock::new();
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
    /// Which of [`PARTS`] are compiled, bit `n` for part `n`.
    ready: AtomicU32,
    only: Option<Only>,
    /// [`LONG_PROGRAM`] and [`LONG_VERTEX`], less in a test.
    from: [usize; 2],
}

impl Set {
    pub fn new(only: Option<Only>, from: [usize; 2]) -> Self {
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
        Some(Self::new(only, [LONG_PROGRAM, LONG_VERTEX]))
    }

    /// Part `n` is compiled.
    pub fn is_built(&self, n: usize) {
        self.ready.fetch_or(1 << n, Ordering::Release);
    }

    pub fn ready(&self, n: usize) -> bool {
        self.ready.load(Ordering::Acquire) & 1 << n != 0
    }

    pub fn all_ready(&self) -> bool {
        (0..PARTS).all(|n| self.ready(n))
    }

    /// Whether a fragment program, or a `vertex` one, of `instructions` in its
    /// main part is long enough.
    pub fn is_long(&self, instructions: usize, vertex: bool) -> bool {
        instructions >= self.from[usize::from(vertex)]
    }

    /// Whether the general shader is to run `g` in a
    /// pass of `pass`.
    pub fn takes(&self, g: &General, pass: PassSize, probe: bool) -> bool {
        let ready = match g.vertex {
            true => (COUNT..PARTS).all(|n| self.ready(n)),
            false => g.form < USED && self.ready(number(g.form, probe)),
        };
        ready && (self.only.as_ref()).is_none_or(|o| o.takes(pass, g.instructions, g.loops))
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
            Some(from) => Some(Set::new(None, [from; 2])),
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

/// The vertex shader, as [`blank`].
pub fn blank_vertex() -> Shader {
    Shader {
        spirv: Stages::Triangles.vertex(),
        general: Some(Arc::default()),
        ..Shader::none()
    }
}

/// Give `shader`, made of the interface of `g`, the descriptors and the uniform
/// buffer that the modules of the general shader have. `word` gives a word of
/// the guest's memory, as [`run_preamble`] takes it.
pub fn fit(
    shader: &mut Shader,
    g: &Arc<General>,
    probe: bool,
    word: &mut dyn FnMut(u64) -> u32,
) -> Result<(), String> {
    if !g.preamble.is_empty() {
        run_preamble(&g.preamble, &mut shader.uniforms, word)
            .ok_or("a preamble that the host does not run")?;
    }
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
    if probe || g.vertex {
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
        let set = Set::new(None, [10, 5]);
        let g = General {
            form: 1,
            ..General::default()
        };
        let pass = PassSize::default();
        assert!(set.is_long(10, false) && !set.is_long(9, false));
        assert!(set.is_long(5, true) && !set.is_long(4, true));
        assert!(!set.takes(&g, pass, false));
        set.is_built(number(1, false));
        assert!(set.takes(&g, pass, false));
        assert!(!set.takes(&g, pass, true));
        (0..COUNT).for_each(|n| set.is_built(n));
        let vertex = General { vertex: true, ..g };
        assert!(!set.all_ready() && !set.takes(&vertex, pass, false));
        (COUNT..PARTS).for_each(|n| set.is_built(n));
        assert!(set.all_ready() && set.takes(&vertex, pass, false));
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
            fit(&mut shader, &g, probe, &mut |_| 0).unwrap();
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
        for stages in Stages::ALL {
            assert_eq!(stages.vertex()[0], 0x0723_0203, "{stages:?}");
        }
    }
}
