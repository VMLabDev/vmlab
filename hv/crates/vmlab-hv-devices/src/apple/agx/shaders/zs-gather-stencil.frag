// The read-back of a multisampled stencil attachment (card GZ26b2d): each
// texel of a one-sample `R8_UINT` image `samples` times as wide is the
// stencil of sample `x % samples` of pixel `x / samples`, read through a
// view of the stencil aspect. Compiled with
// `glslangValidator -V --target-env vulkan1.3 zs-gather-stencil.frag -o zs-gather-stencil.frag.spv`.
#version 450
#extension GL_EXT_samplerless_texture_functions : require

layout(set = 0, binding = 0) uniform utexture2DMS stencil_of;
layout(push_constant) uniform Pass { int samples; } pass;
layout(location = 0) out uvec4 stencil;

void main() {
    ivec2 at = ivec2(gl_FragCoord.xy);
    stencil = uvec4(texelFetch(stencil_of, ivec2(at.x / pass.samples, at.y), at.x % pass.samples).r);
}
