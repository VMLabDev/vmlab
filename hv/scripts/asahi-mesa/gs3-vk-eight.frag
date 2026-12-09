#version 450
// The fragment shader of `gs3-vk eight` (asahi GZ26b2b, ours): a colour of
// its own into each of eight attachments, (n / 8, 1 - n / 8, 0.5, 1).
layout(location = 0) out vec4 o0;
layout(location = 1) out vec4 o1;
layout(location = 2) out vec4 o2;
layout(location = 3) out vec4 o3;
layout(location = 4) out vec4 o4;
layout(location = 5) out vec4 o5;
layout(location = 6) out vec4 o6;
layout(location = 7) out vec4 o7;
vec4 c(float n) { return vec4(n / 8.0, 1.0 - n / 8.0, 0.5, 1.0); }
void main()
{
	o0 = c(0.0);
	o1 = c(1.0);
	o2 = c(2.0);
	o3 = c(3.0);
	o4 = c(4.0);
	o5 = c(5.0);
	o6 = c(6.0);
	o7 = c(7.0);
}
