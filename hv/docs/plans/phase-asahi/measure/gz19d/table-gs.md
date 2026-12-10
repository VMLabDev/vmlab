| Group | Cases | Pass, GZ19c | Pass | Fail | NotSupported |
|---|---|---|---|---|---|
| basic | 15 | 13 | 13 | 1 | 1 |
| input | 23 | 23 | 23 | 0 | 0 |
| conversion | 6 | 6 | 6 | 0 | 0 |
| emit | 23 | 23 | 23 | 0 | 0 |
| varying | 5 | 5 | 5 | 0 | 0 |
| layered | 24 | 18 | 24 | 0 | 0 |
| instanced | 26 | 23 | 25 | 1 | 0 |
| negative | 44 | 44 | 44 | 0 | 0 |
| query | 29 | 29 | 29 | 0 | 0 |
| vertex_transform_feedback | 12 | 12 | 12 | 0 | 0 |
| **all** | 207 | 196 | 204 | 2 | 1 |

| Case (under `dEQP-GLES31.functional.geometry_shading.`) | dEQP | First refusal |
|---|---|---|
| `basic.output_256` | NotSupported: 2048 output components required. | none |
| `basic.output_vary_by_texture` | Fail: Image comparison failed | none |
| `instanced.invocation_output_vary_by_texture` | Fail: Image comparison failed | none |
