#version 450
// textures 2 samplers 2
layout(set = 0, binding = 0) uniform sampler2D t0;
layout(set = 0, binding = 1) uniform sampler2D t1;
layout(location = 0) out vec4 o;
void main() {
    vec2 uv = gl_FragCoord.xy / 64.0;
    o = texture(t0, uv) * 0.5 + texture(t1, uv.yx) * 0.5;
}
