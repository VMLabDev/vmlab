//! A small SPIR-V 1.0 module builder: the words of the instructions that the
//! translator emits, written from the SPIR-V specification (GW5). Types and
//! constants are made once and shared.

use std::collections::HashMap;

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
    /// The level of detail a sample would use (GZ28t).
    pub const IMAGE_QUERY_LOD: u16 = 105;
    pub const CONVERT_F_TO_U: u16 = 109;
    pub const CONVERT_F_TO_S: u16 = 110;
    pub const CONVERT_S_TO_F: u16 = 111;
    pub const CONVERT_U_TO_F: u16 = 112;
    pub const U_CONVERT: u16 = 113;
    pub const S_CONVERT: u16 = 114;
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
    pub const LOOP_MERGE: u16 = 246;
    pub const SELECTION_MERGE: u16 = 247;
    pub const LABEL: u16 = 248;
    pub const BRANCH: u16 = 249;
    pub const BRANCH_CONDITIONAL: u16 = 250;
    pub const RETURN: u16 = 253;
    /// `OpFmaKHR` of `SPV_KHR_fma` (GZ31w).
    pub const FMA_KHR: u16 = 4427;
}

/// Enumerants of the specification that the translator uses.
#[allow(missing_docs)]
pub mod num {
    pub const CAP_SHADER: u32 = 1;
    /// `PrimitiveId` in a fragment shader (GZ30e).
    pub const CAP_GEOMETRY: u32 = 2;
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
    /// `FMAKHR` of `SPV_KHR_fma` (GZ31w).
    pub const CAP_FMA_KHR: u32 = 6030;
    pub const SC_UNIFORM_CONSTANT: u32 = 0;
    pub const SC_INPUT: u32 = 1;
    pub const SC_UNIFORM: u32 = 2;
    pub const SC_OUTPUT: u32 = 3;
    pub const SC_PRIVATE: u32 = 6;
    pub const DEC_BLOCK: u32 = 2;
    pub const DEC_ARRAY_STRIDE: u32 = 6;
    pub const DEC_BUILTIN: u32 = 11;
    pub const DEC_NO_CONTRACTION: u32 = 42;
    pub const DEC_NO_PERSPECTIVE: u32 = 13;
    pub const DEC_FLAT: u32 = 14;
    pub const DEC_COMPONENT: u32 = 31;
    pub const DEC_INPUT_ATTACHMENT_INDEX: u32 = 43;
    pub const DEC_LOCATION: u32 = 30;
    pub const DEC_BINDING: u32 = 33;
    pub const DEC_DESCRIPTOR_SET: u32 = 34;
    pub const DEC_OFFSET: u32 = 35;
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
    pub const GLSL_FMA: u32 = 50;
    pub const GLSL_FIND_U_MSB: u32 = 75;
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

fn inst(out: &mut Vec<u32>, opcode: u16, operands: &[u32]) {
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
    body: Vec<u32>,
    types: HashMap<Type, Id>,
    constants: HashMap<(Id, u32), Id>,
    constants64: HashMap<(Id, u64), Id>,
    bools: [Option<Id>; 2],
    glsl: Option<Id>,
    /// The addressing model: 0 (logical), or 5348 (`PhysicalStorageBuffer64`).
    addressing: u32,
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
    if words.len() < 5 {
        return None;
    }
    // Each instruction, checked to lie inside the module.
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
    let name = string_words("GLSL.std.450");
    let glsl = instructions.iter().find_map(|w| {
        (w[0] & 0xffff == u32::from(op::EXT_INST_IMPORT) && w[2..] == name[..]).then_some(w[1])
    })?;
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
            Type::Void | Type::Bool | Type::Float => Vec::new(),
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
            Type::Float => op::TYPE_FLOAT,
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
        if matches!(t, Type::Float) {
            words.push(32);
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
        self.constant_bits(&u32_type(), v)
    }

    pub fn constant_u16(&mut self, v: u16) -> Id {
        self.constant_bits(&u16_type(), u32::from(v))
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
        let ty = self.ty(&Type::Int {
            width: 64,
            signed: false,
        });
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
        inst(&mut self.globals, op::VARIABLE, &[ptr, id, storage]);
        id
    }

    /// A global variable of `storage` class holding a `t`, starting at the
    /// constant `init` in each invocation (a `Private` variable's
    /// initializer).
    pub fn variable_init(&mut self, storage: u32, t: &Type, init: Id) -> Id {
        let ptr = self.ty(&Type::Pointer(storage, Box::new(t.clone())));
        let id = self.id();
        inst(&mut self.globals, op::VARIABLE, &[ptr, id, storage, init]);
        id
    }

    /// An instruction of the function body with a result of type `t`.
    pub fn emit(&mut self, opcode: u16, t: &Type, operands: &[u32]) -> Id {
        let ty = self.ty(t);
        let id = self.id();
        let mut words = vec![ty, id];
        words.extend_from_slice(operands);
        inst(&mut self.body, opcode, &words);
        id
    }

    /// A label: the start of a block of the function body.
    pub fn label(&mut self, id: Id) {
        inst(&mut self.body, op::LABEL, &[id]);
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
        let mut function = Vec::new();
        inst(&mut function, op::FUNCTION, &[void, main, 0, fn_ty]);
        inst(&mut function, op::LABEL, &[label]);
        function.extend(std::mem::take(&mut self.body));
        inst(&mut function, op::RETURN, &[]);
        inst(&mut function, op::FUNCTION_END, &[]);

        let mut words = vec![0x0723_0203, 0x0001_0000, 0, self.bound, 0];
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
}
