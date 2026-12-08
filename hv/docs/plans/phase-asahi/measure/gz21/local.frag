#version 460
// GZ21, GH14 with GH3: the local read of all eight colour attachments in one
// draw. Attachment n becomes what it held plus what attachment n + 1 held.
#define IN(n) layout(input_attachment_index = n, set = 0, binding = n) uniform subpassInput i##n;
IN(0) IN(1) IN(2) IN(3) IN(4) IN(5) IN(6) IN(7)
layout(location = 0) out vec4 o0;
layout(location = 1) out vec4 o1;
layout(location = 2) out vec4 o2;
layout(location = 3) out vec4 o3;
layout(location = 4) out vec4 o4;
layout(location = 5) out vec4 o5;
layout(location = 6) out vec4 o6;
layout(location = 7) out vec4 o7;
void main() {
    vec4 v[8] = vec4[8](subpassLoad(i0), subpassLoad(i1), subpassLoad(i2), subpassLoad(i3),
                        subpassLoad(i4), subpassLoad(i5), subpassLoad(i6), subpassLoad(i7));
    o0 = v[0] + v[1];
    o1 = v[1] + v[2];
    o2 = v[2] + v[3];
    o3 = v[3] + v[4];
    o4 = v[4] + v[5];
    o5 = v[5] + v[6];
    o6 = v[6] + v[7];
    o7 = v[7] + v[0];
}
