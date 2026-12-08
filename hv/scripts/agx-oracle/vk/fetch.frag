#version 450
// textures 1 samplers 0
layout(set = 0, binding = 0) uniform sampler2D t0;
layout(location = 0) out vec4 o;
void main() { o = texelFetch(t0, ivec2(gl_FragCoord.xy) & 7, 1); }
