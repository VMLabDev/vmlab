---
slug: phase-asahi-gz1
kind: verification
created: 2026-12-07
card: 1689
---

# GZ1 of phase asahi GS1: the host Vulkan facts, a measured spike

The report of row GZ1 of `GS1-GPU.md`. It answers GU1, GU2, GU4 and the
*from memory* marks of GH2 to GH5 with a test program of ours,
`measure/gz1/gz1probe.c`, run on helios on 2026-12-07 on the host GPU and on
the software Vulkan of CI. The codes are those of `GS1-GPU.md` and
`DESIGN.md`. Codes `F1` to `F4` are new and belong to this report. Every
number is *measured* unless it says otherwise. The raw output is in
`measure/gz1/logs/`. No feature code, no Apple file (C1).

## The answers

- **GU1. The import of guest RAM: a udmabuf of the RAM's memfd, imported as
  a dma-buf.** It works on both drivers, at 256 MiB, 2 GiB and 8 GiB. The
  udmabuf takes at most 3.1 ms to create for 8 GiB, and the import takes
  under 1 ms. A compute shader reads what the host wrote through its own
  mapping of the memfd, and the host reads what the shader wrote. This holds
  twice, with a new pattern between, with no copy and no new import. The
  other two ways fail on the host GPU:
  - `VK_EXT_external_memory_host` on the shared mapping of the memfd fails on
    RADV with `VK_ERROR_INVALID_EXTERNAL_HANDLE` at every size, although
    `vkGetMemoryHostPointerPropertiesEXT` accepts the pointer. The control,
    anonymous private memory of 256 MiB, imports. So the backing that the
    apple machine has (`memory.rs` `create_memfd`, a shared mapping with
    `MADV_HUGEPAGE`, `apple.rs` `assemble`) is what RADV refuses. Lavapipe
    imports the host pointer.
  - The memfd as an opaque fd fails on both drivers with the same error.
    An opaque fd is only an fd that a driver exported.
  The udmabuf needs `F_SEAL_SHRINK` on the memfd. vmlab-hv already creates
  it with `MFD_ALLOW_SEALING`. A udmabuf pins the pages of the RAM. Helios
  has `/dev/udmabuf` (`root:kvm`, mode 660, `size_limit_mb` 2147483647), and
  the account `vmlab` is in `kvm`. So GD4 holds, with no fallback to copies.
  GR1 did not happen on this host.
- **GD4 needs device addresses, not descriptors.** Lavapipe's
  `maxStorageBufferRange` is 128 MiB, and RADV's `maxBufferSize` is 4 GiB
  less 4 bytes. With `bufferDeviceAddress`, a buffer of up to 4 GiB is bound
  to the imported memory, and a shader reaches any byte as base plus
  offset. Above 4 GiB, a second buffer bound at the top of the memory reaches
  the last bytes of 8 GiB. This passed on both drivers. So the address table
  of GD4 maps a GPU page to a device address in one of at most
  `ceil(RAM / 4 GiB)` windows. RADV imported 8 GiB in one allocation,
  although its `maxMemoryAllocationSize` is 4 GiB less 4 bytes. Lavapipe also
  imported 8 GiB, with a limit of 2 GiB.
- **GU2. Learning of guest writes: a write log on the watch words that the
  emulator has already.** Every store of the aarch64 emulator reads the
  watch word of its 4 KiB page after it writes. It tells the memory when the
  word is odd (`vmlab-hv-vmm` `vcpu/guest_bus.rs`, card S3, and
  `vmlab-hv-tcg-jit` `emit.rs`). Today an odd word means that a CPU holds
  translated code of the page. A page of a texture that the model converted
  can be armed in the same way. The first store into it then marks the page
  and disarms it. Later stores cost nothing new. On a 64 MiB texture set
  (16,384 pages of 4 KiB), `gz1probe pages` measured:

  | Way | Cost |
  |---|---|
  | Hash of every page at each use (16 KiB or 4 KiB pages) | 1.9 to 2.0 ms per use (34 to 36 GB/s, two runs) |
  | Compare with a shadow copy at each use | 3.0 to 3.4 ms per use, plus 64 MiB kept |
  | Write log: arm the 16,384 words | 0.064 ms per arm |
  | Write log: the first store into an armed page | 30 to 50 ns per page (two runs), once per arm |
  | Write log: a store into a page that is not armed | nothing new: the load and the test are in every store now |

  The write log costs at most 0.9 ms when the guest rewrites the whole set,
  and nothing when it writes none of it. The hash costs about 2 ms at each use,
  whatever the guest wrote. The write-log rows are a C loop shaped like the
  emulator's store path. They were not measured in the JIT itself. The
  membarrier that publishes an armed word to the other CPU threads was
  measured with no other thread (0.1 µs), so its cost under running vCPUs is
  not measured. Two facts stand for GZ10, which designs the log. An odd word
  means "code" today, so a GPU watch needs a bit or a word of its own. The
  log sees the stores of the CPUs, and the GPU model's own write-back (GD6)
  goes around it, which is what the model wants.
