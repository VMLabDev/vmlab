// The read-back of a multisampled depth attachment (card GZ26b2d): each
// texel of a one-sample `R32_SFLOAT` or `R16_UNORM` image `samples` times
// as wide is the depth of sample `x % samples` of pixel `x / samples`,
// read through a view of the depth aspect. Compiled with
// `glslangValidator -V --target-env vulkan1.3 zs-gather-depth.frag -o zs-gather-depth.frag.spv`.
#version 450
#extension GL_EXT_samplerless_texture_functions : require

layout(set = 0, binding = 0) uniform texture2DMS depth_of;
layout(push_constant) uniform Pass { int samples; } pass;
layout(location = 0) out vec4 depth;

void main() {
    ivec2 at = ivec2(gl_FragCoord.xy);
    depth = vec4(texelFetch(depth_of, ivec2(at.x / pass.samples, at.y), at.x % pass.samples).r);
}
