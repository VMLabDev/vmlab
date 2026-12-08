#version 450
// textures 1 samplers 1
layout(set = 0, binding = 1) uniform sampler2D t1;
layout(location = 0) out vec4 o;
void main() { o = textureLod(t1, gl_FragCoord.xy / 64.0, 1.5); }
