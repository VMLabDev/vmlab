| Group | Cases | Pass | Fail |
|---|---|---|---|
| winding | 4 | 0 | 4 |
| shader_input_output | 16 | 3 | 13 |
| misc_draw | 15 | 3 | 12 |
| common_edge | 12 | 0 | 12 |
| fractional_spacing | 2 | 2 | 0 |
| primitive_discard | 36 | 34 | 2 |
| tesscoord | 9 | 9 | 0 |
| user_defined_io | 83 | 59 | 24 |
| state_query | 37 | 37 | 0 |
| invariance | 192 | 140 | 52 |
| **all** | 406 | 287 | 119 |

| First refusal of the failed case | Cases |
|---|---|
| none | 119 |

| Case (under `dEQP-GLES31.functional.tessellation.`) | dEQP | First error of dEQP | First refusal |
|---|---|---|---|
| `winding.triangles_ccw` | Fail: Image verification failed | Failure: wrong number of white pixels; expected approximately 2048 | none |
| `winding.triangles_cw` | Fail: Image verification failed | Failure: expected only red pixels (everything culled) | none |
| `winding.quads_ccw` | Fail: Image verification failed | Failure: expected only white pixels (full-viewport quad) | none |
| `winding.quads_cw` | Fail: Image verification failed | Failure: expected only red pixels (everything culled) | none |
| `shader_input_output.patch_vertices_5_in_10_out` | Fail: Image comparison failed | none | none |
| `shader_input_output.patch_vertices_10_in_5_out` | Fail: Image comparison failed | none | none |
| `shader_input_output.primitive_id_tcs` | Fail: Image comparison failed | none | none |
| `shader_input_output.primitive_id_tes` | Fail: Image comparison failed | none | none |
| `shader_input_output.patch_vertices_in_tcs` | Fail: Image verification failed | Failure: expected all white pixels | none |
| `shader_input_output.patch_vertices_in_tes` | Fail: Image verification failed | Failure: expected all white pixels | none |
| `shader_input_output.tess_level_inner_0_tes` | Fail: Image verification failed | Failure: expected all white pixels | none |
| `shader_input_output.tess_level_inner_1_tes` | Fail: Image verification failed | Failure: expected all white pixels | none |
| `shader_input_output.tess_level_outer_0_tes` | Fail: Image verification failed | Failure: expected all white pixels | none |
| `shader_input_output.tess_level_outer_1_tes` | Fail: Image verification failed | Failure: expected all white pixels | none |
| `shader_input_output.tess_level_outer_2_tes` | Fail: Image verification failed | Failure: expected all white pixels | none |
| `shader_input_output.tess_level_outer_3_tes` | Fail: Image verification failed | Failure: expected all white pixels | none |
| `shader_input_output.barrier` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_cover_triangles_equal_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_cover_triangles_fractional_odd_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_cover_triangles_fractional_even_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_cover_quads_equal_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_cover_quads_fractional_odd_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_cover_quads_fractional_even_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_overlap_triangles_equal_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_overlap_triangles_fractional_odd_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_overlap_triangles_fractional_even_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_overlap_quads_equal_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_overlap_quads_fractional_odd_spacing` | Fail: Image comparison failed | none | none |
| `misc_draw.fill_overlap_quads_fractional_even_spacing` | Fail: Image comparison failed | none | none |
| `common_edge.triangles_equal_spacing` | Fail: Image verification failed | none | none |
| `common_edge.triangles_fractional_odd_spacing` | Fail: Image verification failed | none | none |
| `common_edge.triangles_fractional_even_spacing` | Fail: Image verification failed | none | none |
| `common_edge.quads_equal_spacing` | Fail: Image verification failed | none | none |
| `common_edge.quads_fractional_odd_spacing` | Fail: Image verification failed | none | none |
| `common_edge.quads_fractional_even_spacing` | Fail: Image verification failed | none | none |
| `common_edge.triangles_equal_spacing_precise` | Fail: Image verification failed | none | none |
| `common_edge.triangles_fractional_odd_spacing_precise` | Fail: Image verification failed | none | none |
| `common_edge.triangles_fractional_even_spacing_precise` | Fail: Image verification failed | none | none |
| `common_edge.quads_equal_spacing_precise` | Fail: Image verification failed | none | none |
| `common_edge.quads_fractional_odd_spacing_precise` | Fail: Image verification failed | none | none |
| `common_edge.quads_fractional_even_spacing_precise` | Fail: Image verification failed | none | none |
| `primitive_discard.triangles_fractional_odd_spacing_ccw` | Fail: Image verification failed | Failure: expected all pixels to be black in the area y &gt; 10 (they all correspond to patches that should be discarded) | none |
| `primitive_discard.triangles_fractional_odd_spacing_cw` | Fail: Image verification failed | Failure: expected all pixels to be black in the area y &gt; 10 (they all correspond to patches that should be discarded) | none |
| `user_defined_io.per_patch.vertex_io_array_size_implicit.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch.vertex_io_array_size_shader_builtin.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch.vertex_io_array_size_query.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_array.vertex_io_array_size_implicit.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_array.vertex_io_array_size_shader_builtin.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_array.vertex_io_array_size_query.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_block.vertex_io_array_size_implicit.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_block.vertex_io_array_size_shader_builtin.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_block.vertex_io_array_size_query.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_block_array.vertex_io_array_size_implicit.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_block_array.vertex_io_array_size_shader_builtin.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_patch_block_array.vertex_io_array_size_query.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex.vertex_io_array_size_implicit.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex.vertex_io_array_size_implicit.triangles_explicit_tcs_out_size` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex.vertex_io_array_size_shader_builtin.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex.vertex_io_array_size_shader_builtin.triangles_explicit_tcs_out_size` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex.vertex_io_array_size_query.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex.vertex_io_array_size_query.triangles_explicit_tcs_out_size` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex_block.vertex_io_array_size_implicit.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex_block.vertex_io_array_size_implicit.triangles_explicit_tcs_out_size` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex_block.vertex_io_array_size_shader_builtin.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex_block.vertex_io_array_size_shader_builtin.triangles_explicit_tcs_out_size` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex_block.vertex_io_array_size_query.triangles` | Fail: Image comparison failed | none | none |
| `user_defined_io.per_vertex_block.vertex_io_array_size_query.triangles_explicit_tcs_out_size` | Fail: Image comparison failed | none | none |
| `invariance.primitive_set.triangles_equal_spacing_ccw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.triangles_equal_spacing_cw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.triangles_fractional_odd_spacing_ccw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.triangles_fractional_odd_spacing_cw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.triangles_fractional_even_spacing_ccw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.triangles_fractional_even_spacing_cw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.quads_equal_spacing_ccw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.quads_equal_spacing_cw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.quads_fractional_odd_spacing_ccw` | Fail: Invalid set of primitives | none | none |
| `invariance.primitive_set.quads_fractional_odd_spacing_cw` | Fail: Invalid set of primitives | none | none |
| `invariance.tess_coord_component_range.triangles_equal_spacing_ccw` | Fail: Invalid tessellation coordinate component | none | none |
| `invariance.tess_coord_component_range.triangles_equal_spacing_cw` | Fail: Invalid tessellation coordinate component | none | none |
| `invariance.tess_coord_component_range.triangles_fractional_odd_spacing_ccw` | Fail: Invalid tessellation coordinate component | none | none |
| `invariance.tess_coord_component_range.triangles_fractional_odd_spacing_cw` | Fail: Invalid tessellation coordinate component | none | none |
| `invariance.tess_coord_component_range.triangles_fractional_even_spacing_ccw` | Fail: Invalid tessellation coordinate component | none | none |
| `invariance.tess_coord_component_range.triangles_fractional_even_spacing_cw` | Fail: Invalid tessellation coordinate component | none | none |
| `invariance.tess_coord_component_range.quads_fractional_odd_spacing_ccw` | Fail: Invalid tessellation coordinate component | none | none |
| `invariance.tess_coord_component_range.quads_fractional_odd_spacing_cw` | Fail: Invalid tessellation coordinate component | none | none |
| `invariance.inner_triangle_set.triangles_equal_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.inner_triangle_set.triangles_fractional_odd_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.inner_triangle_set.triangles_fractional_even_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.inner_triangle_set.quads_equal_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.inner_triangle_set.quads_fractional_odd_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.inner_triangle_set.quads_fractional_even_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.outer_triangle_set.triangles_equal_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.outer_triangle_set.triangles_fractional_odd_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.outer_triangle_set.triangles_fractional_even_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.outer_triangle_set.quads_equal_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.outer_triangle_set.quads_fractional_odd_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.outer_triangle_set.quads_fractional_even_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.triangle_set.triangles_equal_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.triangle_set.triangles_fractional_odd_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.triangle_set.triangles_fractional_even_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.triangle_set.quads_equal_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.triangle_set.quads_fractional_odd_spacing` | Fail: Invalid set of primitives | none | none |
| `invariance.outer_edge_division.triangles_equal_spacing` | Fail: Invalid set of vertices | Failure: the number of vertices on outer edge is 0, expected 2 | none |
| `invariance.outer_edge_division.triangles_fractional_odd_spacing` | Fail: Invalid set of vertices | Failure: the number of vertices on outer edge is 3, expected 2 | none |
| `invariance.outer_edge_division.triangles_fractional_even_spacing` | Fail: Invalid set of vertices | Failure: the number of vertices on outer edge is 0, expected 3 | none |
| `invariance.outer_edge_division.quads_equal_spacing` | Fail: Invalid set of vertices | Failure: the number of vertices on outer edge is 4, expected 3 | none |
| `invariance.outer_edge_division.quads_fractional_odd_spacing` | Fail: Invalid set of vertices | Failure: the number of vertices on outer edge is 3, expected 2 | none |
| `invariance.outer_edge_symmetry.triangles_equal_spacing_ccw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_symmetry.triangles_equal_spacing_cw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_symmetry.triangles_fractional_odd_spacing_ccw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_symmetry.triangles_fractional_odd_spacing_cw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_symmetry.triangles_fractional_even_spacing_ccw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_symmetry.triangles_fractional_even_spacing_cw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_index_independence.triangles_equal_spacing_ccw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_index_independence.triangles_equal_spacing_cw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_index_independence.triangles_fractional_odd_spacing_ccw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_index_independence.triangles_fractional_odd_spacing_cw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_index_independence.triangles_fractional_even_spacing_ccw` | Fail: Invalid set of vertices | none | none |
| `invariance.outer_edge_index_independence.triangles_fractional_even_spacing_cw` | Fail: Invalid set of vertices | none | none |
