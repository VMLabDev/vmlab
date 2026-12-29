//! An executor of the SPIR-V that [`crate::translate`] emits, for one
//! invocation, so that the harness of GD5 can check what a translated
//! program computes on hosts with no Vulkan driver (the CI of helios has
//! none that a test may take, GQ2). It reads the module's words, not the
//! translator's structures: it takes the instructions of
//! [`crate::spirv::op`] in one function, follows its branches, and refuses
//! others. A run that takes more than [`MAX_STEPS`] instructions is an
//! error, so a loop that never ends fails the check instead of hanging it.
//!
//! The comparison on a real Vulkan is the seam of GZ6 and needs GZ5's
//! renderer.
//!
//! [`dispatch`] runs a compute module over a grid (GZ14b, GP-f step 5):
//! every invocation of every group, one after another, against one device
//! memory that the module's loads read and its stores write. That order is
//! one the host may choose for a kernel without barriers, shared memory or
//! atomics, where no invocation reads what another wrote (GX12). GZ15 adds
//! the barrier, work group memory and atomics (GP-f step 5, GR14): the
//! invocations of a group run one after another to the group's next
//! control barrier, each stopped there as a [`State`], then on to the next;
//! work group memory is the group's; an atomic is exact, because one
//! invocation runs at a time.

use std::cell::RefCell;

use std::collections::{HashMap, HashSet};

use crate::spirv::{num, op};

#[path = "exec_group.rs"]
mod group;

/// A value of the executor.
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    Undef,
    Bool(bool),
    Int {
        bits: u64,
        width: u32,
    },
    Float(f32),
    Composite(Vec<Val>),
    Ptr {
        var: u32,
        path: Vec<usize>,
    },
    /// An image, by its binding.
    Image(u32),
    /// A sampler, by its binding.
    Sampler(u32),
    /// An image and a sampler together: their bindings.
    SampledImage(u32, u32),
    /// A pointer made from a device address (`OpConvertUToPtr`).
    Device(u64),
    /// The texel of a storage image an atomic takes
    /// (`OpImageTexelPointer`): the image's binding and the integer
    /// coordinate, as a kernel's loads and stores of that image give it
    /// (GZ16b).
    Texel(u32, [u32; 3]),
}

impl Val {
    fn int(&self) -> Result<(u64, u32), ExecError> {
        match self {
            Val::Int { bits, width } => Ok((*bits, *width)),
            Val::Undef => Ok((0, 32)),
            v => Err(ExecError(format!("{v:?} is not an integer"))),
        }
    }

    /// The 32 bits of a scalar.
    pub fn bits32(&self) -> u32 {
        match self {
            Val::Int { bits, .. } => *bits as u32,
            Val::Float(f) => f.to_bits(),
            Val::Bool(b) => u32::from(*b),
            _ => 0,
        }
    }

    fn parts(&self) -> Result<&Vec<Val>, ExecError> {
        match self {
            Val::Composite(v) => Ok(v),
            v => Err(ExecError(format!("{v:?} is not a composite"))),
        }
    }
}

/// A failure to execute: an instruction or form the executor does not take.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[error("spirv execution: {0}")]
pub struct ExecError(pub String);

/// The side of the point whose `PointCoord` a fragment invocation reads
/// (GZ30b): the coordinate is `FragCoord`'s x and y over it.
pub const POINT_SIDE: f32 = 64.0;
/// The `PrimitiveId` of every fragment invocation (GZ30e): the executor
/// draws one primitive, and a number other than 0 tells a read of it from
/// a read of nothing.
pub const PRIMITIVE_ID: u32 = 5;
/// `Position`, `PointSize`, `VertexIndex` and `InstanceIndex` of SPIR-V.
const BUILTIN_POSITION: u32 = 0;
const BUILTIN_POINT_SIZE: u32 = 1;
const BUILTIN_CLIP_DISTANCE: u32 = 3;
const BUILTIN_VERTEX_INDEX: u32 = 42;
const BUILTIN_INSTANCE_INDEX: u32 = 43;
/// The push constant storage class and `OpConvertUToPtr`.
const SC_PUSH_CONSTANT: u32 = 9;
const OP_CONVERT_U_TO_PTR: u16 = 120;
/// The compute built-ins of [`dispatch`] beyond `GlobalInvocationId`.
const BUILTIN_NUM_WORKGROUPS: u32 = 24;
const BUILTIN_WORKGROUP_ID: u32 = 26;
const BUILTIN_LOCAL_INVOCATION_ID: u32 = 27;
const BUILTIN_LOCAL_INVOCATION_INDEX: u32 = 29;
/// What glslang writes for the compute programs of the harness of GD16.
const OP_TYPE_RUNTIME_ARRAY: u16 = 29;
const OP_U_DIV: u16 = 134;
const OP_U_MOD: u16 = 137;
/// What glslang writes for the image kernels of GZ16.
const OP_VECTOR_SHUFFLE: u16 = 79;
const DEC_OFFSET: u32 = 35;
/// GZ17: `FindILsb` of GLSL.std.450.
const GLSL_FIND_I_LSB: u32 = 73;
/// GZ15: work group memory, barriers and atomics.
const SC_WORKGROUP: u32 = 4;
const OP_CONTROL_BARRIER: u16 = 224;
const OP_MEMORY_BARRIER: u16 = 225;
const OP_IMAGE_TEXEL_POINTER: u16 = 60;
const OP_ATOMIC_EXCHANGE: u16 = 229;
const OP_ATOMIC_COMPARE_EXCHANGE: u16 = 230;
const OP_ATOMIC_I_ADD: u16 = 234;
const OP_ATOMIC_I_SUB: u16 = 235;
const OP_ATOMIC_S_MIN: u16 = 236;
const OP_ATOMIC_U_MIN: u16 = 237;
const OP_ATOMIC_S_MAX: u16 = 238;
const OP_ATOMIC_U_MAX: u16 = 239;
const OP_ATOMIC_AND: u16 = 240;
const OP_ATOMIC_OR: u16 = 241;
const OP_ATOMIC_XOR: u16 = 242;

/// The most instructions one run executes.
pub const MAX_STEPS: u64 = 1 << 22;

/// Where an input is interpolated.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum At {
    Center,
    Centroid,
    Sample(i32),
}

/// A read of a scalar input of a fragment program (GZ9): its location and
/// component and its decorations, where it is interpolated, and the pixel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InputAt {
    pub location: u32,
    pub component: u32,
    pub flat: bool,
    pub noperspective: bool,
    pub at: At,
    pub frag_coord: [f32; 4],
}

/// The inputs of a program that reads none.
pub fn no_inputs(_: &InputAt) -> f32 {
    0.0
}

/// Which image instruction a [`Sample`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleKind {
    /// `OpImageSampleImplicitLod` and its `Dref` form: the host picks the
    /// level from the derivatives of the coordinate.
    Implicit,
    /// `OpImageSampleExplicitLod` and its `Dref` form: a level or
    /// gradients.
    Explicit,
    /// `OpImageGather` and `OpImageDrefGather`.
    Gather,
    /// `OpImageFetch` (other than the plain 2D fetch [`Env::fetch`] takes).
    Fetch,
    /// `OpImageQueryLod` (GZ28t): the host computes the level of detail
    /// of a sample at the coordinate from its derivatives, and answers
    /// the level it would use and the level it computed in the first two
    /// words.
    QueryLod,
    /// `OpImageQuerySizeLod` (G523): the size of the image at the level, its
    /// layers after it.
    Size,
}

/// What an image instruction asks of the host's texture unit (GZ10c):
/// everything the module gives it, so that a harness can check the request
/// against what the AGX program meant. The filtering itself, like the
/// interpolation of an input, is the host's (GX5).
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub kind: SampleKind,
    /// The binding of the image and of the sampler (none for a fetch).
    pub image: u32,
    pub sampler: Option<u32>,
    /// The SPIR-V `Dim` of the image and whether it is arrayed.
    pub dim: u32,
    pub arrayed: bool,
    /// The coordinate of a sample, with the layer last as a float.
    pub coord: Vec<f32>,
    /// The coordinate of a fetch, with the layer last.
    pub texel: Vec<i32>,
    /// The reference of a depth comparison.
    pub dref: Option<f32>,
    pub bias: Option<f32>,
    /// The explicit level of a sample.
    pub lod: Option<f32>,
    /// The level of a fetch.
    pub level: Option<i32>,
    /// The gradients in x and in y.
    pub grad: Option<(Vec<f32>, Vec<f32>)>,
    pub min_lod: Option<f32>,
    /// The texel offset, constant or not.
    pub offset: Option<Vec<i32>>,
    /// The sample of a multisampled fetch.
    pub sample: Option<u32>,
    /// The component a gather takes.
    pub component: Option<u32>,
    /// The request is made by the run of a neighbouring pixel up to a
    /// derivative (GZ9d): one the program itself does not make there.
    pub neighbour: bool,
}

impl Sample {
    /// A request of `kind` of the image at binding `image` with nothing
    /// else given.
    pub fn new(kind: SampleKind, image: u32, dim: u32, arrayed: bool) -> Sample {
        Sample {
            kind,
            image,
            sampler: None,
            dim,
            arrayed,
            coord: Vec::new(),
            texel: Vec::new(),
            dref: None,
            bias: None,
            lod: None,
            level: None,
            grad: None,
            min_lod: None,
            offset: None,
            sample: None,
            component: None,
            neighbour: false,
        }
    }
}

/// The texture unit of a program that samples nothing.
pub fn no_samples(_: &Sample) -> [u32; 4] {
    [0; 4]
}

/// What an invocation sees.
#[derive(Clone, Copy)]
pub struct Env<'a> {
    pub frag_coord: [f32; 4],
    pub sample_id: i32,
    /// The invocation numbers of a compute invocation; the third is the
    /// `Layer` of a fragment one (GZ26b2b).
    pub invocation: [u32; 3],
    /// The words of the uniform buffer.
    pub uniforms: &'a [u32],
    /// A texel fetch: binding, x, y, sample (or level), the four
    /// components as bits.
    pub fetch: &'a dyn Fn(u32, u32, u32, u32) -> [u32; 4],
    /// A read of a storage image or of an input attachment: binding, x,
    /// y, sample. An input attachment is read at the invocation's pixel.
    pub read: &'a dyn Fn(u32, u32, u32, u32) -> [u32; 4],
    /// The value of a scalar input. A derivative (`OpDPdx`, `OpDPdy`) is
    /// the difference of the value the module computes at the pixel to the
    /// right or below, so the inputs are a function of `frag_coord`.
    pub inputs: &'a dyn Fn(&InputAt) -> f32,
    /// A sample, a gather or a fetch other than a plain 2D fetch: the four
    /// components as bits (a depth comparison that is not a gather gives
    /// its result in the first).
    pub sample: &'a dyn Fn(&Sample) -> [u32; 4],
    /// The `VertexIndex` and `InstanceIndex` of a vertex invocation.
    pub vertex: [u32; 2],
    /// The words of the push constants.
    pub push: &'a [u32],
    /// The 32-bit word at a 4-aligned device address, `None` where the
    /// device has no memory: a read there is an error of the run.
    pub memory: &'a dyn Fn(u64) -> Option<u32>,
}

/// The memory of a run that reads none.
pub fn no_memory(_: u64) -> Option<u32> {
    None
}

/// What an invocation did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Effects {
    /// The colour outputs by location, as bits.
    pub outputs: HashMap<u32, [u32; 4]>,
    /// The writes of storage images: binding, x, y, sample, components.
    pub writes: Vec<(u32, u32, u32, u32, [u32; 4])>,
    /// The `SampleMask` the invocation wrote.
    pub sample_mask: Option<u32>,
    /// The `FragDepth` the invocation wrote, as bits.
    pub depth: Option<u32>,
    /// The `FragStencilRefEXT` the invocation wrote.
    pub stencil: Option<u32>,
    /// The `Position` a vertex invocation wrote, as bits.
    pub position: Option<[u32; 4]>,
    /// The `PointSize` a vertex invocation wrote, as bits.
    pub point_size: Option<u32>,
    /// The scalar outputs a vertex invocation wrote (its user varyings,
    /// GZ9b) by location and component, as bits.
    pub varyings: HashMap<(u32, u32), u32>,
    /// The `Layer` a vertex invocation wrote (GZ26b2b).
    pub layer: Option<u32>,
    /// The `ViewportIndex` a vertex invocation wrote (GZ28d).
    pub viewport: Option<u32>,
    /// The `ClipDistance` array a vertex invocation wrote, as bits (GZ31k).
    pub clip_distances: Option<Vec<u32>>,
}

