#version 450
// GZ28x2 (GD26): an atomic on one word whose result is used, which Mesa's
// nir_opt_uniform_atomics rewrites with a ballot, the first invocation and
// an exclusive scan (GF46): the form of the 35 GX15 cases of
// `atomic_operations` in GZ28h's glsl table.
layout(set = 0, binding = 5) buffer Counter { uint counter; };
layout(location = 0) out vec4 o;
void main() {
    uint old = atomicAdd(counter, 1u);
    o = vec4(float(old), 0.0, 0.0, 1.0);
}