- **GU4. The pinned Fedora image has a matching driver pair.** The package
  `fedora-44-minimal-202612011600.zip` of `hv/scripts/asahi-fedora.sh`
  (U7), read from the copy in the hv-gate cache of helios, contains:
  - `kernel-16k` 7.3.4-401.asahi.fc44, with `CONFIG_DRM_ASAHI=m`,
    `CONFIG_RUST=y` and `CONFIG_ARM64_16K_PAGES=y`, and the module
    `kernel/drivers/gpu/drm/asahi/asahi.ko.xz`.
  - `mesa-dri-drivers` 26.2.7-1.fc44, with `asahi_dri.so`, and `libdrm`
    2.4.134. Mesa's GL and GLES are there. Mesa's Vulkan driver is not: the
    Minimal flavour installs no `mesa-vulkan-drivers` and has no
    `/usr/share/vulkan/icd.d`. GQ1's GL proof needs none.
  - The UAPI matches. `include/drm-uapi/asahi_drm.h` of Mesa 26.2.7, the same
    file of Mesa 26.3.1 (GW2) and `include/uapi/drm/asahi_drm.h` of the
    kernel tag `asahi-7.3.4-2` (GW1) are the same file (1,194 lines, md5
    `e6e3b792463b4e5842dcd23ca0baf952`).
  - Not checked: whether the Fedora kernel's private firmware structures are
    those of the tag. The package names the same base, 7.3.4, but its source
    was not read. GZ2 reads the Fedora kernel's `drivers/gpu/drm/asahi`
    before it uses this image.
  So GZ11's manual step can use the pinned image as it is. The P7 initramfs
  of GZ3 to GZ11 has no Mesa. Its Mesa for the guest is still to be built
  from the pin of GW2.

### GH1 to GH6, by driver

RADV is Mesa 26.2.6 on `renderD129`, the AMD Raphael iGPU of helios. Lavapipe
is Mesa 25.2.8 of Ubuntu 24.04, the CI's software Vulkan (F2).

| Row | Needs | RADV | Lavapipe |
|---|---|---|---|
| GH1 | Vulkan 1.3, `dynamicRendering` | yes, 1.4.354 | yes, 1.4.318 |
| GH2 | guest RAM as buffer memory | udmabuf as dma-buf: yes. Host pointer on the memfd: no | udmabuf as dma-buf: yes. Host pointer: yes |
| GH3 | `VK_KHR_dynamic_rendering_local_read` | yes, feature on | yes, feature on |
| GH4 | `VK_KHR_fragment_shader_barycentric` | yes, feature on | **no** |
| GH5 | `VK_EXT_shader_stencil_export` | yes | yes |
| GH5 | `shaderInt16`, `shaderFloat16`, `storageBuffer16BitAccess` | yes | yes |
| GH5 | `shaderInt64`, `sampleRateShading` | yes | yes |
| GH6 | BC formats, ETC2 formats | BC yes, ETC2 no | BC yes, ETC2 no |
| GD4 | `bufferDeviceAddress` | yes | yes |

The memory facts are in the GU1 and GD4 answers above. Beyond the design:
both drivers have `VK_EXT_fragment_shader_interlock`. Lavapipe also has
`VK_EXT_rasterization_order_attachment_access`. RADV has
`VK_EXT_map_memory_placed` and lavapipe does not.

**GH4 does not hold on the software Vulkan.** On lavapipe, `ldcf` on a
varying that is not flat has no direct translation. Interpolation at an
offset is the same case. The gate of GQ2 runs on lavapipe, so GZ9 decides
between two options:

- O1, the recommendation: a geometry stage. It gives the fragment shader the
  three vertices' values as flat inputs and the barycentrics as a varying
  without perspective.
- O2: test such shaders on the host GPU only, by hand.

The flat use of `ldcf`, which Mesa emits most, needs no extension.

## Findings beside the questions

- **F1. Helios has no `renderD130`.** It has `renderD128`, the NVIDIA RTX
  5090 at `0000:01:00.0`, which C2 forbids, and `renderD129`, the AMD
  Raphael iGPU at `0000:72:00.0` on RADV. So "RADV on `renderD129` or
  `renderD130`" in GS1-GPU.md means this iGPU only. A test on a discrete
  host GPU under C2 is not possible on helios.
- **F2. Helios has no software Vulkan.** No lavapipe ICD is installed. Its
  ICDs are `nvidia_icd.json` and `radeon_icd.json`, and Arch's
  `vulkan-swrast` is absent. CI's software Vulkan is Ubuntu 24.04's
  `mesa-vulkan-drivers`, which `ci::hv-test-native-deps-install` installs on
  GitHub's runner (`build/hv-pins.toml`, group `test`). GZ1 ran it in a
  throwaway `ubuntu:24.04` container on helios. GQ2 puts the seam tests of
  GS1 on a software Vulkan in `ci::hv-gate`, which runs on helios. For that,
  someone has to install `vulkan-swrast` on helios, which needs root and is
  the operator's step, or the gate has to run those tests in a container.
  GZ5 is the first card that needs this.
