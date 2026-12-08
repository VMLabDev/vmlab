---
slug: phase-asahi-gz12
kind: verification
created: 2026-12-08
card: 1763
---

# GZ12 of phase asahi GS1: a `gpu {}` on the Apple M1 machine

The verification report of row GZ12 of `GS1-GPU.md`: the vmlab side of the
M1's GPU. The codes are those of `GS1-GPU.md`. No Apple file is in the repo
or in CI (C2). The host GPU was `renderD129` (RADV), under the lock
`win3d-gpu-AMD1.lock` (C2).

## What this card built

- **The declaration.** `gpu { mode = "agx" }`, a new mode of the lab file's
  `gpu {}` (`config/model.rs`, `extract.rs`, `schema.wcl`). It is the only
  mode of a `board = "j274"` VM, its own or inherited: each other mode is
  refused there, naming `agx` (`config/hypervisor.rs`,
  `board_gpu_refusal`). A Raspberry Pi keeps refusing any `gpu {}`, and
  every VM that is not a `j274` refuses `agx`. `vram` is refused with it
  (`check_gpu`), and so is `virtual_display`, as for every mode but
  passthrough.
- **The host pick (GF18).** `qemu/hostgpu.rs` `render_plan` treats `agx`
  as `vulkan`: the same pick (`host_gpu`, else the default, else the first
  render node with a warning), the render node from sysfs, and the loader
  filter (`VK_LOADER_DRIVERS_SELECT` from the driver, or the host GPU's
  `vulkan_icd`). It plans no PCI-filter layer, because the guest sees no
  host device.
- **The description (GF19).** `describe.rs` `board_machine`: a `j274` with
  `agx` gets `display.gpu = agx` and the picked `render_node` beside
  `apple-boot-fb`. Without a resolved render node the start is refused.
  Without a `gpu {}` nothing changes. An x86 or `virt` VM refuses `agx`.
- **Snapshots (GQ3).** Online snapshots are refused as for every
  accelerated GPU on vmlab-hv (`vmlab_online_snapshot_refusal`).
- **The profile** `asahi`: its description and the profile pages say that
  the VM's `gpu { mode = "agx" }` adds the GPU. A profile carries no `gpu`.
- **The manual** (`reference/lab-file-vm`, both profile pages) and **the
  PRD** (§5.2's list of modes, §22.9's GPU bullet and its e2e bullet).
- **The guest of the proof.** The stage `gz12` of
  `hv/scripts/asahi-linux.sh`: gz11 with `linux-z15.config`, z15's init and
  the aarch64 agent (the fifth argument) beside gz3's userland, and m1n1's
  variable `chosen.vmlab,agent-uart`.
- **The e2e feature** `vm.asahi.gpu` in the `asahi` scenario, with the lab
  `e2e/labs/asahi-gpu`. It declares the host GPU of `VMLAB_E2E_RENDER_NODE`
  in the run's host config, runs `gz11-scene` through `vmlab exec`, takes
  `vmlab vm screenshot`, and compares the picture with the reference PPM by
  GX5's rule as the GZ11 seam does. `just e2e::run` mounts the Mach-O
  (`VMLAB_E2E_ASAHI_GPU_M1N1`) and the reference
  (`VMLAB_E2E_ASAHI_GPU_REFERENCE`). It skips without them.

## The proof of the row

`just e2e::run --only asahi` on helios at commit a5f39b921, with
`VMLAB_E2E_RENDER_NODE=/dev/dri/renderD129`, the Mach-O of `asahi-linux.sh
... gz12` (m1n1 v1.9.9, the Mesa tree of `asahi-mesa.sh`, the agent of
`guest/build-agent.sh linux-aarch64` at the same commit), and the reference
of `asahi-gz11-reference.sh` (sha256 `4f3b13f0...a382`, the same as GZ11's).
Exit 0, `pass: 1, skip: 1 (of 2)`. `vm.asahi` skipped because the z15
Mach-O was not given. The scenario took 129 s.

```
[asahi] $ vmlab status -v
      state=running ready=yes cached=yes hypervisor=vmlab arch=aarch64 cpus=4 memory=8GiB agent=a5f39b921 host_gpu=e2e keepawake=off env=VK_LOADER_DRIVERS_SELECT=*radeon*
[asahi] $ vmlab exec mac -- ls /dev/dri
[asahi] $ vmlab exec mac -- env LD_LIBRARY_PATH=/lib:/usr/lib MESA_SHADER_CACHE_DISABLE=true HOME=/tmp /bin/gz11-scene
gz11-scene: GL_RENDERER Apple M1 (G13G B1)
gz11-scene: frame 5: draws to glFinish 18362 us, glReadPixels 732 us
gz11-scene: done
[asahi] $ vmlab vm screenshot mac /work/asahi-gpu/screen.png
[asahi] GZ12: 48260 pixels compared, 0 off the reference on its edges, 0 elsewhere
```

## Unit tests in `just ci::check`

- `config::validate::tests::agx_is_the_gpu_of_the_m1_and_of_no_other_vm`
- `qemu::hostgpu::tests::an_agx_gpu_renders_on_the_picked_node_without_the_filter_layer`
- `labd::hypervisor::vmlab_hv::describe::tests::an_agx_gpu_on_the_m1_renders_on_the_picked_render_node`
- `config::hypervisor::tests::a_gpu_refuses_online_snapshots_on_vmlab_hv`
  (with `agx`)

## What is left

- The `vm.asahi` and `vm.asahi.gpu` Mach-Os are built by hand. The e2e
  suite skips both without them, as for Z15.
