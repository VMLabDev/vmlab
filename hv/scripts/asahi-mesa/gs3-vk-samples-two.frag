#version 450
// The second triangle of `gs3-vk samples` (asahi GZ26b2c, ours), drawn in
// the render pass that loads the multisampled image: (0, 1, 0.25, 1).
layout(location = 0) out vec4 colour;
void main() { colour = vec4(0.0, 1.0, 0.25, 1.0); }
