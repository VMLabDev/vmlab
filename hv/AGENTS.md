# AGENTS.md

`vmlab-hv` is an MIT-licensed Rust hypervisor that vmlab
in this repository runs one process per machine, in place of QEMU.

## Before you change anything

For repository layout, workspace dependencies, builds and gates, read
`docs/adr/0022-import-the-hypervisor-into-the-vmlab-workspace.md` from the
repository root. It supersedes the older plans' separate-repository layout
and git dependency decisions.

Read the specification at
`hv/docs/plans/vmlab-hypervisor/SPEC.md` (from the repository root). It is
the contract. A `Dn` reference points at a decision row in `MAP.md`, in the same
directory. Its reasoning is in `notes/`, which you open only when the outcome
alone is not enough. When the spec and your task brief disagree, follow the spec
and say so in your report.

## Crates

- `vmlab-hv`: the binary. Parses `--machine`, `--control`, `--paused` and wires the VMM.
- `vmlab-hv-proto`: the machine description and the control protocol. vmlab depends on it.
- `vmlab-disk`: the `DiskImage` seam, the raw and qcow2 implementations, and the image operations in `ops`. vmlab depends on it.
- `vmlab-hv-audio`: the sound servers of the host behind the trait `HostAudio`, and `Line`, the buffer for sound that comes over a network. The device models and the viewer use it.
- `vmlab-hv-devices`: device models written against the traits in its `lib.rs` (`BusDevice`, `PciDevice`, `VirtioDevice`, `IrqLine`, `MsiSink`, `Snapshot`). They know nothing about KVM.
- `vmlab-hv-vmm`: KVM, guest memory, vCPUs, the buses, the machine model, the control server, and snapshot orchestration.

Shared traits and types are the interface between parallel work. If one needs
to change, make the smallest change that works, and name it in your report.

## Sources and licence

Implement from specifications first: the VIRTIO 1.2 spec, Intel and AMD
manuals, the ACPI spec, the qcow2 spec, the Linux boot protocol, and the
rust-vmm crate docs. Running QEMU or `qemu-img` to observe behaviour is the
usual way to pin what QEMU presents.

Reading QEMU's C source as a reference is allowed, for example to settle how a
device behaves. Writing the Rust is still your own work: never copy QEMU code
or translate it line by line. QEMU is GPLv2 and this project is MIT, so copied
or mechanically translated code would change the project's licence.

Code lifted from crosvm keeps its BSD-3 header and gets a line in
the repository-root `THIRD_PARTY_NOTICES`. Apache-2.0 crates are used as
dependencies, with one exception: the aarch64 decoder is generated from the
LLVM AArch64 TableGen tables (Apache-2.0 WITH LLVM-exception). The generated
files and the helpers ported by hand from LLVM carry the LLVM notice and have
an entry in `THIRD_PARTY_NOTICES`.

For phase macos-m1 the sources and the rules for Apple files are in
`hv/docs/plans/phase-macos-m1/DESIGN.md`: no patch for an Apple binary,
no Apple file in the repo or in CI.

The aarch64 CPU core (`vmlab-hv-tcg-aarch64`) has a stricter rule than the
device rule above. X1: do not read, copy or translate QEMU source under
`target/arm`, `fpu`, `tcg` and `accel/tcg`. X2: do not use sail-arm, Arm's
machine-readable specification (ASL, XML) or the pseudocode of the Arm
Architecture Reference Manual. X3: do not use Unicorn. QEMU is the oracle as a
running program only. What an author may read (S1 to S8) is in
`hv/docs/plans/phase-3d-aarch64/DESIGN.md`, section "Sources". Each semantics
file names in its header the sources that its author read.

The riscv64 CPU core (`vmlab-hv-tcg-rv64`) has the same kind of rule (phase 3b,
`hv/docs/plans/phase-3b-riscv64/DESIGN.md`, section "Sources and licences").
X1: do not read, copy or translate QEMU source under `target/riscv`, `fpu`,
`tcg` and `accel/tcg`. X2: do not use Unicorn or any other emulator under the
GPL. QEMU is a black-box oracle of the CPU only, as a running program. The
sail-riscv model (L1) and the RISC-V manuals (L2, L3) may be read, and each
semantics file names in its header the sources that its author read.

## Finishing a task

A task is done when all three hold:

1. From the repository root, `just ci::check` passes the light merge bar. The lead runs the guest-booting `just ci::hv-gate` before full release e2e or by hand (see `docs/agents/hv-gate.md`). Individual agents do not run it.
2. Every `unimplemented!()` or `todo!()` inside your task's scope has been replaced by working code with tests.
3. The behaviour your task owns is proven by a test at the seam the spec names for it: S1 (the `vmlab-hv` control socket) or S2 (`vmlab-disk` against `qemu-img`). Device unit tests sit below those seams and do not replace them.

Commit on your own branch with conventional-commit messages (`feat(disk): ...`).
Add no co-author trailers. End with a report that lists what works, what you
verified and how, any shared interface you changed, and anything left
unfinished, with the reason.
