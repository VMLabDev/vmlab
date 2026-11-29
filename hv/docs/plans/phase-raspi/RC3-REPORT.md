---
slug: phase-raspi-rc3
kind: verification
created: 2026-11-29
card: 1255
---

# RC3 of phase raspi: the firmware stage

The verification report of row RC3 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-29 unless it
says otherwise.

## What the card built

- **RF1.** `vmlab-hv-firmware/src/raspi/`: `prepare(disk, board)` is pure
  over a `DiskImage` and a `Board`. Its result, `Prepared`, holds the bytes
  to load with their addresses, the entry of the first CPU, the address of
  the tree, the edited tree, the command line, the memory of the ARM and
  of the VideoCore, the framebuffer keys, and a `Log` with one line for
  each thing the stage honoured and each thing it ignored.
- **RF2.** `fat.rs` finds the first FAT partition of an MBR or a GPT table
  and reads FAT12, FAT16 and FAT32, with long names and with the lower-case
  flags of 8.3 names. Names are compared without case. The reader is our
  own and not the `fatfs` crate. The stage only finds and reads files, and
  `fatfs` 0.3 needs storage that is `Read + Write + Seek` and brings a
  writer, a formatter and a clock that the stage does not use. The reader
  is about 300 lines over `DiskImage::read_at`.
- **RF3.** `config.rs` handles the filters `[all]`, `[none]`, `[tryboot]`
  (never true), `[board-type=]` and the model filters (`[pi4]` holds on the
  Pi 4B). A model filter replaces the previous model filter. A filter of
  another kind is ANDed with it. An unknown filter holds nothing and is
  logged. The parser also handles `include` (8 levels at most, missing
  files logged), `initramfs <file> [followkernel|<address>]`, and every key
  of RF3. Other keys are logged once. Each `dtoverlay` and `dtparam` line
  is logged (RF7, card RC18). A missing `config.txt` gives the defaults.
- **RF4.** The stage loads `<os_prefix>kernel8.img`, or the file of
  `kernel`. A gzip kernel is unpacked. The arm64 header gives
  `text_offset` and `image_size`. The kernel goes to `0x20_0000 +
  text_offset`, the initial RAM disk goes after `image_size` on a 4 KiB
  boundary (`followkernel` and `auto_initramfs`) or at its address, and
  the tree goes on the next 2 MiB boundary. These are refused, each with
  the file named: `arm_64bit=0`, a kernel without the arm64 magic, and a
  partition with only `kernel7l.img`, `kernel7.img` or `kernel.img`.
- **RF5.** The stage writes `/memory@0`: the first gigabyte less
  `gpu_mem`, then the rest of the RAM. The address and size cells come
  from the root node, and a region larger than one size cell holds is cut
  into 2 GiB pieces. `total_mem` caps the RAM. The default `gpu_mem` is
  76 MiB (*from memory*), and `gpu_mem_256/512/1024` override it. The
  stage also writes `/chosen/bootargs`, `linux,initrd-start` and `-end`,
  `kaslr-seed` and `rng-seed` (72 bytes from `/dev/urandom` at each run),
  `/serial-number`, `/system` (`linux,revision`, `linux,serial`),
  `local-mac-address` of `ethernet0`, and the reservation of the stub page
  of RK6. It removes each `cpu@n` that has no vCPU (RK7) and the `arm,*-pmu`
  node (RK2). The command line is the tree's `bootargs`, then what the
  firmware adds (`vc_mem.mem_base` and `vc_mem.mem_size`, and
  `bcm2708_fb.fbwidth` and `fbheight` when they are set, *from memory*),
  then the first line of `cmdline.txt`. The stage writes
  `console=serial0` as `console=ttyAMA0` and `serial1` as `ttyS0`, as the
  firmware of a Pi does (*from memory*). Without this the first boot printed
  nothing on the serial port: the kernel knows no console of the name
  `serial0`. `disable_commandline_tags=1` removes the firmware's additions.
  The `dma-ranges` of B2 are not edited: the PCIe host comes with RC5, and
  no source here says what the firmware writes.