#[derive(Clone, Debug)]
enum Ty {
    Void,
    Bool,
    Int(u32),
    /// A 16-bit float, whose value is held as the integer of its bits.
    Half,
    Float,
    Vector(u32, u32),
    Array(u32, u32),
    Struct(Vec<u32>),
    /// An image: its `Dim` and whether it is arrayed.
    Image(u32, bool),
    Sampler,
    Pointer(u32),
    Other,
}

#[derive(Clone, Copy)]
struct Ins<'w> {
    opcode: u16,
    w: &'w [u32],
}

/// The half nearest `a * b + c` of three halves, rounded once to even. The
/// product is exact in 64 bits, and the sum is rounded to odd there, so that
/// the half is of the exact value.
fn half_fma(a: f32, b: f32, c: f32) -> u16 {
    let odd = |sum: f64, error: f64| match error != 0.0 && sum.is_finite() && sum.to_bits() & 1 == 0
    {
        true if (error > 0.0) == (sum > 0.0) => f64::from_bits(sum.to_bits() + 1),
        true => f64::from_bits(sum.to_bits() - 1),
        false => sum,
    };
    let (p, c) = (f64::from(a) * f64::from(b), f64::from(c));
    let sum = p + c;
    let (big, small) = if p.abs() > c.abs() { (p, c) } else { (c, p) };
    let wide = odd(sum, small - (sum - big));
    let single = wide as f32;
    // And to a float in the same way.
    let error = wide - f64::from(single);
    let bits = single.to_bits();
    f32_to_f16(match error != 0.0 && single.is_finite() && bits & 1 == 0 {
        true if (error > 0.0) == (single > 0.0) => f32::from_bits(bits + 1),
        true if single != 0.0 => f32::from_bits(bits - 1),
        _ => single,
    })
}

/// The float of a half float, as `UnpackHalf2x16` gives it.
pub fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h >> 15) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let man = u32::from(h & 0x3ff);
    let bits = match (exp, man) {
        (0, 0) => sign,
        (0, m) => {
            // A subnormal half: normalise.
            let shift = m.leading_zeros() - 21;
            let m = (m << shift) & 0x3ff;
            sign | ((113 - shift) << 23) | (m << 13)
        }
        (31, 0) => sign | 0x7f80_0000,
        (31, m) => sign | 0x7fc0_0000 | (m << 13),
        (e, m) => sign | ((e + 112) << 23) | (m << 13),
    };
    f32::from_bits(bits)
}

/// The half float of a float, rounded to the nearest even, as
/// `PackHalf2x16` gives it.
pub fn f32_to_f16(f: f32) -> u16 {
    let b = f.to_bits();
    let sign = ((b >> 16) & 0x8000) as u16;
    let exp = ((b >> 23) & 0xff) as i32;
    let man = b & 0x7f_ffff;
    if exp == 0xff {
        return sign | 0x7c00 | if man != 0 { 0x200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = man | 0x80_0000;
        let shift = (14 - e) as u32;
        let half = m >> shift;
        let rest = m & ((1 << shift) - 1);
        let mid = 1 << (shift - 1);
        let round = rest > mid || (rest == mid && half & 1 == 1);
        return sign | (half + u32::from(round)) as u16;
    }
    let half = ((e as u32) << 10) | (man >> 13);
    let rest = man & 0x1fff;
    let round = rest > 0x1000 || (rest == 0x1000 && half & 1 == 1);
    sign | (half + u32::from(round)) as u16
}

/// A binary integer operation on two scalars, or component by component
/// on two vectors; the result keeps the first operand's width.
fn zip_int(
    a: &Val,
    b: &Val,
    f: &dyn Fn(u64, u64, u32) -> Result<u64, ExecError>,
) -> Result<Val, ExecError> {
    match (a, b) {
        (Val::Composite(xs), Val::Composite(ys)) if xs.len() == ys.len() => Ok(Val::Composite(
            xs.iter()
                .zip(ys)
                .map(|(x, y)| zip_int(x, y, f))
                .collect::<Result<_, _>>()?,
        )),
        _ => {
            let (a, width) = a.int()?;
            let (b, _) = b.int()?;
            Ok(Val::Int {
                bits: f(a, b, width)? & mask(width),
                width,
            })
        }
    }
}

fn sext(bits: u64, width: u32) -> i64 {
    let shift = 64 - width;
    ((bits << shift) as i64) >> shift
}

fn mask(width: u32) -> u64 {
    if width >= 64 {
        u64::MAX
    } else {
        (1 << width) - 1
    }
}

/// The components of a float scalar or vector.
fn floats(v: &Val) -> Result<Vec<f32>, ExecError> {
    let one = |v: &Val| match v {
        Val::Float(f) => Ok(*f),
        v => Err(ExecError(format!("{v:?} is not a float"))),
    };
    match v {
        Val::Composite(parts) => parts.iter().map(one).collect(),
        v => Ok(vec![one(v)?]),
    }
}

/// The components of an integer scalar or vector, signed.
fn ints(v: &Val) -> Vec<i32> {
    match v {
        Val::Composite(parts) => parts.iter().map(|p| p.bits32() as i32).collect(),
        v => vec![v.bits32() as i32],
    }
}

/// Read the image operands `w` (the mask, then its operands in the order
/// of its bits) into `q`.
fn image_operands(
    q: &mut Sample,
    w: &[u32],
    get: &dyn Fn(u32) -> Result<Val, ExecError>,
) -> Result<(), ExecError> {
    let Some((&mask, mut ids)) = w.split_first() else {
        return Ok(());
    };
    let mut next = || -> Result<Val, ExecError> {
        let (id, rest) = ids
            .split_first()
            .ok_or_else(|| ExecError("image operands end early".into()))?;
        ids = rest;
        get(*id)
    };
    let float = |v: Val| match v {
        Val::Float(f) => Ok(f),
        v => Err(ExecError(format!("{v:?} is not a float"))),
    };
    for bit in 0..8 {
        let flag = 1u32 << bit;
        if mask & flag == 0 {
            continue;
        }
        match flag {
            num::IMAGE_OPERANDS_BIAS => q.bias = Some(float(next()?)?),
            num::IMAGE_OPERANDS_LOD => match next()? {
                Val::Float(f) => q.lod = Some(f),
                v => q.level = Some(v.bits32() as i32),
            },
            num::IMAGE_OPERANDS_GRAD => {
                let dx = floats(&next()?)?;
                let dy = floats(&next()?)?;
                q.grad = Some((dx, dy));
            }
            num::IMAGE_OPERANDS_CONST_OFFSET | num::IMAGE_OPERANDS_OFFSET => {
                q.offset = Some(ints(&next()?));
            }
            num::IMAGE_OPERANDS_SAMPLE => q.sample = Some(next()?.bits32()),
            num::IMAGE_OPERANDS_MIN_LOD => q.min_lod = Some(float(next()?)?),
            _ => return Err(ExecError(format!("image operand {flag:#x}"))),
        }
    }
    // `SignExtend` and `ZeroExtend` take no operand, and say what the
    // executor's 32-bit texels already are: glslang writes them on the
    // image loads and stores of an integer image (GZ16).
    if (mask & !0x3000) >> 8 != 0 {
        return Err(ExecError(format!("image operands {mask:#x}")));
    }
    Ok(())
}

/// The result of an image instruction of type `ty` from the bits of four
/// components: a vector of the type's components, or the first as a
/// scalar.
fn texel_value(types: &HashMap<u32, Ty>, ty: u32, texel: [u32; 4]) -> Val {
    let scalar = |t: Option<&Ty>, b: u32| match t {
        Some(Ty::Float) => Val::Float(f32::from_bits(b)),
        _ => Val::Int {
            bits: u64::from(b),
            width: 32,
        },
    };
    match types.get(&ty) {
        Some(Ty::Vector(e, n)) => {
            let e = types.get(e);
            Val::Composite(
                texel
                    .iter()
                    .take(*n as usize)
                    .map(|b| scalar(e, *b))
                    .collect(),
            )
        }
        t => scalar(t, texel[0]),
    }
}

/// Device memory that a [`dispatch`] reads and writes: the 32-bit word at
/// a 4-aligned device address.
pub trait DeviceMemory {
    /// The word, `None` where the device has no memory.
    fn read(&self, address: u64) -> Option<u32>;
    /// Write the word; `false` where the device has no memory.
    fn write(&mut self, address: u64, value: u32) -> bool;
    /// The texel of the image at `binding` at the integer coordinate
    /// (x, y and the layer or z, 0 where the image has none), its four
    /// components as bits, for a fetch or a read of a [`dispatch`] (GZ16);
    /// `None` where the device has no such image.
    fn texel(&self, binding: u32, coord: [u32; 3]) -> Option<[u32; 4]> {
        let _ = (binding, coord);
        None
    }
    /// Write the texel of a storage image; `false` where the device has no
    /// such image.
    fn write_texel(&mut self, binding: u32, coord: [u32; 3], texel: [u32; 4]) -> bool {
        let _ = (binding, coord, texel);
        false
    }
    /// The answer of the texture unit to a sample, a gather or a fetch of a
    /// sampled image of a [`dispatch`] (#1843), as [`Env::sample`] gives
    /// it; `None` where the device samples no such image. A fetch at level
    /// 0 that [`DeviceMemory::texel`] answers does not come here.
    fn sample(&self, q: &Sample) -> Option<[u32; 4]> {
        let _ = q;
        None
    }
    /// Write sample `sample` of the texel of a multisampled storage image
    /// (GZ16e); the default writes sample 0 as [`Self::write_texel`] and
    /// has no other.
    fn write_sample(
        &mut self,
        binding: u32,
        coord: [u32; 3],
        sample: u32,
        texel: [u32; 4],
    ) -> bool {
        sample == 0 && self.write_texel(binding, coord, texel)
    }
}

/// The grid of a [`dispatch`]: the number of groups and the local size on
/// each axis. `limit` runs only the invocations whose global id is below it
/// on every axis, as the GPU runs a launch whose global size is not a whole
/// number of groups (GF21); `None` runs them all.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Grid {
    pub groups: [u32; 3],
    pub local: [u32; 3],
    pub limit: Option<[u32; 3]>,
}

/// The most invocations one [`dispatch`] runs.
pub const MAX_INVOCATIONS: u64 = 1 << 16;

/// What one invocation of a dispatch knows beyond [`Env`].
struct Compute<'a> {
    workgroup: [u32; 3],
    local: [u32; 3],
    index: u32,
    groups: [u32; 3],
    store: &'a dyn Fn(u64, u32) -> bool,
    /// The texels of the device's images (GZ16).
    texel: &'a dyn Fn(u32, [u32; 3]) -> Option<[u32; 4]>,
    /// The device's texture unit for a sampled image (#1843).
    sampled: &'a dyn Fn(&Sample) -> Option<[u32; 4]>,
    /// The writes of the device's images: binding, coordinate, sample
    /// (GZ16e) and texel.
    write_texel: &'a dyn Fn(u32, [u32; 3], u32, [u32; 4]) -> bool,
    /// The work group memory of the invocation's group, by variable (GZ15).
    shared: &'a RefCell<HashMap<u32, Val>>,
    /// The invocations of the group (GZ17).
    threads: u32,
}

