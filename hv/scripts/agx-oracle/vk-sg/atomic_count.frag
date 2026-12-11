#version 450
// GZ28x, GF47 K2: the fragment shader of dEQP's VertexFetchCount.frag in
// form, an atomic add of 1 to one word, which Mesa's
// nir_opt_uniform_atomics makes one atomic of the subgroup's count.
layout(set = 0, binding = 5) buffer Counter { uint counter; };
layout(location = 0) out vec4 o;
void main() {
    atomicAdd(counter, 1u);
    o = vec4(1.0);
}
