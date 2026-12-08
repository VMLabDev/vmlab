#version 460
// GZ21: one colour for each instance (GH13, GH14).
layout(location = 0) flat in int inst;
layout(location = 0) out vec4 colour;
void main() { colour = vec4(float(inst + 1) * 64.0 / 255.0, 0.0, 0.0, 1.0); }
