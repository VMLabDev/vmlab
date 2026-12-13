## GZ32f: incremental serial reads in the batch runner (card #2147)

On helios at `1b8ce6080`, `GZ28_LAVAPIPE=1 GZ28_BATCH=0 measure/gz28/run.sh api 0 300 1000`
ran in the Arch Linux container with lavapipe and no host GPU. The 300
sorted `@R` lines matched GZ31x's `measure/gz31/gz31x-api-one-start.txt.gz`
exactly (91 Pass, 205 NotSupported, 4 Fail). X6's
`api.image_clearing.dedicated_allocation.clear_color_attachment.single_layer.a2r10g10b10_unorm_pack32_64x11_clamp_input_sample_count_2`
again failed with a colour mismatch. One start produced one `@S`, 300
`@T` and no `@N` lines. The unit test
`watched_deqp_output_survives_split_lines_and_a_restart` passed with a
split `DeviceLost` line and one case left for the next start.

