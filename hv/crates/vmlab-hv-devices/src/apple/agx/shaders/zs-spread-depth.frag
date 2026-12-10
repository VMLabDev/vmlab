// The upload of a multisampled depth attachment (card GZ26b2d, F3 of
// GZ26b2c-REPORT.md): each sample's depth from a one-sample image that
// holds a pixel's samples side by side, `samples` texels wide, as the
// packed form of the depth buffer does. The image is `R32_SFLOAT` for a
// float depth and `R16_UNORM` for a 16-bit one, which a float carries
// exactly. `gl_SampleID` runs the shader once per sample. Compiled with
// `glslangValidator -V --target-env vulkan1.3 zs-spread-depth.frag -o zs-spread-depth.frag.spv`.
#version 450
#extension GL_EXT_samplerless_texture_functions : require

layout(set = 0, binding = 0) uniform texture2D wide;
layout(push_constant) uniform Pass { int samples; } pass;

void main() {
    ivec2 at = ivec2(gl_FragCoord.xy);
    gl_FragDepth = texelFetch(wide, ivec2(at.x * pass.samples + gl_SampleID, at.y), 0).r;
}