- **RF6.** Every `bluetooth*` and `wifi@*` node is disabled, and the SD
  host of the radio (`mmcnr`) is disabled with it, as the overlay
  `disable-wifi` does. With the host enabled, `mmc-bcm2835` logged
  "Timeout waiting for hardware interrupt" every 10 s. The PL011 and the
  mini UART are set `okay`, `serial0` is the PL011 and `serial1` the mini
  UART, and `/chosen/vmlab,agent-uart` names the mini UART.
- **RG6 and RF9.** `Boot::BoardFirmware {}` (`"kind": "board_firmware"`)
  is a new form in `vmlab-hv-proto`. Only a `raspi` machine takes it, with
  exactly one disk, the SD card (`bus = "sd"`, RC2). The stage reads the
  card through the same open image that the EMMC2 holds, so a reset reads
  what the guest wrote, through qcow2 as well as raw. The machine runs the stage at build and again at each
  reset: `Virt::images` is behind a lock, and `Peripherals::restage` puts
  the new images and the new command line and memory split into the
  mailbox (`Property::set_boot`). If the stage fails at a reset, the reset
  fails with the reason.

Shared interfaces changed: `Boot` has the variant `BoardFirmware`.
`Virt::images` is a `Mutex<Images>`. `Mailbox::property_mut`,
`Property::set_boot` and `Property::board` are new. RF8's kernel reader
moved to `vmlab_hv_firmware::raspi::kernel_image`, so both boot forms use
one reader.

## RU7: the `config.txt` of each image

The fixtures in `vmlab-hv-firmware/src/raspi/fixtures/` are text files
read from the images below with a reader of the test author's own:

| Image | URL | sha256 of the `.img.xz` |
|---|---|---|
| Raspberry Pi OS Lite 64-bit 2026-10-06 (trixie) | `https://downloads.raspberrypi.com/raspios_lite_arm64/images/raspios_lite_arm64-2026-10-06/2026-10-06-raspios-trixie-arm64-lite.img.xz` | `483db18a48da399b5b7022ffae9a07bc6d99daab30e593aedac09b69ff422843` |
| Ubuntu Server 26.04.1 for Pi | `https://cdimage.ubuntu.com/releases/26.04.1/release/ubuntu-26.04.1-preinstalled-server-arm64+raspi.img.xz` | `d59ef9c6e85b906995501f166d00726ab80b59be7b65cdeac0fa31b996053e13` |

- Raspberry Pi OS: no `os_prefix`. It has `auto_initramfs=1` and
  `arm_64bit=1`, which are honoured, so the stage loads `kernel8.img` and
  `initramfs8`. These are ignored: `dtparam=audio=on`,
  `camera_auto_detect`, `display_auto_detect`, `dtoverlay=vc4-kms-v3d`,
  `max_framebuffers`, `disable_fw_kms_setup`, `disable_overscan`,
  `arm_boost`, and `[cm4] otg_mode`, `[cm5]` and `[pi5]`, whose filters do
  not hold. `cmdline.txt` has `console=serial0,115200 console=tty1
  root=PARTUUID=27b94958-02 ... rootwait resize`. The boot partition also
  has cloud-init `user-data`, `meta-data` and `network-config`, which is
  input for RU2 (RC8).
- Ubuntu: **yes, it uses `os_prefix`**: `os_prefix=current/` under
  `[all]`, and `new/` under `[tryboot]`. It has `kernel=vmlinuz` (gzip),
  `initramfs initrd.img followkernel`, `cmdline=cmdline.txt` and
  `enable_uart=1`. Four `dtparam` lines are logged (`audio`, `i2c_arm`,
  `spi`, `watchdog`). `autoboot.txt` says `tryboot_a_b=1`. The stage does
  not read `autoboot.txt` and boots the first FAT partition. Its
  `cmdline.txt` has `console=serial0,115200 ... root=LABEL=writable
  rootfstype=ext4 panic=10 rootwait fixrtc`. Its initial RAM disk is
  systemd with dracut (73 MiB).

