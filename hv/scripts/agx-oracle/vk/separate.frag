#version 450
// textures 1 samplers 1
layout(set = 0, binding = 2) uniform texture2D img;
layout(set = 0, binding = 3) uniform sampler smp;
layout(location = 0) out vec4 o;
void main() { o = texture(sampler2D(img, smp), gl_FragCoord.xy / 64.0); }
