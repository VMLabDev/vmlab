#version 450
// The read-back of `gs3-vk samples` (asahi GZ26b2c, GZ26b2d, ours): run
// once per sample (gl_SampleID), it reads its own sample of the
// multisampled colour attachment through local read and writes it, packed
// as RGBA8, into the word ((y * 64 + x) * samples + sample) of a storage
// buffer. The attachment keeps its value.
layout(input_attachment_index = 0, set = 0, binding = 0) uniform subpassInputMS tile;
layout(std430, set = 0, binding = 1) buffer Samples { uint words[]; } samples_out;
layout(location = 0) out vec4 colour;
void main()
{
	ivec2 p = ivec2(gl_FragCoord.xy);
	vec4 c = subpassLoad(tile, gl_SampleID);
	samples_out.words[(p.y * 64 + p.x) * gl_NumSamples + gl_SampleID] = packUnorm4x8(c);
	colour = c;
}
