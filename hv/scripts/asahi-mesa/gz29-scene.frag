#version 450
// The fragment shader of gz29-scene (asahi GZ29, ours). Mode 0 is the
// draw's colour, mode 1 the image that the compute shader filled, sampled
// nearest, and mode 2 the indicator of the occlusion query: the count of
// samples that the query wrote into the uniform buffer (by
// vkCmdCopyQueryPoolResults) decides its colours. Its left 64 pixels are
// green when the count is the one expected and red when it is not, and
// the next 128 are 16 cells of 8 pixels, the bits of the count from the
// highest, white for a one and dark grey for a zero.
layout(set = 0, binding = 1) uniform sampler2D tex;
layout(set = 0, binding = 2) uniform Query {
    uint samples;
} query;
layout(push_constant) uniform Draw {
    vec4 rect;
    vec4 colour;
    float depth;
    int mode;
    uint expect;
} draw;
layout(location = 0) in vec2 uv;
layout(location = 0) out vec4 o;
void main() {
    if (draw.mode == 1) {
        o = texture(tex, uv);
    } else if (draw.mode == 2) {
        int x = int(floor(gl_FragCoord.x - draw.rect.x));
        if (x < 64) {
            o = query.samples == draw.expect ? vec4(0.0, 1.0, 0.0, 1.0)
                                             : vec4(1.0, 0.0, 0.0, 1.0);
        } else {
            uint bit = 15u - uint((x - 64) / 8);
            o = ((query.samples >> bit) & 1u) != 0u ? vec4(1.0)
                                                    : vec4(0.25, 0.25, 0.25, 1.0);
        }
    } else {
        o = draw.colour;
    }
}
