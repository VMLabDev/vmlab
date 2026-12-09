// The read-back of a multisampled host image (card GZ26b2c, F2 of
// GZ26b2-REPORT.md): each texel of a one-sample image `samples` times as
// wide is the sample `x % samples` of the attachment's pixel
// `x / samples`, the packed form of the target (`Target::packed_size`).
// Both are viewed as unsigned integers of the texel's size. Compiled with
// `glslangValidator -V --target-env vulkan1.3 gather.frag -o gather.frag.spv`.
#version 450
#extension GL_EXT_samplerless_texture_functions : require

layout(set = 0, binding = 0) uniform utexture2DMS samples_of;
layout(push_constant) uniform Pass { int samples; } pass;
layout(location = 0) out uvec4 colour;

void main() {
    ivec2 at = ivec2(gl_FragCoord.xy);
    colour = texelFetch(samples_of, ivec2(at.x / pass.samples, at.y), at.x % pass.samples);
}
