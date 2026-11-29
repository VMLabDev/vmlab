---
slug: phase-raspi-rc8
kind: verification
created: 2026-11-29
card: 1347
---

# RC8 of phase raspi: vmlab declares, describes and reaches a Raspberry Pi machine

The verification report of row RC8 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-29 unless it
says otherwise.

## What the card built

- **RV1, the declaration.** `board = "<name>"` on a `vm` and on a
  `template` (`config::model::Board`, the twelve names of the design). A
  template records its board in `template.wcl` and in the OCI config blob,
  and its clones inherit it; a variant keeps its base's. vmlab-hv models
  `pi4b`, `pi400`, `cm4` and `pi3b` (`Board::raspi`); the other eight names
  are refused naming RC13 or RC17. The resolver gives a board VM the machine
  `raspi`, no firmware, four vCPUs unless a layer says fewer, and the RAM of
  the profile where the board is made with that size, else the board's
  largest size up to 2 GiB (Q6, RK7). Validation (`config::hypervisor`,
  `board_refusals` and `board_hardware_refusals`) refuses, naming the board:
  a RAM size the board is not made with, more than four vCPUs, a second
  disk, a CD-ROM, a floppy or `media`, more than one NIC, a `gpu {}`, audio,
  `usb`, a TPM, a `cpu_model`, any firmware setting, a fixed `clock`, an
  agent channel other than the board's UART, and `hypervisor = "qemu"`. A
  board template is refused an `iso` or `scratch` source, `media` and
  `disk` blocks, and an arch other than `aarch64`.
- **RV1, `describe.rs`.** `describe::raspi` composes vmlab-hv's
  `Machine::Raspi(board)`: `Boot::BoardFirmware {}`, the VM's one disk as
  the SD card (`bus = "sd"`, `disk0`, carrying an online snapshot's machine
  state on group B2 and not on the Pi 3B), the board's NIC (GENET on B2, the
  LAN9514 on the Pi 3B) on the plain stream socket, the firmware's
  framebuffer (`bcm2835-fb`) on `display.sock` and `vnc.sock`, the PL011 as
  the serial log, and the agent's socket on `com2`, the mini UART. A TAP is
  refused (the lab gives a board's NIC a stream, `takes_tap_fds`), and a NAT
  segment's jumbo MTU is not described for the board's 1500-byte NIC, as for
  an emulated pc NIC. No RTC start is described (RV5).
- **RV2, the template from an image.** `source "image"` takes a published
  raw image, `.img` or `.img.xz` (`template/sdcard.rs`): it is unpacked into
  the build's work directory with the host's `xz` and imported as the base,
  and the file the definition names is never written. On a board template
  the build copies the staged `aarch64` agent and the bootstrap's
  `install.sh` to `vmlab/` on the first FAT partition of the image's MBR
  table and appends to `user-data`, through mtools, one `runcmd` entry and,
  where the image names no users, `users: [default]`. The entry runs
  `install.sh` from `/boot/firmware` or `/boot`, whichever holds it; `install.sh` installs the agent and its systemd unit as it does from
  the bootstrap ISO. The build attaches no bootstrap ISO to a board and
  waits up to 30 minutes for the agent's handshake (the emulated first boot
  resizes the card and runs cloud-init first). A `user-data` that is not a
  `#cloud-config` document, or that already has a `runcmd`, is refused.
