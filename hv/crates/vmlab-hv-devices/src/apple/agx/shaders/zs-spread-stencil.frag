// The upload of a multisampled stencil attachment (card GZ26b2d): each
// sample's stencil from a one-sample `R8_UINT` image of a pixel's samples
// side by side, written as the stencil reference of the sample
// (`VK_EXT_shader_stencil_export`), which the pass's stencil test of
// `ALWAYS` and `REPLACE` stores. Compiled with
// `glslangValidator -V --target-env vulkan1.3 zs-spread-stencil.frag -o zs-spread-stencil.frag.spv`.
#version 450
#extension GL_EXT_samplerless_texture_functions : require
#extension GL_ARB_shader_stencil_export : require

layout(set = 0, binding = 0) uniform utexture2D wide;
layout(push_constant) uniform Pass { int samples; } pass;

void main() {
    ivec2 at = ivec2(gl_FragCoord.xy);
    gl_FragStencilRefARB =
        int(texelFetch(wide, ivec2(at.x * pass.samples + gl_SampleID, at.y), 0).r);
}
