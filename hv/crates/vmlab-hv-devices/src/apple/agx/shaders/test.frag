// The fixed test shader of card GZ5 (GS1-GPU.md, P3). Red is the pixel's
// column and green its row, both modulo 256; blue and alpha are bytes 2
// and 3 of the 32-bit word at the GPU address `word`, which the shader
// finds through the address table of GD4: the first level has an entry
// for each 32 MiB of the 39-bit VA, the device address of a second level
// of 2048 entries, each the device address of a 16K page, 0 where nothing
// maps. An address that does not map gives blue 0 and alpha 0. Every
// output location writes the same colour. Compiled with
// `glslangValidator -V --target-env vulkan1.3 test.frag -o test.frag.spv`.
#version 450
#extension GL_EXT_buffer_reference : require
#extension GL_EXT_shader_explicit_arithmetic_types_int64 : require

layout(buffer_reference, std430, buffer_reference_align = 8) readonly buffer Table {
    uint64_t entry[];
};
layout(buffer_reference, std430, buffer_reference_align = 4) readonly buffer Word {
    uint value;
};

layout(push_constant) uniform Push {
    uint64_t table;
    uint64_t word;
} push;

layout(location = 0) out vec4 out0;
layout(location = 1) out vec4 out1;
layout(location = 2) out vec4 out2;
layout(location = 3) out vec4 out3;
layout(location = 4) out vec4 out4;
layout(location = 5) out vec4 out5;
layout(location = 6) out vec4 out6;
layout(location = 7) out vec4 out7;

uint64_t resolve(uint64_t va) {
    uint64_t second = Table(push.table).entry[uint(va >> 25)];
    if (second == 0ul) {
        return 0ul;
    }
    uint64_t page = Table(second).entry[uint((va >> 14) & 2047ul)];
    if (page == 0ul) {
        return 0ul;
    }
    return page + (va & 16383ul);
}

void main() {
    uint64_t address = resolve(push.word);
    uint value = address == 0ul ? 0u : Word(address).value;
    vec4 word = unpackUnorm4x8(value);
    uvec2 pixel = uvec2(gl_FragCoord.xy);
    vec4 colour = vec4(float(pixel.x & 255u) / 255.0, float(pixel.y & 255u) / 255.0, word.z, word.w);
    out0 = colour;
    out1 = colour;
    out2 = colour;
    out3 = colour;
    out4 = colour;
    out5 = colour;
    out6 = colour;
    out7 = colour;
}
