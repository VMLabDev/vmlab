#version 450
// The fragment shader of `gs3-vk tex` (asahi GZ23, ours): one texture and
// two samplers of a descriptor set. The left half of the image samples
// level 0 through the nearest sampler that clamps to the edge, the right
// half level 2 through the one that clamps to a custom border colour, at
// coordinates from -0.25 to 1.25 across it.
layout(set = 0, binding = 0) uniform texture2D tex;
layout(set = 0, binding = 1) uniform sampler near;
layout(set = 0, binding = 2) uniform sampler bordered;
layout(location = 0) out vec4 o;
void main() {
    vec2 uv = gl_FragCoord.xy / 64.0;
    vec4 a = textureLod(sampler2D(tex, near), vec2(uv.x * 2.0, uv.y), 0.0);
    vec4 b = textureLod(sampler2D(tex, bordered), vec2((uv.x - 0.5) * 3.0 - 0.25, uv.y), 2.0);
    o = uv.x < 0.5 ? a : b;
}
