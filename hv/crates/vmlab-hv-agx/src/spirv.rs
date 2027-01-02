//! A small SPIR-V 1.0 module builder: the words of the instructions that the
//! translator emits, written from the SPIR-V specification (GW5). Types and
//! constants are made once and shared.

use crate::ids::{IdMap, IdSet};
use crate::shorten::{Adds, Known, shorten};
use std::collections::{HashMap, HashSet};

/// A result id.
pub type Id = u32;

/// The opcodes the translator emits (SPIR-V specification, section 3.49).
#[allow(missing_docs)]
pub mod op {
    pub const EXTENSION: u16 = 10;
    pub const EXT_INST_IMPORT: u16 = 11;
    pub const EXT_INST: u16 = 12;
    pub const MEMORY_MODEL: u16 = 14;
    pub const ENTRY_POINT: u16 = 15;
    pub const EXECUTION_MODE: u16 = 16;
    pub const CAPABILITY: u16 = 17;
    pub const TYPE_VOID: u16 = 19;
    pub const TYPE_BOOL: u16 = 20;
    pub const TYPE_INT: u16 = 21;
    pub const TYPE_FLOAT: u16 = 22;
    pub const TYPE_VECTOR: u16 = 23;
    pub const TYPE_IMAGE: u16 = 25;
    pub const TYPE_SAMPLER: u16 = 26;
    pub const TYPE_SAMPLED_IMAGE: u16 = 27;
    pub const TYPE_ARRAY: u16 = 28;
    pub const TYPE_STRUCT: u16 = 30;
    pub const TYPE_POINTER: u16 = 32;
    pub const TYPE_FUNCTION: u16 = 33;
    pub const CONSTANT_TRUE: u16 = 41;
    pub const CONSTANT_FALSE: u16 = 42;
    pub const CONSTANT: u16 = 43;
    pub const FUNCTION: u16 = 54;
    pub const FUNCTION_END: u16 = 56;
    pub const VARIABLE: u16 = 59;
    pub const LOAD: u16 = 61;
    pub const STORE: u16 = 62;
    pub const ACCESS_CHAIN: u16 = 65;
    pub const DECORATE: u16 = 71;
    pub const MEMBER_DECORATE: u16 = 72;
    pub const COMPOSITE_CONSTRUCT: u16 = 80;
    pub const COMPOSITE_EXTRACT: u16 = 81;
    pub const COMPOSITE_INSERT: u16 = 82;
    pub const SAMPLED_IMAGE: u16 = 86;
    pub const IMAGE_SAMPLE_IMPLICIT_LOD: u16 = 87;
    pub const IMAGE_SAMPLE_EXPLICIT_LOD: u16 = 88;
    pub const IMAGE_SAMPLE_DREF_IMPLICIT_LOD: u16 = 89;
    pub const IMAGE_SAMPLE_DREF_EXPLICIT_LOD: u16 = 90;
    pub const IMAGE_FETCH: u16 = 95;
    pub const IMAGE_GATHER: u16 = 96;
    pub const IMAGE_DREF_GATHER: u16 = 97;
    pub const IMAGE_READ: u16 = 98;
    pub const IMAGE_WRITE: u16 = 99;
    pub const IMAGE_QUERY_SIZE_LOD: u16 = 103;
    /// The level of detail a sample would use (GZ28t).
    pub const IMAGE_QUERY_LOD: u16 = 105;
    pub const CONVERT_F_TO_U: u16 = 109;
    pub const CONVERT_F_TO_S: u16 = 110;
    pub const CONVERT_S_TO_F: u16 = 111;
    pub const CONVERT_U_TO_F: u16 = 112;
    pub const U_CONVERT: u16 = 113;
    pub const S_CONVERT: u16 = 114;
    pub const F_CONVERT: u16 = 115;
    pub const BITCAST: u16 = 124;
    pub const S_NEGATE: u16 = 126;
    pub const F_NEGATE: u16 = 127;
    pub const I_ADD: u16 = 128;
    pub const F_ADD: u16 = 129;
    pub const I_SUB: u16 = 130;
    pub const F_SUB: u16 = 131;
    pub const I_MUL: u16 = 132;
    pub const F_MUL: u16 = 133;
    pub const U_DIV: u16 = 134;
    pub const F_DIV: u16 = 136;
    pub const U_MOD: u16 = 137;
    pub const IS_NAN: u16 = 156;
    pub const IS_INF: u16 = 157;
    pub const LOGICAL_OR: u16 = 166;
    pub const LOGICAL_AND: u16 = 167;
    pub const LOGICAL_NOT: u16 = 168;
    pub const SELECT: u16 = 169;
    pub const I_EQUAL: u16 = 170;
    pub const I_NOT_EQUAL: u16 = 171;
    pub const U_GREATER_THAN: u16 = 172;
    pub const S_GREATER_THAN: u16 = 173;
    pub const U_GREATER_THAN_EQUAL: u16 = 174;
    pub const S_GREATER_THAN_EQUAL: u16 = 175;
    pub const U_LESS_THAN: u16 = 176;
    pub const S_LESS_THAN: u16 = 177;
    pub const U_LESS_THAN_EQUAL: u16 = 178;
    pub const S_LESS_THAN_EQUAL: u16 = 179;
    pub const F_ORD_EQUAL: u16 = 180;
    pub const F_ORD_NOT_EQUAL: u16 = 182;
    pub const F_ORD_LESS_THAN: u16 = 184;
    pub const F_ORD_GREATER_THAN: u16 = 186;
    pub const F_ORD_LESS_THAN_EQUAL: u16 = 188;
    pub const F_ORD_GREATER_THAN_EQUAL: u16 = 190;
    pub const SHIFT_RIGHT_LOGICAL: u16 = 194;
    pub const SHIFT_RIGHT_ARITHMETIC: u16 = 195;
    pub const SHIFT_LEFT_LOGICAL: u16 = 196;
    pub const BITWISE_OR: u16 = 197;
    pub const BITWISE_XOR: u16 = 198;
    pub const BITWISE_AND: u16 = 199;
    pub const NOT: u16 = 200;
    pub const BIT_REVERSE: u16 = 204;
    pub const BIT_COUNT: u16 = 205;
    pub const DPDX: u16 = 207;
    pub const DPDY: u16 = 208;
    pub const F_MOD: u16 = 141;
    pub const CONSTANT_COMPOSITE: u16 = 44;
    pub const CONSTANT_NULL: u16 = 46;
    pub const LOOP_MERGE: u16 = 246;
    pub const SELECTION_MERGE: u16 = 247;
    pub const LABEL: u16 = 248;
    pub const BRANCH: u16 = 249;
    pub const BRANCH_CONDITIONAL: u16 = 250;
    pub const RETURN: u16 = 253;
    /// `OpGroupNonUniformQuadSwap` of SPIR-V 1.3 (G377).
    pub const QUAD_SWAP: u16 = 366;
    /// `OpFmaKHR` of `SPV_KHR_fma` (GZ31w).
    pub const FMA_KHR: u16 = 4427;
}

