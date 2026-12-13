## GZ31b: C2 fixed (card #2082)

Measured on helios on 2026-12-12 in the work folder
`/home/vmlab/src/stc/b2082`, on RADV `renderD129` with
`measure/gz28/run.sh api 0` and `GZ28_NAMES` naming the cases. The folder
`b2071/assets` was no longer on helios and no other `deqp-vk.img` was
found there, so `run.sh assets` built the assets again in `b2082/assets`,
as D4 did. No device was lost and no line of any run names one or an Xid.

**The cause.** The test records, in one command buffer, `vkCmdFillBuffer`
of its staging buffer with zero, `vkCmdCopyBufferToImage` of it into the
image, then `vkCmdClearColorImage` (or `vkCmdClearDepthStencilImage`), then
the read back. Mesa's Vulkan driver makes each of the first three a kernel
of one compute job (`hk_cmd_clear.c`): the copy writes the image through
its PBE slot, and the clear is `libagx_fill_uint4` for a level that is not
compressed and `libagx_fast_clear` for one that is, both of which store
the packed colour by address, whatever the format. The model held the
copied image as a host storage image of the job (GZ16) and wrote it back
to guest memory at the job's wait, the bytes that differ from guest
memory: so the zeros of the copy landed over the colour of the clear, and
every case read back zero (`Color:(0, 0, 0, 0)`, or alpha 1 for a format
without alpha; depth 0, stencil 0). That is the same for each format kind
(unorm, snorm, float, int, sRGB, packed, depth and stencil), as the clear
is a fill of bytes. The cases that passed before fit: a format the host
binds no storage image of (`a1r5g5b5`, `a1b5g5r5`) is written by address
(GZ16c), which waits around the copy, and the `clamp_input` cases expect
zero.

**The fix** (`compute.rs`, `run`): before a launch that stores by address,
the job waits and forgets the host storage images it holds, so they are
written back before the stores; and a launch with a storage image after a
launch that stored waits first, as its image is read from guest memory
when it is recorded. Two launches that store, with no image between them,
still run with no wait between them. The test
`a_launch_that_stores_follows_the_write_back_of_the_images_before_it`
(`cdm_tests.rs`) records a copy into an image, the driver's
`libagx_fill_uint4` and a copy again, and holds the waits and the forget
between them.

**The rerun** (`measure/gz31b/c2-rerun.txt.gz`): the 385 cases of C2,
373 `clear_color_image` and 12 `clear_depth_stencil_image`, all **Pass**,
341 s of case time, no line of vmlab-hv but the two INFO lines of the
start.

**No regression in `api.image_clearing`** (`measure/gz31b/image_clearing.txt.gz`,
every line of vmlab-hv kept): the 2,238 cases of the GZ31 sample of the
group again, 1,944 s in one run.

| Run | Pass | Fail | NotSupported |
|---|---|---|---|
| GZ31 | 384 | 470 | 1,384 |
| GZ31b | 771 | 83 | 1,384 |

No case went from Pass to Fail. 387 went from Fail to Pass: the 385 of
C2 and 2 more. The 83 that still fail each have a line of vmlab-hv, of
causes already carded: C3 (`rgb10a2` converts) 33 on loads and 14 on
stores, C4 (no host colour attachment) 22, C5 (a swizzle the renderer
does not store) 8, C6 (a render of several layers whose end-of-tile
program stores one layer) 6.

