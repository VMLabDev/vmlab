| Group | Cases | Pass | Fail | NotSupported |
|---|---|---|---|---|
| buffer.ssbo.device_group_sparse_binding_aliased | 6 | 0 | 0 | 6 |
| buffer.ssbo.device_group_sparse_residency | 6 | 0 | 0 | 6 |
| buffer.ssbo.read_write | 1 | 0 | 1 | 0 |
| buffer.ssbo.sparse_binding_aliased | 6 | 6 | 0 | 0 |
| buffer.ssbo.sparse_residency | 50 | 43 | 7 | 0 |
| **all** | 69 | 49 | 8 | 12 |

| First refusal or fault of the case that did not pass | Cases |
|---|---|
| none | 17 |
| draw 0: the fragment shader at X: main offset X: store: store outside a kernel | 1 |
| a job of pipe 2 ran past the timeout, and the firmware halted on it | 1 |
| the host lost the Vulkan device (VK_ERROR_DEVICE_LOST) | 1 |

| Case (under `dEQP-VK.sparse_resources.`) | dEQP | First refusal or fault |
|---|---|---|
| `buffer.ssbo.device_group_sparse_binding_aliased.buffer_size_2_10` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_binding_aliased.buffer_size_2_12` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_binding_aliased.buffer_size_2_16` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_binding_aliased.buffer_size_2_17` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_binding_aliased.buffer_size_2_20` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_binding_aliased.buffer_size_2_24` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_residency.buffer_size_2_10` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_residency.buffer_size_2_12` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_residency.buffer_size_2_16` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_residency.buffer_size_2_17` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_residency.buffer_size_2_20` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.device_group_sparse_residency.buffer_size_2_24` | NotSupported (Sparse binding device group tests not supported with 1 physical device at vktSparseResourcesBase.cpp:124) | none |
| `buffer.ssbo.read_write.sparse_residency_non_resident_strict` | Fail (Some buffer values were incorrect) | draw 0: the fragment shader at X: main offset X: store: store outside a kernel |
| `buffer.ssbo.sparse_residency.non_resident_buffer_strict_copy_dest_alloc_none_1024` | Fail (Failed) | none |
| `buffer.ssbo.sparse_residency.non_resident_buffer_strict_copy_dest_alloc_none_16777216` | Fail (Failed) | none |
| `buffer.ssbo.sparse_residency.non_resident_buffer_strict_copy_dest_alloc_none_65536` | Fail (Failed) | none |
| `buffer.ssbo.sparse_residency.non_resident_buffer_strict_copy_dest_alloc_partial_16777216` | Fail (Failed) | none |
| `buffer.ssbo.sparse_residency.non_resident_buffer_strict_copy_dest_alloc_partial_65536` | Fail (Failed) | none |
| `buffer.ssbo.sparse_residency.non_resident_buffer_strict_copy_src_alloc_partial_16777216` | Fail (Failed) | a job of pipe 2 ran past the timeout, and the firmware halted on it |
| `buffer.ssbo.sparse_residency.non_resident_buffer_strict_copy_src_alloc_partial_65536` | Fail (Failed) | the host lost the Vulkan device (VK_ERROR_DEVICE_LOST) |
