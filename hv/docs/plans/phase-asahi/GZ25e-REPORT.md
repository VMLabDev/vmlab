---
slug: phase-asahi-gz25e
kind: verification
created: 2026-12-10
card: 1923
---

# GZ25e of phase asahi GS3: the depth bias word on the GL and the Vulkan driver

N1 and N2 of the review of #1911 (GZ25d), which are F3 and F2 of
`GZ25d-REPORT.md`. Codes `F1` to `F4` are new and belong to this report.
Mesa at `mesa-26.3.1` (commit `fec8830e`) and the fork kernel
`linux-asahi-7.3.4-2` of the stage gz22, read for facts only (D3). No Apple
file is in the repo or in CI (C2). Measured on helios on 2026-12-10 in the
work folder `/home/vmlab/src/stc/b1923`, at `7405916eb`, on `renderD129`
(RADV) under C2's lock. The trimmed output is in `measure/gz25e/logs/`.

## The result in short

- **One hardware word, one model.** The depth bias formula is chosen by
  bit 18 of the fragment job's `isp_ctl`, which the kernel copies from
  the render command's `DRM_ASAHI_RENDER_DBIAS_IS_INT`. Under the bit the
  entry's constant is an offset in depth of 0 to 1. Both drivers write
  into that same word. They differ only in the value they write, so the
  model needs no driver-specific path.
- **N1 is modelled.** The model reads the bit and no longer infers it from
  the depth format, so `FORCE_UNORM` on a float depth buffer is covered.
- **The GL test passes.** `gz25e-bias` draws with `glPolygonOffset` into a
  `GL_DEPTH_COMPONENT16` texture and reads back every stored depth. It
  matches the host reference for all five units.
- **Baseline: 432 cases, 432 pass**, as at GZ25d, with no refusal.

## Findings

- **F1. The bit is in `isp_ctl`.** The fork kernel (`queue/render.rs`)
  builds `isp_ctl` as `0xc000` ORed with the command's
  `DRM_ASAHI_RENDER_DBIAS_IS_INT` (`1 << 18`), with the comment "chosen to
  match hardware bit". It writes the result to `JobParameters1.aux_fb_info.isp_ctl`,
  offset 0x30, between `isp_dbias_base` and the framebuffer width. The
  model reads it there (`queue.rs`, `layout::fragment::ISP_CTL`,
  `ZsWords::isp_ctl`). `draw::depth_bias` takes the integer formula where
  the bit is set (`zs::DBIAS_IS_INT`).
- **F2. Under the bit the constant is a depth offset.** This is Mesa's
  Vulkan driver (`hk_depth_bias_factor`): it writes the application's
  constant over 2^16 for an exact `D16_UNORM` bias and over 2^24 for an
  exact `FORCE_UNORM` one. Those are the constant times the least
  representable value of a 16-bit and of a 24-bit unorm depth, so the
  hardware adds the entry itself. A non-exact bias is twice that, within
  Vulkan's bound. The driver advertises `depthBiasExact` and
  `leastRepresentableValueForceUnormRepresentation`, so the CTS holds the
  driver to this meaning. Without the bit the entry is a factor of the
  format's least representable value. The Vulkan driver writes the
  constant unchanged in that case. The host takes the bias under the bit
  with `VK_EXT_depth_bias_control`'s float representation (r = 1), and
  every other bias as `vkCmdSetDepthBias` does (GZ25d).
- **F3. The GL driver writes GL's units times two into the same word.**
  `agx_upload_depth_bias` writes `offset_units * 2` for every depth
  format, and `agx_pipe.c` sets the bit for a `Z16_UNORM` depth buffer.
  On a 16-bit buffer one unit of `glPolygonOffset` is therefore an offset
  of 2 in depth, about 131,070 steps. This is not the "2 depth units"
  that F2 of GZ25d named. On a float buffer the bit is clear and a unit is
  two least representable values, inside GL's bound. The model gives the
  hardware's result for the word the guest wrote, so the GL guest sees
  what the GL driver would give on an M1. The GL driver's 16-bit bias is
  much larger than GL asks for. That is the driver's choice and not the
  model's. GL's `polygon_offset` tests check a minimum displacement and
  clamping, so an offset that is too large passes them. No M1 was used
  to confirm this: the meaning comes from the two drivers and the kernel
  (F2).