/// Enumerants of the specification that the translator uses.
#[allow(missing_docs)]
pub mod num {
    pub const CAP_SHADER: u32 = 1;
    /// `PrimitiveId` in a fragment shader (GZ30e).
    pub const CAP_GEOMETRY: u32 = 2;
    pub const CAP_FLOAT16: u32 = 9;
    pub const CAP_INT64: u32 = 11;
    pub const CAP_INT16: u32 = 22;
    pub const CAP_IMAGE_GATHER_EXTENDED: u32 = 25;
    pub const CAP_STORAGE_IMAGE_MULTISAMPLE: u32 = 27;
    /// A multisampled storage image of layers (GZ26b2d).
    pub const CAP_IMAGE_MS_ARRAY: u32 = 48;
    pub const CAP_MIN_LOD: u32 = 42;
    pub const CAP_SAMPLED_CUBE_ARRAY: u32 = 45;
    /// `OpImageQueryLod` (GZ28t).
    pub const CAP_IMAGE_QUERY: u32 = 50;
    pub const CAP_SAMPLE_RATE_SHADING: u32 = 35;
    pub const CAP_INPUT_ATTACHMENT: u32 = 40;
    pub const CAP_INTERPOLATION_FUNCTION: u32 = 52;
    /// `GroupNonUniform` and `GroupNonUniformQuad` (G377).
    pub const CAP_GROUP: u32 = 61;
    pub const CAP_GROUP_QUAD: u32 = 68;
    pub const CAP_STENCIL_EXPORT: u32 = 5013;
    pub const CAP_STORAGE_IMAGE_READ_WITHOUT_FORMAT: u32 = 55;
    pub const CAP_STORAGE_IMAGE_WRITE_WITHOUT_FORMAT: u32 = 56;
    pub const MODEL_VERTEX: u32 = 0;
    pub const MODEL_FRAGMENT: u32 = 4;
    pub const MODEL_GL_COMPUTE: u32 = 5;
    pub const MODE_ORIGIN_UPPER_LEFT: u32 = 7;
    pub const MODE_LOCAL_SIZE: u32 = 17;
    pub const MODE_DEPTH_REPLACING: u32 = 12;
    /// GZ31w (R3): `SignedZeroInfNanPreserve` of `SPV_KHR_float_controls`
    /// (core in Vulkan 1.2), the capability and the execution mode.
    pub const CAP_SIGNED_ZERO_INF_NAN_PRESERVE: u32 = 4466;
    pub const MODE_SIGNED_ZERO_INF_NAN_PRESERVE: u32 = 4461;
    /// The other capabilities of `SPV_KHR_float_controls`: `DenormPreserve`,
    /// `DenormFlushToZero`, `RoundingModeRTE` and `RoundingModeRTZ`.
    pub const CAP_FLOAT_CONTROLS_OTHER: [u32; 4] = [4464, 4465, 4467, 4468];
    /// `DenormPreserve` and `RoundingModeRTE`, for the 16-bit floats of a
    /// module that converts them itself (`translate::Bindings::native_halves`).
    pub const CAP_DENORM_PRESERVE: u32 = 4464;
    pub const CAP_ROUNDING_MODE_RTE: u32 = 4467;
    pub const MODE_DENORM_PRESERVE: u32 = 4459;
    pub const MODE_ROUNDING_MODE_RTE: u32 = 4462;
    /// `FMAKHR` of `SPV_KHR_fma` (GZ31w).
    pub const CAP_FMA_KHR: u32 = 6030;
    pub const SC_UNIFORM_CONSTANT: u32 = 0;
    pub const SC_INPUT: u32 = 1;
    pub const SC_UNIFORM: u32 = 2;
    pub const SC_OUTPUT: u32 = 3;
    pub const SC_PUSH_CONSTANT: u32 = 9;
    pub const SC_PRIVATE: u32 = 6;
    pub const DEC_BLOCK: u32 = 2;
    pub const DEC_ARRAY_STRIDE: u32 = 6;
    pub const DEC_BUILTIN: u32 = 11;
    pub const DEC_NO_CONTRACTION: u32 = 42;
    /// The `DontUnroll` of `OpLoopMerge`.
    pub const LOOP_DONT_UNROLL: u32 = 2;
    pub const DEC_NO_PERSPECTIVE: u32 = 13;
    pub const DEC_FLAT: u32 = 14;
    pub const DEC_COMPONENT: u32 = 31;
    pub const DEC_INPUT_ATTACHMENT_INDEX: u32 = 43;
    pub const DEC_LOCATION: u32 = 30;
    pub const DEC_BINDING: u32 = 33;
    pub const DEC_DESCRIPTOR_SET: u32 = 34;
    pub const DEC_OFFSET: u32 = 35;
    pub const DEC_INVARIANT: u32 = 18;
    pub const DEC_XFB_BUFFER: u32 = 36;
    pub const DEC_XFB_STRIDE: u32 = 37;
    pub const CAP_TRANSFORM_FEEDBACK: u32 = 53;
    pub const MODE_XFB: u32 = 11;
    pub const BUILTIN_POSITION: u32 = 0;
    pub const BUILTIN_FRAG_COORD: u32 = 15;
    pub const BUILTIN_POINT_COORD: u32 = 16;
    pub const BUILTIN_PRIMITIVE_ID: u32 = 7;
    pub const BUILTIN_LAYER: u32 = 9;
    pub const BUILTIN_VIEWPORT_INDEX: u32 = 10;
    pub const CAP_SHADER_VIEWPORT_INDEX_LAYER: u32 = 5254;
    pub const BUILTIN_SAMPLE_ID: u32 = 18;
    pub const BUILTIN_SAMPLE_MASK: u32 = 20;
    pub const BUILTIN_FRAG_DEPTH: u32 = 22;
    pub const BUILTIN_HELPER_INVOCATION: u32 = 23;
    pub const BUILTIN_FRONT_FACING: u32 = 17;
    pub const BUILTIN_FRAG_STENCIL_REF: u32 = 5014;
    pub const DIM_SUBPASS_DATA: u32 = 6;
    pub const BUILTIN_GLOBAL_INVOCATION_ID: u32 = 28;
    pub const DIM_2D: u32 = 1;
    pub const DIM_3D: u32 = 2;
    pub const DIM_CUBE: u32 = 3;
    pub const IMAGE_OPERANDS_BIAS: u32 = 0x1;
    pub const IMAGE_OPERANDS_LOD: u32 = 0x2;
    pub const IMAGE_OPERANDS_GRAD: u32 = 0x4;
    pub const IMAGE_OPERANDS_CONST_OFFSET: u32 = 0x8;
    pub const IMAGE_OPERANDS_OFFSET: u32 = 0x10;
    pub const IMAGE_OPERANDS_SAMPLE: u32 = 0x40;
    pub const IMAGE_OPERANDS_MIN_LOD: u32 = 0x80;
    /// GLSL.std.450 instructions of slice 3.
    pub const GLSL_ROUND_EVEN: u32 = 2;
    pub const GLSL_TRUNC: u32 = 3;
    pub const GLSL_FABS: u32 = 4;
    pub const GLSL_FLOOR: u32 = 8;
    pub const GLSL_CEIL: u32 = 9;
    pub const GLSL_SIN: u32 = 13;
    pub const GLSL_EXP2: u32 = 29;
    pub const GLSL_LOG2: u32 = 30;
    pub const GLSL_INVERSE_SQRT: u32 = 32;
    pub const GLSL_FCLAMP: u32 = 43;
    pub const GLSL_FMA: u32 = 50;
    pub const GLSL_FIND_U_MSB: u32 = 75;
    /// GLSL.std.450 `NClamp`: a NaN becomes the least value.
    pub const GLSL_NCLAMP: u32 = 81;
    /// GLSL.std.450 `InterpolateAtCentroid` and `InterpolateAtSample`.
    pub const GLSL_INTERPOLATE_AT_CENTROID: u32 = 76;
    pub const GLSL_INTERPOLATE_AT_SAMPLE: u32 = 77;
    /// GLSL.std.450 `UnpackHalf2x16`.
    pub const GLSL_UNPACK_HALF_2X16: u32 = 62;
    /// GLSL.std.450 `PackHalf2x16`.
    pub const GLSL_PACK_HALF_2X16: u32 = 58;
}