/// Run the compute module `words` over `grid`, with its uniform words and
/// push constants, against `memory`. Gives the number of invocations run.
///
/// The invocations of a group run one after another to the group's next
/// control barrier, and then on to the one after it (GZ15, GP-f step 5):
/// every invocation of the group must reach the same barriers, or the run
/// is an error, as a barrier outside uniform control flow is undefined on
/// the host. Work group memory is the group's, and starts zero.
pub fn dispatch(
    words: &[u32],
    grid: &Grid,
    uniforms: &[u32],
    push: &[u32],
    memory: &mut dyn DeviceMemory,
) -> Result<u64, ExecError> {
    let threads: u64 = grid.local.iter().map(|n| u64::from(*n)).product();
    let groups: u64 = grid.groups.iter().map(|n| u64::from(*n)).product();
    if threads.saturating_mul(groups) > MAX_INVOCATIONS {
        return Err(ExecError(format!(
            "a grid of {groups} groups of {threads} is more than {MAX_INVOCATIONS} invocations"
        )));
    }
    let parsed = parse(words)?;
    let cell = RefCell::new(memory);
    let read = |a: u64| cell.borrow().read(a);
    let store = |a: u64, v: u32| cell.borrow_mut().write(a, v);
    let texel = |b: u32, c: [u32; 3]| cell.borrow().texel(b, c);
    let write_texel =
        |b: u32, c: [u32; 3], s: u32, t: [u32; 4]| cell.borrow_mut().write_sample(b, c, s, t);
    let plain = |b: u32, x: u32, y: u32, _: u32| texel(b, [x, y, 0]).unwrap_or([0; 4]);
    // #1843: a sampled image's samples, and its fetches at a level, go to
    // the device's texture unit; a device that samples none reads the
    // texel as before.
    let sampled = |q: &Sample| cell.borrow().sample(q);
    let sample = |q: &Sample| sampled(q).unwrap_or([0; 4]);
    let mut ran = 0;
    let [lx, ly, lz] = grid.local;
    for gz in 0..grid.groups[2] {
        for gy in 0..grid.groups[1] {
            for gx in 0..grid.groups[0] {
                let mut members = Vec::new();
                for z in 0..lz {
                    for y in 0..ly {
                        for x in 0..lx {
                            let gid = [gx * lx + x, gy * ly + y, gz * lz + z];
                            if let Some(limit) = grid.limit
                                && (0..3).any(|c| gid[c] >= limit[c])
                            {
                                continue;
                            }
                            members.push((gid, [x, y, z]));
                        }
                    }
                }
                let shared = RefCell::new(HashMap::new());
                let threads = lx * ly * lz;
                // Each invocation: not yet run, stopped at a barrier, at a
                // group instruction, ready to go on, or ended.
                let mut slots: Vec<Slot> = members.iter().map(|_| Slot::Fresh).collect();
                let mut barriers = 0;
                let mut ended_since = 0;
                loop {
                    for (k, &(gid, [x, y, z])) in members.iter().enumerate() {
                        let resume = match std::mem::replace(&mut slots[k], Slot::Ended) {
                            Slot::Fresh => None,
                            Slot::Ready(state) => Some(state),
                            other => {
                                slots[k] = other;
                                continue;
                            }
                        };
                        let env = Env {
                            frag_coord: [0.0; 4],
                            sample_id: 0,
                            invocation: gid,
                            uniforms,
                            fetch: &plain,
                            read: &plain,
                            inputs: &no_inputs,
                            sample: &sample,
                            vertex: [0; 2],
                            push,
                            memory: &read,
                        };
                        let c = Compute {
                            workgroup: [gx, gy, gz],
                            local: [x, y, z],
                            index: (z * ly + y) * lx + x,
                            groups: grid.groups,
                            store: &store,
                            texel: &texel,
                            sampled: &sampled,
                            write_texel: &write_texel,
                            shared: &shared,
                            threads,
                        };
                        slots[k] = match run_parsed(
                            &parsed,
                            words,
                            &env,
                            None,
                            Some(&c),
                            resume,
                            None,
                            &Swaps::default(),
                        )
                        .map_err(|e| ExecError(format!("invocation {gid:?}: {}", e.0)))?
                        {
                            Outcome::Barrier(state) => Slot::Barrier(state),
                            Outcome::Group(state, r) => Slot::Group(state, r),
                            Outcome::Done(_) => {
                                ran += 1;
                                ended_since += 1;
                                Slot::Ended
                            }
                            Outcome::Probe(_) => {
                                return Err(ExecError("a probe in a dispatch".into()));
                            }
                        };
                    }
                    // GZ17: the group instructions, for each subgroup and
                    // instruction, over the invocations stopped at it.
                    if slots.iter().any(|s| matches!(s, Slot::Group(..))) {
                        resolve_groups(&members, &mut slots, lx, ly)?;
                        continue;
                    }
                    let stopped = slots
                        .iter()
                        .filter(|s| matches!(s, Slot::Barrier(_)))
                        .count();
                    if stopped == 0 {
                        break;
                    }
                    if ended_since > 0 {
                        return Err(ExecError(format!(
                            "group {:?}: after barrier {barriers}, {stopped} invocations reached another barrier and {ended_since} ended",
                            [gx, gy, gz]
                        )));
                    }
                    for s in &mut slots {
                        if let Slot::Barrier(state) = std::mem::replace(s, Slot::Ended) {
                            *s = Slot::Ready(state);
                        }
                    }
                    barriers += 1;
                }
            }
        }
    }
    Ok(ran)
}

/// Where an invocation of a [`dispatch`] is.
enum Slot {
    Fresh,
    Ready(Box<State>),
    Barrier(Box<State>),
    Group(Box<State>, group::Request),
    Ended,
}

/// Give every invocation stopped at a group instruction its result: the
/// invocations of one subgroup stopped at one instruction are its active
/// ones (GZ17).
fn resolve_groups(
    members: &[([u32; 3], [u32; 3])],
    slots: &mut [Slot],
    lx: u32,
    ly: u32,
) -> Result<(), ExecError> {
    let index = |k: usize| {
        let [x, y, z] = members[k].1;
        (z * ly + y) * lx + x
    };
    let mut sets: HashMap<(u32, usize), Vec<usize>> = HashMap::new();
    for (k, s) in slots.iter().enumerate() {
        if let Slot::Group(state, _) = s {
            sets.entry((index(k) / group::SIZE, state.pc))
                .or_default()
                .push(k);
        }
    }
    for ks in sets.values() {
        let lanes: Vec<(u32, &group::Request)> = ks
            .iter()
            .map(|&k| match &slots[k] {
                Slot::Group(_, r) => (index(k) % group::SIZE, r),
                _ => unreachable!("a member of the set is at the instruction"),
            })
            .collect();
        if lanes.iter().any(|(_, r)| r.opcode != lanes[0].1.opcode) {
            return Err(ExecError("two group instructions at one place".into()));
        }
        let results = group::resolve(&lanes)?;
        for (&k, v) in ks.iter().zip(results) {
            if let Slot::Group(mut state, r) = std::mem::replace(&mut slots[k], Slot::Ended) {
                state.values.insert(r.result, v);
                slots[k] = Slot::Ready(state);
            }
        }
    }
    Ok(())
}

/// Run the entry point of `words` once in `env`.
pub fn run(words: &[u32], env: &Env) -> Result<Effects, ExecError> {
    run_writing(words, env, None)
}

/// [`run`], with `store` writing a 32-bit word of device memory for the
/// stores and atomics of a draw's invocation (the probe and the misses of
/// GZ24); `false` where the device has no memory. The run of a
/// neighbouring pixel that a derivative takes writes nothing.
pub fn run_device(
    words: &[u32],
    env: &Env,
    store: &dyn Fn(u64, u32) -> bool,
) -> Result<Effects, ExecError> {
    run_writing(words, env, Some(store))
}

fn run_writing(
    words: &[u32],
    env: &Env,
    store: Option<&dyn Fn(u64, u32) -> bool>,
) -> Result<Effects, ExecError> {
    let parsed = parse(words)?;
    match run_parsed(
        &parsed,
        words,
        env,
        None,
        None,
        None,
        store,
        &Swaps::default(),
    )? {
        Outcome::Done(e) => Ok(e),
        Outcome::Probe(_) => Err(ExecError("a probe with no target".into())),
        Outcome::Barrier(_) | Outcome::Group(..) => {
            Err(ExecError("a barrier outside a dispatch".into()))
        }
    }
}

enum Outcome {
    Done(Effects),
    Probe(Val),
    /// Stopped at a control barrier (GZ15).
    Barrier(Box<State>),
    /// Stopped at a group instruction of the subgroup, after it, with its
    /// operands (GZ17).
    Group(Box<State>, group::Request),
}

/// The value at `path` inside a variable's value.
fn at_path<'v>(root: &'v mut Val, path: &[usize]) -> Result<&'v mut Val, ExecError> {
    let mut slot = root;
    for &p in path {
        slot = match slot {
            Val::Composite(v) => v
                .get_mut(p)
                .ok_or_else(|| ExecError("store index out of range".into()))?,
            _ => return Err(ExecError("store into a scalar".into())),
        };
    }
    Ok(slot)
}

/// The module's words read once: its types, constants, variables,
/// decorations and the body of its one function. A [`dispatch`] reads it
/// once for all its invocations.
struct Parsed<'w> {
    types: HashMap<u32, Ty>,
    values: HashMap<u32, Val>,
    vars: HashMap<u32, (u32, u32)>,
    /// The constant a variable starts at, where its declaration names one.
    inits: HashMap<u32, u32>,
    decorations: HashMap<u32, Vec<(u32, u32)>>,
    offsets: HashMap<(u32, u32), u32>,
    body: Vec<Ins<'w>>,
    subpass_types: Vec<u32>,
    /// The place in the body of each label.
    labels: HashMap<u32, usize>,
}

/// What an invocation stopped at a barrier holds (GZ15): its values, its
/// variables, its effects so far and where it goes on.
struct State {
    values: HashMap<u32, Val>,
    memory: HashMap<u32, Val>,
    unwritten: HashSet<u32>,
    effects: Effects,
    ptr_types: HashMap<u32, u32>,
    pc: usize,
    steps: u64,
}

/// Run the module; with `probe`, stop at the instruction of the body at
/// that index on its arrival of that number (from 1) and give the value of
/// the id, and take every derivative met on the way as zero (the run of a
/// neighbouring pixel for a derivative). The number is how often the run
/// that asks reached the derivative, so a derivative in a loop sees the
/// neighbour's value of the same iteration: SPIR-V defines a derivative
/// only where the quad runs together.
fn run_inner(
    words: &[u32],
    env: &Env,
    probe: Option<(usize, u32, u32)>,
    compute: Option<&Compute>,
    swaps: &Swaps,
) -> Result<Outcome, ExecError> {
    let parsed = parse(words)?;
    run_parsed(&parsed, words, env, probe, compute, None, None, swaps)
}

/// The values that the pixels of a quad exchanged so far, by the instruction, its
/// arrival and the pixel that gives the value. A pixel takes the values of
/// three others, whose runs take them of three others again, so without this
/// the runs grow by a factor with each exchange.
type Swaps = std::cell::RefCell<HashMap<(usize, u32, [u32; 2]), Val>>;

