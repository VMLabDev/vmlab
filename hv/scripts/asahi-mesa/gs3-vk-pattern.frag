#version 450
// The pattern of `gs3-vk sparse` (asahi GZ27c, ours): each texel of the
// sparse image of 256 by 256 gets its column in red, its row in green and
// the round's salt, a push constant, in blue.
layout(push_constant) uniform Salt { float salt; } pc;
layout(location = 0) out vec4 o;
void main() {
    vec2 c = floor(gl_FragCoord.xy);
    o = vec4(c.x / 255.0, c.y / 255.0, pc.salt, 1.0);
}
