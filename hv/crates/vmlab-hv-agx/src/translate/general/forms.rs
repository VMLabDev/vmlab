//! The fixed forms of the general shader (`general.frag`, card #3736): what its
//! modules declare, whatever program they run. A module is made for each of
//! [`FORMS`], one for the draw and one for its probe, when vmlab-hv is built:
//! `build.rs` of `vmlab-hv-devices` takes this file too, so it uses nothing of
//! the crate.

/// The scalar varyings of a module: the components of the locations from 0 on.
pub const INPUTS: u32 = 32;
/// The location of the reference corner of the planes (`planes.rs`), after the
/// varyings, and how many planes follow it.
pub const PLANES_BASE: u32 = INPUTS / 4;
pub const PLANES: u32 = 15;
/// The floats of a captured vertex: its position, and its varyings.
pub const VERTEX_FLOATS: u32 = 4 + INPUTS;
/// Where the push constants have the address of the captured vertices, after the
/// plane of each varying (`planes.rs`), and all their bytes.
pub const PUSH_VERTICES: u32 = 80;
pub const PUSH_BYTES: u32 = PUSH_VERTICES + 8;
/// The samplers in the array at `HEAP_BINDING`.
pub const SAMPLERS: u32 = 64;
/// The images in the array at `TABLE_BINDING`.
pub const IMAGES: u32 = 128;
/// The words of the uniform buffer: [`HEAD`], then what a translated module has
/// there.
pub const UNIFORM_WORDS: u32 = 1024;
pub const HEAD: usize = 16;
/// The words of a record, and the storage buffer of the records.
pub const WORDS: usize = 8;
pub const RECORDS_BINDING: u32 = 3072;

/// The numbers that the source has for those of the translator.
pub const TABLE: u32 = 8192;
pub const HEAP: u32 = 4096;
pub const ATTACHMENT: u32 = 96;
pub const TILE_COPY: u32 = 112;

/// The render targets of a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Form {
    /// Each by its number, and whether it is of unsigned integers and not of
    /// floats.
    pub targets: &'static [(u32, bool)],
    /// The module loads all of them before the program runs, and a helper
    /// invocation what target 0 held before the draw.
    pub loads: bool,
}

/// The forms of the long programs of macOS 27.3.1, one that loads nothing, and
/// the one of the programs that the tests have for a draw that reads the tile.
pub const FORMS: [Form; 4] = [
    Form {
        targets: &[(0, false), (1, true), (3, false)],
        loads: true,
    },
    Form {
        targets: &[(0, false), (2, true), (4, false)],
        loads: true,
    },
    Form {
        targets: &[(0, false)],
        loads: false,
    },
    Form {
        targets: &[(0, false)],
        loads: true,
    },
];

/// The GLSL that stands in the place of the line `INTERFACE` of the source, for the
/// vertex shader (card #3851): the position and every varying of [`INPUTS`]. A
/// value past them is one that no fragment shader reads. With `capture` the host
/// writes all of them into buffer 0, [`VERTEX_FLOATS`] a vertex.
#[allow(dead_code, reason = "the build script calls it")]
pub fn vertex_interface(capture: bool) -> String {
    let mut t = String::from("#define VERTEX\n#define SET 1\n");
    if capture {
        t += &format!(
            "layout(xfb_buffer=0,xfb_stride={}) out;\nlayout(xfb_buffer=0,xfb_offset=0) out gl_PerVertex{{vec4 gl_Position;}};\n",
            4 * VERTEX_FLOATS
        );
    } else {
        t += "out gl_PerVertex{vec4 gl_Position;};\n";
    }
    t += "invariant gl_Position;\n";
    let mut end = String::from("gl_Position=formed(place);");
    for n in 0..INPUTS {
        let (location, component) = (n / 4, n % 4);
        let place = match capture {
            true => format!(",xfb_buffer=0,xfb_offset={}", 16 + 4 * n),
            false => String::new(),
        };
        t += &format!(
            "layout(location={location},component={component}{place}) out float out{n};\n"
        );
        end += &format!("out{n}=V[{n}];");
    }
    t += "#define TILE_START place=vec4(0);[[dont_unroll]] for(uint v=0u;v<INPUTS;v++)V[v]=0.0;\n";
    t += &format!("#define TILE_END {end}\n");
    t += &format!("#define UNIFORM_WORDS {UNIFORM_WORDS}\n#define RECORDS {RECORDS_BINDING}\n");
    t += &format!("#define INPUTS {}u\n", INPUTS + 1);
    t
}

