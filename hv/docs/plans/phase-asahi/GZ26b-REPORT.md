---
slug: phase-asahi-gz26b
kind: verification
created: 2026-12-09
card: 1845
---

# GZ26b of phase asahi GS3: the tilebuffer of the render pass, first part

The verification report of the first part of GZ26b, the split of row GZ26
of `GS1-GPU.md` that `GZ26-REPORT.md` proposed. The codes `F1` to `F5` of
that report are cited as GZ26 F1 to F5. Codes `F1` to `F3` here are new and
belong to this report. Mesa at `mesa-26.3.1` was read for facts under D3
(`asahi/vulkan/hk_cmd_draw.c`: `hk_build_bg_eot`,
`hk_pack_ppp_multisamplectrl`, `hk_default_sample_positions`;
`asahi/vulkan/hk_queue.c`; `gallium/drivers/asahi/agx_state.c` and
`agx_pipe.c`), and the Asahi kernel at `asahi-7.3.4-2`
(`fw/fragment.rs`, `JobParameters1`). Nothing of either was copied. No Apple
file is in the repo or in CI (C2).

GZ26b is larger than one run. This part takes the tilebuffer of a job from
its programs, so the stored attachments are where Mesa put them and sRGB
where the driver made them, and refuses the two forms GZ26b names to refuse.
The host images of layers and samples, spilled attachments and the `gs3-vk`
proof are not built. The split is at the end.

## What this part built

- **The tilebuffer from the end-of-tile program** (`target::tilebuffer`,
  `background::tile_stores`, `background::tilebuffer`). Each store of
  Mesa's end-of-tile program is an `imgwblk` whose tile offset is a
  constant that `ldimm` loads just before it, and whose texture state slot
  is the stored render target (F1). The model reads these stores before it
  translates any program of the job, and takes from them the tile offset
  of each stored target and the job's tile map. The background program,
  the end-of-tile program and every draw's fragment program are translated
  with that map, and with the job's samples (`Bindings::samples`). Before
  this part the model laid out the stored targets alone.
- **GZ26 F5 removed for the stored targets.** An attachment that the render
  pass does not store has no PBE, but it keeps its place in Mesa's layout.
  The stores give the offsets that Mesa chose, so the stored targets are
  right whatever the other attachments are. A draw that writes the tile
  offset of an attachment that is neither stored nor in the map is still
  refused by name by the translator ("no render target at tile offset").
- **GZ26 F4 removed.** A store in the renderable format `srgba8` makes its
  target's format sRGB. The target then gets an sRGB host attachment, which
  converts what the shader writes as the tilebuffer does, and an alignment
  of 4 in the tile.
- **The samples of a job** (`target::job_samples`, `Tilebuffer::of`). One
  count for every target of the job. Two counts in one job are refused by
  name. Mesa's layout (`tile_layout`) is taken at that count, and a store
  whose dimension (`2d` or `2d_ms`) does not match it is refused.
- **What the tilebuffer refuses by name**: a target that the end-of-tile
  program does not store or stores twice, a store into a slot that is no
  target, an `srgba8` store of a format with no sRGB form, an sRGB target
  stored in another format, an offset that is unaligned, that overlaps
  another target, or that passes the 64 bytes of a sample, and a sample
  size that passes the 32,767 bytes of a tile at the job's samples.
- **Sample locations refused by name (GX18)** (`target::sample_locations`).
  The fragment job's `ppp_multisamplectl` (`JobParameters1` + 0x18) is read
  into `Fragment::multisamplectl`. The value 0, or the default of the job's
  samples (F2), is drawn. Any other value is the program's own locations
  and is refused by name, since the host has no `VK_EXT_sample_locations`
  (GH16).
- **ASTC refused by name (GH15)** (`sampling::not_sampled`). An ASTC
  texture is sampled where the host device takes its format, as before.
  Where the device does not, the refusal now names ASTC and GH15.

## Proofs

- `tilebuffer_tests.rs`, seven tests: the stores of an end-of-tile program
  are its offsets and formats, and an offset that is no constant is
  refused. The offsets are the stores' when an attachment is not stored,
  and eight attachments are each where their store says. A store in
  `srgba8` makes RGBA8 and BGRA8 targets sRGB, with the sRGB host format.
  Every refusal of the tilebuffer. The samples of a job, with Mesa's layout
  spilling at four samples where it fits at one. The standard sample
  locations and 0 are drawn and others are refused (GX18). The ASTC
  refusal names GH15.
- `render_tests.rs`: the test of Mesa's end-of-tile program now also
  checks the tile map it gives (offset 0, one sample) and refuses a store
  of a slot that names no target.
- `cargo test -q -p vmlab-hv-devices --lib apple::agx` on helios: 283
  passed, 0 failed.

## Findings

- **F1. The end-of-tile program names each stored target's tile offset.**
  Every store program of the corpus of `tests/bg_eot.rs` is `ldimm r0,
  <offset>` and then `imgwblk r0l, ts<rt>, ...` in the target's renderable
  format. So the offsets of the stored targets need no layout of the
  attachments, which the job does not name (GZ26 F5).
- **F2. The default sample locations.** Both drivers write `0x88` at one
  sample, `0x44cc` at two and `0xeaa26e26` at four into
  `ppp_multisamplectl` when the program sets none. The Vulkan driver leaves
  0 in a control stream with no draw, and keeps the first value that a draw
  commits for the whole control stream.
- **F3. A clear or load of an attachment that is not stored.** The
  background program writes the tile of every attachment with a clear or
  load op. An attachment with a clear op and no store op has no store in
  the end-of-tile program, so its tile offset is not in the map, and the
  background program's write of it is refused by name. The fix is to give
  such writes a host location that has no attachment, so the host discards
  them. Not built here.

## What this part did not do, and the split

The rest of GZ26b, proposed as two cards:

- **GZ26b2. Layers and samples on the host.** A host image of the view's
  layers and the layer output of the vertex program (GH14), a
  multisampled host image with its upload and read-back sample by sample
  through a shader, the background program's load of a multisampled or
  layered target, and the host check of eight colour attachments with the
  local read of GH3 on all of them. F3 here. Proof: harness tests for
  each, and `gs3-vk` rendering to eight attachments and to a layered image,
  read back.
- **GZ26b3. Spilled attachments.** The attachments that do not fit the
  tilebuffer, written as images by the fragment program (GF40, GZ16's
  `imgw`), and the background program's descriptors of them
  (`hk_usc_upload_spilled_rt_descs`). Proof: a harness test and `gs3-vk`
  rendering to eight RGBA32F attachments, read back.

GZ26c (the seam and the baselines) follows both.

## Commands

```sh
# on helios, in the checkout of the branch
cd hv
cargo test -q -p vmlab-hv-devices --lib apple::agx::tilebuffer_tests
cargo test -q -p vmlab-hv-devices --lib apple::agx
```
