#version 450
#extension GL_ARB_shader_viewport_layer_array : require
// The vertex shader of `gs3-vk layers` (asahi GZ26b2b, ours): the position
// from the vertex buffer, into the layer of the instance, which it also
// gives the fragment shader as a flat varying.
layout(location = 0) in vec2 pos;
layout(location = 0) flat out uint layer;
void main()
{
	gl_Position = vec4(pos, 0.0, 1.0);
	gl_Layer = gl_InstanceIndex;
	layer = uint(gl_InstanceIndex);
}
