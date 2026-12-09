// The upload of a multisampled host image (card GZ26b2c, F2 of
// GZ26b2-REPORT.md): each sample of the attachment from a one-sample image
// that holds a pixel's samples side by side, `samples` texels wide, as the
// packed form of the target does (`Target::packed_size`). Both are viewed
// as unsigned normalised bytes or 16-bit components of the texel's size
// (`vulkan::raw_format`), which a float carries exactly.
// `gl_SampleID` runs the shader once per sample. Compiled with
// `glslangValidator -V --target-env vulkan1.3 spread.frag -o spread.frag.spv`.
#version 450
#extension GL_EXT_samplerless_texture_functions : require

layout(set = 0, binding = 0) uniform texture2D wide;
layout(push_constant) uniform Pass { int samples; } pass;
layout(location = 0) out vec4 colour;

void main() {
    ivec2 at = ivec2(gl_FragCoord.xy);
    colour = texelFetch(wide, ivec2(at.x * pass.samples + gl_SampleID, at.y), 0);
}
