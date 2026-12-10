| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| basic | 15 | 13 | 1 | 1 |
| input | 23 | 23 | 0 | 0 |
| conversion | 6 | 6 | 0 | 0 |
| emit | 23 | 23 | 0 | 0 |
| varying | 5 | 5 | 0 | 0 |
| layered | 24 | 18 | 6 | 0 |
| instanced | 26 | 23 | 3 | 0 |
| negative | 44 | 44 | 0 | 0 |
| query | 29 | 29 | 0 | 0 |
| vertex_transform_feedback | 12 | 12 | 0 | 0 |
| **all** | 207 | 196 | 10 | 1 |

| First refusal of the failed case | Cases |
|---|---|
| the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array | 8 |
| the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program | 2 |
| none | 1 |

| Case (under `dEQP-GLES31.functional.geometry_shading.`) | dEQP | First error of dEQP | First refusal |
|---|---|---|---|
| `basic.output_256` | NotSupported: 2048 output components required. | none | none |
| `basic.output_vary_by_texture` | Fail: Image comparison failed | glGetError(); | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
| `layered.render_with_default_layer_2d_multisample_array` | Fail: Detected invalid layer content | Image verification failed. Got unexpected pixels. | the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array |
| `layered.render_to_one_2d_multisample_array` | Fail: Detected invalid layer content | Image verification failed. Got unexpected pixels. | the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array |
| `layered.render_to_all_2d_multisample_array` | Fail: Detected invalid layer content | Image verification failed. Got unexpected pixels. | the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array |
| `layered.render_different_to_2d_multisample_array` | Fail: Detected invalid layer content | Image verification failed. Got unexpected pixels. | the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array |
| `layered.fragment_layer_2d_multisample_array` | Fail: Detected invalid layer content | Image verification failed. Got unexpected pixels. | the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array |
| `layered.layer_provoking_vertex_2d_multisample_array` | Fail: Detected invalid layer content | none | the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array |
| `instanced.invocation_per_layer_2d_multisample_array` | Fail: Detected invalid layer content | Image verification failed. Got unexpected pixels. | the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array |
| `instanced.multiple_layers_per_invocation_2d_multisample_array` | Fail: Detected invalid layer content | Image verification failed. Got unexpected pixels. | the end-of-tile program: the imgwblk at +X: dimension 2d_ms_array |
| `instanced.invocation_output_vary_by_texture` | Fail: Image comparison failed | glGetError(); | the kernel of the launch at X: main offset X: smpf: an implicit level outside a fragment program |