## The proofs of the row

### RO6: unit tests on FAT images that the test builds

`vmlab-hv-firmware` `raspi::tests` (13 tests) and the builder
`raspi::testing` cover these cases:

- FAT16 and FAT32 through MBR and GPT, with long names over three entries,
  8.3 names in both cases, subdirectories two deep, a deleted entry, an
  empty file, and the size limit.
- Every filter.
- `include`, including a loop of includes.
- Every form of `initramfs`.
- Each fixture's honoured and ignored keys.
- The whole stage on the Raspberry Pi OS layout (gzip kernel, initramfs,
  tree), on both FAT types. Each edit of the tree is compared field by
  field.
- The Ubuntu layout through `os_prefix`, with the `[tryboot]` set present
  and not used.
- Each refused kernel.
- No `config.txt`.
- `gpu_mem` and its size forms, `total_mem`, the 8 GiB split,
  `disable_commandline_tags`, the framebuffer keys, `device_tree` and its
  absence.
- CPUs that have no vCPU.
- An initial RAM disk that overlaps the kernel.
- A tree written and read back.

The test tree has the nodes of `bcm2711-rpi-4-b` that the stage edits, as
the tree of the image has them (the dump of RM1). The reference is that
tree, because QEMU's `raspi4b` loads a tree that it is given and does not
edit it the way the firmware does.

`vmlab-hv-vmm` `raspi::tests` adds four machine tests:

- A kernel from the SD card starts with the edited tree in X0.
- `Assembled::reset` loads the kernel and the command line that the card
  has at the time of the reset, and an unreadable card fails the reset with
  its reason.
- A guest reset through `PM_RSTC` boots through the stage again.
- `board_firmware` is refused without its one disk, with two disks, with a
  missing image, and on `virt` (where an SD card is refused too). A
  32-bit kernel on the card fails the build by its name.

### S1: the two unmodified images

`just raspi-s1-firmware` (hv/) fetches the two images above by sha256
(`scripts/raspi-images.sh`, cached, nothing committed), builds vmlab-hv in
release, and runs `vmlab-hv-tests/tests/s1_raspi_firmware.rs`. That test
puts a qcow2 overlay on each image as the SD card (the image is never
written), boots it with `"boot": {"kind": "board_firmware"}`, gives no
kernel and no tree, and waits for `login:` on the serial console. Then it
types Alt+SysRq+B on the VL805's USB keyboard (RC5) over the display
socket: the guest kernel restarts the board through the power manager's
watchdog, the path `reboot` takes at its end. The test waits for the next
`Booting Linux` and the next `login:`, checks that the stage ran twice
(once at power-on, once at the reset) and that the second boot shows the
same board, console and command line, and stops the machine with `quit`.

Result on helios, commit `e342c488`, 4 vCPUs, 2 GiB: 2 passed.

| Image | Power-on to the login | Keys to the kernel again | Keys to the second login |
|---|---|---|---|
| Raspberry Pi OS Lite 2026-10-06 | 59.1 s | 3.8 s | 49.3 s |
| Ubuntu Server 26.04.1 | 103.7 s | 6.3 s | 87.3 s |

An earlier run on the same host (load 10 to 15) gave 65.1, 3.8 and 52.8 s,
and 105.7, 6.8 and 98.8 s.