/// A type, the key of the type cache.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    Void,
    Bool,
    Int {
        width: u32,
        signed: bool,
    },
    Float,
    /// The 16-bit float, between its bits and a 32-bit float alone.
    Half,
    /// The 64-bit float, which the geometry shader of the planes computes in.
    Double,
    Vector(Box<Type>, u32),
    Array(Box<Type>, u32),
    /// A struct with one member of the given type at offset 0, decorated as
    /// a uniform block.
    Block(Box<Type>),
    /// An image: `dim` is a SPIR-V `Dim`, `depth` marks the image of a
    /// depth comparison.
    Image {
        sampled_type: Box<Type>,
        dim: u32,
        depth: bool,
        arrayed: bool,
        ms: bool,
        storage: bool,
    },
    /// A sampler state.
    Sampler,
    /// An image and a sampler together (`OpTypeSampledImage`).
    SampledImage(Box<Type>),
    /// An input attachment: the colour of the render target at the
    /// invocation's own pixel (GH3).
    Subpass {
        sampled_type: Box<Type>,
        ms: bool,
    },
    Pointer(u32, Box<Type>),
    Function(Box<Type>),
}

/// The 32-bit unsigned type, which most of the translation computes in.
pub fn u32_type() -> Type {
    Type::Int {
        width: 32,
        signed: false,
    }
}

/// The 16-bit unsigned type of a register half.
pub fn u16_type() -> Type {
    Type::Int {
        width: 16,
        signed: false,
    }
}

pub(crate) fn inst(out: &mut Vec<u32>, opcode: u16, operands: &[u32]) {
    out.push(((operands.len() as u32 + 1) << 16) | u32::from(opcode));
    out.extend_from_slice(operands);
}

