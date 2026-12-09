#version 450
// The triangle of `gs3-vk samples` (asahi GZ26b2c, ours): one colour, the
// triangle colour of gs3-vk, (1, 0, 0.5, 1).
layout(location = 0) out vec4 colour;
void main() { colour = vec4(1.0, 0.0, 0.5, 1.0); }