/// The vertex shader of triangles whose vertices were captured with
/// [`vertex_interface`]: it reads them at the address that the push constants have
/// at byte `at`, one after the other.
#[allow(dead_code, reason = "the build script calls it")]
pub fn kept_vertices(at: u32) -> String {
    let mut t = format!(
        "#version 460\n#extension GL_EXT_buffer_reference:require\n#extension GL_EXT_scalar_block_layout:require\n\
         layout(buffer_reference,scalar,buffer_reference_align=4) readonly buffer Kept{{float v[];}};\n\
         layout(push_constant,scalar) uniform Push{{layout(offset={at}) Kept kept;}} push;\n\
         out gl_PerVertex{{vec4 gl_Position;}};\n"
    );
    let mut main = format!(
        "uint n={VERTEX_FLOATS}u*uint(gl_VertexIndex);\ngl_Position=vec4(push.kept.v[n],push.kept.v[n+1u],push.kept.v[n+2u],push.kept.v[n+3u]);\n"
    );
    for n in 0..INPUTS {
        t += &format!(
            "layout(location={},component={}) out float out{n};\n",
            n / 4,
            n % 4
        );
        main += &format!("out{n}=push.kept.v[n+{}u];\n", 4 + n);
    }
    t + "void main(){" + &main + "}\n"
}

/// The GLSL that stands in the place of the line `INTERFACE` of the source.
#[allow(dead_code, reason = "the build script calls it")]
pub fn interface(form: &Form, probe: bool) -> String {
    let mut t = String::from("#define SET 0\n");
    let mut hosts = String::new();
    for n in 0..INPUTS {
        let (location, component) = (n / 4, n % 4);
        t += &format!(
            "layout(location={location},component={component}) noperspective in float in{n};\n"
        );
        hosts += &format!("case {n}u:return in{n};");
    }
    t += &format!("float host(uint n){{switch(n){{{hosts}}}return 0.0;}}\n");
    let mut planes = String::new();
    for n in 0..=PLANES {
        t += &format!("layout(location={}) flat in vec4 pl{n};\n", PLANES_BASE + n);
        planes += &format!("case {n}u:return pl{n};");
    }
    t += &format!("vec4 plane(uint n){{switch(n){{{planes}}}return vec4(0);}}\n");
    let (mut start, mut end) = (String::new(), String::new());
    for (rt, uint) in form.targets {
        let (k, to_bits, from_bits) = match uint {
            true => ("u", "uvec4", "uvec4"),
            false => ("", "floatBitsToUint", "uintBitsToFloat"),
        };
        t += &format!("layout(location={rt}) out {k}vec4 out{rt};\n");
        end += &format!("out{rt}={from_bits}(T[{rt}]);");
        if !form.loads {
            start += &format!("T[{rt}]=uvec4(0);");
            continue;
        }
        t += &format!(
            "layout(set=0,binding={},input_attachment_index={rt}) uniform {k}subpassInput att{rt};\n",
            ATTACHMENT + rt
        );
        start += &format!("T[{rt}]={to_bits}(subpassLoad(att{rt}));");
        if *rt == 0 {
            t += &format!(
                "layout(set=0,binding={}) uniform {k}texture2D copy{rt};\n",
                TILE_COPY + rt
            );
            start += &format!(
                "if(gl_HelperInvocation)T[{rt}]={to_bits}(texelFetch(copy{rt},min(ivec2(gl_FragCoord.xy),textureSize(copy{rt},0)-1),0));"
            );
        }
    }
    t += &format!("#define TILE_START {start}\n#define TILE_END {end}\n");
    t += &format!("#define UNIFORM_WORDS {UNIFORM_WORDS}\n#define RECORDS {RECORDS_BINDING}\n");
    if probe {
        t += "#define PROBE\n";
    } else {
        t += &format!(
            "layout(set=0,binding={HEAP}) uniform sampler smp[{SAMPLERS}];\nlayout(set=0,binding={TABLE}) uniform texture2D tb[{IMAGES}];\n"
        );
    }
    t
}