fn parse(words: &[u32]) -> Result<Parsed<'_>, ExecError> {
    if words.len() < 5 || words[0] != 0x0723_0203 {
        return Err(ExecError("not a SPIR-V module".into()));
    }
    let mut insts = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let count = (words[i] >> 16) as usize;
        if count == 0 || i + count > words.len() {
            return Err(ExecError(format!("bad instruction at word {i}")));
        }
        insts.push(Ins {
            opcode: words[i] as u16,
            w: &words[i + 1..i + count],
        });
        i += count;
    }

    let mut types: HashMap<u32, Ty> = HashMap::new();
    let mut values: HashMap<u32, Val> = HashMap::new();
    let mut vars: HashMap<u32, (u32, u32)> = HashMap::new();
    let mut inits: HashMap<u32, u32> = HashMap::new();
    let mut decorations: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
    // The `Offset` of each member of a struct, for an access chain through
    // a device address.
    let mut offsets: HashMap<(u32, u32), u32> = HashMap::new();
    let mut body = Vec::new();
    let mut in_function = false;
    let mut subpass_types: Vec<u32> = Vec::new();
    for ins in &insts {
        let w = ins.w;
        match ins.opcode {
            op::TYPE_VOID => {
                types.insert(w[0], Ty::Void);
            }
            op::TYPE_BOOL => {
                types.insert(w[0], Ty::Bool);
            }
            op::TYPE_INT => {
                types.insert(w[0], Ty::Int(w[1]));
            }
            op::TYPE_FLOAT if w[1] == 16 => {
                types.insert(w[0], Ty::Half);
            }
            op::TYPE_FLOAT => {
                types.insert(w[0], Ty::Float);
            }
            op::TYPE_VECTOR => {
                types.insert(w[0], Ty::Vector(w[1], w[2]));
            }
            op::TYPE_ARRAY => {
                let len = values.get(&w[2]).map(Val::bits32).unwrap_or(0);
                types.insert(w[0], Ty::Array(w[1], len));
            }
            OP_TYPE_RUNTIME_ARRAY => {
                types.insert(w[0], Ty::Array(w[1], 0));
            }
            op::TYPE_STRUCT => {
                types.insert(w[0], Ty::Struct(w[1..].to_vec()));
            }
            op::TYPE_IMAGE => {
                if w[2] == num::DIM_SUBPASS_DATA {
                    subpass_types.push(w[0]);
                }
                types.insert(w[0], Ty::Image(w[2], w[4] != 0));
            }
            op::TYPE_POINTER => {
                types.insert(w[0], Ty::Pointer(w[2]));
            }
            op::TYPE_FUNCTION | op::TYPE_SAMPLED_IMAGE => {
                types.insert(w[0], Ty::Other);
            }
            op::TYPE_SAMPLER => {
                types.insert(w[0], Ty::Sampler);
            }
            op::CONSTANT => {
                let v = match types.get(&w[0]) {
                    Some(Ty::Int(width)) => Val::Int {
                        bits: (u64::from(w[2]) | u64::from(w.get(3).copied().unwrap_or(0)) << 32)
                            & mask(*width),
                        width: *width,
                    },
                    Some(Ty::Float) => Val::Float(f32::from_bits(w[2])),
                    Some(Ty::Half) => Val::Int {
                        bits: u64::from(w[2]) & mask(16),
                        width: 16,
                    },
                    _ => return Err(ExecError("constant of an unknown type".into())),
                };
                values.insert(w[1], v);
            }
            op::CONSTANT_COMPOSITE => {
                let parts = w[2..]
                    .iter()
                    .map(|id| values.get(id).cloned().unwrap_or(Val::Undef))
                    .collect();
                values.insert(w[1], Val::Composite(parts));
            }
            op::CONSTANT_TRUE => {
                values.insert(w[1], Val::Bool(true));
            }
            op::CONSTANT_FALSE => {
                values.insert(w[1], Val::Bool(false));
            }
            op::VARIABLE => {
                let pointee = match types.get(&w[0]) {
                    Some(Ty::Pointer(p)) => *p,
                    _ => return Err(ExecError("variable without a pointer type".into())),
                };
                vars.insert(w[1], (w[2], pointee));
                if let Some(&init) = w.get(3) {
                    inits.insert(w[1], init);
                }
            }
            op::DECORATE => {
                decorations
                    .entry(w[0])
                    .or_default()
                    .push((w[1], w.get(2).copied().unwrap_or(0)));
            }
            op::MEMBER_DECORATE if w.get(2) == Some(&DEC_OFFSET) => {
                offsets.insert((w[0], w[1]), w.get(3).copied().unwrap_or(0));
            }
            op::FUNCTION => in_function = true,
            op::FUNCTION_END => in_function = false,
            _ if in_function => body.push(*ins),
            _ => {}
        }
    }
    let labels = body
        .iter()
        .enumerate()
        .filter(|(_, i)| i.opcode == op::LABEL)
        .map(|(n, i)| (i.w[0], n))
        .collect();
    Ok(Parsed {
        types,
        values,
        vars,
        inits,
        decorations,
        offsets,
        body,
        subpass_types,
        labels,
    })
}

