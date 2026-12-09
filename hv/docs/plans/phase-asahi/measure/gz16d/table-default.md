| Group | Cases | Pass | Fail |
|---|---|---|---|
| 2d | 133 | 8 | 125 |
| cube | 159 | 10 | 149 |
| 3d | 159 | 10 | 149 |
| 2d_array | 159 | 10 | 149 |
| buffer | 125 | 23 | 102 |
| early_fragment_tests | 12 | 0 | 12 |
| **all** | 747 | 61 | 686 |

| First refusal of the failed case | Cases |
|---|---|
| the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet | 550 |
| the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 | 73 |
| none | 17 |
| the kernel of the launch at X: main offset X: smpi: no binding for ts256 | 12 |
| the image at X (slot 1): no entry at level 0 | 12 |
| the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program | 10 |
| draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y | 10 |
| draw 0: no fragment shader in the PPP state | 2 |

| Case (under `dEQP-GLES31.functional.image_load_store.`) | dEQP | First refusal |
|---|---|---|
| `2d.store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.store.rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.load_store.rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.exchange_r32f_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.exchange_r32f_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.add_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.add_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.min_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.min_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.max_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.max_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.and_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.and_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.or_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.or_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.xor_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.xor_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.exchange_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.exchange_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.comp_swap_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.comp_swap_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.add_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.add_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.min_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.min_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.max_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.max_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.and_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.and_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.or_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.or_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.xor_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.xor_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.exchange_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.exchange_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.comp_swap_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.atomic.comp_swap_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.qualifiers.coherent_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `2d.qualifiers.volatile_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `2d.qualifiers.coherent_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `2d.qualifiers.volatile_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `2d.qualifiers.coherent_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `2d.qualifiers.volatile_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `2d.qualifiers.restrict` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba32f_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba32f_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba16f_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba16f_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32f_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32f_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32f_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32f_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32f_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32f_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba32ui_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba16ui_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8ui_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8ui_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32ui_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba32i_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba16i_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8i_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8i_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32i_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.r32i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_snorm_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_snorm_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_snorm_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_snorm_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_snorm_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.format_reinterpret.rgba8_snorm_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.readonly_32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.readonly_12x34` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.readonly_1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.readonly_7x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.writeonly_32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.writeonly_12x34` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.writeonly_1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.writeonly_7x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.readonly_writeonly_32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.readonly_writeonly_12x34` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.readonly_writeonly_1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d.image_size.readonly_writeonly_7x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba16f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.r32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba16ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba8ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.r32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba16i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba8i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.r32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba8_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.store.rgba8_snorm_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba16f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.r32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba16ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba8ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.r32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba16i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba8i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.r32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba8_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.load_store.rgba8_snorm_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.exchange_r32f_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.exchange_r32f_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.add_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.add_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.min_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.min_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.max_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.max_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.and_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.and_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.or_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.or_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.xor_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.xor_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.exchange_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.exchange_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.comp_swap_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.comp_swap_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.add_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.add_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.min_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.min_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.max_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.max_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.and_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.and_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.or_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.or_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.xor_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.xor_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.exchange_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.exchange_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.comp_swap_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.atomic.comp_swap_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.qualifiers.coherent_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `cube.qualifiers.volatile_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `cube.qualifiers.coherent_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `cube.qualifiers.volatile_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `cube.qualifiers.coherent_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `cube.qualifiers.volatile_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `cube.qualifiers.restrict` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba32f_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba32f_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba16f_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba16f_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32f_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32f_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32f_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32f_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32f_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32f_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba32ui_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba16ui_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8ui_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8ui_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32ui_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba32i_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba16i_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8i_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8i_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32i_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.r32i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_snorm_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_snorm_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_snorm_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_snorm_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_snorm_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.format_reinterpret.rgba8_snorm_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.readonly_32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.readonly_12x12` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.readonly_1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.readonly_7x7` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.writeonly_32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.writeonly_12x12` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.writeonly_1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.writeonly_7x7` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.readonly_writeonly_32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.readonly_writeonly_12x12` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.readonly_writeonly_1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `cube.image_size.readonly_writeonly_7x7` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba16f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.r32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba16ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba8ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.r32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba16i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba8i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.r32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba8_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.store.rgba8_snorm_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba16f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.r32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba16ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba8ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.r32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba16i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba8i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.r32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba8_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.load_store.rgba8_snorm_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.exchange_r32f_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.exchange_r32f_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.add_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.add_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.min_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.min_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.max_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.max_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.and_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.and_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.or_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.or_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.xor_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.xor_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.exchange_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.exchange_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.comp_swap_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.comp_swap_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.add_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.add_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.min_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.min_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.max_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.max_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.and_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.and_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.or_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.or_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.xor_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.xor_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.exchange_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.exchange_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.comp_swap_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.atomic.comp_swap_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.qualifiers.coherent_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `3d.qualifiers.volatile_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `3d.qualifiers.coherent_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `3d.qualifiers.volatile_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `3d.qualifiers.coherent_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `3d.qualifiers.volatile_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `3d.qualifiers.restrict` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba32f_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba32f_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba16f_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba16f_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32f_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32f_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32f_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32f_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32f_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32f_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba32ui_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba16ui_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8ui_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8ui_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32ui_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba32i_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba16i_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8i_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8i_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32i_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.r32i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_snorm_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_snorm_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_snorm_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_snorm_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_snorm_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.format_reinterpret.rgba8_snorm_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.readonly_32x32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.readonly_12x34x56` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.readonly_1x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.readonly_7x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.writeonly_32x32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.writeonly_12x34x56` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.writeonly_1x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.writeonly_7x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.readonly_writeonly_32x32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.readonly_writeonly_12x34x56` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.readonly_writeonly_1x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `3d.image_size.readonly_writeonly_7x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.rgba32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.rgba16f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.r32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba16ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba8ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.r32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba16i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba8i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.r32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.rgba8_single_layer` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.store.rgba8_snorm_single_layer` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `2d_array.load_store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba16f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.r32f_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba16ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba8ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.r32ui_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba16i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba8i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.r32i_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba8_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.load_store.rgba8_snorm_single_layer` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.exchange_r32f_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.exchange_r32f_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.add_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.add_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.min_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.min_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.max_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.max_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.and_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.and_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.or_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.or_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.xor_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.xor_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.exchange_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.exchange_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.comp_swap_r32ui_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.comp_swap_r32ui_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.add_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.add_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.min_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.min_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.max_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.max_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.and_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.and_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.or_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.or_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.xor_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.xor_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.exchange_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.exchange_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.comp_swap_r32i_result` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.atomic.comp_swap_r32i_return_value` | Fail: Image verification failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.qualifiers.coherent_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `2d_array.qualifiers.volatile_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `2d_array.qualifiers.coherent_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `2d_array.qualifiers.volatile_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `2d_array.qualifiers.coherent_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `2d_array.qualifiers.volatile_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: no binding for ts256 |
| `2d_array.qualifiers.restrict` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba32f_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba32f_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba16f_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba16f_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32f_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32f_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32f_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32f_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32f_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32f_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba32ui_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba16ui_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8ui_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8ui_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32ui_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba32i_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba16i_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8i_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8i_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32i_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.r32i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_snorm_r32f` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_snorm_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_snorm_r32ui` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_snorm_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_snorm_r32i` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.format_reinterpret.rgba8_snorm_rgba8` | Fail: Image comparison failed | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.readonly_32x32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.readonly_12x34x56` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.readonly_1x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.readonly_7x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.writeonly_32x32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.writeonly_12x34x56` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.writeonly_1x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.writeonly_7x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.readonly_writeonly_32x32x32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.readonly_writeonly_12x34x56` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.readonly_writeonly_1x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `2d_array.image_size.readonly_writeonly_7x1x1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.store.rgba32f` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.rgba16f` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.r32f` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.rgba32ui` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.rgba16ui` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.rgba8ui` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.r32ui` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.rgba32i` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.rgba16i` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.rgba8i` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.r32i` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.store.rgba8` | Fail: Image comparison failed | the image at X (slot 1): no entry at level 0 |
| `buffer.load_store.rgba32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.rgba16f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.rgba32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.rgba16i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.rgba8i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.load_store.rgba8` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.atomic.exchange_r32f_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.add_r32ui_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.min_r32ui_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.max_r32ui_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.and_r32ui_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.or_r32ui_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.xor_r32ui_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.exchange_r32ui_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.comp_swap_r32ui_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.add_r32i_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.min_r32i_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.max_r32i_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.and_r32i_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.or_r32i_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.xor_r32i_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.exchange_r32i_return_value` | Fail: Image verification failed | none |
| `buffer.atomic.comp_swap_r32i_return_value` | Fail: Image verification failed | none |
| `buffer.qualifiers.coherent_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.qualifiers.volatile_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.qualifiers.coherent_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.qualifiers.volatile_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.qualifiers.coherent_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.qualifiers.volatile_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.qualifiers.restrict` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba32f_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba32f_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba16f_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba16f_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32f_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32f_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32f_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32f_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32f_rgba8` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32f_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba32ui_rgba32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba16ui_rgba16i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8ui_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8ui_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32ui_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32ui_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32ui_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32ui_rgba8` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32ui_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba32i_rgba32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba16i_rgba16ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8i_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8i_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32i_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32i_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32i_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32i_rgba8` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.r32i_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8_r32f` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8_rgba8ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8_r32ui` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8_rgba8i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8_r32i` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.format_reinterpret.rgba8_rgba8_snorm` | Fail: Image comparison failed | the kernel of the launch at X: main offset X: smpi: a load of a written image at a level not known to be 0 |
| `buffer.image_size.readonly_32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.readonly_12` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.readonly_1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.readonly_7` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.writeonly_32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.writeonly_12` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.writeonly_1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.writeonly_7` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.readonly_writeonly_32` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.readonly_writeonly_12` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.readonly_writeonly_1` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `buffer.image_size.readonly_writeonly_7` | Fail: Got wrong value | the kernel of the launch at X samples the texture of state slot 0, which a kernel does not yet |
| `early_fragment_tests.no_early_fragment_tests_depth` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.no_early_fragment_tests_stencil` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.early_fragment_tests_depth` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.early_fragment_tests_stencil` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.no_early_fragment_tests_depth_fbo` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.no_early_fragment_tests_stencil_fbo` | Fail: Got wrong value | draw 0: no fragment shader in the PPP state |
| `early_fragment_tests.early_fragment_tests_depth_fbo` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.early_fragment_tests_stencil_fbo` | Fail: Got wrong value | draw 0: no fragment shader in the PPP state |
| `early_fragment_tests.no_early_fragment_tests_depth_fbo_with_no_depth` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.no_early_fragment_tests_stencil_fbo_with_no_stencil` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.early_fragment_tests_depth_fbo_with_no_depth` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
| `early_fragment_tests.early_fragment_tests_stencil_fbo_with_no_stencil` | Fail: Got wrong value | draw 0: the fragment shader at X: main offset X: mfsr: only thread_in_grid_x and _y |
