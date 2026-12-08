#version 450
// textures 1 samplers 1
layout(set = 0, binding = 0) uniform sampler2D t0;
layout(location = 0) out vec4 o;
void main() {
    vec2 uv = gl_FragCoord.xy / 64.0;
    o = textureGrad(t0, uv, vec2(0.25, 0.0), vec2(0.0, 0.125));
}
