//! The table of the command stream's structures (GF11): the enumerations
//! and the 84 structures of Mesa's `genxml/cmdbuf.xml` at `mesa-26.3.1`
//! (GW2), each as its name, its size in bytes and its fields. A field is
//! its name, its first bit, its width, its kind, the modifier of its
//! encoding and the value it must hold, if any. Written for this model from
//! what the file says (D3): the names and bit positions are facts of the
//! encoding, nothing of Mesa's generator or headers is copied.

use super::cmdbuf::{Enum, Field, Kind, Modifier, Struct};

const fn f(
    name: &'static str,
    start: u32,
    size: u32,
    kind: Kind,
    modifier: Modifier,
    exact: Option<u64>,
) -> Field {
    Field {
        name,
        start,
        size,
        kind,
        modifier,
        exact,
    }
}

// The enumerations of the structures.
pub static CHANNEL: Enum = Enum {
    name: "Channel",
    values: &[
        ("R", 0x0),
        ("G", 0x1),
        ("B", 0x2),
        ("A", 0x3),
        ("1", 0x4),
        ("0", 0x5),
    ],
};
pub static ZS_FUNC: Enum = Enum {
    name: "ZS Func",
    values: &[
        ("Never", 0x0),
        ("Less", 0x1),
        ("Equal", 0x2),
        ("Lequal", 0x3),
        ("Greater", 0x4),
        ("Not Equal", 0x5),
        ("Gequal", 0x6),
        ("Always", 0x7),
    ],
};
pub static COMPARE_FUNC: Enum = Enum {
    name: "Compare func",
    values: &[
        ("Lequal", 0x0),
        ("Gequal", 0x1),
        ("Less", 0x2),
        ("Greater", 0x3),
        ("Equal", 0x4),
        ("Not Equal", 0x5),
        ("Always", 0x6),
        ("Never", 0x7),
    ],
};
pub static STENCIL_OP: Enum = Enum {
    name: "Stencil Op",
    values: &[
        ("Keep", 0x0),
        ("Zero", 0x1),
        ("Replace", 0x2),
        ("Incr Sat", 0x3),
        ("Decr Sat", 0x4),
        ("Invert", 0x5),
        ("Incr Wrap", 0x6),
        ("Decr Wrap", 0x7),
    ],
};
pub static VISIBILITY_MODE: Enum = Enum {
    name: "Visibility Mode",
    values: &[("None", 0x0), ("Counting", 0x2), ("Boolean", 0x3)],
};
pub static POLYGON_MODE: Enum = Enum {
    name: "Polygon Mode",
    values: &[("Fill", 0x0), ("Line", 0x1), ("Point", 0x2)],
};
pub static PRIMITIVE: Enum = Enum {
    name: "Primitive",
    values: &[
        ("Points", 0x0),
        ("Lines", 0x1),
        ("Line strip", 0x3),
        ("Line loop", 0x5),
        ("Triangles", 0x6),
        ("Triangle strip", 0x9),
        ("Triangle fan", 0xb),
        // G61 (card #2943), TR: no public source names it.
        ("Rectangles", 0xd),
        ("Quads", 0xe),
        ("Quad strip", 0xf),
    ],
};
pub static OBJECT_TYPE: Enum = Enum {
    name: "Object Type",
    values: &[
        ("Triangle", 0x0),
        ("Line", 0x1),
        ("Point sprite UV=10", 0x2),
        ("Point sprite UV=01", 0x4),
        // G44 (card #2943), TR: Mesa says that a rectangle type exists,
        // without its number. PowerVR's name for 7, a tessellated object
        // with no geometry shader, does not fit the draws that have it.
        ("Rectangle", 0x7),
    ],
};
pub static LAYOUT: Enum = Enum {
    name: "Layout",
    values: &[
        ("Linear", 0x0),
        ("Twiddled", 0x1),
        ("GPU", 0x2),
        ("Interchange", 0x3),
    ],
};
pub static CHANNELS: Enum = Enum {
    name: "Channels",
    values: &[
        ("R8", 0x0),
        // G2057 (card #3484), TR: no public source names it.
        ("R8 of two planes", 0x1),
        ("R16", 0x9),
        ("R8G8", 0xa),
        ("R5G6B5", 0xb),
        ("R4G4B4A4", 0xc),
        ("A1R5G5B5", 0xd),
        ("R5G5B5A1", 0xe),
        ("R32", 0x21),
        ("R16G16", 0x23),
        ("R11G11B10", 0x25),
        ("R10G10B10A2", 0x26),
        ("R9G9B9E5", 0x27),
        ("R8G8B8A8", 0x28),
        ("R32G32", 0x31),
        ("R16G16B16A16", 0x32),
        ("R32G32B32 (Emulated)", 0x36),
        ("R32G32B32A32", 0x38),
        ("GBGR 422", 0x40),
        ("BGRG 422", 0x41),
        // G52 (card #2943), TR: no public source names it.
        ("Two planes 420", 0x42),
        // G1975 (card #3444), TR: no public source names it.
        ("Two planes 444", 0x44),
        // G2399 (card #3580), TR: no public source names it.
        ("Two planes 420 of ten bits", 0x46),
        // G162 (card #2973), TR: no public source names it.
        ("Two planes XR10A8", 0x4c),
        ("PVRTC 2bpp", 0x50),
        ("PVRTC 4bpp", 0x51),
        ("ETC2 RGB8", 0x58),
        ("ETC2 RGBA8", 0x59),
        ("ETC2 RGB8A1", 0x5a),
        ("EAC R11", 0x5b),
        ("EAC RG11", 0x5c),
        ("ASTC 4x4", 0x60),
        ("ASTC 5x4", 0x61),
        ("ASTC 5x5", 0x62),
        ("ASTC 6x5", 0x63),
        ("ASTC 6x6", 0x64),
        ("ASTC 8x5", 0x65),
        ("ASTC 8x6", 0x66),
        ("ASTC 8x8", 0x67),
        ("ASTC 10x5", 0x68),
        ("ASTC 10x6", 0x69),
        ("ASTC 10x8", 0x6a),
        ("ASTC 10x10", 0x6b),
        ("ASTC 12x10", 0x6c),
        ("ASTC 12x12", 0x6d),
        ("BC1", 0x74),
        ("BC2", 0x75),
        ("BC3", 0x76),
        ("BC4", 0x77),
        ("BC5", 0x78),
        ("BC6H", 0x79),
        ("BC6H Ufloat", 0x7a),
        ("BC7", 0x7b),
    ],
};
pub static TEXTURE_TYPE: Enum = Enum {
    name: "Texture Type",
    values: &[
        ("Unorm", 0x0),
        ("Snorm", 0x1),
        ("Uint", 0x2),
        ("Sint", 0x3),
        ("Float", 0x4),
        ("XR", 0x5),
    ],
};
pub static SHADE_MODEL: Enum = Enum {
    name: "Shade model",
    values: &[
        ("Flat vertex 0", 0x0),
        ("Flat vertex 2", 0x2),
        ("Linear", 0x3),
        // G515 (card #3046), TR: no public source names it.
        ("Perspective 5", 0x5),
        ("Flat vertex 1", 0x6),
        ("Perspective", 0x7),
    ],
};
pub static COEFFICIENT_SOURCE: Enum = Enum {
    name: "Coefficient source",
    values: &[
        ("Varying", 0x0),
        ("Fragcoord Z", 0x1),
        ("Point coord", 0x2),
        ("Primitive ID", 0x3),
        ("Barycentric coord", 0x5),
    ],
};
pub static TEXTURE_DIMENSION: Enum = Enum {
    name: "Texture dimension",
    values: &[
        ("1D", 0x0),
        ("1D Array", 0x1),
        ("2D", 0x2),
        ("2D Array", 0x3),
        ("2D Multisampled", 0x4),
        ("3D", 0x5),
        ("Cube", 0x6),
        ("Cube Array", 0x7),
        ("2D Array Multisampled", 0x8),
    ],
};
pub static SAMPLE_COUNT: Enum = Enum {
    name: "Sample Count",
    values: &[("2", 0x0), ("4", 0x1)],
};
pub static IMAGE_MODE: Enum = Enum {
    name: "Image Mode",
    values: &[
        ("Normal", 0x0),
        ("Not sparse but probably with counters", 0x1),
        ("Sparse but probably no counters", 0x2),
        ("Sparse", 0x3),
    ],
};
pub static WRAP: Enum = Enum {
    name: "Wrap",
    values: &[
        ("Clamp to edge", 0x0),
        ("Repeat", 0x1),
        ("Mirrored repeat", 0x2),
        ("Clamp to border", 0x3),
        ("Clamp (GL)", 0x4),
        ("Mirrored clamp to edge", 0x5),
    ],
};
pub static MIP_FILTER: Enum = Enum {
    name: "Mip filter",
    values: &[("None", 0x0), ("Nearest", 0x1), ("Linear", 0x2)],
};
pub static BORDER_COLOUR: Enum = Enum {
    name: "Border colour",
    values: &[
        ("Transparent black", 0x0),
        ("Opaque black", 0x1),
        ("Opaque white", 0x2),
        ("Custom", 0x3),
    ],
};
pub static FILTER: Enum = Enum {
    name: "Filter",
    values: &[("Nearest", 0x0), ("Linear", 0x1), ("Bicubic", 0x2)],
};
pub static SAMPLER_STATES: Enum = Enum {
    name: "Sampler states",
    values: &[
        ("0", 0x0),
        ("4 compact", 0x1),
        ("8 compact", 0x2),
        ("12 compact", 0x3),
        ("16 compact", 0x4),
        ("8 extended", 0x6),
        ("16 extended", 0x7),
    ],
};
pub static CONSERVATIVE_DEPTH: Enum = Enum {
    name: "Conservative depth",
    values: &[
        ("Any", 0x0),
        ("Greater", 0x1),
        ("Less", 0x2),
        ("Unchanged", 0x3),
    ],
};
pub static PASS_TYPE: Enum = Enum {
    name: "Pass type",
    values: &[
        ("Opaque", 0x0),
        ("Translucent", 0x1),
        ("Punch through", 0x2),
        ("Translucent punch through", 0x3),
    ],
};
pub static PPP_VERTEX: Enum = Enum {
    name: "PPP Vertex",
    values: &[("0", 0x1), ("1", 0x2), ("2", 0x3)],
};
pub static USC_CONTROL: Enum = Enum {
    name: "USC Control",
    values: &[
        ("Preshader", 0x38),
        ("Fragment properties", 0x58),
        ("No preshader", 0x88),
        ("Shader", 0xd),
        ("Uniform", 0x1d),
        ("Uniform high", 0x3d),
        ("Shared", 0x4d),
        ("Registers", 0x8d),
        ("Sampler", 0x9d),
        ("Texture", 0xdd),
    ],
};
pub static SHARED_LAYOUT: Enum = Enum {
    name: "Shared layout",
    values: &[
        ("Vertex/compute", 0x24),
        ("32x32", 0x2f),
        ("32x16", 0x3f),
        ("16x16", 0x36),
    ],
};
pub static VDM_BLOCK_TYPE: Enum = Enum {
    name: "VDM Block Type",
    values: &[
        ("PPP State Update", 0x0),
        ("Barrier", 0x1),
        ("VDM State Update", 0x2),
        ("Index List", 0x3),
        ("Stream Link", 0x4),
        ("Tessellate", 0x5),
        ("Stream terminate", 0x6),
    ],
};
pub static INDEX_SIZE: Enum = Enum {
    name: "Index size",
    values: &[("U8", 0x0), ("U16", 0x1), ("U32", 0x2)],
};
pub static VDM_VERTEX: Enum = Enum {
    name: "VDM Vertex",
    values: &[("0", 0x0), ("1", 0x1), ("2", 0x2)],
};
pub static PARTITION_MODE: Enum = Enum {
    name: "Partition mode",
    values: &[
        ("Pow 2", 0x0),
        ("Integer", 0x1),
        ("Fractional odd", 0x2),
        ("Fractional even", 0x3),
    ],
};
pub static STEP_FUNCTION: Enum = Enum {
    name: "Step function",
    values: &[
        ("Constant", 0x0),
        ("Per patch", 0x1),
        ("Per instance", 0x2),
        ("Per patch and per instance", 0x3),
    ],
};
pub static PATCH_TYPE: Enum = Enum {
    name: "Patch type",
    values: &[("Triangles", 0x0), ("Quads", 0x1)],
};
pub static FACTOR_TYPE: Enum = Enum {
    name: "Factor type",
    values: &[("FP16", 0x0), ("FP32", 0x1)],
};
pub static CDM_BLOCK_TYPE: Enum = Enum {
    name: "CDM Block Type",
    values: &[
        ("Launch", 0x0),
        ("Stream Link", 0x1),
        ("Stream Terminate", 0x2),
        ("Barrier", 0x3),
        ("Stream Return", 0x4),
    ],
};
pub static CDM_MODE: Enum = Enum {
    name: "CDM Mode",
    values: &[
        ("Direct", 0x0),
        ("Indirect global", 0x1),
        ("Indirect local", 0x2),
    ],
};
pub static ZLS_FORMAT: Enum = Enum {
    name: "ZLS Format",
    values: &[("32F", 0x0), ("16", 0x2)],
};
pub static ZLS_TILING: Enum = Enum {
    name: "ZLS Tiling",
    values: &[("GPU", 0x0), ("Twiddled", 0x1)],
};