- **F3. The GitHub runner may have no `/dev/udmabuf`.** That device was not
  checked there. Lavapipe imports the host pointer of the same memfd
  (above). So GZ5 can take udmabuf where the device opens and the host
  pointer where it does not, and both paths were measured on lavapipe.
- **F4. The probe stayed inside C2, with one exception at the start.** RADV
  ran with `VK_DRIVER_FILES` set to RADV's ICD alone, under
  `flock win3d-gpu-AMD1.lock` with `timeout 1800`. Each run held the lock
  for under one minute. There was no sudo, no bind and no unload. Every
  Vulkan call returned success, with no lost device. The kernel log is not
  readable by the accounts that the card has (no `adm` or `systemd-journal`
  group), so it was not checked for GPU errors. The exception: before the
  probe, one `vulkaninfo --summary` as the ssh account listed the properties
  of every ICD's devices, the NVIDIA GPU among them. It created no device
  and submitted no work.

## Versions

- Helios: kernel `7.3.1-1-cachyos`, `mesa` 26.2.6-1 and `vulkan-radeon`
  26.2.6-1 (driver info `Mesa 26.2.6-arch3.1`, conformance 1.4.5.3),
  `vulkan-icd-loader` 1.4.363.0, glslang 16.6.0, AMD Ryzen 9 9950X.
- The software Vulkan: `mesa-vulkan-drivers` 25.2.8-0ubuntu0.24.04.5 (LLVM
  20.1.2, 256 bits, conformance 1.3.1.1), `libvulkan1` 1.3.275.0, in
  `ubuntu:24.04`.
- Fedora (GU4): the versions in the GU4 answer, from the image's RPM
  database.
- Sources read for GU2: `vmlab-hv-vmm/src/vcpu/guest_bus.rs`,
  `vmlab-hv-tcg-jit/src/tlb.rs` and `emit.rs`, and
  `vmlab-hv-vmm/src/memory.rs` and `apple.rs`, at `e383f8e1`.

## Commands

```sh
# On helios as vmlab, the work folder under b1689 (C2). The probe and its
# shaders are measure/gz1/ of this directory.
bash measure/gz1/run.sh /home/vmlab/src/stc/b1689/run2 measure/gz1
#   builds gz1probe (gcc, glslangValidator), then:
#   ./gz1probe pages                                          > pages.log
#   VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
#     flock -w 3600 win3d-gpu-AMD1.lock timeout 1800 \
#     ./gz1probe facts drm:129 .                              > radv.log
#   docker run --rm --device /dev/udmabuf ubuntu:24.04 ... \
#     gz1probe facts llvmpipe                                 > lavapipe.log
# GZ1_SIZES_MIB=256,2048,8192 is the default list of RAM sizes.

# GU4: the package from the hv-gate cache, read-only.
pkg=/var/build/cache/vmlab/stc/.ci-cache/asahi-g1/fedora/package
LIBGUESTFS_BACKEND=direct guestfish --ro -a $pkg/boot.img \
  run : mount /dev/sda / : download /config-7.3.4-401.asahi.fc44.aarch64+16k config
grep -E 'DRM_ASAHI|^CONFIG_RUST=|ARM64_16K' config
LIBGUESTFS_BACKEND=direct guestfish --ro -a $pkg/root.img <<'G'
run
mount-options subvol=root /dev/sda /
find /usr/lib/modules/7.3.4-401.asahi.fc44.aarch64+16k/kernel/drivers/gpu/drm/asahi
glob ls /usr/lib64/dri
download /usr/lib/sysimage/rpm/rpmdb.sqlite db/rpmdb.sqlite
download /usr/lib/sysimage/rpm/rpmdb.sqlite-wal db/rpmdb.sqlite-wal
G
rpm --dbpath $PWD/db -qa --qf '%{NAME} %{VERSION}-%{RELEASE}\n' | grep -E '^(kernel|mesa|libdrm)'

# GU4: the UAPI, each into an empty directory.
curl -sfLO https://gitlab.freedesktop.org/mesa/mesa/-/raw/mesa-26.2.7/include/drm-uapi/asahi_drm.h
curl -sfLO https://gitlab.freedesktop.org/mesa/mesa/-/raw/mesa-26.3.1/include/drm-uapi/asahi_drm.h
curl -sfLO https://raw.githubusercontent.com/AsahiLinux/linux/asahi-7.3.4-2/include/uapi/drm/asahi_drm.h
md5sum asahi_drm.h   # e6e3b792463b4e5842dcd23ca0baf952 for each
```
