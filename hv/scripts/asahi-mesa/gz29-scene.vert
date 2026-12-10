#version 450
// The vertex shader of gz29-scene (asahi GZ29, ours): a unit square from
// the vertex buffer placed on a rectangle in pixels of the 256 by 192
// target (Vulkan's rows run down) at the depth of the draw.
layout(location = 0) in vec2 unit;
layout(push_constant) uniform Draw {
    vec4 rect;
    vec4 colour;
    float depth;
    int mode;
    uint expect;
} draw;
layout(location = 0) out vec2 uv;
void main() {
    vec2 px = mix(draw.rect.xy, draw.rect.zw, unit);
    gl_Position = vec4(px / vec2(256.0, 192.0) * 2.0 - 1.0, draw.depth, 1.0);
    uv = unit;
}