/// Run a parsed module from its start, or from the barrier where `resume`
/// stopped.
#[allow(clippy::too_many_arguments)]
fn run_parsed(
    parsed: &Parsed,
    words: &[u32],
    env: &Env,
    probe: Option<(usize, u32, u32)>,
    compute: Option<&Compute>,
    resume: Option<Box<State>>,
    device_store: Option<&dyn Fn(u64, u32) -> bool>,
    swaps: &Swaps,
) -> Result<Outcome, ExecError> {
    // Who writes device memory: a dispatch, or a draw's invocation run by
    // `run_device`. A neighbour's run for a derivative writes nothing.
    let store: Option<&dyn Fn(u64, u32) -> bool> = match compute {
        Some(c) => Some(c.store),
        None => device_store,
    };
    let types = &parsed.types;
    let vars = &parsed.vars;
    let inits = &parsed.inits;
    let decorations = &parsed.decorations;
    let offsets = &parsed.offsets;
    let subpass_types = &parsed.subpass_types;
    let body = &parsed.body;
    // GZ17: a resumed invocation takes its values and variables from where
    // it stopped, so they are not made again.
    let resuming = resume.is_some();
    let mut values = if resuming {
        HashMap::new()
    } else {
        parsed.values.clone()
    };

    let decoration = |id: u32, d: u32| -> Option<u32> {
        decorations
            .get(&id)
            .and_then(|v| v.iter().find(|(k, _)| *k == d).map(|(_, x)| *x))
    };

    fn zero(types: &HashMap<u32, Ty>, t: u32) -> Val {
        match types.get(&t) {
            Some(Ty::Int(w)) => Val::Int { bits: 0, width: *w },
            Some(Ty::Float) => Val::Float(0.0),
            Some(Ty::Bool) => Val::Bool(false),
            Some(Ty::Vector(e, n)) | Some(Ty::Array(e, n)) => {
                Val::Composite((0..*n).map(|_| zero(types, *e)).collect())
            }
            Some(Ty::Struct(m)) => Val::Composite(m.iter().map(|e| zero(types, *e)).collect()),
            _ => Val::Undef,
        }
    }

    let mut memory: HashMap<u32, Val> = HashMap::new();
    // The Private and Output variables nothing has stored to yet: SPIR-V
    // leaves their value undefined, so a load of one is the translator's
    // mistake, which a driver would not report. Not so for an array, the
    // register file: a guarded write takes the register it leaves alone, which
    // the program itself may never have written.
    let mut unwritten: HashSet<u32> = vars
        .iter()
        .filter(|(id, (sc, pointee))| {
            matches!(*sc, num::SC_PRIVATE | num::SC_OUTPUT)
                && !inits.contains_key(id)
                && !matches!(types.get(pointee), Some(Ty::Array(..)))
        })
        .map(|(id, _)| *id)
        .collect();
    let mut outputs: Vec<(u32, u32)> = Vec::new();
    let mut builtin_outputs: Vec<(u32, u32)> = Vec::new();
    let mut scalar_outputs: Vec<(u32, u32, u32)> = Vec::new();
    // The scalar inputs by variable, and the bindings of input attachments.
    let mut inputs: HashMap<u32, InputAt> = HashMap::new();
    let mut subpasses: Vec<u32> = Vec::new();
    // The Dim and arrayedness of each image binding.
    let mut image_kinds: HashMap<u32, (u32, bool)> = HashMap::new();
    let has = |id: u32, d: u32| -> bool {
        decorations
            .get(&id)
            .is_some_and(|v| v.iter().any(|(k, _)| *k == d))
    };
    for (&id, &(sc, pointee)) in vars {
        let v = match sc {
            num::SC_INPUT => match decoration(id, num::DEC_BUILTIN) {
                Some(num::BUILTIN_FRAG_COORD) => {
                    Val::Composite(env.frag_coord.iter().map(|f| Val::Float(*f)).collect())
                }
                Some(num::BUILTIN_SAMPLE_ID) => Val::Int {
                    bits: env.sample_id as u32 as u64,
                    width: 32,
                },
                // GZ33z: an invocation of the executor covers its one
                // sample.
                Some(num::BUILTIN_SAMPLE_MASK) => Val::Composite(vec![Val::Int {
                    bits: 1u64 << (env.sample_id.clamp(0, 31) as u32),
                    width: 32,
                }]),
                // GZ30b: the executor's point is a square of
                // [`POINT_SIDE`] pixels at the origin, its coordinate from
                // the upper left.
                Some(num::BUILTIN_POINT_COORD) => Val::Composite(
                    env.frag_coord[..2]
                        .iter()
                        .map(|f| Val::Float(*f / POINT_SIDE))
                        .collect(),
                ),
                Some(num::BUILTIN_PRIMITIVE_ID) => Val::Int {
                    bits: u64::from(PRIMITIVE_ID),
                    width: 32,
                },
                // GZ28: the executor runs no helper invocation.
                Some(num::BUILTIN_HELPER_INVOCATION) => Val::Bool(false),
                // GZ28e: the executor draws front faces.
                Some(num::BUILTIN_FRONT_FACING) => Val::Bool(true),
                // GZ26b2b: the layer of a fragment invocation is the third
                // of its invocation numbers.
                Some(num::BUILTIN_LAYER) => Val::Int {
                    bits: u64::from(env.invocation[2]),
                    width: 32,
                },
                Some(BUILTIN_VERTEX_INDEX) => Val::Int {
                    bits: u64::from(env.vertex[0]),
                    width: 32,
                },
                Some(BUILTIN_INSTANCE_INDEX) => Val::Int {
                    bits: u64::from(env.vertex[1]),
                    width: 32,
                },
                Some(num::BUILTIN_GLOBAL_INVOCATION_ID) => Val::Composite(
                    env.invocation
                        .iter()
                        .map(|x| Val::Int {
                            bits: u64::from(*x),
                            width: 32,
                        })
                        .collect(),
                ),
                Some(
                    b @ (BUILTIN_WORKGROUP_ID
                    | BUILTIN_LOCAL_INVOCATION_ID
                    | BUILTIN_LOCAL_INVOCATION_INDEX
                    | BUILTIN_NUM_WORKGROUPS),
                ) => {
                    let c = compute.ok_or_else(|| {
                        ExecError(format!("input built-in {b} outside a dispatch"))
                    })?;
                    let uint = |x: u32| Val::Int {
                        bits: u64::from(x),
                        width: 32,
                    };
                    match b {
                        BUILTIN_WORKGROUP_ID => Val::Composite(c.workgroup.map(uint).to_vec()),
                        BUILTIN_LOCAL_INVOCATION_ID => Val::Composite(c.local.map(uint).to_vec()),
                        BUILTIN_NUM_WORKGROUPS => Val::Composite(c.groups.map(uint).to_vec()),
                        _ => uint(c.index),
                    }
                }
                Some(b)
                    if compute.is_some_and(|c| group::builtin(b, c.index, c.threads).is_some()) =>
                {
                    let c = compute.expect("checked");
                    group::builtin(b, c.index, c.threads).expect("checked")
                }
                Some(b) => return Err(ExecError(format!("input built-in {b}"))),
                None => {
                    let location = decoration(id, num::DEC_LOCATION)
                        .ok_or_else(|| ExecError(format!("input {id} has no location")))?;
                    let at = InputAt {
                        location,
                        component: decoration(id, num::DEC_COMPONENT).unwrap_or(0),
                        flat: has(id, num::DEC_FLAT),
                        noperspective: has(id, num::DEC_NO_PERSPECTIVE),
                        at: At::Center,
                        frag_coord: env.frag_coord,
                    };
                    inputs.insert(id, at);
                    Val::Float((env.inputs)(&at))
                }
            },
            num::SC_UNIFORM => {
                // The words of the buffer fill its integers in order.
                fn fill(v: &mut Val, words: &mut impl Iterator<Item = u32>) {
                    match v {
                        Val::Composite(parts) => parts.iter_mut().for_each(|p| fill(p, words)),
                        Val::Int { bits, .. } => *bits = u64::from(words.next().unwrap_or(0)),
                        _ => {}
                    }
                }
                let mut v = zero(types, pointee);
                fill(&mut v, &mut env.uniforms.iter().copied());
                v
            }
            SC_PUSH_CONSTANT => {
                // The words fill the integers in order, two to a 64-bit one.
                fn fill(v: &mut Val, words: &mut impl Iterator<Item = u32>) {
                    match v {
                        Val::Composite(parts) => parts.iter_mut().for_each(|p| fill(p, words)),
                        Val::Int { bits, width } => {
                            let lo = u64::from(words.next().unwrap_or(0));
                            *bits = if *width == 64 {
                                lo | u64::from(words.next().unwrap_or(0)) << 32
                            } else {
                                lo
                            };
                        }
                        _ => {}
                    }
                }
                let mut v = zero(types, pointee);
                fill(&mut v, &mut env.push.iter().copied());
                v
            }
            num::SC_UNIFORM_CONSTANT => {
                let binding = decoration(id, num::DEC_BINDING).unwrap_or(u32::MAX);
                if subpass_types.contains(&pointee) {
                    subpasses.push(binding);
                }
                match types.get(&pointee) {
                    Some(Ty::Sampler) => Val::Sampler(binding),
                    // An array of samplers (the sampler heap of GD19, GZ23):
                    // element `i` is reported as binding `binding + i`.
                    Some(Ty::Array(e, len)) if matches!(types.get(e), Some(Ty::Sampler)) => {
                        Val::Composite((0..*len).map(|i| Val::Sampler(binding + i)).collect())
                    }
                    // An array of images (the table of GZ24): element `i`
                    // is binding `binding + i`.
                    Some(Ty::Array(e, len)) if matches!(types.get(e), Some(Ty::Image(..))) => {
                        if let Some(Ty::Image(dim, arrayed)) = types.get(e) {
                            for i in 0..*len {
                                image_kinds.insert(binding + i, (*dim, *arrayed));
                            }
                        }
                        Val::Composite((0..*len).map(|i| Val::Image(binding + i)).collect())
                    }
                    Some(Ty::Image(dim, arrayed)) => {
                        image_kinds.insert(binding, (*dim, *arrayed));
                        Val::Image(binding)
                    }
                    _ => Val::Image(binding),
                }
            }
            num::SC_OUTPUT => {
                match decoration(id, num::DEC_BUILTIN) {
                    Some(b) => builtin_outputs.push((id, b)),
                    None if matches!(types.get(&pointee), Some(Ty::Float)) => {
                        scalar_outputs.push((
                            id,
                            decoration(id, num::DEC_LOCATION).unwrap_or(0),
                            decoration(id, num::DEC_COMPONENT).unwrap_or(0),
                        ))
                    }
                    None => outputs.push((id, decoration(id, num::DEC_LOCATION).unwrap_or(0))),
                }
                zero(types, pointee)
            }
            // GZ15: work group memory is the group's, kept by the dispatch;
            // it starts zero.
            SC_WORKGROUP => {
                let c = compute.ok_or_else(|| {
                    ExecError(format!("work group variable {id} outside a dispatch"))
                })?;
                c.shared
                    .borrow_mut()
                    .entry(id)
                    .or_insert_with(|| zero(types, pointee));
                continue;
            }
            _ if resuming => continue,
            // #1882: a variable with an initializer starts at it.
            _ if inits.contains_key(&id) => values
                .get(&inits[&id])
                .cloned()
                .ok_or_else(|| ExecError(format!("the initializer of variable {id}")))?,
            _ => zero(types, pointee),
        };
        memory.insert(id, v);
    }

    let mut effects = Effects::default();
    let get = |values: &HashMap<u32, Val>, id: u32| -> Result<Val, ExecError> {
        values
            .get(&id)
            .cloned()
            .or_else(|| {
                vars.contains_key(&id).then(|| Val::Ptr {
                    var: id,
                    path: vec![],
                })
            })
            .ok_or_else(|| ExecError(format!("id {id} has no value")))
    };
    let result_width = |t: u32| -> u32 {
        match types.get(&t) {
            Some(Ty::Int(w)) => *w,
            _ => 32,
        }
    };

    let labels = &parsed.labels;
    let target = |id: u32| -> Result<usize, ExecError> {
        labels
            .get(&id)
            .copied()
            .ok_or_else(|| ExecError(format!("no label {id}")))
    };
    let float = |v: &Val| -> Result<f32, ExecError> {
        match v {
            Val::Float(f) => Ok(*f),
            Val::Undef => Ok(0.0),
            v => Err(ExecError(format!("{v:?} is not a float"))),
        }
    };
    // A float or a half, which a comparison takes as it is.
    let compared = |v: &Val| match v {
        Val::Int { bits, width: 16 } => Ok(f16_to_f32(*bits as u16)),
        v => float(v),
    };
    let boolean = |v: &Val| -> Result<bool, ExecError> {
        match v {
            Val::Bool(b) => Ok(*b),
            v => Err(ExecError(format!("{v:?} is not a bool"))),
        }
    };

    // The pointer type of each value that is a device address, for an access
    // chain through it.
    let mut ptr_types: HashMap<u32, u32> = HashMap::new();
    let mut pc = 0;
    let mut steps = 0u64;
    if let Some(saved) = resume {
        let saved = *saved;
        values = saved.values;
        memory = saved.memory;
        unwritten = saved.unwritten;
        effects = saved.effects;
        ptr_types = saved.ptr_types;
        pc = saved.pc;
        steps = saved.steps;
    }
    let shared = |var: u32| vars.get(&var).is_some_and(|(sc, _)| *sc == SC_WORKGROUP);
    // The arrivals of a probe at its instruction, and how often this run
    // reached each derivative.
    let mut arrivals = 0u32;
    let mut reached: HashMap<usize, u32> = HashMap::new();
    while pc < body.len() {
        steps += 1;
        if steps > MAX_STEPS {
            return Err(ExecError(format!("more than {MAX_STEPS} steps")));
        }
        if let Some((at, id, nth)) = probe
            && pc == at
        {
            arrivals += 1;
            if arrivals == nth {
                return Ok(Outcome::Probe(get(&values, id)?));
            }
        }
        let ins = body[pc];
        pc += 1;
        let w = ins.w;
        let v = match ins.opcode {
            op::DPDX | op::DPDY if probe.is_some() => Val::Float(0.0),
            op::DPDX | op::DPDY => {
                let here = float(&get(&values, w[2])?)?;
                let mut next = *env;
                // The other pixel of the quad, whose pixels are at even places.
                let c = usize::from(ins.opcode == op::DPDY);
                let odd = next.frag_coord[c].floor() as u32 & 1 == 1;
                next.frag_coord[c] += if odd { -1.0 } else { 1.0 };
                let nth = reached.entry(pc - 1).or_insert(0);
                *nth += 1;
                let probe = Some((pc - 1, w[2], *nth));
                let Outcome::Probe(there) = run_inner(words, &next, probe, compute, swaps)? else {
                    return Err(ExecError("the neighbour's run ended early".into()));
                };
                let there = float(&there)?;
                Val::Float(if odd { here - there } else { there - here })
            }
            // G377: in a fragment, the value in the neighbour of the quad,
            // whose pixels are at even places: x, y or both the other of
            // the pair. A dispatch's is a group instruction (GZ17).
            op::QUAD_SWAP if compute.is_none() => {
                let Val::Int { bits, .. } = get(&values, w[4])? else {
                    return Err(ExecError("the direction of a quad swap".into()));
                };
                let mut next = *env;
                for (c, on) in [(0, bits != 1), (1, bits != 0)] {
                    if on {
                        let odd = next.frag_coord[c].floor() as u32 & 1 == 1;
                        next.frag_coord[c] += if odd { -1.0 } else { 1.0 };
                    }
                }
                let nth = reached.entry(pc - 1).or_insert(0);
                *nth += 1;
                let probe = Some((pc - 1, w[3], *nth));
                let pixel = [0, 1].map(|c| next.frag_coord[c].floor() as u32);
                let place = (pc - 1, *nth, pixel);
                let known = swaps.borrow().get(&place).cloned();
                match known {
                    Some(there) => there,
                    None => {
                        let Outcome::Probe(there) = run_inner(words, &next, probe, compute, swaps)?
                        else {
                            return Err(ExecError("the neighbour's run ended early".into()));
                        };
                        swaps.borrow_mut().insert(place, there.clone());
                        there
                    }
                }
            }
            op::F_MOD => {
                let a = float(&get(&values, w[2])?)?;
                let b = float(&get(&values, w[3])?)?;
                Val::Float(a - b * (a / b).floor())
            }
            op::RETURN => break,
            op::LABEL | op::SELECTION_MERGE | op::LOOP_MERGE => continue,
            op::BRANCH => {
                pc = target(w[0])?;
                continue;
            }
            op::BRANCH_CONDITIONAL => {
                let c = boolean(&get(&values, w[0])?)?;
                pc = target(if c { w[1] } else { w[2] })?;
                continue;
            }
            op::I_ADD
            | op::I_SUB
            | op::I_MUL
            | op::BITWISE_XOR
            | op::SHIFT_RIGHT_ARITHMETIC
            | OP_U_DIV
            | OP_U_MOD => {
                let opcode = ins.opcode;
                zip_int(
                    &get(&values, w[2])?,
                    &get(&values, w[3])?,
                    &|a, b, width| match opcode {
                        op::I_ADD => Ok(a.wrapping_add(b)),
                        op::I_SUB => Ok(a.wrapping_sub(b)),
                        op::I_MUL => Ok(a.wrapping_mul(b)),
                        op::BITWISE_XOR => Ok(a ^ b),
                        OP_U_DIV | OP_U_MOD if b & mask(width) == 0 => {
                            Err(ExecError("an unsigned division by zero".into()))
                        }
                        OP_U_DIV => Ok((a & mask(width)) / (b & mask(width))),
                        OP_U_MOD => Ok((a & mask(width)) % (b & mask(width))),
                        _ => {
                            let sh = (b.min(u64::from(width - 1))) as u32;
                            Ok((sext(a, width) >> sh) as u64)
                        }
                    },
                )?
            }
            op::S_NEGATE => {
                let (a, width) = get(&values, w[2])?.int()?;
                Val::Int {
                    bits: a.wrapping_neg() & mask(width),
                    width,
                }
            }
            op::BIT_REVERSE => {
                let (a, width) = get(&values, w[2])?.int()?;
                Val::Int {
                    bits: a.reverse_bits() >> (64 - width),
                    width,
                }
            }
            op::BIT_COUNT => {
                let (a, _) = get(&values, w[2])?.int()?;
                Val::Int {
                    bits: u64::from(a.count_ones()),
                    width: result_width(w[0]),
                }
            }
            op::LOGICAL_OR | op::LOGICAL_AND => {
                let a = boolean(&get(&values, w[2])?)?;
                let b = boolean(&get(&values, w[3])?)?;
                Val::Bool(if ins.opcode == op::LOGICAL_OR {
                    a || b
                } else {
                    a && b
                })
            }
            op::LOGICAL_NOT => Val::Bool(!boolean(&get(&values, w[2])?)?),
            op::IS_NAN => Val::Bool(compared(&get(&values, w[2])?)?.is_nan()),
            op::IS_INF => Val::Bool(float(&get(&values, w[2])?)?.is_infinite()),
            op::F_NEGATE => Val::Float(-float(&get(&values, w[2])?)?),
            // GZ31w: `SPV_KHR_fma`'s fused multiply-add.
            op::FMA_KHR if matches!(types.get(&w[0]), Some(Ty::Half)) => {
                let [a, b, c] = [w[2], w[3], w[4]].map(|id| match get(&values, id) {
                    Ok(Val::Int { bits, width: 16 }) => Ok(f16_to_f32(bits as u16)),
                    v => Err(ExecError(format!("a half fma of {v:?}"))),
                });
                Val::Int {
                    bits: u64::from(half_fma(a?, b?, c?)),
                    width: 16,
                }
            }
            op::FMA_KHR => {
                let a = float(&get(&values, w[2])?)?;
                let b = float(&get(&values, w[3])?)?;
                let c = float(&get(&values, w[4])?)?;
                Val::Float(a.mul_add(b, c))
            }
            op::F_ADD | op::F_SUB | op::F_MUL | op::F_DIV => {
                let half = matches!(types.get(&w[0]), Some(Ty::Half));
                let [a, b] = [w[2], w[3]].map(|id| {
                    let v = get(&values, id)?;
                    if half { compared(&v) } else { float(&v) }
                });
                let (a, b) = (a?, b?);
                let r = match ins.opcode {
                    op::F_ADD => a + b,
                    op::F_SUB => a - b,
                    op::F_MUL => a * b,
                    _ => a / b,
                };
                // The nearest half of the float is that of the exact value.
                match half {
                    true => Val::Int {
                        bits: u64::from(f32_to_f16(r)),
                        width: 16,
                    },
                    false => Val::Float(r),
                }
            }
            op::F_ORD_EQUAL
            | op::F_ORD_NOT_EQUAL
            | op::F_ORD_LESS_THAN
            | op::F_ORD_GREATER_THAN
            | op::F_ORD_LESS_THAN_EQUAL
            | op::F_ORD_GREATER_THAN_EQUAL => {
                let a = compared(&get(&values, w[2])?)?;
                let b = compared(&get(&values, w[3])?)?;
                Val::Bool(match ins.opcode {
                    op::F_ORD_EQUAL => a == b,
                    // Ordered: false where either is NaN.
                    op::F_ORD_NOT_EQUAL => a.partial_cmp(&b).is_some_and(|o| o.is_ne()),
                    op::F_ORD_LESS_THAN => a < b,
                    op::F_ORD_GREATER_THAN => a > b,
                    op::F_ORD_LESS_THAN_EQUAL => a <= b,
                    _ => a >= b,
                })
            }
            // Between a half and a 32-bit float, under the modes that the
            // module names: the nearest even half, subnormals kept.
            op::F_CONVERT => match (get(&values, w[2])?, types.get(&w[0])) {
                (Val::Float(f), Some(Ty::Half)) => Val::Int {
                    bits: u64::from(f32_to_f16(f)),
                    width: 16,
                },
                (Val::Int { bits, width: 16 }, Some(Ty::Float)) => {
                    Val::Float(f16_to_f32(bits as u16))
                }
                (v, _) => return Err(ExecError(format!("convert of {v:?}"))),
            },
            op::CONVERT_U_TO_F => {
                let (a, _) = get(&values, w[2])?.int()?;
                Val::Float(a as f32)
            }
            op::CONVERT_S_TO_F => {
                let (a, width) = get(&values, w[2])?.int()?;
                Val::Float(sext(a, width) as f32)
            }
            op::CONVERT_F_TO_S => {
                let f = float(&get(&values, w[2])?)?;
                let width = result_width(w[0]);
                Val::Int {
                    bits: (f as i64) as u64 & mask(width),
                    width,
                }
            }
            OP_CONVERT_U_TO_PTR => Val::Device(get(&values, w[2])?.int()?.0),
            // GZ16b: the texel of a storage image, for an atomic; the
            // sample is 0, a multisampled image being refused.
            OP_IMAGE_TEXEL_POINTER => {
                let Val::Ptr { var, .. } = get(&values, w[2])? else {
                    return Err(ExecError("a texel pointer of a non-pointer".into()));
                };
                let Some(Val::Image(binding)) = memory.get(&var) else {
                    return Err(ExecError("a texel pointer into a non-image".into()));
                };
                let binding = *binding;
                if get(&values, w[4])?.bits32() != 0 {
                    return Err(ExecError("a texel pointer to a sample other than 0".into()));
                }
                let coord = match get(&values, w[3])? {
                    v @ Val::Composite(_) => v,
                    v => Val::Composite(vec![v]),
                };
                let c = coord.parts()?;
                Val::Texel(binding, [0, 1, 2].map(|i| c.get(i).map_or(0, Val::bits32)))
            }
            op::ACCESS_CHAIN if matches!(get(&values, w[2])?, Val::Device(_)) => {
                let Val::Device(mut address) = get(&values, w[2])? else {
                    unreachable!()
                };
                let mut t = match ptr_types.get(&w[2]).and_then(|p| types.get(p)) {
                    Some(Ty::Pointer(p)) => *p,
                    _ => {
                        return Err(ExecError(
                            "an access chain of an untyped device pointer".into(),
                        ));
                    }
                };
                for idx in &w[3..] {
                    let (bits, width) = get(&values, *idx)?.int()?;
                    let i = sext(bits, width);
                    let (next, step) = match types.get(&t) {
                        Some(Ty::Struct(m)) => {
                            let member = *m
                                .get(i as usize)
                                .ok_or_else(|| ExecError("a member out of range".into()))?;
                            let off = offsets.get(&(t, i as u32)).copied().ok_or_else(|| {
                                ExecError("a device struct member with no offset".into())
                            })?;
                            address = address.wrapping_add(u64::from(off));
                            (member, 0)
                        }
                        Some(Ty::Array(e, _)) => {
                            let stride = decoration(t, num::DEC_ARRAY_STRIDE)
                                .ok_or_else(|| ExecError("a device array with no stride".into()))?;
                            (*e, i64::from(stride))
                        }
                        Some(Ty::Vector(e, _)) => {
                            let size = match types.get(e) {
                                Some(Ty::Int(w)) => i64::from(*w / 8),
                                _ => 4,
                            };
                            (*e, size)
                        }
                        other => return Err(ExecError(format!("an access chain into {other:?}"))),
                    };
                    address = address.wrapping_add(i.wrapping_mul(step) as u64);
                    t = next;
                }
                Val::Device(address)
            }
            op::LOAD if matches!(get(&values, w[2])?, Val::Device(_)) => {
                let Val::Device(address) = get(&values, w[2])? else {
                    unreachable!()
                };
                let (width, count) = match types.get(&w[0]) {
                    Some(Ty::Vector(e, n)) => (result_width(*e), *n),
                    _ => (result_width(w[0]), 1),
                };
                let word = |a: u64| -> Result<u64, ExecError> {
                    (env.memory)(a).map(u64::from).ok_or_else(|| {
                        ExecError(format!(
                            "a read of device address {a:#x}, where there is no memory"
                        ))
                    })
                };
                if !address.is_multiple_of(u64::from(width / 8)) {
                    return Err(ExecError(format!(
                        "a {width}-bit read of device address {address:#x}, which is not aligned"
                    )));
                }
                let read = |a: u64| -> Result<Val, ExecError> {
                    let bits = match width {
                        32 => word(a)?,
                        64 => word(a)? | word(a + 4)? << 32,
                        _ => return Err(ExecError(format!("a {width}-bit device read"))),
                    };
                    Ok(Val::Int { bits, width })
                };
                match count {
                    1 => read(address)?,
                    n => Val::Composite(
                        (0..u64::from(n))
                            .map(|i| read(address + i * u64::from(width / 8)))
                            .collect::<Result<_, _>>()?,
                    ),
                }
            }
            op::LOAD => {
                let Val::Ptr { var, path } = get(&values, w[2])? else {
                    return Err(ExecError("load of a non-pointer".into()));
                };
                if unwritten.contains(&var) {
                    let (sc, pointee) = vars[&var];
                    return Err(ExecError(format!(
                        "a load of variable {var} (storage class {sc}, type {:?}), which nothing has stored to",
                        types.get(&pointee)
                    )));
                }
                // The element is found by reference and only it is copied:
                // a register file or a hidden array of GD13 is large.
                fn element(root: Option<&Val>, path: &[usize]) -> Result<Val, ExecError> {
                    let mut v = match root {
                        Some(v) => v,
                        None => return Ok(Val::Undef),
                    };
                    for p in path {
                        v = match v.parts()?.get(*p) {
                            Some(v) => v,
                            None => return Ok(Val::Undef),
                        };
                    }
                    Ok(v.clone())
                }
                if shared(var) {
                    let c = compute.ok_or_else(|| ExecError("work group memory".into()))?;
                    element(c.shared.borrow().get(&var), &path)?
                } else {
                    element(memory.get(&var), &path)?
                }
            }
            // A neighbour of the quad writes nothing, but it runs on past its
            // stores to a later exchange.
            op::STORE if probe.is_some() && matches!(get(&values, w[0])?, Val::Device(_)) => {
                continue;
            }
            op::STORE if matches!(get(&values, w[0])?, Val::Device(_)) => {
                let Val::Device(mut address) = get(&values, w[0])? else {
                    unreachable!()
                };
                let store = store.ok_or_else(|| {
                    ExecError("a store to device memory outside a dispatch".into())
                })?;
                let elements = match get(&values, w[1])? {
                    Val::Composite(v) => v,
                    v => vec![v],
                };
                for v in elements {
                    let (bits, width) = v.int()?;
                    if !address.is_multiple_of(u64::from(width / 8)) {
                        return Err(ExecError(format!(
                            "a {width}-bit write of device address {address:#x}, which is not aligned"
                        )));
                    }
                    let words: &[(u64, u32)] = match width {
                        32 => &[(address, bits as u32)],
                        64 => &[(address, bits as u32), (address + 4, (bits >> 32) as u32)],
                        _ => return Err(ExecError(format!("a {width}-bit device write"))),
                    };
                    for &(a, v) in words {
                        if !store(a, v) {
                            return Err(ExecError(format!(
                                "a write of device address {a:#x}, where there is no memory"
                            )));
                        }
                    }
                    address += u64::from(width / 8);
                }
                continue;
            }
            op::STORE => {
                let Val::Ptr { var, path } = get(&values, w[0])? else {
                    return Err(ExecError("store to a non-pointer".into()));
                };
                unwritten.remove(&var);
                let value = get(&values, w[1])?;
                if shared(var) {
                    let c = compute.ok_or_else(|| ExecError("work group memory".into()))?;
                    let mut map = c.shared.borrow_mut();
                    let root = map
                        .get_mut(&var)
                        .ok_or_else(|| ExecError("store target".into()))?;
                    *at_path(root, &path)? = value;
                } else {
                    let root = memory
                        .get_mut(&var)
                        .ok_or_else(|| ExecError("store target".into()))?;
                    *at_path(root, &path)? = value;
                }
                continue;
            }
            // GZ15: a barrier of the work group stops the invocation; the
            // dispatch runs the others of its group to it and then goes on.
            OP_CONTROL_BARRIER => {
                if compute.is_none() {
                    return Err(ExecError("a control barrier outside a dispatch".into()));
                }
                return Ok(Outcome::Barrier(Box::new(State {
                    values,
                    memory,
                    unwritten,
                    effects,
                    ptr_types,
                    pc,
                    steps,
                })));
            }
            // The executor runs one invocation at a time against one memory,
            // so every write is seen by the next read: a memory barrier
            // orders nothing more.
            OP_MEMORY_BARRIER => continue,
            // GZ17: a group instruction of the subgroup stops the
            // invocation; the dispatch gives the result to every
            // invocation of the subgroup stopped at it.
            o if group::is_exchange(o) => {
                if compute.is_none() {
                    return Err(ExecError("a group instruction outside a dispatch".into()));
                }
                let r = group::request(o, w, &|id| get(&values, id))?;
                return Ok(Outcome::Group(
                    Box::new(State {
                        values,
                        memory,
                        unwritten,
                        effects,
                        ptr_types,
                        pc,
                        steps,
                    }),
                    r,
                ));
            }
            o if group::is_local(o) => {
                let c = compute
                    .ok_or_else(|| ExecError("a group instruction outside a dispatch".into()))?;
                group::local(o, w, c.index % group::SIZE, &|id| get(&values, id))?
            }
            OP_ATOMIC_EXCHANGE
            | OP_ATOMIC_COMPARE_EXCHANGE
            | OP_ATOMIC_I_ADD
            | OP_ATOMIC_I_SUB
            | OP_ATOMIC_S_MIN
            | OP_ATOMIC_U_MIN
            | OP_ATOMIC_S_MAX
            | OP_ATOMIC_U_MAX
            | OP_ATOMIC_AND
            | OP_ATOMIC_OR
            | OP_ATOMIC_XOR => {
                let width = result_width(w[0]);
                let (value, comparator) = if ins.opcode == OP_ATOMIC_COMPARE_EXCHANGE {
                    (get(&values, w[6])?.int()?.0, get(&values, w[7])?.int()?.0)
                } else {
                    (get(&values, w[5])?.int()?.0, 0)
                };
                let opcode = ins.opcode;
                let apply = |old: u64| -> u64 {
                    let (a, b) = (old & mask(width), value & mask(width));
                    let (sa, sb) = (sext(a, width), sext(b, width));
                    let r = match opcode {
                        OP_ATOMIC_EXCHANGE => b,
                        OP_ATOMIC_COMPARE_EXCHANGE => {
                            if a == comparator & mask(width) {
                                b
                            } else {
                                a
                            }
                        }
                        OP_ATOMIC_I_ADD => a.wrapping_add(b),
                        OP_ATOMIC_I_SUB => a.wrapping_sub(b),
                        OP_ATOMIC_S_MIN => sa.min(sb) as u64,
                        OP_ATOMIC_U_MIN => a.min(b),
                        OP_ATOMIC_S_MAX => sa.max(sb) as u64,
                        OP_ATOMIC_U_MAX => a.max(b),
                        OP_ATOMIC_AND => a & b,
                        OP_ATOMIC_OR => a | b,
                        _ => a ^ b,
                    };
                    r & mask(width)
                };
                let old = match get(&values, w[2])? {
                    Val::Device(address) => {
                        // 32 bits, and 64 for the probe's set (GZ24).
                        let bytes = u64::from(width / 8);
                        if !matches!(width, 32 | 64) || !address.is_multiple_of(bytes) {
                            return Err(ExecError(format!(
                                "a {width}-bit atomic at device address {address:#x}"
                            )));
                        }
                        let none = || {
                            ExecError(format!(
                                "an atomic at device address {address:#x}, where there is no memory"
                            ))
                        };
                        let mut old = u64::from((env.memory)(address).ok_or_else(none)?);
                        if width == 64 {
                            old |= u64::from((env.memory)(address + 4).ok_or_else(none)?) << 32;
                        }
                        match store {
                            Some(store) => {
                                let new = apply(old);
                                if !store(address, new as u32)
                                    || (width == 64 && !store(address + 4, (new >> 32) as u32))
                                {
                                    return Err(none());
                                }
                            }
                            None if probe.is_some() => {}
                            None => {
                                return Err(ExecError("an atomic outside a dispatch".into()));
                            }
                        }
                        old
                    }
                    Val::Ptr { var, path } => {
                        let c = compute
                            .ok_or_else(|| ExecError("an atomic outside a dispatch".into()))?;
                        let mut map = c.shared.borrow_mut();
                        let root = if shared(var) {
                            map.get_mut(&var)
                        } else {
                            memory.get_mut(&var)
                        }
                        .ok_or_else(|| ExecError("atomic target".into()))?;
                        let slot = at_path(root, &path)?;
                        let (old, _) = slot.int()?;
                        *slot = Val::Int {
                            bits: apply(old),
                            width,
                        };
                        old
                    }
                    Val::Texel(binding, at) => {
                        let c = compute
                            .ok_or_else(|| ExecError("an atomic outside a dispatch".into()))?;
                        if width != 32 {
                            return Err(ExecError(format!("a {width}-bit image atomic")));
                        }
                        let mut texel = (c.texel)(binding, at).ok_or_else(|| {
                            ExecError(format!(
                                "an atomic at {at:?} of the image at binding {binding}, which the device does not have"
                            ))
                        })?;
                        let old = u64::from(texel[0]);
                        texel[0] = apply(old) as u32;
                        if !(c.write_texel)(binding, at, 0, texel) {
                            return Err(ExecError(format!(
                                "an atomic at {at:?} of the image at binding {binding}, which the device does not have"
                            )));
                        }
                        old
                    }
                    v => return Err(ExecError(format!("an atomic on {v:?}"))),
                };
                Val::Int {
                    bits: old & mask(width),
                    width,
                }
            }
            op::ACCESS_CHAIN => {
                let Val::Ptr { var, mut path } = get(&values, w[2])? else {
                    return Err(ExecError("access chain of a non-pointer".into()));
                };
                for idx in &w[3..] {
                    path.push(get(&values, *idx)?.bits32() as usize);
                }
                Val::Ptr { var, path }
            }
            OP_VECTOR_SHUFFLE => {
                let a = get(&values, w[2])?;
                let b = get(&values, w[3])?;
                let both: Vec<Val> = a.parts()?.iter().chain(b.parts()?).cloned().collect();
                Val::Composite(
                    w[4..]
                        .iter()
                        .map(|i| both.get(*i as usize).cloned().unwrap_or(Val::Undef))
                        .collect(),
                )
            }
            op::COMPOSITE_CONSTRUCT => Val::Composite(
                w[2..]
                    .iter()
                    .map(|id| get(&values, *id))
                    .collect::<Result<_, _>>()?,
            ),
            op::COMPOSITE_EXTRACT => {
                let mut v = get(&values, w[2])?;
                for idx in &w[3..] {
                    v = v.parts()?.get(*idx as usize).cloned().unwrap_or(Val::Undef);
                }
                v
            }
            op::COMPOSITE_INSERT => {
                let object = get(&values, w[2])?;
                let mut c = get(&values, w[3])?;
                if let Val::Composite(parts) = &mut c
                    && let Some(slot) = parts.get_mut(w[4] as usize)
                {
                    *slot = object;
                }
                c
            }
            op::U_CONVERT => {
                let (bits, _) = get(&values, w[2])?.int()?;
                let width = result_width(w[0]);
                Val::Int {
                    bits: bits & mask(width),
                    width,
                }
            }
            op::S_CONVERT => {
                let (bits, from) = get(&values, w[2])?.int()?;
                let width = result_width(w[0]);
                Val::Int {
                    bits: sext(bits, from) as u64 & mask(width),
                    width,
                }
            }
            op::BITCAST if matches!(types.get(&w[0]), Some(Ty::Pointer(_))) => {
                // A 64-bit device address as a pointer, as glslang writes
                // the constructor of a buffer reference.
                Val::Device(get(&values, w[2])?.int()?.0)
            }
            op::BITCAST => {
                let bits = get(&values, w[2])?.bits32();
                match types.get(&w[0]) {
                    Some(Ty::Float) => Val::Float(f32::from_bits(bits)),
                    // GZ17: a 16-bit integer keeps its width, so that a
                    // signed group operation compares it as 16 bits.
                    Some(Ty::Int(16) | Ty::Half) => Val::Int {
                        bits: u64::from(bits) & mask(16),
                        width: 16,
                    },
                    _ => Val::Int {
                        bits: u64::from(bits),
                        width: 32,
                    },
                }
            }
            op::CONVERT_F_TO_U => match get(&values, w[2])? {
                Val::Float(f) => {
                    let width = result_width(w[0]);
                    Val::Int {
                        bits: (f as u64) & mask(width),
                        width,
                    }
                }
                v => return Err(ExecError(format!("convert of {v:?}"))),
            },
            op::SHIFT_LEFT_LOGICAL | op::SHIFT_RIGHT_LOGICAL
                if get(&values, w[3])?.int()?.0 >= u64::from(result_width(w[0])) =>
            {
                // SPIR-V leaves the result undefined; the translation never
                // uses it, so any value will do.
                Val::Int {
                    bits: 0,
                    width: result_width(w[0]),
                }
            }
            op::SHIFT_LEFT_LOGICAL | op::SHIFT_RIGHT_LOGICAL | op::BITWISE_OR | op::BITWISE_AND => {
                let opcode = ins.opcode;
                zip_int(&get(&values, w[2])?, &get(&values, w[3])?, &|a, b, _| {
                    Ok(match opcode {
                        op::SHIFT_LEFT_LOGICAL => a.checked_shl(b as u32).unwrap_or(0),
                        op::SHIFT_RIGHT_LOGICAL => a.checked_shr(b as u32).unwrap_or(0),
                        op::BITWISE_OR => a | b,
                        _ => a & b,
                    })
                })?
            }
            op::NOT => {
                let (a, width) = get(&values, w[2])?.int()?;
                Val::Int {
                    bits: !a & mask(width),
                    width,
                }
            }
            op::I_EQUAL
            | op::I_NOT_EQUAL
            | op::U_GREATER_THAN
            | op::S_GREATER_THAN
            | op::U_GREATER_THAN_EQUAL
            | op::S_GREATER_THAN_EQUAL
            | op::U_LESS_THAN
            | op::S_LESS_THAN
            | op::U_LESS_THAN_EQUAL
            | op::S_LESS_THAN_EQUAL => {
                let (a, width) = get(&values, w[2])?.int()?;
                let (b, _) = get(&values, w[3])?.int()?;
                let (sa, sb) = (sext(a, width), sext(b, width));
                Val::Bool(match ins.opcode {
                    op::I_EQUAL => a == b,
                    op::I_NOT_EQUAL => a != b,
                    op::U_GREATER_THAN => a > b,
                    op::S_GREATER_THAN => sa > sb,
                    op::U_GREATER_THAN_EQUAL => a >= b,
                    op::S_GREATER_THAN_EQUAL => sa >= sb,
                    op::U_LESS_THAN => a < b,
                    op::S_LESS_THAN => sa < sb,
                    op::U_LESS_THAN_EQUAL => a <= b,
                    _ => sa <= sb,
                })
            }
            op::SELECT => {
                let c = get(&values, w[2])?;
                let (x, y) = (get(&values, w[3])?, get(&values, w[4])?);
                match c {
                    Val::Bool(b) => {
                        if b {
                            x
                        } else {
                            y
                        }
                    }
                    Val::Composite(cs) => {
                        let (xs, ys) = (x.parts()?.clone(), y.parts()?.clone());
                        Val::Composite(
                            cs.iter()
                                .zip(xs.into_iter().zip(ys))
                                .map(|(c, (x, y))| if *c == Val::Bool(true) { x } else { y })
                                .collect(),
                        )
                    }
                    v => return Err(ExecError(format!("select on {v:?}"))),
                }
            }
            op::EXT_INST => match w[3] {
                num::GLSL_UNPACK_HALF_2X16 => {
                    let bits = get(&values, w[4])?.bits32();
                    Val::Composite(vec![
                        Val::Float(f16_to_f32(bits as u16)),
                        Val::Float(f16_to_f32((bits >> 16) as u16)),
                    ])
                }
                num::GLSL_PACK_HALF_2X16 => {
                    let v = get(&values, w[4])?;
                    let p = v.parts()?;
                    let lo = f32_to_f16(f32::from_bits(p[0].bits32()));
                    let hi = f32_to_f16(f32::from_bits(p[1].bits32()));
                    Val::Int {
                        bits: u64::from(lo) | u64::from(hi) << 16,
                        width: 32,
                    }
                }
                num::GLSL_FIND_U_MSB => {
                    let (a, width) = get(&values, w[4])?.int()?;
                    let r = if a == 0 {
                        u64::MAX
                    } else {
                        u64::from(63 - a.leading_zeros())
                    };
                    Val::Int {
                        bits: r & mask(width),
                        width,
                    }
                }
                // GZ17: findLSB, which the subgroup kernels use.
                GLSL_FIND_I_LSB => {
                    let (a, width) = get(&values, w[4])?.int()?;
                    let a = a & mask(width);
                    let r = if a == 0 {
                        u64::MAX
                    } else {
                        u64::from(a.trailing_zeros())
                    };
                    Val::Int {
                        bits: r & mask(width),
                        width,
                    }
                }
                num::GLSL_FCLAMP | num::GLSL_NCLAMP => {
                    let x = float(&get(&values, w[4])?)?;
                    let lo = float(&get(&values, w[5])?)?;
                    let hi = float(&get(&values, w[6])?)?;
                    Val::Float(x.max(lo).min(hi))
                }
                num::GLSL_FMA => {
                    let a = float(&get(&values, w[4])?)?;
                    let b = float(&get(&values, w[5])?)?;
                    let c = float(&get(&values, w[6])?)?;
                    Val::Float(a.mul_add(b, c))
                }
                n @ (num::GLSL_ROUND_EVEN
                | num::GLSL_TRUNC
                | num::GLSL_FABS
                | num::GLSL_FLOOR
                | num::GLSL_CEIL
                | num::GLSL_SIN
                | num::GLSL_EXP2
                | num::GLSL_LOG2
                | num::GLSL_INVERSE_SQRT) => {
                    let a = float(&get(&values, w[4])?)?;
                    Val::Float(match n {
                        num::GLSL_ROUND_EVEN => a.round_ties_even(),
                        num::GLSL_TRUNC => a.trunc(),
                        num::GLSL_FABS => a.abs(),
                        num::GLSL_FLOOR => a.floor(),
                        num::GLSL_CEIL => a.ceil(),
                        num::GLSL_SIN => a.sin(),
                        num::GLSL_EXP2 => a.exp2(),
                        num::GLSL_LOG2 => a.log2(),
                        _ => 1.0 / a.sqrt(),
                    })
                }
                n @ (num::GLSL_INTERPOLATE_AT_CENTROID | num::GLSL_INTERPOLATE_AT_SAMPLE) => {
                    let Val::Ptr { var, .. } = get(&values, w[4])? else {
                        return Err(ExecError("interpolation of a non-pointer".into()));
                    };
                    let mut q = *inputs
                        .get(&var)
                        .ok_or_else(|| ExecError("interpolation of a non-input".into()))?;
                    q.at = if n == num::GLSL_INTERPOLATE_AT_CENTROID {
                        At::Centroid
                    } else {
                        At::Sample(get(&values, w[5])?.bits32() as i32)
                    };
                    Val::Float((env.inputs)(&q))
                }
                n => return Err(ExecError(format!("GLSL.std.450 instruction {n}"))),
            },
            op::SAMPLED_IMAGE => {
                let (Val::Image(image), Val::Sampler(sampler)) =
                    (get(&values, w[2])?, get(&values, w[3])?)
                else {
                    return Err(ExecError("a sampled image of other values".into()));
                };
                Val::SampledImage(image, sampler)
            }
            op::IMAGE_SAMPLE_IMPLICIT_LOD
            | op::IMAGE_SAMPLE_EXPLICIT_LOD
            | op::IMAGE_SAMPLE_DREF_IMPLICIT_LOD
            | op::IMAGE_SAMPLE_DREF_EXPLICIT_LOD
            | op::IMAGE_GATHER
            | op::IMAGE_DREF_GATHER => {
                let Val::SampledImage(image, sampler) = get(&values, w[2])? else {
                    return Err(ExecError("a sample of a non-sampled image".into()));
                };
                let (dim, arrayed) = image_kinds.get(&image).copied().unwrap_or((0, false));
                let kind = match ins.opcode {
                    op::IMAGE_SAMPLE_IMPLICIT_LOD | op::IMAGE_SAMPLE_DREF_IMPLICIT_LOD => {
                        SampleKind::Implicit
                    }
                    op::IMAGE_GATHER | op::IMAGE_DREF_GATHER => SampleKind::Gather,
                    _ => SampleKind::Explicit,
                };
                let mut q = Sample::new(kind, image, dim, arrayed);
                q.neighbour = probe.is_some();
                q.sampler = Some(sampler);
                q.coord = floats(&get(&values, w[3])?)?;
                let mut rest = 4;
                match ins.opcode {
                    op::IMAGE_SAMPLE_DREF_IMPLICIT_LOD
                    | op::IMAGE_SAMPLE_DREF_EXPLICIT_LOD
                    | op::IMAGE_DREF_GATHER => {
                        q.dref = Some(float(&get(&values, w[4])?)?);
                        rest = 5;
                    }
                    op::IMAGE_GATHER => {
                        q.component = Some(get(&values, w[4])?.bits32());
                        rest = 5;
                    }
                    _ => {}
                }
                image_operands(&mut q, &w[rest..], &|id| get(&values, id))?;
                let texel = (env.sample)(&q);
                texel_value(types, w[0], texel)
            }
            op::IMAGE_QUERY_LOD => {
                let Val::SampledImage(image, sampler) = get(&values, w[2])? else {
                    return Err(ExecError("a level query of a non-sampled image".into()));
                };
                let (dim, arrayed) = image_kinds.get(&image).copied().unwrap_or((0, false));
                let mut q = Sample::new(SampleKind::QueryLod, image, dim, arrayed);
                q.neighbour = probe.is_some();
                q.sampler = Some(sampler);
                q.coord = floats(&get(&values, w[3])?)?;
                texel_value(types, w[0], (env.sample)(&q))
            }
            op::IMAGE_QUERY_SIZE_LOD => {
                let Val::Image(image) = get(&values, w[2])? else {
                    return Err(ExecError("a size query of a non-image".into()));
                };
                let (dim, arrayed) = image_kinds.get(&image).copied().unwrap_or((0, false));
                let mut q = Sample::new(SampleKind::Size, image, dim, arrayed);
                q.level = Some(get(&values, w[3])?.bits32() as i32);
                texel_value(types, w[0], (env.sample)(&q))
            }
            op::IMAGE_FETCH | op::IMAGE_READ => {
                let Val::Image(binding) = get(&values, w[2])? else {
                    return Err(ExecError("fetch from a non-image".into()));
                };
                let coord = get(&values, w[3])?;
                let c = coord.parts()?;
                let mut q = Sample::new(SampleKind::Fetch, binding, 0, false);
                q.neighbour = probe.is_some();
                if let Some((dim, arrayed)) = image_kinds.get(&binding) {
                    (q.dim, q.arrayed) = (*dim, *arrayed);
                }
                image_operands(&mut q, &w[4..], &|id| get(&values, id))?;
                // A kernel reads the device's image at every component of
                // its coordinate, at level 0 (GZ16).
                if let Some(k) = compute
                    && q.offset.is_none()
                    && q.level.unwrap_or(0) == 0
                {
                    let at = [0, 1, 2].map(|i| c.get(i).map_or(0, Val::bits32));
                    // #1843: else a fetch of a sampled image, which the
                    // device's texture unit answers.
                    let texel = match (k.texel)(binding, at) {
                        Some(t) => Some(t),
                        None => {
                            q.texel = c.iter().map(|v| v.bits32() as i32).collect();
                            (k.sampled)(&q)
                        }
                    };
                    let texel = texel.ok_or_else(|| {
                        ExecError(format!(
                            "a load at {at:?} of the image at binding {binding}, which the device does not have"
                        ))
                    })?;
                    values.insert(w[1], texel_value(types, w[0], texel));
                    continue;
                }
                // #1843: a kernel's fetch of a sampled image at a level or
                // an offset goes to the device's texture unit.
                if let Some(k) = compute {
                    q.texel = c.iter().map(|v| v.bits32() as i32).collect();
                    if let Some(texel) = (k.sampled)(&q) {
                        values.insert(w[1], texel_value(types, w[0], texel));
                        continue;
                    }
                    q.texel.clear();
                }
                let plain = c.len() == 2 && q.offset.is_none();
                let texel = if ins.opcode == op::IMAGE_FETCH && !plain {
                    q.texel = c.iter().map(|v| v.bits32() as i32).collect();
                    (env.sample)(&q)
                } else {
                    let (mut x, mut y) = (c[0].bits32(), c[1].bits32());
                    if subpasses.contains(&binding) {
                        x = x.wrapping_add(env.frag_coord[0] as u32);
                        y = y.wrapping_add(env.frag_coord[1] as u32);
                    }
                    let extra = match w.get(5) {
                        Some(id) => get(&values, *id)?.bits32(),
                        None => 0,
                    };
                    if ins.opcode == op::IMAGE_FETCH {
                        (env.fetch)(binding, x, y, extra)
                    } else {
                        (env.read)(binding, x, y, extra)
                    }
                };
                texel_value(types, w[0], texel)
            }
            op::IMAGE_WRITE => {
                let Val::Image(binding) = get(&values, w[0])? else {
                    return Err(ExecError("write to a non-image".into()));
                };
                // A 1D image's coordinate is a scalar.
                let coord = match get(&values, w[1])? {
                    v @ Val::Composite(_) => v,
                    v => Val::Composite(vec![v, Val::Int { bits: 0, width: 32 }]),
                };
                let c = coord.parts()?;
                let texel = get(&values, w[2])?;
                let t = texel.parts()?;
                let sample = match w.get(4) {
                    Some(id) => get(&values, *id)?.bits32(),
                    None => 0,
                };
                // A kernel's store goes to the device's image, at every
                // component of its coordinate (GZ16).
                if let Some(k) = compute {
                    let at = [0, 1, 2].map(|i| c.get(i).map_or(0, Val::bits32));
                    let bits = [t[0].bits32(), t[1].bits32(), t[2].bits32(), t[3].bits32()];
                    if !(k.write_texel)(binding, at, sample, bits) {
                        return Err(ExecError(format!(
                            "a store at {at:?} of the image at binding {binding}, which the device does not have"
                        )));
                    }
                    continue;
                }
                effects.writes.push((
                    binding,
                    c[0].bits32(),
                    c[1].bits32(),
                    sample,
                    [t[0].bits32(), t[1].bits32(), t[2].bits32(), t[3].bits32()],
                ));
                continue;
            }
            n => return Err(ExecError(format!("opcode {n} is not taken"))),
        };
        if matches!(v, Val::Device(_)) {
            ptr_types.insert(w[1], w[0]);
        }
        values.insert(w[1], v);
    }

    for (id, location) in outputs {
        let v = memory.get(&id).cloned().unwrap_or(Val::Undef);
        let p = v.parts()?;
        effects.outputs.insert(
            location,
            [p[0].bits32(), p[1].bits32(), p[2].bits32(), p[3].bits32()],
        );
    }
    for (id, location, component) in scalar_outputs {
        let v = memory.get(&id).cloned().unwrap_or(Val::Undef);
        effects.varyings.insert((location, component), v.bits32());
    }
    for (id, builtin) in builtin_outputs {
        let v = memory.get(&id).cloned().unwrap_or(Val::Undef);
        match builtin {
            num::BUILTIN_SAMPLE_MASK => {
                effects.sample_mask = Some(v.parts()?.first().map(Val::bits32).unwrap_or(0));
            }
            num::BUILTIN_FRAG_DEPTH => effects.depth = Some(v.bits32()),
            num::BUILTIN_FRAG_STENCIL_REF => effects.stencil = Some(v.bits32()),
            BUILTIN_POSITION => {
                let p = v.parts()?;
                effects.position =
                    Some([p[0].bits32(), p[1].bits32(), p[2].bits32(), p[3].bits32()]);
            }
            BUILTIN_POINT_SIZE => effects.point_size = Some(v.bits32()),
            num::BUILTIN_LAYER => effects.layer = Some(v.bits32()),
            num::BUILTIN_VIEWPORT_INDEX => effects.viewport = Some(v.bits32()),
            BUILTIN_CLIP_DISTANCE => {
                effects.clip_distances = Some(v.parts()?.iter().map(Val::bits32).collect());
            }
            b => return Err(ExecError(format!("output built-in {b}"))),
        }
    }
    Ok(Outcome::Done(effects))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn halves_convert_both_ways() {
        for f in [
            0.0f32,
            1.0,
            -2.5,
            0.333_251_95,
            65504.0,
            6.1035156e-5,
            5.96e-8,
        ] {
            let h = f32_to_f16(f);
            assert_eq!(f32_to_f16(f16_to_f32(h)), h, "{f}");
        }
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f16_to_f32(0xc100), -2.5);
    }
}
