# Hypervisor gate

Run `just ci::hv-gate` only for a full release or by hand. For a full
release, the lead runs `just ci::check`, then `just ci::hv-gate`, then the
whole vmlab-hv e2e suite on the exact pushed release commit. A nonzero
gate exit blocks the full suite and publication.

A pre-release requires only `just ci::check` and the
[small vmlab-hv e2e set](release-gate.md) on the exact pushed commit.

In the vmlab-owned full copy of the pushed release commit on helios, run:

```sh
set -eu
. ~/.cargo/env
export PATH="$HOME/.local/bin:$PATH"
export VMLAB_SKIP_UPDATES=1
export VMLAB_TARGET_ROOT=/var/build/cache/vmlab/lead
cd "$VMLAB_TARGET_ROOT/src"
/var/build/cache/vmlab/bin/heavy just ci::hv-gate
```

Use `terrarium run vmlab-helios-vmlab --name release-hv-gate -- sh -c '<script above>'`
to retain the log. Record the release branch, exact commit, command, exit
code, passed/failed/ignored counts and run ID on the release card. Near the
end of the log, `Test binary counts` gives those counts per package and
binary. Doctest counts appear in the preceding `test result:` lines.
The failure summary lists each failed test with its binary and captured
panic text. The raw libtest stream is in `test-results/hv-gate.json` under
`VMLAB_TARGET_ROOT` (or `target` when unset). For a full release, start
e2e only after the gate passes. The wrapper waits for a shared heavy-run slot and
applies the target resource limits. Obey target GPU and
VFIO reservations. In particular, no GPU use before 14:15 UTC on 2026-11-10.

`hv-nightly.yml` runs the same gate on `next` at 02:30 UTC on GitHub-hosted
Ubuntu. We chose a scheduled workflow rather than a Terrarium schedule so
it outlives card agents, retains logs and does not contend for shared helios
hardware. It has no push/PR/manual trigger and explicitly checks out `next`,
never a card branch. GitHub activates schedules after this workflow reaches
the default branch. A missing KVM device fails the run, not a green skip.

The gate sets `VMLAB_REQUIRE_KVM=1`. Packages with KVM tests probe read/write
access during their Cargo build. Without KVM, ordinary tests are reported
as ignored with a reason by libtest. Required mode fails the build instead.
Cargo tracks `VMLAB_REQUIRE_KVM` and the read/write probe result that `just`
exports as `VMLAB_KVM_ACCESS`. Direct Cargo runs can reuse a cached probe.
Switching between `just` and Cargo can trigger one rebuild when the variable
changes. Build and run on the same host. Do not copy prebuilt test binaries
between hosts.

The gate prepares the x86_64 and aarch64 kernels and initramfs with
`just guest-build 'x86_64 aarch64'` (the aarch64 pair boots the S1 tests on
the emulated aarch64 machine, `s1_aarch64.rs`) and builds the pinned Alpine S1 rootfs with
`sqfstar`. It caches these files by their build inputs under `.ci-cache/hv-guest`
(under `VMLAB_TARGET_ROOT` when set). The build needs `cpio`, `sqfstar`, and
the `x86_64-unknown-linux-musl` and `aarch64-unknown-linux-musl` Rust targets
on a cache miss. Missing guest
fixtures fail the gate. Successful S1 tests log guest output, including
`boot-to-agent-ready` and the guest's `uname`. Other host-asset and GPU
prerequisites still apply, so inspect the log for their skips.

The gate also runs RO4 of phase raspi (`s1_raspi_acceptance.rs`, card RC9):
it fetches the three pinned Raspberry Pi images with
`hv/scripts/raspi-images.sh` into `.ci-cache/raspi-images` (about 3.2 GiB to
download once, kept unpacked and sparse), builds the `linux-aarch64` agent
with `guest/build-agent.sh` and a release `vmlab-hv`, and boots each image on
the Pi 4B, the Pi 400 and the CM4 to agent ready. It needs `curl`, `xz`,
mtools, the `aarch64-unknown-linux-musl` Rust target and, to read the
framebuffer, `tesseract`.

With the same image and agent it runs RO4 and RO7 of group B1
(`s1_raspi_b1_acceptance.rs`, card RC13): Raspberry Pi OS Lite on the Pi 3B,
the 3B+, the 3A+, the CM3, the CM3+ and the Zero 2 W to agent ready.

The real PipeWire and PulseAudio smoke tests inspect sinks with `pw-dump`
and `pactl --format=json list sinks`, respectively. They print `SKIP` directly
to the gate log when the session or inspection tool is unavailable, there
are no sinks, or only the headless `auto_null` Dummy Output is present.
These runtime skips are counted as passed by libtest, not ignored. Set
`VMLAB_REQUIRE_AUDIO=1` to fail on any of those missing prerequisites.
Sessions with other sinks still run the PCM assertions. The tests do not
create or change sinks in the user's audio session.

