#version 450
// textures 1 samplers 1
layout(set = 0, binding = 0) uniform sampler2D t0;
layout(location = 0) out vec4 o;
void main() { o = textureOffset(t0, gl_FragCoord.xy / 64.0, ivec2(1, -2)); }
