---
slug: phase-macos-m1-ms4
kind: verification
created: 2026-12-19
card: 2780
---

# MS4 of phase macos-m1: the first user process runs from the RAM disk root

The report of row MC11 of `DESIGN.md`: the root is mounted from the RAM
disk of B6a under the static trust cache, and the first process starts.
The codes are those of the design. Every fact is *measured* on helios on
2026-12-19, as the account vmlab, by the checklist F5. The work that led
here is in `MC6-REPORT.md`, sections MC6u to MC7a.

By V6 and MD10 this report holds names, counts, sizes, times and lines
of the guest's own console. No Apple binary was disassembled or changed
(MD2, MD3), and no setting turns a check of the guest off (ST5).

## The pass line

**MS4 passes.** The unmodified kernel of macOS 13.5 mounts the restore
RAM disk as root, loads `/sbin/launchd` as pid 1, and pid 1 runs to the
end of the run and starts more programs. As seen on the console of run
`r3`:

```
load_init_program: attempting to load /sbin/launchd
```

then two `shared_region` lines of the kernel that name `1(launchd)`,
launchd's own lines for its boot tasks (26 tasks, each with a line
that launchd skips it), `shared_region` lines that name `3(xpcproxy)`, `3(syslogd)` and
`4(restored_externa)`, and the lines of the restore daemon `restored_external`: it sets sysctls, runs
`/sbin/mount_tmpfs` and a firewall helper as children (a line for each that the child
ended, with the status 0), and opens two listening sockets. No panic
and no reset to 299.6 s of the kernel's time.

## The run (F5 step 5)

- **The commit.** The tree of `card-2778` at `5eecda778` plus the four
  fixes of `card-2780` up to `dab4642ba`: what `next` holds once both
  branches are merged. Card #2778 was not in `next` at the time of the
  run, so the build was made from that sum in `b2780` on helios.
- **The command.** `vmlab-hv --machine machine.json --control
  control.sock` of the release build, with no scratch hook. The machine:
  `apple` `j274`, CPU `apple-m1`, 8 vCPUs, 8 GiB, the boot kind
  `apple_kernel_collection` with the four files of the 13.5 boot set and
  `root_ramdisk` (the RAM disk of the manifest's "Erase" entry and its
  trust cache), the command line `-v serial=3`, no disk, no NIC. 300 s
  of host time.
- **The instruction count.** About 10.5 billion over the eight vCPUs.
  The vCPUs 0 to 3 run, 4 to 7 stay parked.
- **Interrupts and the watchdog.** 84 distinct AIC lines are unmasked.
  The kernel writes the watchdog last at 8.7 s of host time, and the
  machine is not reset.
- **New rows.** Three, all in the CPU model, in MC7a's table: EL0's
  access to `SPRR_PERM_EL0` (TR), the open fields of the SPRR locks
  (TR and D), the counter alias at EL0 (T3 and D).
- **The stops on the way.** Y9 to Y13, each with its cause, in MC6z and
  MC7a.

## What MS4 answers

- **MU21: no.** The installer system of B6a attaches no shared library
  image. The RAM disk holds about 2,300 files and no shared library cache;
  the libraries are single files, and the loader runs without a shared
  region. So this boot does not measure B4 or MU17 (BR1).
- **MU13, as far as a boot shows.** The kernel runs six programs of
  the RAM disk under its static trust cache (`launchd`, `xpcproxy`,
  `syslogd`, `restored_external`, `mount_tmpfs`, the firewall helper). No line of
  the console refuses one. What the code security driver checks beyond
  that was not traced.
- **MU14 and MU17: not measured.** A RAM disk root is not asked for a
  seal, and nothing attaches a signed image.

## The stop after MS4

Y14: the restore daemon waits for the IOKit resource `IONVRAM`
and for a NAND service. The machine of the run has no NVRAM and no
disk. The restore system then expects a host on USB (B6c). The
questions Q39 and Q40 of MC7a are about what to do with it.

Card #2784 (MC7b of `MC6-REPORT.md`) fixed the first half: the machine
has the NOR flash with the NVRAM store behind its SPI controller, the
kernel's NVRAM controller registers, and the daemon no longer waits for
`IONVRAM`. MS4 holds with the SPRR mask registers of that card. The
NAND service is the ANS2 under Apple's driver (#2782). Behind both the
restore system asks for a reboot, and the restart panics for want of a
PMU driver (Y16, open).

## F5 steps 2 and 6

`git status --porcelain` was empty and `just ci::apple-assets` passed
before the work, and both are checked again after the last commit. No
VM of the card runs after the report, and the builds and the files
taken out of the RAM disk are removed from `b2780`.