fn string_words(s: &str) -> Vec<u32> {
    let mut bytes = s.as_bytes().to_vec();
    bytes.push(0);
    while !bytes.len().is_multiple_of(4) {
        bytes.push(0);
    }
    bytes
        .chunks(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// A module under construction.
#[derive(Default)]
pub struct Module {
    bound: u32,
    capabilities: Vec<u32>,
    extensions: Vec<u32>,
    imports: Vec<u32>,
    entry: Vec<u32>,
    modes: Vec<u32>,
    annotations: Vec<u32>,
    globals: Vec<u32>,
    /// The start of the function body, ahead of `body`.
    first: Vec<u32>,
    /// The `Private` variables, and those that a draw or dispatch only reads.
    private: IdSet<Id>,
    constant: IdSet<Id>,
    /// The pointers in `first`, by their variable and index.
    places: IdMap<(Id, Id), Id>,
    body: Vec<u32>,
    types: HashMap<Type, Id>,
    constants: HashMap<(Id, u32), Id>,
    constants64: HashMap<(Id, u64), Id>,
    bools: [Option<Id>; 2],
    glsl: Option<Id>,
    /// The addressing model: 0 (logical), or 5348 (`PhysicalStorageBuffer64`).
    addressing: u32,
    /// The label of the block that the next instruction goes into.
    block: Id,
    /// The type of the 32-bit unsigned integers, and the ids of that type.
    u32_type: Id,
    u32s: HashSet<Id>,
}

/// Each instruction of `words`, a part of a module that the translator wrote.
pub(crate) fn split(mut words: &[u32]) -> Vec<&[u32]> {
    let mut out = Vec::new();
    while let Some(first) = words.first() {
        let (ins, rest) = words.split_at((first >> 16) as usize);
        out.push(ins);
        words = rest;
    }
    out
}

/// Each instruction of `words`, a module, checked to lie inside it; `None`
/// where the module is shorter than its header or an instruction runs past
/// its end.
pub(crate) fn instructions(words: &[u32]) -> Option<Vec<&[u32]>> {
    if words.len() < 5 {
        return None;
    }
    let mut instructions = Vec::new();
    let mut i = 5;
    while i < words.len() {
        let n = (words[i] >> 16) as usize;
        if n == 0 || i + n > words.len() {
            return None;
        }
        instructions.push(&words[i..i + n]);
        i += n;
    }
    Some(instructions)
}

/// GZ31w (M5): `words`, a module of the translator, with each
/// GLSL.std.450 `Fma` the `OpFmaKHR` of `SPV_KHR_fma`, or `None` where it
/// has no `Fma`. The AGX's `ffma` is fused, but Vulkan gives `Fma` the
/// precision of an `OpFMul` and an `OpFAdd`, and a host may split it (RADV
/// does on chips that prefer `v_mad_f32`, Mesa's
/// `nir_float_muladd_support_prefers_split`): the product is then rounded,
/// and one past the largest float is an infinity, which an infinite
/// addend of the other sign makes a NaN. `OpFmaKHR` is fused on every
/// host that takes it (`VK_KHR_shader_fma`, `shaderFmaFloat32`), so the
/// device gives it the modules where it has that feature. The ids, the
/// types and the operands are the same: only the instruction changes,
/// and the capability and the extension go in front.
pub fn fuse_fma(words: &[u32]) -> Option<Vec<u32>> {
    let instructions = instructions(words)?;
    let name = string_words("GLSL.std.450");
    let glsl = instructions.iter().find(|w| {
        w[0] & 0xffff == u32::from(op::EXT_INST_IMPORT) && w.len() > 2 && w[2..] == name[..]
    })?[1];
    let is_fma = |w: &[u32]| {
        w[0] & 0xffff == u32::from(op::EXT_INST)
            && w.len() == 8
            && w[3] == glsl
            && w[4] == num::GLSL_FMA
    };
    if !instructions.iter().any(|w| is_fma(w)) {
        return None;
    }
    let mut out = words[..5].to_vec();
    inst(&mut out, op::CAPABILITY, &[num::CAP_FMA_KHR]);
    let mut extension = false;
    for w in instructions {
        if !extension && w[0] & 0xffff != u32::from(op::CAPABILITY) {
            inst(&mut out, op::EXTENSION, &string_words("SPV_KHR_fma"));
            extension = true;
        }
        if is_fma(w) {
            inst(&mut out, op::FMA_KHR, &[w[1], w[2], w[5], w[6], w[7]]);
        } else {
            out.extend_from_slice(w);
        }
    }
    Some(out)
}

/// G2654 (card #3682): `words`, a vertex shader of the translator, with the
/// transform feedback of its `Position`, four floats a vertex in buffer 0. The
/// host then writes the position of each vertex of each primitive, in the order
/// of the primitives. `None` for a module that writes no `Position`.
pub fn capturing_position(words: &[u32]) -> Option<Vec<u32>> {
    let instructions = instructions(words)?;
    let opcode = |w: &[u32]| (w[0] & 0xffff) as u16;
    let builtin = [num::DEC_BUILTIN, num::BUILTIN_POSITION];
    let position = instructions
        .iter()
        .find(|w| opcode(w) == op::DECORATE && w.len() == 4 && w[2..] == builtin)?[1];
    let main = instructions
        .iter()
        .find(|w| opcode(w) == op::ENTRY_POINT && w.len() > 2)?[2];
    let mut out = words[..5].to_vec();
    inst(&mut out, op::CAPABILITY, &[num::CAP_TRANSFORM_FEEDBACK]);
    let mut mode = false;
    let mut placed = false;
    for w in instructions {
        // The execution modes stand after the entry point, and the
        // decorations together.
        if !placed && opcode(w) == op::DECORATE {
            for (decoration, value) in [
                (num::DEC_OFFSET, 0),
                (num::DEC_XFB_BUFFER, 0),
                (num::DEC_XFB_STRIDE, 16),
            ] {
                inst(&mut out, op::DECORATE, &[position, decoration, value]);
            }
            placed = true;
        }
        out.extend_from_slice(w);
        if !mode && opcode(w) == op::ENTRY_POINT {
            inst(&mut out, op::EXECUTION_MODE, &[main, num::MODE_XFB]);
            mode = true;
        }
    }
    Some(out)
}

/// GZ32d (N1 of #2130): `words`, a module of the translator, as a host
/// without `shaderSignedZeroInfNanPreserveFloat32` may take it: with no
/// `SignedZeroInfNanPreserve`, neither the execution mode nor the
/// capability, and with no `SPV_KHR_float_controls` where no other
/// capability of it is left. Vulkan does not allow the mode on such a host.
///
/// Without the mode the host may take a float operation as if no source
/// and no result were a NaN, an infinity or a zero of the negative sign,
/// and the AGX keeps all three. So a module is refused, by the instruction,
/// where it has one of the operations that a compiler folds under that
/// assumption (Mesa's `nir_opt_algebraic` gates each on the mode): an
/// `OpIsNan` or an `OpIsInf` (false), a float comparison of a value with
/// itself, a multiply or an `Fma` with a constant zero factor (`0 * x` as
/// 0, the fold of W6 of GZ31w), an add of the constant +0 or an `Fma` of
/// that addend (`x + 0` as `x`, which loses -0), a subtract from the
/// constant +0 or of the constant -0, a subtract of a value from itself or
/// an add of a value and its negation (0), and a divide of the constant
/// zero or of a value by itself. A module with none of them is the same
/// computation under either rule as far as a fold of one instruction
/// reaches: a host that folds over several instructions after it has
/// propagated constants is not covered.
pub fn without_float_preserve(words: &[u32]) -> Result<Vec<u32>, String> {
    let instructions =
        instructions(words).ok_or("a translated module whose instructions run past its end")?;
    if let Some(why) = needs_float_preserve(&instructions) {
        return Err(format!(
            "a translated module needs SignedZeroInfNanPreserve, which the host lacks (shaderSignedZeroInfNanPreserveFloat32): {why} (GZ32d)"
        ));
    }
    let opcode = |w: &[u32]| (w[0] & 0xffff) as u16;
    let float_controls = string_words("SPV_KHR_float_controls");
    let other_control = instructions.iter().any(|w| {
        opcode(w) == op::CAPABILITY && w.len() == 2 && num::CAP_FLOAT_CONTROLS_OTHER.contains(&w[1])
    });
    let mut out = words[..5].to_vec();
    for w in instructions {
        let dropped = match opcode(w) {
            op::CAPABILITY => w[1..] == [num::CAP_SIGNED_ZERO_INF_NAN_PRESERVE],
            op::EXTENSION => !other_control && w[1..] == float_controls[..],
            op::EXECUTION_MODE => w.len() == 4 && w[2] == num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE,
            _ => false,
        };
        if !dropped {
            out.extend_from_slice(w);
        }
    }
    Ok(out)
}

/// The first instruction of `instructions` whose result a host may change
/// without `SignedZeroInfNanPreserve`, by a fold of that instruction
/// ([`without_float_preserve`]), in words; `None` where there is none.
fn needs_float_preserve(instructions: &[&[u32]]) -> Option<String> {
    // The width of each scalar float type, and the vectors of them.
    let mut widths: HashMap<Id, u32> = HashMap::new();
    let mut vectors: HashMap<Id, u32> = HashMap::new();
    // Each float constant that is a zero, by whether it is -0.
    let mut zeros: HashMap<Id, bool> = HashMap::new();
    // The source of each `OpFNegate`.
    let mut negated: HashMap<Id, Id> = HashMap::new();
    let mut glsl = None;
    let glsl_name = string_words("GLSL.std.450");
    let zero = |zeros: &HashMap<Id, bool>, id: Id| zeros.contains_key(&id);
    let pos_zero = |zeros: &HashMap<Id, bool>, id: Id| zeros.get(&id) == Some(&false);
    let neg_zero = |zeros: &HashMap<Id, bool>, id: Id| zeros.get(&id) == Some(&true);
    for (n, w) in instructions.iter().enumerate() {
        let at = |what: &str| format!("{what}, instruction {n} (result %{})", w[2]);
        match (w[0] & 0xffff) as u16 {
            op::TYPE_FLOAT if w.len() >= 3 => {
                widths.insert(w[1], w[2]);
            }
            op::TYPE_VECTOR if w.len() == 4 => {
                if let Some(width) = widths.get(&w[2]) {
                    vectors.insert(w[1], *width);
                }
            }
            op::CONSTANT if w.len() >= 4 => {
                if let Some(&width) = widths.get(&w[1]) {
                    let value = u64::from(w[3]) | w.get(4).map_or(0, |h| u64::from(*h) << 32);
                    let sign = 1u64 << (width.clamp(1, 64) - 1);
                    if value & !sign == 0 {
                        zeros.insert(w[2], value & sign != 0);
                    }
                }
            }
            op::CONSTANT_COMPOSITE if w.len() >= 4 && vectors.contains_key(&w[1]) => {
                let first = zeros.get(&w[3]).copied();
                if let Some(negative) = first
                    && w[3..].iter().all(|c| zeros.get(c) == Some(&negative))
                {
                    zeros.insert(w[2], negative);
                }
            }
            op::CONSTANT_NULL
                if w.len() == 3 && (widths.contains_key(&w[1]) || vectors.contains_key(&w[1])) =>
            {
                zeros.insert(w[2], false);
            }
            op::EXT_INST_IMPORT if w.len() > 2 && w[2..] == glsl_name[..] => glsl = Some(w[1]),
            op::F_NEGATE if w.len() == 4 => {
                negated.insert(w[2], w[3]);
            }
            op::IS_NAN if w.len() == 4 => return Some(at("an OpIsNan")),
            op::IS_INF if w.len() == 4 => return Some(at("an OpIsInf")),
            // `OpFOrdEqual` to `OpFUnordGreaterThanEqual`.
            180..=191 if w.len() == 5 && w[3] == w[4] => {
                return Some(at("a float comparison of a value with itself"));
            }
            op::F_MUL if w.len() == 5 && (zero(&zeros, w[3]) || zero(&zeros, w[4])) => {
                return Some(at("a multiply by the constant zero"));
            }
            op::F_ADD if w.len() == 5 => {
                if pos_zero(&zeros, w[3]) || pos_zero(&zeros, w[4]) {
                    return Some(at("an add of the constant +0"));
                }
                if negated.get(&w[4]) == Some(&w[3]) || negated.get(&w[3]) == Some(&w[4]) {
                    return Some(at("an add of a value and its negation"));
                }
            }
            op::F_SUB if w.len() == 5 => {
                if pos_zero(&zeros, w[3]) || neg_zero(&zeros, w[4]) {
                    return Some(at("a subtract from the constant +0 or of the constant -0"));
                }
                if w[3] == w[4] {
                    return Some(at("a subtract of a value from itself"));
                }
            }
            op::F_DIV if w.len() == 5 && (w[3] == w[4] || zero(&zeros, w[3])) => {
                return Some(at("a divide of the constant zero or of a value by itself"));
            }
            op::EXT_INST
                if w.len() == 8
                    && Some(w[3]) == glsl
                    && w[4] == num::GLSL_FMA
                    && (zero(&zeros, w[5]) || zero(&zeros, w[6]) || pos_zero(&zeros, w[7])) =>
            {
                return Some(at("an Fma of a constant zero factor or of the addend +0"));
            }
            op::FMA_KHR
                if w.len() == 6
                    && (zero(&zeros, w[3]) || zero(&zeros, w[4]) || pos_zero(&zeros, w[5])) =>
            {
                return Some(at(
                    "an OpFmaKHR of a constant zero factor or of the addend +0",
                ));
            }
            _ => {}
        }
    }
    None
}

impl Module {
    pub fn new() -> Module {
        Module {
            bound: 1,
            ..Module::default()
        }
    }

    /// A fresh result id.
    pub fn id(&mut self) -> Id {
        let id = self.bound;
        self.bound += 1;
        id
    }

    pub fn capability(&mut self, cap: u32) {
        if !self.capabilities.contains(&cap) {
            self.capabilities.push(cap);
        }
    }

    pub fn extension(&mut self, name: &str) {
        let words = string_words(name);
        let mut probe = Vec::new();
        inst(&mut probe, op::EXTENSION, &words);
        if !self
            .extensions
            .windows(probe.len())
            .any(|w| w == probe.as_slice())
        {
            self.extensions.extend(probe);
        }
    }

    /// Take the `PhysicalStorageBuffer64` addressing model, so that a
    /// pointer can be made from a device address
    /// (`SPV_KHR_physical_storage_buffer`).
    pub fn physical_storage_buffer(&mut self) {
        self.addressing = 5348;
    }

    /// The id of the GLSL.std.450 instruction set.
    pub fn glsl(&mut self) -> Id {
        if let Some(id) = self.glsl {
            return id;
        }
        let id = self.id();
        let mut operands = vec![id];
        operands.extend(string_words("GLSL.std.450"));
        inst(&mut self.imports, op::EXT_INST_IMPORT, &operands);
        self.glsl = Some(id);
        id
    }

    pub fn ty(&mut self, t: &Type) -> Id {
        if let Some(id) = self.types.get(t) {
            return *id;
        }
        let operands: Vec<u32> = match t {
            Type::Void | Type::Bool | Type::Half | Type::Float | Type::Double => Vec::new(),
            Type::Int { width, signed } => vec![*width, u32::from(*signed)],
            Type::Vector(e, n) => vec![self.ty(e), *n],
            Type::Array(e, n) => {
                let e = self.ty(e);
                let n = self.constant_u32(*n);
                vec![e, n]
            }
            Type::Block(e) => vec![self.ty(e)],
            Type::Image {
                sampled_type,
                dim,
                depth,
                arrayed,
                ms,
                storage,
            } => vec![
                self.ty(sampled_type),
                *dim,
                u32::from(*depth),
                u32::from(*arrayed),
                u32::from(*ms),
                if *storage { 2 } else { 1 },
                0,
            ],
            Type::Subpass { sampled_type, ms } => vec![
                self.ty(sampled_type),
                num::DIM_SUBPASS_DATA,
                0,
                0,
                u32::from(*ms),
                2,
                0,
            ],
            Type::Sampler => Vec::new(),
            Type::SampledImage(i) => vec![self.ty(i)],
            Type::Pointer(sc, e) => vec![*sc, self.ty(e)],
            Type::Function(r) => vec![self.ty(r)],
        };
        let id = self.id();
        let opcode = match t {
            Type::Void => op::TYPE_VOID,
            Type::Bool => op::TYPE_BOOL,
            Type::Int { .. } => op::TYPE_INT,
            Type::Half | Type::Float | Type::Double => op::TYPE_FLOAT,
            Type::Vector(..) => op::TYPE_VECTOR,
            Type::Array(..) => op::TYPE_ARRAY,
            Type::Block(..) => op::TYPE_STRUCT,
            Type::Image { .. } | Type::Subpass { .. } => op::TYPE_IMAGE,
            Type::Sampler => op::TYPE_SAMPLER,
            Type::SampledImage(..) => op::TYPE_SAMPLED_IMAGE,
            Type::Pointer(..) => op::TYPE_POINTER,
            Type::Function(..) => op::TYPE_FUNCTION,
        };
        let mut words = vec![id];
        match t {
            Type::Half => words.push(16),
            Type::Float => words.push(32),
            Type::Double => words.push(64),
            _ => {}
        }
        words.extend(operands);
        inst(&mut self.globals, opcode, &words);
        if let Type::Block(e) = t {
            inst(&mut self.annotations, op::DECORATE, &[id, num::DEC_BLOCK]);
            inst(
                &mut self.annotations,
                op::MEMBER_DECORATE,
                &[id, 0, num::DEC_OFFSET, 0],
            );
            if let Type::Array(inner, _) = e.as_ref() {
                let array = self.ty(e);
                let stride = match inner.as_ref() {
                    Type::Int { width, .. } => width / 8,
                    Type::Vector(_, n) => 4 * n,
                    _ => 4,
                };
                self.decorate(array, num::DEC_ARRAY_STRIDE, &[stride]);
            }
        }
        self.types.insert(t.clone(), id);
        id
    }

    fn constant_bits(&mut self, t: &Type, bits: u32) -> Id {
        let ty = self.ty(t);
        if let Some(id) = self.constants.get(&(ty, bits)) {
            return *id;
        }
        let id = self.id();
        inst(&mut self.globals, op::CONSTANT, &[ty, id, bits]);
        self.constants.insert((ty, bits), id);
        id
    }

    pub fn constant_u32(&mut self, v: u32) -> Id {
        let id = self.constant_bits(&u32_type(), v);
        self.u32s.insert(id);
        id
    }

    pub fn constant_u16(&mut self, v: u16) -> Id {
        self.constant_bits(&u16_type(), u32::from(v))
    }

    /// A half of the bits `bits`.
    pub fn constant_half(&mut self, bits: u16) -> Id {
        self.constant_bits(&Type::Half, u32::from(bits))
    }

    pub fn constant_i32(&mut self, v: i32) -> Id {
        self.constant_bits(
            &Type::Int {
                width: 32,
                signed: true,
            },
            v as u32,
        )
    }

    pub fn constant_u64(&mut self, v: u64) -> Id {
        let t = Type::Int {
            width: 64,
            signed: false,
        };
        self.constant_64(&t, v)
    }

    fn constant_64(&mut self, t: &Type, v: u64) -> Id {
        let ty = self.ty(t);
        if let Some(id) = self.constants64.get(&(ty, v)) {
            return *id;
        }
        let id = self.id();
        inst(
            &mut self.globals,
            op::CONSTANT,
            &[ty, id, v as u32, (v >> 32) as u32],
        );
        self.constants64.insert((ty, v), id);
        id
    }

    pub fn constant_f64(&mut self, v: f64) -> Id {
        self.constant_64(&Type::Double, v.to_bits())
    }

    pub fn constant_bool(&mut self, v: bool) -> Id {
        if let Some(id) = self.bools[usize::from(v)] {
            return id;
        }
        let ty = self.ty(&Type::Bool);
        let id = self.id();
        let opcode = if v {
            op::CONSTANT_TRUE
        } else {
            op::CONSTANT_FALSE
        };
        inst(&mut self.globals, opcode, &[ty, id]);
        self.bools[usize::from(v)] = Some(id);
        id
    }

    pub fn constant_f32(&mut self, v: f32) -> Id {
        self.constant_bits(&Type::Float, v.to_bits())
    }

    /// A constant vector of `t` from constant ids.
    pub fn constant_composite(&mut self, t: &Type, parts: &[Id]) -> Id {
        let ty = self.ty(t);
        let id = self.id();
        let mut words = vec![ty, id];
        words.extend_from_slice(parts);
        inst(&mut self.globals, op::CONSTANT_COMPOSITE, &words);
        id
    }

    pub fn decorate(&mut self, target: Id, decoration: u32, extra: &[u32]) {
        let mut operands = vec![target, decoration];
        operands.extend_from_slice(extra);
        inst(&mut self.annotations, op::DECORATE, &operands);
    }

    /// A global variable of `storage` class holding a `t`.
    pub fn variable(&mut self, storage: u32, t: &Type) -> Id {
        let ptr = self.ty(&Type::Pointer(storage, Box::new(t.clone())));
        let id = self.id();
        self.named(id, storage);
        inst(&mut self.globals, op::VARIABLE, &[ptr, id, storage]);
        id
    }

    /// Keep the class of the variable `id` for [`shorten`].
    fn named(&mut self, id: Id, storage: u32) {
        match storage {
            num::SC_PRIVATE => self.private.insert(id),
            num::SC_PUSH_CONSTANT => self.constant.insert(id),
            _ => false,
        };
    }

    /// [`Module::variable`] with an `id` that code before it names already.
    pub fn variable_as(&mut self, id: Id, storage: u32, t: &Type) {
        let ptr = self.ty(&Type::Pointer(storage, Box::new(t.clone())));
        self.named(id, storage);
        inst(&mut self.globals, op::VARIABLE, &[ptr, id, storage]);
    }

    /// A global variable of `storage` class holding a `t`, starting at the
    /// constant `init` in each invocation (a `Private` variable's
    /// initializer).
    pub fn variable_init(&mut self, storage: u32, t: &Type, init: Id) -> Id {
        let ptr = self.ty(&Type::Pointer(storage, Box::new(t.clone())));
        let id = self.id();
        self.named(id, storage);
        inst(&mut self.globals, op::VARIABLE, &[ptr, id, storage, init]);
        id
    }

    /// An instruction of the function body with a result of type `t`.
    pub fn emit(&mut self, opcode: u16, t: &Type, operands: &[u32]) -> Id {
        let ty = self.ty(t);
        let id = self.id();
        if self.u32_type == 0 {
            self.u32_type = self.ty(&u32_type());
        }
        if ty == self.u32_type {
            self.u32s.insert(id);
        }
        let mut words = vec![ty, id];
        words.extend_from_slice(operands);
        inst(&mut self.body, opcode, &words);
        id
    }

    /// The pointer, of the type `t`, to the element of the constant `index` of
    /// the global array `variable`. It is made one time, at the start of the
    /// function, so that every block can use it: a long shader names its
    /// registers 20,000 times (card #3687).
    pub fn place(&mut self, t: &Type, variable: Id, index: Id) -> Id {
        if let Some(id) = self.places.get(&(variable, index)) {
            return *id;
        }
        let ty = self.ty(t);
        let id = self.id();
        inst(
            &mut self.first,
            op::ACCESS_CHAIN,
            &[ty, id, variable, index],
        );
        self.places.insert((variable, index), id);
        id
    }

    /// A label: the start of a block of the function body.
    pub fn label(&mut self, id: Id) {
        self.block = id;
        inst(&mut self.body, op::LABEL, &[id]);
    }

    /// The label of the block that the next instruction goes into.
    pub fn block(&self) -> Id {
        self.block
    }

    /// Whether `id` is a 32-bit unsigned integer that [`Module::emit`] or
    /// [`Module::constant_u32`] made.
    pub fn is_u32(&self, id: Id) -> bool {
        self.u32s.contains(&id)
    }

    /// An instruction of the function body with no result.
    pub fn emit_void(&mut self, opcode: u16, operands: &[u32]) {
        inst(&mut self.body, opcode, operands);
    }

    /// The finished module: one entry point `main` of `model` whose body is
    /// what was emitted, with the interface variables `interface`.
    pub fn finish(mut self, model: u32, interface: &[Id], modes: &[Vec<u32>]) -> Vec<u32> {
        let void = self.ty(&Type::Void);
        let fn_ty = self.ty(&Type::Function(Box::new(Type::Void)));
        let main = self.id();
        let label = self.id();
        let mut entry = vec![model, main];
        entry.extend(string_words("main"));
        entry.extend_from_slice(interface);
        inst(&mut self.entry, op::ENTRY_POINT, &entry);
        for m in modes {
            let mut operands = vec![main];
            operands.extend_from_slice(m);
            inst(&mut self.modes, op::EXECUTION_MODE, &operands);
        }
        let of = |t: &Type| self.types.get(t).copied().unwrap_or(0);
        let known = Known {
            private: &self.private,
            constant: &self.constant,
            places: &self.places,
            u16_type: of(&u16_type()),
            u32_type: of(&u32_type()),
            half_type: of(&Type::Half),
            float_type: of(&Type::Float),
            bools: self.bools.map(|id| id.unwrap_or(0)),
        };
        let mut code = std::mem::take(&mut self.first);
        code.append(&mut self.body);
        let adds = Adds {
            annotations: &mut self.annotations,
            globals: &mut self.globals,
            bound: &mut self.bound,
            constants: &mut self.constants,
        };
        let code = shorten(code, &known, adds);
        let mut function = Vec::new();
        inst(&mut function, op::FUNCTION, &[void, main, 0, fn_ty]);
        inst(&mut function, op::LABEL, &[label]);
        function.extend(code);
        inst(&mut function, op::RETURN, &[]);
        inst(&mut function, op::FUNCTION_END, &[]);

        // G377: the group operations are of SPIR-V 1.3.
        let version = if self.capabilities.contains(&num::CAP_GROUP) {
            0x0001_0300
        } else {
            0x0001_0000
        };
        let mut words = vec![0x0723_0203, version, 0, self.bound, 0];
        for cap in &self.capabilities {
            inst(&mut words, op::CAPABILITY, &[*cap]);
        }
        words.extend(self.extensions);
        words.extend(self.imports);
        inst(&mut words, op::MEMORY_MODEL, &[self.addressing, 1]);
        words.extend(self.entry);
        words.extend(self.modes);
        words.extend(self.annotations);
        words.extend(self.globals);
        words.extend(function);
        words
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_type_and_a_constant_are_made_once() {
        let mut m = Module::new();
        let a = m.ty(&u32_type());
        let b = m.ty(&u32_type());
        assert_eq!(a, b);
        assert_eq!(m.constant_u32(7), m.constant_u32(7));
        assert_ne!(m.constant_u32(7), m.constant_u16(7));
    }

    #[test]
    fn the_header_carries_the_bound() {
        let mut m = Module::new();
        let _ = m.ty(&Type::Bool);
        let words = m.finish(num::MODEL_GL_COMPUTE, &[], &[]);
        assert_eq!(words[0], 0x0723_0203);
        assert_eq!(words[1], 0x0001_0000);
        assert!(words[3] > 1);
    }

    /// A module of the translator's form whose body `body` builds from two
    /// loaded floats, with `SignedZeroInfNanPreserve` as `finish` of
    /// `translate` declares it.
    fn float_module(body: impl FnOnce(&mut Module, Id, Id)) -> Vec<u32> {
        let mut m = Module::new();
        m.capability(num::CAP_SHADER);
        m.capability(num::CAP_SIGNED_ZERO_INF_NAN_PRESERVE);
        m.extension("SPV_KHR_float_controls");
        let var = m.variable(num::SC_INPUT, &Type::Float);
        let x = m.emit(op::LOAD, &Type::Float, &[var]);
        let y = m.emit(op::LOAD, &Type::Float, &[var]);
        body(&mut m, x, y);
        // What the body made last is used, so it stays.
        let out = m.variable(num::SC_OUTPUT, &Type::Float);
        m.emit_void(op::STORE, &[out, out - 2]);
        m.finish(
            num::MODEL_GL_COMPUTE,
            &[],
            &[
                vec![num::MODE_LOCAL_SIZE, 1, 1, 1],
                vec![num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE, 32],
            ],
        )
    }

    fn opcodes(words: &[u32]) -> Vec<&[u32]> {
        instructions(words).unwrap()
    }

    /// GZ32d (N1 of #2130): for a host without
    /// `shaderSignedZeroInfNanPreserveFloat32` the module loses the mode,
    /// its capability and `SPV_KHR_float_controls`, and keeps every other
    /// instruction.
    #[test]
    fn a_module_for_a_host_without_the_float_control_has_no_preserve_mode() {
        let words = float_module(|m, x, y| {
            let one = m.constant_f32(1.0);
            let p = m.emit(op::F_MUL, &Type::Float, &[x, y]);
            m.emit(op::F_ADD, &Type::Float, &[p, one]);
        });
        let has = |words: &[u32], opcode: u16, operands: &[u32]| {
            opcodes(words)
                .iter()
                .any(|w| (w[0] & 0xffff) as u16 == opcode && w[1..].ends_with(operands))
        };
        let mode = [num::MODE_SIGNED_ZERO_INF_NAN_PRESERVE, 32];
        let cap = [num::CAP_SIGNED_ZERO_INF_NAN_PRESERVE];
        let ext = string_words("SPV_KHR_float_controls");
        assert!(has(&words, op::EXECUTION_MODE, &mode));
        assert!(has(&words, op::CAPABILITY, &cap));
        assert!(has(&words, op::EXTENSION, &ext));
        let plain = without_float_preserve(&words).unwrap();
        assert!(!has(&plain, op::EXECUTION_MODE, &mode));
        assert!(!has(&plain, op::CAPABILITY, &cap));
        assert!(!has(&plain, op::EXTENSION, &ext));
        assert_eq!(opcodes(&plain).len(), opcodes(&words).len() - 3);
        assert_eq!(plain[..5], words[..5]);
        assert!(has(
            &plain,
            op::EXECUTION_MODE,
            &[num::MODE_LOCAL_SIZE, 1, 1, 1]
        ));
        // Another float control keeps the extension.
        let mut other = float_module(|_, _, _| {});
        let at = 5 + 2;
        other.splice(at..at, [(2 << 16) | u32::from(op::CAPABILITY), 4464]);
        assert!(has(
            &without_float_preserve(&other).unwrap(),
            op::EXTENSION,
            &ext
        ));
    }

    /// GZ32d: a module that has an operation a compiler folds when it
    /// takes no source and no result as a NaN, an infinity or -0 is
    /// refused by that operation, and one with the zero that does not
    /// change the result is not.
    #[test]
    fn a_module_whose_result_depends_on_the_preserve_mode_is_refused_by_name() {
        type Body = fn(&mut Module, Id, Id);
        let refused: [(Body, &str); 13] = [
            (
                |m, x, _| {
                    m.emit(op::IS_NAN, &Type::Bool, &[x]);
                },
                "an OpIsNan",
            ),
            (
                |m, x, _| {
                    m.emit(op::IS_INF, &Type::Bool, &[x]);
                },
                "an OpIsInf",
            ),
            (
                |m, x, _| {
                    m.emit(op::F_ORD_EQUAL, &Type::Bool, &[x, x]);
                },
                "a float comparison of a value with itself",
            ),
            (
                |m, x, _| {
                    let z = m.constant_f32(0.0);
                    m.emit(op::F_MUL, &Type::Float, &[x, z]);
                },
                "a multiply by the constant zero",
            ),
            (
                |m, x, _| {
                    let z = m.constant_f32(-0.0);
                    m.emit(op::F_MUL, &Type::Float, &[z, x]);
                },
                "a multiply by the constant zero",
            ),
            (
                |m, x, _| {
                    let z = m.constant_f32(0.0);
                    let v = Type::Vector(Box::new(Type::Float), 2);
                    let zz = m.constant_composite(&v, &[z, z]);
                    let xx = m.emit(op::COMPOSITE_CONSTRUCT, &v, &[x, x]);
                    m.emit(op::F_MUL, &v, &[xx, zz]);
                },
                "a multiply by the constant zero",
            ),
            (
                |m, x, _| {
                    let z = m.constant_f32(0.0);
                    m.emit(op::F_ADD, &Type::Float, &[x, z]);
                },
                "an add of the constant +0",
            ),
            (
                |m, x, _| {
                    let n = m.emit(op::F_NEGATE, &Type::Float, &[x]);
                    m.emit(op::F_ADD, &Type::Float, &[n, x]);
                },
                "an add of a value and its negation",
            ),
            (
                |m, x, _| {
                    let z = m.constant_f32(-0.0);
                    m.emit(op::F_SUB, &Type::Float, &[x, z]);
                },
                "a subtract from the constant +0 or of the constant -0",
            ),
            (
                |m, x, _| {
                    m.emit(op::F_SUB, &Type::Float, &[x, x]);
                },
                "a subtract of a value from itself",
            ),
            (
                |m, x, _| {
                    let z = m.constant_f32(0.0);
                    m.emit(op::F_DIV, &Type::Float, &[z, x]);
                },
                "a divide of the constant zero or of a value by itself",
            ),
            (
                |m, x, y| {
                    let z = m.constant_f32(0.0);
                    let glsl = m.glsl();
                    let ty = Type::Float;
                    m.emit(op::EXT_INST, &ty, &[glsl, num::GLSL_FMA, x, y, z]);
                },
                "an Fma of a constant zero factor or of the addend +0",
            ),
            (
                |m, x, y| {
                    let z = m.constant_f32(0.0);
                    m.emit(op::FMA_KHR, &Type::Float, &[z, x, y]);
                },
                "an OpFmaKHR of a constant zero factor or of the addend +0",
            ),
        ];
        for (body, what) in refused {
            let why = without_float_preserve(&float_module(body)).unwrap_err();
            assert!(why.contains(what), "{why}");
            assert!(
                why.contains("shaderSignedZeroInfNanPreserveFloat32"),
                "{why}"
            );
        }
        // The same zeros where the fold is exact under IEEE: `x + -0`,
        // `x - +0`, `-0 - x`, the addend -0 of an `Fma`, and operations of
        // two different values.
        let kept: [Body; 6] = [
            |m, x, _| {
                let z = m.constant_f32(-0.0);
                m.emit(op::F_ADD, &Type::Float, &[x, z]);
            },
            |m, x, _| {
                let z = m.constant_f32(0.0);
                m.emit(op::F_SUB, &Type::Float, &[x, z]);
            },
            |m, x, _| {
                let z = m.constant_f32(-0.0);
                m.emit(op::F_SUB, &Type::Float, &[z, x]);
            },
            |m, x, y| {
                let z = m.constant_f32(-0.0);
                let glsl = m.glsl();
                m.emit(op::EXT_INST, &Type::Float, &[glsl, num::GLSL_FMA, x, y, z]);
            },
            |m, x, y| {
                m.emit(op::F_SUB, &Type::Float, &[x, y]);
                m.emit(op::F_DIV, &Type::Float, &[x, y]);
                m.emit(op::F_ORD_LESS_THAN, &Type::Bool, &[x, y]);
            },
            |m, x, _| {
                // A zero of an integer type is not a float zero.
                let z = m.constant_u32(0);
                let f = m.emit(op::BITCAST, &Type::Float, &[z]);
                m.emit(op::F_MUL, &Type::Float, &[x, f]);
            },
        ];
        for body in kept {
            without_float_preserve(&float_module(body)).unwrap();
        }
    }

    /// G2654: the module with transform feedback is the module with one
    /// capability, one mode and three decorations of `Position` more, each in
    /// its section. A module with no `Position` has none.
    #[test]
    fn a_module_captures_the_position_of_its_vertices() {
        let module = |builtin: u32| {
            let mut m = Module::new();
            m.capability(num::CAP_SHADER);
            let v4 = Type::Vector(Box::new(Type::Float), 4);
            let v = m.variable(num::SC_OUTPUT, &v4);
            m.decorate(v, num::DEC_BUILTIN, &[builtin]);
            (m.finish(num::MODEL_VERTEX, &[v], &[]), v)
        };
        let (words, v) = module(num::BUILTIN_POSITION);
        let made = capturing_position(&words).unwrap();
        let (old, new) = (opcodes(&words), opcodes(&made));
        let mut added: Vec<&[u32]> = new.iter().copied().filter(|w| !old.contains(w)).collect();
        assert_eq!(new.len(), old.len() + added.len());
        assert_eq!(added.remove(0)[1..], [num::CAP_TRANSFORM_FEEDBACK]);
        assert_eq!(added.remove(0)[2..], [num::MODE_XFB]);
        let decorations: Vec<&[u32]> = added.iter().map(|w| &w[1..]).collect();
        assert_eq!(decorations, [[v, 35, 0], [v, 36, 0], [v, 37, 16]]);
        // Capabilities, the entry point, modes and decorations in this order.
        let order: Vec<u16> = new.iter().map(|w| (w[0] & 0xffff) as u16).collect();
        let at = |opcode: u16| order.iter().position(|o| *o == opcode).unwrap();
        assert_eq!(at(op::CAPABILITY), 0);
        assert_eq!(at(op::EXECUTION_MODE), at(op::ENTRY_POINT) + 1);
        assert!(at(op::DECORATE) > at(op::EXECUTION_MODE));
        assert_eq!(capturing_position(&module(1).0), None);
    }
}
