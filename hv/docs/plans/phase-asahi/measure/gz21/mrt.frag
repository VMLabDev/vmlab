#version 460
// GZ21, GH14: eight colour attachments, attachment n gets (n + 1) / 255.
layout(location = 0) out vec4 o0;
layout(location = 1) out vec4 o1;
layout(location = 2) out vec4 o2;
layout(location = 3) out vec4 o3;
layout(location = 4) out vec4 o4;
layout(location = 5) out vec4 o5;
layout(location = 6) out vec4 o6;
layout(location = 7) out vec4 o7;
void main() {
    o0 = vec4(1.0 / 255.0);
    o1 = vec4(2.0 / 255.0);
    o2 = vec4(3.0 / 255.0);
    o3 = vec4(4.0 / 255.0);
    o4 = vec4(5.0 / 255.0);
    o5 = vec4(6.0 / 255.0);
    o6 = vec4(7.0 / 255.0);
    o7 = vec4(8.0 / 255.0);
}
