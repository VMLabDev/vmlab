# The tools of the capture spike (AC2)

These are the tools of P0 proof 3 of `../DESIGN.md`. Their numbers are in
`../P0-REPORT.md`. Nothing here is built or run by the merge bar.

| File | What it is |
|---|---|
| `layout.rs` | The offsets of the version-2 region (L2, L3) and of the spike's measure page. Shared by the two programs. |
| `capture/` | The Windows program. `capture mover` draws a borderless window with moving content and a QPC stamp in each frame. `capture capture` captures one window with Windows.Graphics.Capture into slot 0 (H2, H3, L4). `capture probe` lists the IVSHMEM interfaces, maps each one, and tries a second map of the same one (F5). |
| `reader/` | The host program. It maps the region of a running vmlab-hv through `/proc/<pid>/fd`, keeps the host clock in the measure page, and reads slot 0 as the AC1 reader will: the checks of L5, the copy of the front buffer into a memfd of its own (W6), the sequence check and three tries (L4). |
| `hv-launch.py` | The host config's `vmlab_hv` for the spike. It gives the machine the shared-memory device with a 256 MiB region. |
| `fetch-ivshmem.sh` | Downloads the Red Hat IVSHMEM driver that `guest/vdisplay-windows/dependencies.json` pins and checks its sha256. |
| `install-ivshmem.ps1` | Installs that driver alone in the guest, with the Red Hat signer check and without the Test Mode check (H8). |
| `lab-2d/`, `lab-win3d/` | The two guests: Windows 11 with no `gpu {}` (WARP), and Windows 11 with the win3d driver on a host GPU. Both with Secure Boot off (D9). |
| `prepare.sh` | Readies a running VM: the program, the driver, and a logged-on standard user `spike` on the console. |
| `run.sh` | One measurement: the mover and the capture run in the console session as `spike`, the reader runs on the host. |
| `start-in-console.ps1` | Starts a command file in the console session as the logged-on user, through a scheduled task with an interactive principal. `run.sh` copies it into the guest. |
| `results/` | The JSON of every run of `../P0-REPORT.md`. |

## Why the program writes the header (`--standalone`)

AC1 (#1309) builds the version-2 window device and ran at the same time as
this card. Until it is merged, the host has only the version-1 device. With
`--standalone` the capture program takes a version-1 device of at least
256 MiB and writes the version-2 header itself, with one slot at `0x3000` and
the heap at `0x10000`. The version-1 reader of vmlab-hv then stays idle: it
reads `0x100` and `0x110`, which the version-2 layout leaves at zero. Without
`--standalone` the program takes only a device whose host-written header has
version 2 and the windows feature, as H4 says.

## The measure page

The page at `0x2000` is the spike's own and not part of the contract. The
reader writes its `CLOCK_MONOTONIC` there every 20 µs. The capture program
reads it when a frame arrives, so it can give each frame's present time in
host time: the host time it read, less the QPC span from the present to that
read. It writes one record per published frame into a ring by sequence: the
app's present (from the stamp), the composition time of the frame
(`SystemRelativeTime`), and the publication. The reader subtracts these from
its own time after the copy.

## Build

On a Linux host with the pinned toolchain and the mingw-w64 gcc:

```sh
cd capture
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS=-Ctarget-feature=+crt-static \
  cargo build --release --target x86_64-pc-windows-gnu
cd ../reader && cargo build --release
```

## Run

The host config of the run's `XDG_CONFIG_HOME` sets
`vmlab_hv = "<this dir>/hv-launch.py"`, and `VMLAB_HV_SPIKE_BINARY` names the
real `vmlab-hv`. Then:

```sh
./fetch-ivshmem.sh /tmp/ivshmem
(cd lab-2d && vmlab up)
./prepare.sh lab-2d /tmp/ivshmem capture/target/x86_64-pc-windows-gnu/release/capture.exe
./run.sh lab-2d full-2b 30 --pattern full -- --standalone
./run.sh lab-2d box-2b 30 --pattern box -- --standalone
./run.sh lab-2d full-3b 30 --pattern full -- --standalone --buffers 3
./run.sh lab-2d full-nocmp 30 --pattern full -- --standalone --no-compare
```

Mover options: `--pattern full|box`, `--width`, `--height`, `--seconds`,
`--display WxH` (the desktop mode while it runs).
Capture options: `--standalone`, `--memory` (the region in the program's own
memory: the guest side alone, for a guest without a working IVSHMEM device),
`--buffers 2|3`, `--no-compare`, `--adapter hardware|warp`, `--class`,
`--hwnd`, `--pipeline` (two staging textures: a frame's copy is issued when
it arrives and mapped without waiting once the GPU has done it, O3a) and
`--from-shadow` (with the compare, the rows go into the buffer from the
compare's copy of the frame, not from the mapped staging memory again).

For a guest without the device, `SPIKE_NO_DRIVER=1 prepare.sh ...` skips the
driver and `SPIKE_READER=none run.sh ... -- --memory` skips the reader. This
is how the win3d numbers were taken: vmlab-hv refuses the shared-memory
device beside Venus, so `lab-win3d` runs with the real vmlab-hv as
`vmlab_hv`, not `hv-launch.py`.

The IVSHMEM driver does not load with Secure Boot on (`../P0-REPORT.md`,
K1), so `lab-2d` sets `secure_boot = false` (D9). Its first boot with Secure
Boot off failed once in Windows setup (M6). The runs of the report booted the
machine first without the line, then put it back and restarted the machine
(`vmlab vm stop win`, `vmlab vm start win`).
