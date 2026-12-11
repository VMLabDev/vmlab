#version 450
// GZ28x, GF47 K1: the statistic of fragment shader invocations as the
// driver's prolog counts it (agx_nir_lower_stats_fs), written in GLSL:
// the covered samples of an invocation that is not a helper, added to one
// word.
layout(set = 0, binding = 5) buffer Counter { uint counter; };
layout(location = 0) out vec4 o;
void main() {
    if (!gl_HelperInvocation)
        atomicAdd(counter, uint(bitCount(gl_SampleMaskIn[0])));
    o = vec4(1.0);
}