/// The structures, in the order of the genxml.
#[rustfmt::skip]
pub static STRUCTS: [Struct; 84] = [
    Struct {
        name: "CF binding header",
        size: 4,
        fields: &[
            f("Number of 32-bit slots", 0, 8, Kind::Uint, Modifier::None, None),
            f("Number of coefficient registers", 8, 8, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "CF binding",
        size: 4,
        fields: &[
            f("Components", 0, 2, Kind::Uint, Modifier::Minus(1), None),
            f("Shade model", 2, 3, Kind::Enum(&SHADE_MODEL), Modifier::None, None),
            f("Source", 5, 3, Kind::Enum(&COEFFICIENT_SOURCE), Modifier::None, None),
            f("Base slot", 8, 8, Kind::Uint, Modifier::None, None),
            f("Base coefficient register", 16, 8, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Sparse block",
        size: 4,
        fields: &[
            f("Address", 0, 26, Kind::Address, Modifier::Shr(14), None),
            f("Unknown", 30, 1, Kind::Bool, Modifier::None, None),
            f("Enabled", 31, 1, Kind::Bool, Modifier::None, None),
        ],
    },
    Struct {
        name: "PBE",
        size: 24,
        fields: &[
            f("Dimension", 0, 4, Kind::Enum(&TEXTURE_DIMENSION), Modifier::None, None),
            f("Layout", 4, 2, Kind::Enum(&LAYOUT), Modifier::None, None),
            f("Channels", 6, 7, Kind::Enum(&CHANNELS), Modifier::None, None),
            f("Type", 13, 3, Kind::Enum(&TEXTURE_TYPE), Modifier::None, None),
            f("Swizzle R", 16, 2, Kind::Enum(&CHANNEL), Modifier::None, None),
            f("Swizzle G", 18, 2, Kind::Enum(&CHANNEL), Modifier::None, None),
            f("Swizzle B", 20, 2, Kind::Enum(&CHANNEL), Modifier::None, None),
            f("Swizzle A", 22, 2, Kind::Enum(&CHANNEL), Modifier::None, None),
            f("Width", 24, 14, Kind::Uint, Modifier::Minus(1), None),
            f("Height", 38, 14, Kind::Uint, Modifier::Minus(1), None),
            f("Unk 52", 52, 1, Kind::Bool, Modifier::None, None),
            f("Rotate 90", 53, 1, Kind::Bool, Modifier::None, None),
            f("Flip vertical", 54, 1, Kind::Bool, Modifier::None, None),
            f("Samples", 56, 1, Kind::Enum(&SAMPLE_COUNT), Modifier::None, None),
            f("Unk mipmapped", 58, 1, Kind::Bool, Modifier::None, None),
            f("Compressed", 59, 1, Kind::Bool, Modifier::None, None),
            f("Mode", 60, 2, Kind::Enum(&IMAGE_MODE), Modifier::None, None),
            f("Buffer", 64, 36, Kind::Address, Modifier::Shr(4), None),
            f("Level", 100, 4, Kind::Uint, Modifier::None, None),
            f("Levels", 104, 4, Kind::Uint, Modifier::Minus(1), None),
            f("Layers", 108, 14, Kind::Uint, Modifier::Minus(1), None),
            f("Page-aligned layers", 124, 1, Kind::Bool, Modifier::None, None),
            f("sRGB", 125, 1, Kind::Bool, Modifier::None, None),
            f("Extended", 127, 1, Kind::Bool, Modifier::None, None),
            f("Stride", 104, 21, Kind::Hex, Modifier::None, None),
            f("Acceleration buffer", 128, 64, Kind::Address, Modifier::Shr(4), None),
            f("Depth (linear)", 128, 11, Kind::Uint, Modifier::Minus(1), None),
            f("Layer stride (linear)", 139, 27, Kind::Uint, Modifier::Shr(7), None),
            f("Level offset (sw)", 128, 27, Kind::Uint, Modifier::Shr(7), None),
            f("Aligned width MSAA (sw)", 128, 15, Kind::Uint, Modifier::None, None),
            f("Sample count log2 (sw)", 143, 2, Kind::Uint, Modifier::None, None),
            f("Tile width (sw)", 155, 4, Kind::Uint, Modifier::Log2, None),
            f("Tile height (sw)", 159, 4, Kind::Uint, Modifier::Log2, None),
            f("Layer stride (sw)", 163, 27, Kind::Uint, Modifier::Shr(7), None),
            f("Buffer offset (sw)", 128, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Texture",
        size: 24,
        fields: &[
            f("Dimension", 0, 4, Kind::Enum(&TEXTURE_DIMENSION), Modifier::None, None),
            f("Layout", 4, 2, Kind::Enum(&LAYOUT), Modifier::None, None),
            f("Channels", 6, 7, Kind::Enum(&CHANNELS), Modifier::None, None),
            f("Type", 13, 3, Kind::Enum(&TEXTURE_TYPE), Modifier::None, None),
            f("Swizzle R", 16, 3, Kind::Enum(&CHANNEL), Modifier::None, None),
            f("Swizzle G", 19, 3, Kind::Enum(&CHANNEL), Modifier::None, None),
            f("Swizzle B", 22, 3, Kind::Enum(&CHANNEL), Modifier::None, None),
            f("Swizzle A", 25, 3, Kind::Enum(&CHANNEL), Modifier::None, None),
            f("Width", 28, 14, Kind::Uint, Modifier::Minus(1), None),
            f("Height", 42, 14, Kind::Uint, Modifier::Minus(1), None),
            f("First level", 56, 4, Kind::Uint, Modifier::None, None),
            f("Last level", 60, 4, Kind::Uint, Modifier::None, None),
            f("Samples", 64, 1, Kind::Enum(&SAMPLE_COUNT), Modifier::None, None),
            f("Address", 66, 36, Kind::Hex, Modifier::Shr(4), None),
            f("Unk mipmapped", 102, 1, Kind::Bool, Modifier::None, None),
            f("Compressed", 103, 1, Kind::Bool, Modifier::None, None),
            f("Mode", 104, 2, Kind::Enum(&IMAGE_MODE), Modifier::None, None),
            f("Compression", 106, 2, Kind::Hex, Modifier::None, None),
            f("sRGB", 108, 1, Kind::Bool, Modifier::None, None),
            f("sRGB 2-channel", 109, 1, Kind::Bool, Modifier::None, None),
            f("Stride", 110, 18, Kind::Hex, Modifier::Shr(4), None),
            f("Depth", 110, 14, Kind::Uint, Modifier::Minus(1), None),
            f("Page-aligned layers", 126, 1, Kind::Bool, Modifier::None, None),
            f("Extended", 127, 1, Kind::Bool, Modifier::None, None),
            f("Acceleration buffer", 128, 64, Kind::Address, Modifier::Shr(4), None),
            f("Depth (linear)", 128, 11, Kind::Uint, Modifier::Minus(1), None),
            f("Layer stride (linear)", 139, 27, Kind::Uint, Modifier::Shr(7), None),
            f("Buffer size (sw)", 128, 32, Kind::Uint, Modifier::None, None),
            f("Buffer offset (sw)", 160, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Sampler",
        size: 8,
        fields: &[
            f("Minimum LOD", 0, 10, Kind::Lod, Modifier::None, None),
            f("Maximum LOD", 10, 10, Kind::Lod, Modifier::None, None),
            f("Maximum anisotropy", 20, 3, Kind::Uint, Modifier::Log2, None),
            f("Magnify", 23, 2, Kind::Enum(&FILTER), Modifier::None, None),
            f("Minify", 25, 2, Kind::Enum(&FILTER), Modifier::None, None),
            f("Mip filter", 27, 2, Kind::Enum(&MIP_FILTER), Modifier::None, None),
            f("Wrap S", 29, 3, Kind::Enum(&WRAP), Modifier::None, None),
            f("Wrap T", 32, 3, Kind::Enum(&WRAP), Modifier::None, None),
            f("Wrap R", 35, 3, Kind::Enum(&WRAP), Modifier::None, None),
            f("Pixel coordinates", 38, 1, Kind::Bool, Modifier::None, None),
            f("Compare func", 39, 3, Kind::Enum(&COMPARE_FUNC), Modifier::None, None),
            f("Compare enable", 42, 1, Kind::Bool, Modifier::None, None),
            f("Border colour", 55, 2, Kind::Enum(&BORDER_COLOUR), Modifier::None, None),
            f("Seamful cube maps", 57, 1, Kind::Bool, Modifier::None, None),
        ],
    },
    Struct {
        name: "Border",
        size: 16,
        fields: &[
            f("Channel 0", 0, 32, Kind::Hex, Modifier::None, None),
            f("Channel 1", 32, 32, Kind::Hex, Modifier::None, None),
            f("Channel 2", 64, 32, Kind::Hex, Modifier::None, None),
            f("Channel 3", 96, 32, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "Scissor",
        size: 16,
        fields: &[
            f("Max X", 0, 16, Kind::Uint, Modifier::None, None),
            f("Min X", 16, 16, Kind::Uint, Modifier::None, None),
            f("Max Y", 32, 16, Kind::Uint, Modifier::None, None),
            f("Min Y", 48, 16, Kind::Uint, Modifier::None, None),
            f("Min Z", 64, 32, Kind::Float, Modifier::None, None),
            f("Max Z", 96, 32, Kind::Float, Modifier::None, None),
        ],
    },
    Struct {
        name: "Depth bias",
        size: 12,
        fields: &[
            f("Depth bias", 0, 32, Kind::Float, Modifier::None, None),
            f("Slope scale", 32, 32, Kind::Float, Modifier::None, None),
            f("Clamp", 64, 32, Kind::Float, Modifier::None, None),
        ],
    },
    Struct {
        name: "Counts",
        size: 4,
        fields: &[
            f("Unknown 0", 0, 1, Kind::Hex, Modifier::None, None),
            f("Uniform register count", 1, 3, Kind::Uint, Modifier::Groups(64), None),
            f("Texture state register count", 4, 5, Kind::Uint, Modifier::Groups(8), None),
            f("Sampler state register count", 9, 3, Kind::Enum(&SAMPLER_STATES), Modifier::None, None),
            f("Preshader register count", 12, 4, Kind::Uint, Modifier::Groups(16), None),
            f("CF binding count", 16, 7, Kind::Uint, Modifier::None, None),
            f("Unknown", 16, 16, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "PPP Header",
        size: 4,
        fields: &[
            f("Fragment control", 0, 1, Kind::Bool, Modifier::None, None),
            f("Fragment control 2", 1, 1, Kind::Bool, Modifier::None, None),
            f("Fragment front face", 2, 1, Kind::Bool, Modifier::None, None),
            f("Fragment front face 2", 3, 1, Kind::Bool, Modifier::None, None),
            f("Fragment front stencil", 4, 1, Kind::Bool, Modifier::None, None),
            f("Fragment back face", 5, 1, Kind::Bool, Modifier::None, None),
            f("Fragment back face 2", 6, 1, Kind::Bool, Modifier::None, None),
            f("Fragment back stencil", 7, 1, Kind::Bool, Modifier::None, None),
            f("Depth bias/scissor", 8, 1, Kind::Bool, Modifier::None, None),
            f("Region clip", 10, 1, Kind::Bool, Modifier::None, None),
            f("Viewport", 11, 1, Kind::Bool, Modifier::None, None),
            f("Viewport count", 12, 4, Kind::Uint, Modifier::Minus(1), None),
            f("W clamp", 16, 1, Kind::Bool, Modifier::None, None),
            f("Output select", 17, 1, Kind::Bool, Modifier::None, None),
            f("Varying counts 32", 18, 1, Kind::Bool, Modifier::None, None),
            f("Varying counts 16", 19, 1, Kind::Bool, Modifier::None, None),
            f("Cull", 21, 1, Kind::Bool, Modifier::None, None),
            f("Cull 2", 22, 1, Kind::Bool, Modifier::None, None),
            f("Fragment shader", 23, 1, Kind::Bool, Modifier::None, None),
            f("Occlusion query", 24, 1, Kind::Bool, Modifier::None, None),
            f("Occlusion query 2", 25, 1, Kind::Bool, Modifier::None, None),
            f("Output unknown", 26, 1, Kind::Bool, Modifier::None, None),
            f("Output size", 27, 1, Kind::Bool, Modifier::None, None),
            f("Varying word 2", 28, 1, Kind::Bool, Modifier::None, None),
        ],
    },
    Struct {
        name: "Region clip",
        size: 8,
        fields: &[
            f("Max X", 0, 9, Kind::Uint, Modifier::Minus(1), None),
            f("Min X", 16, 9, Kind::Uint, Modifier::None, None),
            f("Enable", 31, 1, Kind::Bool, Modifier::None, None),
            f("Max Y", 32, 9, Kind::Uint, Modifier::Minus(1), None),
            f("Min Y", 48, 9, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Viewport control",
        size: 4,
        fields: &[
        ],
    },
    Struct {
        name: "Viewport",
        size: 24,
        fields: &[
            f("Translate X", 0, 32, Kind::Float, Modifier::None, None),
            f("Scale X", 32, 32, Kind::Float, Modifier::None, None),
            f("Translate Y", 64, 32, Kind::Float, Modifier::None, None),
            f("Scale Y", 96, 32, Kind::Float, Modifier::None, None),
            f("Translate Z", 128, 32, Kind::Float, Modifier::None, None),
            f("Scale Z", 160, 32, Kind::Float, Modifier::None, None),
        ],
    },
    Struct {
        name: "Fragment face",
        size: 4,
        fields: &[
            f("Stencil reference", 0, 8, Kind::Hex, Modifier::None, None),
            f("Line width", 8, 8, Kind::Hex, Modifier::None, None),
            f("Polygon mode", 18, 2, Kind::Enum(&POLYGON_MODE), Modifier::None, None),
            f("Disable depth write", 21, 1, Kind::Bool, Modifier::None, None),
            f("Unk - visibility test internal", 22, 2, Kind::Hex, Modifier::None, None),
            f("Depth function", 24, 3, Kind::Enum(&ZS_FUNC), Modifier::None, None),
        ],
    },
    Struct {
        name: "Fragment face 2",
        size: 4,
        fields: &[
            f("Disable depth write", 21, 1, Kind::Bool, Modifier::None, None),
            f("Conservative depth", 22, 2, Kind::Enum(&CONSERVATIVE_DEPTH), Modifier::None, None),
            f("Depth function", 24, 3, Kind::Enum(&ZS_FUNC), Modifier::None, None),
            f("Object type", 28, 4, Kind::Enum(&OBJECT_TYPE), Modifier::None, None),
        ],
    },
    Struct {
        name: "Fragment stencil",
        size: 4,
        fields: &[
            f("Write mask", 0, 8, Kind::Hex, Modifier::None, None),
            f("Read mask", 8, 8, Kind::Hex, Modifier::None, None),
            f("Depth pass", 16, 3, Kind::Enum(&STENCIL_OP), Modifier::None, None),
            f("Depth fail", 19, 3, Kind::Enum(&STENCIL_OP), Modifier::None, None),
            f("Stencil fail", 22, 3, Kind::Enum(&STENCIL_OP), Modifier::None, None),
            f("Compare", 25, 3, Kind::Enum(&ZS_FUNC), Modifier::None, None),
        ],
    },
    Struct {
        name: "Fragment control",
        size: 4,
        fields: &[
            f("Unk 1", 9, 1, Kind::Bool, Modifier::None, Some(1)),
            f("Visibility mode", 14, 2, Kind::Enum(&VISIBILITY_MODE), Modifier::None, None),
            f("Scissor enable", 16, 1, Kind::Bool, Modifier::None, None),
            f("Depth bias enable", 17, 1, Kind::Bool, Modifier::None, None),
            f("Stencil test enable", 18, 1, Kind::Bool, Modifier::None, None),
            f("Two-sided stencil", 19, 1, Kind::Bool, Modifier::None, None),
            f("Tag write disable", 21, 1, Kind::Bool, Modifier::None, None),
            f("Sample mask after depth/stencil", 25, 1, Kind::Bool, Modifier::None, None),
            f("Disable tri merging", 26, 1, Kind::Bool, Modifier::None, None),
            f("Pass type", 29, 3, Kind::Enum(&PASS_TYPE), Modifier::None, None),
        ],
    },
    Struct {
        name: "Fragment occlusion query",
        size: 4,
        fields: &[
            f("Index", 17, 15, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Fragment occlusion query 2",
        size: 4,
        fields: &[
            f("Unknown", 0, 17, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "W Clamp",
        size: 4,
        fields: &[
            f("W Clamp", 0, 32, Kind::Float, Modifier::None, None),
        ],
    },
    Struct {
        name: "Cull",
        size: 4,
        fields: &[
            f("Cull front", 0, 1, Kind::Bool, Modifier::None, None),
            f("Cull back", 1, 1, Kind::Bool, Modifier::None, None),
            // G51 (card #2938), TR: named by PowerVR's `STATE_PPP_CTRL`
            // (`wclampen`, `pretransform`), not by Mesa's `cmdbuf.xml`.
            f("Clamp W", 5, 1, Kind::Bool, Modifier::None, None),
            f("Pretransform", 6, 1, Kind::Bool, Modifier::None, None),
            f("Flat shading vertex", 7, 2, Kind::Enum(&PPP_VERTEX), Modifier::None, None),
            f("Depth clip", 10, 1, Kind::Bool, Modifier::None, None),
            f("Depth clamp", 11, 1, Kind::Bool, Modifier::None, None),
            f("Primitive MSAA", 15, 1, Kind::Bool, Modifier::None, None),
            f("Front face CCW", 16, 1, Kind::Bool, Modifier::None, None),
            f("Rasterizer discard", 17, 1, Kind::Bool, Modifier::None, None),
        ],
    },
    Struct {
        name: "Cull 2",
        size: 4,
        fields: &[
            f("Clamp W", 5, 1, Kind::Bool, Modifier::None, None),
            f("Draw clipped edges", 9, 1, Kind::Bool, Modifier::None, None),
            f("Needs Primitive ID", 12, 1, Kind::Bool, Modifier::None, None),
            f("Rasterizer discard", 17, 1, Kind::Bool, Modifier::None, None),
        ],
    },
    Struct {
        name: "Varying Counts",
        size: 4,
        fields: &[
            f("Smooth", 0, 8, Kind::Uint, Modifier::None, None),
            f("Flat", 8, 8, Kind::Uint, Modifier::None, None),
            f("Linear", 16, 8, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Varying 2",
        size: 8,
        fields: &[
        ],
    },
    Struct {
        name: "Output Select",
        size: 4,
        fields: &[
            f("Clip distance plane 0", 0, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 1", 1, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 2", 2, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 3", 3, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 4", 4, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 5", 5, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 6", 6, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 7", 7, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 8", 8, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 9", 9, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 10", 10, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 11", 11, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 12", 12, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 13", 13, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 14", 14, 1, Kind::Bool, Modifier::None, None),
            f("Clip distance plane 15", 15, 1, Kind::Bool, Modifier::None, None),
            f("Varyings", 16, 1, Kind::Bool, Modifier::None, None),
            f("Point size", 18, 1, Kind::Bool, Modifier::None, None),
            f("Viewport target", 19, 1, Kind::Bool, Modifier::None, None),
            f("Render target", 20, 1, Kind::Bool, Modifier::None, None),
            f("Frag coord Z", 21, 1, Kind::Bool, Modifier::None, None),
            f("Barycentric coordinates", 22, 1, Kind::Bool, Modifier::None, None),
        ],
    },
    Struct {
        name: "Output Unknown",
        size: 4,
        fields: &[
        ],
    },
    Struct {
        name: "Output Size",
        size: 4,
        fields: &[
            f("Count", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Depth bias/Scissor",
        size: 4,
        fields: &[
            f("Scissor", 0, 16, Kind::Uint, Modifier::None, None),
            f("Depth bias", 16, 16, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Fragment Shader Word 0",
        size: 4,
        fields: &[
            f("Unknown 0", 0, 1, Kind::Hex, Modifier::None, None),
            f("Uniform register count", 1, 3, Kind::Uint, Modifier::Groups(64), None),
            f("Texture state register count", 4, 5, Kind::Uint, Modifier::Groups(8), None),
            f("Sampler state register count", 9, 3, Kind::Enum(&SAMPLER_STATES), Modifier::None, None),
            f("Preshader register count", 12, 4, Kind::Uint, Modifier::Groups(16), None),
            f("CF binding count", 16, 7, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Fragment Shader Word 1",
        size: 4,
        fields: &[
            f("Unknown 1:0", 0, 2, Kind::Hex, Modifier::None, None),
            f("Pipeline", 6, 26, Kind::Address, Modifier::Shr(6), None),
        ],
    },
    Struct {
        name: "Fragment Shader Word 2",
        size: 4,
        fields: &[
            f("CF bindings", 2, 30, Kind::Address, Modifier::Shr(2), None),
        ],
    },
    Struct {
        name: "Fragment Shader Word 3",
        size: 4,
        fields: &[
            f("Unknown", 0, 4, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "USC Uniform",
        size: 8,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0x1d)),
            f("Start (halfs)", 8, 8, Kind::Uint, Modifier::None, None),
            f("Size (halfs)", 20, 6, Kind::Uint, Modifier::Groups(1), None),
            f("Buffer", 26, 38, Kind::Address, Modifier::Shr(2), None),
        ],
    },
    Struct {
        name: "USC Uniform High",
        size: 8,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0x3d)),
            f("Start (halfs)", 8, 8, Kind::Uint, Modifier::None, None),
            f("Size (halfs)", 20, 6, Kind::Uint, Modifier::Groups(1), None),
            f("Buffer", 26, 38, Kind::Address, Modifier::Shr(2), None),
        ],
    },
    Struct {
        name: "USC Texture",
        size: 8,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0xdd)),
            f("Start", 8, 8, Kind::Uint, Modifier::None, None),
            f("Count", 20, 7, Kind::Uint, Modifier::None, None),
            f("Buffer", 27, 36, Kind::Address, Modifier::Shr(3), None),
        ],
    },
    Struct {
        name: "USC Sampler",
        size: 8,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0x9d)),
            f("Start", 8, 8, Kind::Uint, Modifier::None, None),
            f("Count", 20, 7, Kind::Uint, Modifier::None, None),
            f("Buffer", 27, 36, Kind::Address, Modifier::Shr(3), None),
        ],
    },
    Struct {
        name: "USC Shared",
        size: 4,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0x4d)),
            f("Uses shared memory", 8, 1, Kind::Bool, Modifier::None, None),
            f("Layout", 10, 6, Kind::Enum(&SHARED_LAYOUT), Modifier::None, None),
            f("Sample count", 16, 2, Kind::Uint, Modifier::Log2, None),
            f("Sample stride in 8 bytes", 20, 4, Kind::Uint, Modifier::None, None),
            f("Bytes per threadgroup", 24, 8, Kind::Uint, Modifier::Groups(256), None),
        ],
    },
    Struct {
        name: "USC Shader",
        size: 6,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0xd)),
            f("Loads varyings", 8, 1, Kind::Bool, Modifier::None, None),
            f("Unk 1", 9, 1, Kind::Bool, Modifier::None, None),
            f("Unk 2", 10, 6, Kind::Uint, Modifier::None, None),
            f("Code", 16, 32, Kind::Address, Modifier::None, None),
        ],
    },
    Struct {
        name: "USC Registers",
        size: 4,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0x8d)),
            f("Register count", 8, 5, Kind::Uint, Modifier::Groups(8), None),
            f("Unk 1", 13, 1, Kind::Bool, Modifier::None, None),
            f("Spill size", 18, 4, Kind::Hex, Modifier::None, None),
            f("Unk 4", 24, 8, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "USC No Preshader",
        size: 2,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0x88)),
        ],
    },
    Struct {
        name: "USC Preshader",
        size: 8,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0x38)),
            f("Unk", 8, 24, Kind::Hex, Modifier::None, Some(0xc08000)),
            f("Code", 32, 32, Kind::Address, Modifier::None, None),
        ],
    },
    Struct {
        name: "USC Fragment Properties",
        size: 4,
        fields: &[
            f("Tag", 0, 8, Kind::Enum(&USC_CONTROL), Modifier::None, Some(0x58)),
            f("Early-z testing", 8, 1, Kind::Bool, Modifier::None, None),
            f("Unk 2", 9, 1, Kind::Bool, Modifier::None, None),
            f("Unconditional discard 1", 10, 1, Kind::Bool, Modifier::None, None),
            f("Unconditional discard 2", 11, 1, Kind::Bool, Modifier::None, None),
            f("Unk 3", 12, 4, Kind::Hex, Modifier::None, None),
            f("Unk 4", 16, 8, Kind::Hex, Modifier::None, None),
            f("Unk 5", 24, 8, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "PPP State",
        size: 8,
        fields: &[
            f("Pointer (hi)", 0, 8, Kind::Hex, Modifier::None, None),
            f("Size (words)", 8, 8, Kind::Uint, Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&VDM_BLOCK_TYPE), Modifier::None, Some(0x0)),
            f("Pointer (lo)", 32, 32, Kind::Address, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Barrier",
        size: 4,
        fields: &[
            f("USC cache inval", 3, 1, Kind::Bool, Modifier::None, None),
            f("Unk 4", 4, 1, Kind::Bool, Modifier::None, None),
            f("Unk 5", 5, 1, Kind::Bool, Modifier::None, None),
            f("Unk 6", 6, 1, Kind::Bool, Modifier::None, None),
            f("Unk 8", 8, 1, Kind::Bool, Modifier::None, None),
            f("Unk 11", 11, 1, Kind::Bool, Modifier::None, None),
            f("Unk 20", 20, 1, Kind::Bool, Modifier::None, None),
            f("Unk 24", 24, 1, Kind::Bool, Modifier::None, None),
            f("Unk 26", 26, 1, Kind::Bool, Modifier::None, None),
            f("Returns", 27, 1, Kind::Bool, Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&VDM_BLOCK_TYPE), Modifier::None, Some(0x1)),
        ],
    },
    Struct {
        name: "VDM State",
        size: 4,
        fields: &[
            f("Restart index present", 0, 1, Kind::Bool, Modifier::None, None),
            f("Vertex shader word 0 present", 1, 1, Kind::Bool, Modifier::None, None),
            f("Vertex shader word 1 present", 2, 1, Kind::Bool, Modifier::None, None),
            f("Vertex outputs present", 3, 1, Kind::Bool, Modifier::None, None),
            f("Tessellation present", 4, 1, Kind::Bool, Modifier::None, None),
            f("Vertex unknown present", 5, 1, Kind::Bool, Modifier::None, None),
            f("Tessellation scale present", 7, 1, Kind::Bool, Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&VDM_BLOCK_TYPE), Modifier::None, Some(0x2)),
        ],
    },
    Struct {
        name: "VDM State Restart Index",
        size: 4,
        fields: &[
            f("Value", 0, 32, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM State Vertex Shader Word 0",
        size: 4,
        fields: &[
            f("Unknown 0", 0, 1, Kind::Hex, Modifier::None, None),
            f("Uniform register count", 1, 3, Kind::Uint, Modifier::Groups(64), None),
            f("Texture state register count", 4, 5, Kind::Uint, Modifier::Groups(8), None),
            f("Sampler state register count", 9, 3, Kind::Enum(&SAMPLER_STATES), Modifier::None, None),
            f("Preshader register count", 12, 4, Kind::Uint, Modifier::Groups(16), None),
        ],
    },
    Struct {
        name: "VDM State Vertex Shader Word 1",
        size: 4,
        fields: &[
            f("Unknown 1:0", 0, 2, Kind::Hex, Modifier::None, None),
            f("Pipeline", 6, 26, Kind::Address, Modifier::Shr(6), None),
        ],
    },
    Struct {
        name: "VDM State Vertex Outputs",
        size: 4,
        fields: &[
            f("Output count 1", 0, 8, Kind::Uint, Modifier::None, None),
            f("Output count 2", 8, 8, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM State Tessellation",
        size: 4,
        fields: &[
            f("Unknown", 0, 17, Kind::Hex, Modifier::None, None),
            f("Step function", 17, 2, Kind::Enum(&STEP_FUNCTION), Modifier::None, None),
            f("Factor type", 19, 1, Kind::Enum(&FACTOR_TYPE), Modifier::None, None),
            f("Patch type", 20, 1, Kind::Enum(&PATCH_TYPE), Modifier::None, None),
            f("Unknown 3", 21, 2, Kind::Hex, Modifier::None, None),
            f("Max tess factor", 23, 6, Kind::Uint, Modifier::Minus(1), None),
            f("Counterclockwise winding", 29, 1, Kind::Bool, Modifier::None, None),
            f("Partition mode", 30, 2, Kind::Enum(&PARTITION_MODE), Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM State Tessellation Scale",
        size: 4,
        fields: &[
            f("Scale", 0, 16, Kind::Half, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM State Vertex Unknown",
        size: 4,
        fields: &[
            f("Flat shading control", 0, 2, Kind::Enum(&VDM_VERTEX), Modifier::None, None),
            f("Unknown 4", 4, 1, Kind::Bool, Modifier::None, None),
            f("Unknown 5", 5, 1, Kind::Bool, Modifier::None, None),
            f("Generate primitive ID", 6, 1, Kind::Bool, Modifier::None, None),
        ],
    },
    Struct {
        name: "Index List",
        size: 4,
        fields: &[
            f("Index buffer hi", 0, 8, Kind::Hex, Modifier::None, None),
            f("Primitive", 8, 8, Kind::Enum(&PRIMITIVE), Modifier::None, None),
            f("Restart enable", 16, 1, Kind::Bool, Modifier::None, None),
            f("Index size", 17, 3, Kind::Enum(&INDEX_SIZE), Modifier::None, None),
            f("Index buffer size present", 20, 1, Kind::Bool, Modifier::None, None),
            f("Index buffer present", 21, 1, Kind::Bool, Modifier::None, None),
            f("Index count present", 22, 1, Kind::Bool, Modifier::None, None),
            f("Instance count present", 23, 1, Kind::Bool, Modifier::None, None),
            f("Start present", 24, 1, Kind::Bool, Modifier::None, None),
            f("Unk 1 present", 25, 1, Kind::Bool, Modifier::None, None),
            f("Indirect buffer present", 26, 1, Kind::Bool, Modifier::None, None),
            f("Unk 2 present", 27, 1, Kind::Bool, Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&VDM_BLOCK_TYPE), Modifier::None, Some(0x3)),
        ],
    },
    Struct {
        name: "Index List: Buffer lo",
        size: 4,
        fields: &[
            f("Buffer lo", 0, 32, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "Index List: Count",
        size: 4,
        fields: &[
            f("Count", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Index List: Instances",
        size: 4,
        fields: &[
            f("Count", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Index List: Start",
        size: 4,
        fields: &[
            f("Start", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "Index List: Buffer size",
        size: 4,
        fields: &[
            f("Size", 0, 32, Kind::Uint, Modifier::Shr(2), None),
        ],
    },
    Struct {
        name: "Index List: Indirect buffer",
        size: 8,
        fields: &[
            f("Address hi", 0, 8, Kind::Hex, Modifier::None, None),
            f("Address lo", 32, 32, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Stream Link",
        size: 8,
        fields: &[
            f("Target hi", 0, 8, Kind::Hex, Modifier::None, None),
            f("With return", 28, 1, Kind::Bool, Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&VDM_BLOCK_TYPE), Modifier::None, Some(0x4)),
            f("Target lo", 32, 32, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Tessellate",
        size: 4,
        fields: &[
            f("Factor buffer hi", 0, 8, Kind::Hex, Modifier::None, None),
            f("Unknown 0", 8, 12, Kind::Hex, Modifier::None, None),
            f("Unknown 2", 20, 1, Kind::Bool, Modifier::None, None),
            f("Factor buffer present", 21, 1, Kind::Bool, Modifier::None, None),
            f("Patch count present", 22, 1, Kind::Bool, Modifier::None, None),
            f("Instance count present", 22, 1, Kind::Bool, Modifier::None, None),
            f("Base patch present", 23, 1, Kind::Bool, Modifier::None, None),
            f("Base instance present", 25, 1, Kind::Bool, Modifier::None, None),
            f("Instance stride present", 25, 1, Kind::Bool, Modifier::None, None),
            f("Indirect present", 26, 1, Kind::Bool, Modifier::None, None),
            f("Factor buffer size present", 28, 1, Kind::Bool, Modifier::None, None),
            f("Unknown 1", 28, 1, Kind::Hex, Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&VDM_BLOCK_TYPE), Modifier::None, Some(0x5)),
        ],
    },
    Struct {
        name: "VDM Tessellate: Factor buffer",
        size: 4,
        fields: &[
            f("Factor buffer lo", 0, 32, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Tessellate: Patch count",
        size: 4,
        fields: &[
            f("Patch count", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Tessellate: Instance count",
        size: 4,
        fields: &[
            f("Instance count", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Tessellate: Base patch",
        size: 4,
        fields: &[
            f("Base patch", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Tessellate: Base instance",
        size: 4,
        fields: &[
            f("Base instance", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Tessellate: Instance stride",
        size: 4,
        fields: &[
            f("Instance stride", 0, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Tessellate: Indirect",
        size: 12,
        fields: &[
            f("Address hi", 0, 8, Kind::Hex, Modifier::None, None),
            f("Address lo", 32, 32, Kind::Hex, Modifier::None, None),
            f("Size", 64, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "VDM Tessellate: Factor buffer size",
        size: 4,
        fields: &[
            f("Size (words)", 0, 32, Kind::Uint, Modifier::Minus(1), None),
        ],
    },
    Struct {
        name: "VDM Stream Terminate",
        size: 32,
        fields: &[
            f("Block Type", 29, 3, Kind::Enum(&VDM_BLOCK_TYPE), Modifier::None, Some(0x6)),
        ],
    },
    Struct {
        name: "CDM Launch Word 0",
        size: 4,
        fields: &[
            f("Uniform register count", 1, 3, Kind::Uint, Modifier::Groups(64), None),
            f("Texture state register count", 4, 5, Kind::Uint, Modifier::Groups(8), None),
            f("Sampler state register count", 9, 3, Kind::Enum(&SAMPLER_STATES), Modifier::None, None),
            f("Preshader register count", 12, 4, Kind::Uint, Modifier::Groups(16), None),
            f("Mode", 27, 2, Kind::Enum(&CDM_MODE), Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&CDM_BLOCK_TYPE), Modifier::None, Some(0x0)),
        ],
    },
    Struct {
        name: "CDM Launch Word 1",
        size: 4,
        fields: &[
            f("Pipeline", 6, 26, Kind::Address, Modifier::Shr(6), None),
        ],
    },
    Struct {
        name: "CDM Unk G14X",
        size: 8,
        fields: &[
            f("Unknown 30", 62, 1, Kind::Bool, Modifier::None, Some(1)),
        ],
    },
    Struct {
        name: "CDM Indirect",
        size: 8,
        fields: &[
            f("Address hi", 0, 8, Kind::Hex, Modifier::None, None),
            f("Address lo", 34, 30, Kind::Hex, Modifier::Shr(2), None),
        ],
    },
    Struct {
        name: "CDM Global size",
        size: 12,
        fields: &[
            f("X", 0, 32, Kind::Uint, Modifier::None, None),
            f("Y", 32, 32, Kind::Uint, Modifier::None, None),
            f("Z", 64, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "CDM Local size",
        size: 12,
        fields: &[
            f("X", 0, 32, Kind::Uint, Modifier::None, None),
            f("Y", 32, 32, Kind::Uint, Modifier::None, None),
            f("Z", 64, 32, Kind::Uint, Modifier::None, None),
        ],
    },
    Struct {
        name: "CDM Barrier",
        size: 4,
        fields: &[
            f("Unk 0", 0, 1, Kind::Bool, Modifier::None, None),
            f("Unk 1", 1, 1, Kind::Bool, Modifier::None, None),
            f("Unk 2", 2, 1, Kind::Bool, Modifier::None, None),
            f("USC cache inval", 3, 1, Kind::Bool, Modifier::None, None),
            f("Unk 4", 4, 1, Kind::Bool, Modifier::None, None),
            f("Unk 5", 5, 1, Kind::Bool, Modifier::None, None),
            f("Unk 6", 6, 1, Kind::Bool, Modifier::None, None),
            f("Unk 7", 7, 1, Kind::Bool, Modifier::None, None),
            f("Unk 8", 8, 1, Kind::Bool, Modifier::None, None),
            f("Unk 9", 9, 1, Kind::Bool, Modifier::None, None),
            f("Unk 10", 10, 1, Kind::Bool, Modifier::None, None),
            f("Unk 11", 11, 1, Kind::Bool, Modifier::None, None),
            f("Unk 12", 12, 1, Kind::Bool, Modifier::None, None),
            f("Unk 13", 13, 1, Kind::Bool, Modifier::None, None),
            f("Unk 14", 14, 1, Kind::Bool, Modifier::None, None),
            f("Unk 15", 15, 1, Kind::Bool, Modifier::None, None),
            f("Unk 16", 16, 1, Kind::Bool, Modifier::None, None),
            f("Unk 17", 17, 1, Kind::Bool, Modifier::None, None),
            f("Unk 18", 18, 1, Kind::Bool, Modifier::None, None),
            f("Unk 19", 19, 1, Kind::Bool, Modifier::None, None),
            f("Unk 20", 20, 1, Kind::Bool, Modifier::None, None),
            f("Unk 24", 24, 1, Kind::Bool, Modifier::None, None),
            f("Unk 26", 26, 1, Kind::Bool, Modifier::None, None),
            f("Returns", 27, 1, Kind::Bool, Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&CDM_BLOCK_TYPE), Modifier::None, Some(0x3)),
        ],
    },
    Struct {
        name: "CDM Stream Link",
        size: 8,
        fields: &[
            f("Target hi", 0, 8, Kind::Hex, Modifier::None, None),
            f("With return", 28, 1, Kind::Bool, Modifier::None, None),
            f("Block Type", 29, 3, Kind::Enum(&CDM_BLOCK_TYPE), Modifier::None, Some(0x1)),
            f("Target lo", 32, 32, Kind::Hex, Modifier::None, None),
        ],
    },
    Struct {
        name: "CDM Stream Terminate",
        size: 8,
        fields: &[
            f("Block Type", 29, 3, Kind::Enum(&CDM_BLOCK_TYPE), Modifier::None, Some(0x2)),
        ],
    },
    Struct {
        name: "CDM Stream Return",
        size: 8,
        fields: &[
            f("Block Type", 29, 3, Kind::Enum(&CDM_BLOCK_TYPE), Modifier::None, Some(0x4)),
        ],
    },
    Struct {
        name: "ZLS Control",
        size: 8,
        fields: &[
            f("Unknown 0", 0, 1, Kind::Bool, Modifier::None, None),
            f("Z Load Tiling", 1, 1, Kind::Enum(&ZLS_TILING), Modifier::None, None),
            f("Z Load Compress", 2, 1, Kind::Bool, Modifier::None, None),
            f("S Load Tiling", 3, 1, Kind::Enum(&ZLS_TILING), Modifier::None, None),
            f("S Load Compress", 4, 1, Kind::Bool, Modifier::None, None),
            f("Z Store Tiling", 5, 1, Kind::Enum(&ZLS_TILING), Modifier::None, None),
            f("Z Store Compress", 6, 1, Kind::Bool, Modifier::None, None),
            f("S Store Tiling", 7, 1, Kind::Enum(&ZLS_TILING), Modifier::None, None),
            f("S Store Compress", 8, 1, Kind::Bool, Modifier::None, None),
            f("S Load", 14, 1, Kind::Bool, Modifier::None, None),
            f("Z Load", 15, 1, Kind::Bool, Modifier::None, None),
            f("S Store", 18, 1, Kind::Bool, Modifier::None, None),
            f("Z Store", 19, 1, Kind::Bool, Modifier::None, None),
            f("Z Format", 25, 2, Kind::Enum(&ZLS_FORMAT), Modifier::None, None),
            f("Z Resolve", 56, 1, Kind::Bool, Modifier::None, None),
            f("S Resolve", 58, 1, Kind::Bool, Modifier::None, None),
        ],
    },
    Struct {
        name: "CR ISP ZLS Pixels",
        size: 4,
        fields: &[
            f("X", 0, 15, Kind::Uint, Modifier::Minus(1), None),
            f("Y", 15, 15, Kind::Uint, Modifier::Minus(1), None),
        ],
    },
    Struct {
        name: "CR PPP Control",
        size: 4,
        fields: &[
            f("OpenGL", 0, 1, Kind::Bool, Modifier::None, None),
            f("Enable W Clamp", 1, 1, Kind::Bool, Modifier::None, None),
            f("Default point size", 8, 1, Kind::Bool, Modifier::None, None),
            f("Fixed point format", 9, 1, Kind::Uint, Modifier::None, None),
        ],
    },
];