- **RU2.** The pinned Raspberry Pi OS image (`2026-10-06-raspios-trixie-
  arm64-lite`, the one `hv/scripts/raspi-images.sh` pins) was read on
  helios with `sfdisk -d` and mtools, read only: its first partition is
  FAT32 (LBA) at sector 16384, and its boot partition carries
  `user-data` (`#cloud-config`, every key commented out), `meta-data`
  (`dsmode: local`, `instance_id: rpios-image`) and `network-config` (all
  commented out). That is a cloud-init NoCloud seed, the same mechanism as
  Ubuntu for Pi. So RV2 has one route for both images, and the older
  `firstrun.sh` through `systemd.run=` in `cmdline.txt` is not needed. The
  image's `cmdline.txt` is `console=serial0,115200 console=tty1
  root=PARTUUID=… rootfstype=ext4 fsck.repair=yes rootwait resize`.
- **RV3, the agent's port.** `agent_transport = "board-uart"`
  (`profiles::AgentTransport::BoardUart`). The Rust agent
  (`guest/agent/src/unix/linux.rs`) reads
  `/sys/firmware/devicetree/base/chosen/vmlab,agent-uart`, finds the tty
  whose `device/of_node` resolves to that node, and serves on it as a
  serial port: raw mode at 115200, and it speaks first, as on COM1. With
  the property present and no tty of it yet, it waits rather than taking
  COM1. The host side treats `board-uart` as a UART (`is_uart`): the
  handshake waits for the guest's first byte.
- **RV4, profiles.** `raspios` and `ubuntu-raspi`: `agent_transport =
  "board-uart"`, four vCPUs, 2 GiB, `acpi_shutdown = false` (a board has no
  ACPI power button, so a stop goes through the agent, whose `poweroff`
  ends the machine by RF9), and no machine, firmware or devices.
- **RV5, the clock.** `clock = "host"` sets the time through the agent at
  each handshake, as `boot_clock.rs` does on every machine; a fixed clock is
  refused on a board.
- **The manual and the PRD.** PRD §22.6; the manual's vm and template
  references, the profiles guide and reference, and a "Raspberry Pi
  templates" section in the templates guide.
- **The e2e scenario.** `e2e/scenarios/raspi.py` (`vm.raspi`) with
  `e2e/templates/raspi` and `e2e/labs/raspi`: it builds the template from
  the pinned Raspberry Pi OS Lite image on a Pi 4B, brings up a lab VM on
  it, waits for agent readiness, and runs `vmlab exec` (`cat
  /proc/device-tree/model`, `nproc`). The e2e image now builds the
  `linux-aarch64` agent and carries `xz-utils`.

## Sources read

RS3: the boot partition of the pinned Raspberry Pi OS image, read as data
(the file list, `user-data`, `meta-data`, `network-config`,
`cmdline.txt`). `vmlab-hv-firmware/src/raspi/mod.rs` and its tests for the
value of `/chosen/vmlab,agent-uart`, and `vmlab-hv-vmm/src/raspi.rs` for
what the machine description of a `raspi` machine takes. The cloud-init
NoCloud format *from memory*. No QEMU source, no Linux source and no file
under `target/arm` was read (X1).

## The proofs of the row

### The e2e scenario

`just e2e::run --only raspi` on helios (images `vmlab-e2e-b1347` and
`vmlab-build-b1347`, the tree of commit `712b6e73`, run 4): **pass, 1 of 1**, 197 s for the scenario. In order:

- `vmlab template build`: the pinned image from the artefact cache, unpacked
  to `sdcard.img`, `pi4b: writing the agent's first-boot files to the boot
  partition`, the build VM booted, `agent: verified (linux agent=unknown,
  agent answering)` (the e2e image's agent stamp), `sealing: graceful
  shutdown` (through the agent: the board has no ACPI), installed; 158 s.
- `vmlab up` 13.7 s; `status -v` shows `ready=yes hypervisor=vmlab
  arch=aarch64 cpus=4 memory=2GiB`.
- `vmlab exec pi -- cat /proc/device-tree/model`: `Raspberry Pi 4 Model B`.
  `vmlab exec pi -- nproc`: `4`. `vmlab down` 9.0 s.

Findings on the way, each fixed in this card:

1. The e2e image had no `linux-aarch64` agent to stage; it builds one now.
2. A NAT segment is jumbo (9000), and vmlab-hv's `raspi` machine takes an
   MTU of 1500 only: the board's NIC is described without the segment MTU,
   as an emulated pc NIC is.
3. Run 3 reached the serial login with a lease from the lab's DHCP over
   GENET, and cloud-init read vmlab's `user-data` from `/boot/firmware`
   (3548 bytes, the image's 3277 plus the entry), but never ran `runcmd`:
   its final stage is `After=multi-user.target`, and Raspberry Pi OS's
   `userconfig.service`, the interactive first-user dialog, holds that
   target on an image with no user. cloud-init's `raspberry-pi-os` distro
   masks that service when it adds a user, so the entry now also asks for
   `users: [default]` (the image's `pi`, password locked). Read from the
   guest's disk with `debugfs`, read only, after the run.

### Unit tests (in `just ci::check`)

- `describe::tests::a_pi4b_vm_is_the_raspi_machine_of_its_board` and
  `what_a_board_launch_cannot_describe_is_refused`.
- `config::validate::tests::a_board_vm_is_refused_what_its_board_does_not_have`.
- `profiles::tests::the_raspberry_pi_profiles_put_the_agent_on_the_board_uart`.
- `template::sdcard::tests` (4): the boot partition of the pinned image's
  table, the refusals of a card without a FAT partition and of GPT, the
  `user-data` that keeps the image's lines and gains one `runcmd`, and the
  refusals of a non-cloud-config `user-data` and of one with a `runcmd`.
- `template::meta::tests::round_trip_full` now carries a board.
- The agent: `unix::linux::tests::the_board_uart_is_the_tty_of_the_named_node`
  in a sysfs laid out as a Pi 4B's kernel lays it out.

## Measurements

- **Speed (the bench pin of #1205).** Not run. The bench measures
  vmlab-hv directly (`hv/bench/run.py`, `HvBackend`), and this card changes
  nothing under `hv/crates`: `git diff origin/next -- hv/crates` is empty,
  so the vmlab-hv binary of the row is the one of `next`. The latest row of
  `next` in `hv/bench/history/aarch64.jsonl` (commit `d92550ca`,
  `boot_to_agent_ready` median 36.35 s, `boot_mips` median 499.08) stands
  for both sides.

## Shared interfaces changed

- The lab file: `board` on `vm` and `template`, and the source kind
  `image`. Template metadata and the OCI config blob: `board`.
- Profiles: `agent_transport = "board-uart"`; the profiles `raspios` and
  `ubuntu-raspi`.
- `ResolvedVm::board`, `AgentTransport::BoardUart`, `is_uart` and `as_str`.
- No change to `vmlab-hv-proto` or any crate under `hv/crates`.

## Status of the proofs of RC8

| Proof | Status |
|---|---|
| RV1: schema, validation, `describe.rs` | Holds: unit tests in `just ci::check`. |
| RV2: template from an image, first-boot files | Holds: unit tests in `just ci::check`, and the e2e build. |
| RV3: the agent's port | Holds: unit test of the lookup, and the handshake in the e2e run. |
| RV4: profiles | Holds: unit test. |
| RV5: the clock | `clock = "host"` through the agent; fixed clock refused (unit test of validation not separate). |
| RU2 | Answered above. |
| e2e: a lab with a Pi 4B reaches agent ready and `vmlab exec` runs | Holds: `vm.raspi` passed on helios (run 4). The scenario is outside `just ci::check`. |
| `just ci::check` | See the card's result. |

## Left for later cards

Ubuntu for Pi as a board template is not run here (RC9, with the desktop
image and the Pi 400 and CM4). The B1 boards other than the Pi 3B and the
B3 boards are RC13 and RC17. A board VM's shares ride SMB only.