- Raspberry Pi OS Lite: the log shows `Machine model: Raspberry Pi 4
  Model B`, the command line of the stage (`... vc_mem.mem_base=0x3b400000
  vc_mem.mem_size=0x40000000 console=ttyAMA0,115200 console=tty1
  root=PARTUUID=27b94958-02 ...`), `Freeing initrd memory`,
  `fe215040.serial: ttyS0 at MMIO 0xfe215040` (the agent's port), `printk:
  console [ttyAMA0] enabled`, and `raspberrypi login:`.
- Ubuntu Server: `kernel: current/vmlinuz`, `initramfs: current/initrd.img`,
  `device tree: current/bcm2711-rpi-4-b.dtb` and `command line:
  current/cmdline.txt` in the log of the stage, `Running in initrd.`, a
  command line that ends in `root=LABEL=writable rootfstype=ext4 panic=10
  rootwait fixrtc`, and the login.
- SysRq's own line (`sysrq: Resetting`) does not reach the serial log: an
  emergency restart resets the board before the console prints it. The
  kernel is back 4 to 7 s after the keys. systemd's hardware watchdog, the
  other way this board resets, has a timeout of a minute.

The recipe builds vmlab-hv in release, as RC2's `raspi-sd-s1` does: RC2
found that under a debug build systemd loads its units for longer than
the 1-minute watchdog that it arms. That was not run again here.

## Speed (the bench pin of #1205)

The aarch64 boot row (`bench/run.py --backend vmlab-hv --arch aarch64
--vcpus 1 --suite boot --guest debian-13 --repeats 3`, release build, pin
`14-15,30-31`, governor `performance`), with the AAVMF pair of
`guest/fetch-firmware.sh aarch64`. "Before" is `next` at `c2e8d400`, built
from a `git archive` of it into its own target directory. "After" is this
card at `1ef012ef`. The runs alternated. The eight rows are in
`hv/bench/history/aarch64.jsonl`. Their `commit` fields were written by
hand, because the archive of the before tree has no git metadata.

| Run | Commit | `boot_to_agent_ready` median (s, samples) | `boot_mips` median | load average at the start |
|---|---|---|---|---|
| 07:00 | after | 32.48 (32.48, 32.29, 36.31) | 552.49 | 4.7 |
| 07:04 | before | 60.37 (45.56, 64.32, 60.37) | 299.81 | 9.9 |
| 07:07 | after | 38.49 (34.05, 38.49, 39.04) | 466.60 | 15.9 |
| 07:10 | before | 45.33 (45.33, 69.35, 42.50) | 396.04 | 11.3 |

Another user's work ran on helios during these runs (load 10 to 16 of 32
CPUs), so the spread is wide. In both pairs "after" is not slower than
"before". The 07:00 "after" row, at low load, matches RC1's 32.76 s on the
same row. The change on the `virt` path is a lock taken on `images` at
power-on and in `release_secondaries` at each poll. That lock is never
contended on `virt`, which has no spin table. The emulator core is
unchanged.

## Sources read

RS3: the device tree `bcm2711-rpi-4-b.dtb` of the Raspberry Pi OS image,
as data (aliases, `/chosen`, the CPU nodes, the UARTs and their
`bluetooth` children, `wifi@1`, `/pmu`, `/memory@0`), and the
`config.txt` documentation *from memory*. RS4: the Devicetree
Specification 0.4, the Linux arm64 boot protocol, the Microsoft FAT
specification 1.03, and the UEFI specification's chapter on GPT. No QEMU
source and no Linux source was read. No file under `target/arm` was read
(X1).

## Status of the proofs of RC3

| Proof | Status |
|---|---|
| RO6 | Holds: 13 stage tests and 4 machine tests in `just ci::check`. |
| S1, both images boot with no kernel and no tree from outside | Holds: `just raspi-s1-firmware`, 2 passed at `e342c488` (above). |
| S1, to the login | Holds: Raspberry Pi OS Lite in 59.1 s, Ubuntu Server in 103.7 s. |
| S1, a reboot inside the guest comes back | Holds: after Alt+SysRq+B the stage runs again at the reset and each image reaches the login again (49.3 s and 87.3 s after the keys). Also proved at the machine (a guest reset through `PM_RSTC`). |
| RU7 | Answered above, with the fixtures. |
| Speed before and after (#1205) | No slowdown seen in two alternating pairs on a loaded host (above). |

## Left for later cards

A later card can fuzz the stage's parser, whose input the guest can write
before a reset, and check its arithmetic for overflow (review F3 of this
card). RC18 handles `dtparam` and `dtoverlay`. RC5 owns the
`dma-ranges` of the PCIe host. `autoboot.txt` (`tryboot_a_b`,
`boot_partition`) is not read.