The gate runs the boots of stage G1 of phase asahi (`s1_apple.rs`, cards Z1
to Z5): `hv/scripts/asahi-g1.sh` builds m1n1 v1.9.9, Linux 6.18.36 with 4K
and with 16K pages, each with a busybox initramfs, and U-Boot 2025.10 from
their pinned sources into `.ci-cache/asahi-g1`, and the tests boot them on
the Apple M1 machine: m1n1 to its proxy (P4), Linux to its shell at EL1 at
1, 2 and 8 vCPUs, and under `apple-m1` at EL2 with 16K pages, with a
snapshot under load and a watchdog reboot, and U-Boot to its prompt. Card
Z8 adds a third 16K Linux with the ASC mailbox driver, the RTKit library
and the test driver of the test coprocessor, whose RTKit boot, shutdown
and restart the test reads from the kernel log. A
cache miss needs `clang`, `ld.lld`, the LLVM binutils, `dtc` and `fdtput`,
`cpio`, `bc` or busybox's, the U-Boot host tool headers (OpenSSL, GnuTLS,
libuuid), `uv` for the P4 client, and a Rust toolchain with `rust-src` for
m1n1 (`M1N1_RUSTUP_TOOLCHAIN`, by default the toolchain active outside the
repository). U-Boot is built with Arm's GNU toolchain that
`scripts/guest-toolchains.sh` pins, which the script fetches by its sha256
into the same cache.

After the other tests the gate runs the stage `ci::hv-gate-gz11` (card GZ11b
of phase asahi): the seam of GZ11, the known picture of Mesa's `asahi` in the
guest against the reference, and after it the seam of GZ20 (the proof of GS2:
`gz20-scene`, a compute shader, transform feedback and tessellation, against
its reference), with the machine's `agx` GPU on
`render_device = "software"`. By MD15 no software Vulkan is installed on the
host, so the test binary and the release `vmlab-hv` run in a throwaway
`archlinux:latest` container with Arch's lavapipe as the only Vulkan driver
and `/dev/udmabuf` when the host has it (`hv/scripts/asahi-gz11-lavapipe.sh`).
`asahi-g1.sh` builds its inputs: the Mesa userland of `asahi-gs3.sh` in
`.ci-cache/asahi-gs3` (Mesa and the `deqp-vk` image of GZ22, built once per
key), the fork kernel of the stage gz11, and the two reference pictures on zink
over lavapipe in an Ubuntu container, which are rendered at each run. The
seams' log is `test-results/gz11/seam.log`. With GZ20 a cold run of the stage
took 1293 s with a new `asahi-gs3` key, the two tests 19 s
(`hv/docs/plans/phase-asahi/measure/gz20`). The stage adds about 19 minutes to a gate
with a cold cache (measured on helios, with the builds of `vmlab-hv` and the
test binary), about 30 minutes when a change of `asahi-gs3.sh` makes a new
key and the `deqp-vk` image is built again (1755 s at b786b2fb3), and about
95 seconds to a warm one, of which the test is 8 seconds (`hv/docs/plans/phase-asahi/measure/gz11b`). It runs alone with
`just ci::hv-gate-gz11`, which builds the `--gz11` inputs of `asahi-g1.sh`
only, or `just ci::hv-gate-gz11 <inputs>` on a directory that `asahi-g1.sh`
printed. It needs docker and the network for the containers' packages.

The gate then runs `just ci::agx-render` (#2931). It builds the
`vmlab-hv-devices` unit test binary on the host and runs the entire
`apple::agx::render_tests` module in a fresh Arch container with only
lavapipe, without a guest, KVM or host render node. The container sets
`VMLAB_HV_TEST_REQUIRE_VULKAN=1` so a missing device fails the run.
The recipe lists unsupported subcases by test name and reason. On helios
with a warm build cache and `vulkan-swrast` 26.3.2, it took 21.3 seconds
including setup (11.4 seconds in libtest). All 118 tests passed, with
four skipping the 2× multisampling subcase. No whole tests were excluded.
This stage runs outside `ci::check`.

Test VM permits count only this user's vmlab test VMs through shared slot
locks in `/tmp/vmlab-hv-vm-slots-<uid>`, across checkouts and test processes.
The default hard cap is two, configurable with a positive
`VMLAB_HV_TEST_VM_LIMIT`. Unrelated QEMU and vmlab-hv processes do not consume
slots. Before boot, Linux `MemAvailable` must cover the VM's 24 GiB cap plus
a 32 GiB host floor. Other host workloads therefore affect the memory check,
but not the VM count. No VM-limit override is needed for the docker labs.
The memory check is a point-in-time check, not a reservation against other
host workloads.

While blocked, the permit prints either the occupied own-slot limit or
the available memory, required memory, VM cap and host floor. It waits up to
`VMLAB_HV_TEST_PROCESS_TIMEOUT_SECS` (default 600 seconds) for each check,
and a timeout error includes the reason.