- **F4. `FORCE_UNORM` on a float depth buffer (N1)** sets the bit with a
  float depth format (`hk_cmd_draw.c`, `dbias_is_int`). A render command
  holds one value of the bit. When the representation changes within a
  render pass, the Vulkan driver splits the control stream, so every draw
  of a job shares the job's bit. The model reads the bit per job, and the
  whole case is covered.

## What this card changed

In `vmlab-hv-devices/src/apple/agx`:

- `queue.rs`: `layout::fragment::ISP_CTL` (0x30 in `JobParameters1`) and
  `ZsWords::isp_ctl`, read with the other depth and stencil words.
- `zs.rs`: `DBIAS_IS_INT`, the bit (1 << 18). `vulkan.rs` names the bit
  in its refusal of an integer bias on a host without the float
  representation.
- `draw.rs`, `depth_bias`: the integer formula follows the bit and no
  longer the depth format.

The tests:

- `render_tests.rs`: the GZ25d test now sets the bit. Two new cases share
  its body (`biased_depth_case`):
  `a_forced_unorm_depth_bias_on_a_float_depth_buffer_moves_the_depth_by_its_constant`
  (the bit on a 32-bit float buffer: each depth plus 0.125 within 2^-20)
  and `a_depth_bias_without_the_integer_bit_is_a_factor_on_a_16_bit_depth_buffer`
  (a 16-bit buffer without the bit: an entry of 0.125 moves no depth by a
  step).
- `hv/scripts/asahi-mesa/gz25e-bias.c`, built by `asahi-mesa.sh` into the
  gz22 tree: GLES 3.0. A flat quad at window depth 0.5 is drawn into a
  16-bit depth texture under `glPolygonOffset(0, units)` for the units 0,
  1/1024, -1/1024, 1/256 and 1. A second pass reads every texel back as a
  16-bit integer through an `R32UI` target.
- `s1_apple.rs`,
  `a_gles3_depth_bias_on_a_16_bit_depth_buffer_is_the_hardware_formula`:
  boots the gz22 kernel, runs `gz25e-bias` with `nocompress`, and checks
  each case's least and greatest depth against the host reference
  `clamp(0.5 + 2 * units, 0, 1) * 65535` within one step.

## Proofs

- **GL test** (`logs/gl-bias.log`): 1 passed. Depths 32768, 32895, 32640,
  33279 and 65535 at every pixel, for units 0, 1/1024, -1/1024, 1/256 and
  1.
- **lavapipe** (`logs/lavapipe-render-tests.log`, the container half of
  `measure/gz6/run.sh`, `apple::agx::render_tests`): 58 passed and 2
  failed. All three bias cases passed. The 2 failures are the known reads
  of a corpus file that the container does not have
  (`cdm_tests.rs:1295`), as at GZ25d.
- **Vulkan seam and GL seam of GZ25b** (`logs/seams-and-baseline.log`):
  both passed, with the counts of GZ25d.
- **Baseline**: all 432 cases of `dEQP-VK.query_pool.occlusion_query.*`
  pass in one machine in 274 s. No `@H` line is other than `INFO`.

## Commands

```sh
# the agx render tests on lavapipe, from the branch's checkout as vmlab
# (the container half of measure/gz6/run.sh, filter apple::agx::render_tests)
# the GL test, the seams and the baseline, in b1923 (Mesa, deqp, m1n1 and the
# kernel tree copied from b1912; Mesa's build is incremental)
GZ25B_DIR=/home/vmlab/src/stc/b1923 hv/docs/plans/phase-asahi/measure/gz25b/seam.sh \
    a_gles3_depth_bias_on_a_16_bit_depth_buffer_is_the_hardware_formula
GZ25B_DIR=/home/vmlab/src/stc/b1923 hv/docs/plans/phase-asahi/measure/gz25b/seam.sh
```
