| Group | Cases | Pass, GL driver | Pass, zink |
|---|---|---|---|
| preprocessor | 516 | 516 | 516 |
| constants | 79 | 79 | 79 |
| linkage | 49 | 49 | 49 |
| conversions | 524 | 524 | 524 |
| conditionals | 41 | 41 | 41 |
| declarations | 6 | 6 | 6 |
| swizzles | 648 | 648 | 648 |
| functions | 256 | 256 | 256 |
| keywords | 95 | 95 | 95 |
| reserved_operators | 24 | 24 | 24 |
| qualification_order | 34 | 34 | 34 |
| scoping | 76 | 76 | 76 |
| invalid_implicit_conversions | 256 | 256 | 256 |
| misc | 2 | 2 | 2 |
| indexing | 568 | 560 | 556 |
| loops | 625 | 625 | 625 |
| operator | 2,949 | 2,949 | 2,949 |
| matrix | 738 | 738 | 738 |
| return | 38 | 38 | 38 |
| discard | 25 | 20 | 25 |
| struct | 102 | 92 | 102 |
| builtin_variable | 22 | 21 | 21 |
| texture_functions | 17 | 17 | 17 |
| invariance | 36 | 36 | 36 |
| fragdata | 7 | 7 | 7 |
| algorithm | 4 | 4 | 4 |
| constant_expressions | 462 | 462 | 462 |
| function | 4 | 4 | 4 |
| random | 1,898 | 1,898 | 1,898 |
| **all** | 10,101 | 10,077 | 10,088 |

| Case | GL driver | zink |
|---|---|---|
| `dEQP-GLES2.functional.shaders.discard.basic_texture` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.discard.dynamic_loop_texture` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.discard.function_static_loop_texture` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.discard.function_texture` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.discard.static_loop_texture` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.indexing.varying_array.vec4_dynamic_loop_write_dynamic_loop_read` | Pass | Fail (Fail) |
| `dEQP-GLES2.functional.shaders.indexing.varying_array.vec4_dynamic_write_dynamic_loop_read` | Pass | Fail (Fail) |
| `dEQP-GLES2.functional.shaders.indexing.varying_array.vec4_static_loop_write_dynamic_loop_read` | Pass | Fail (Fail) |
| `dEQP-GLES2.functional.shaders.indexing.varying_array.vec4_static_write_dynamic_loop_read` | Pass | Fail (Fail) |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_array_fragment` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_array_vertex` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_fragment` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_in_array_function_arg_fragment` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_in_array_function_arg_vertex` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_in_function_arg_fragment` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_in_function_arg_vertex` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_nested_fragment` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_nested_vertex` | Fail (Fail) | Pass |
| `dEQP-GLES2.functional.shaders.struct.uniform.sampler_vertex` | Fail (Fail) | Pass |

GL driver: 15,677 frames, 22,151 draws, 0 with a probe (0.00 %)
  WARN 2: apple/agx@206400000: the renderer: the kernel of the launch at 0x_: main offset 0x_: imgwblk: no image binding for ts2
  WARN 1: apple/agx@206400000: the renderer: draw 1: the fragment shader at 0x_: main offset 0x_: iterproj: a coefficient register named by a register
  WARN 1: apple/agx@206400000: the renderer: draw 1: the vertex shader: the main at 0x_: no entry at level 0
  WARN 1: apple/agx@206400000: the renderer: draw 1: the fragment shader: the main at 0x_: no entry at level 0
  WARN 1: apple/agx@206400000: the renderer: draw 1: a coefficient source 2 (a point coordinate, a primitive ID or barycentrics), which GZ9b does not bind
zink: 29,597 frames, 29,672 draws, 0 with a probe (0.00 %)
  WARN 8: apple/agx@206400000: the renderer: draw 0: the fragment shader at 0x_: main offset 0x_: iterproj: a coefficient register named by a register
  WARN 2: apple/agx@206400000: the renderer: draw 0: the vertex shader: the main at 0x_: no entry at level 0
  WARN 2: apple/agx@206400000: the renderer: draw 0: the fragment shader: the main at 0x_: no entry at level 0
  WARN 1: apple/agx@206400000: the renderer: draw 0: a coefficient source 2 (a point coordinate, a primitive ID or barycentrics), which GZ9b does not bind

