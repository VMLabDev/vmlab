#version 450
// The fragment shader of `gs3-vk layers` (asahi GZ26b2b, ours): a colour of
// the layer, (0.25 + layer / 4, 1 - layer / 4, 0.5, 1).
layout(location = 0) flat in uint layer;
layout(location = 0) out vec4 colour;
void main()
{
	float z = float(layer) * 0.25;
	colour = vec4(0.25 + z, 1.0 - z, 0.5, 1.0);
}
