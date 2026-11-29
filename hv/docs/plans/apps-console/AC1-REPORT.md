---
slug: apps-console
kind: report
created: 2026-11-29
card: 1309
---

# AC1: the version-2 window region and one surface per slot

This is the report of AC1 (`DESIGN.md`, section 10). Proof 1 holds. Proof 2
stops at its first step: the IVSHMEM driver does not load with Secure Boot on.
That is R1, and by Q7 the work stops there and goes back to the operator.

## What was built

- The window device: `window_display` in the machine description
  (`vmlab-hv-proto`), version 2 of the region in
  `vmlab-hv-devices/src/vdisplay.rs`, and the reader in `vdisplay_windows.rs`
  (L1 to L6). The slot count is a field of the device, 1 to 32, default 1.
- The vmm wiring: KVM memory slot 130 for its BAR2 (GPU blob mappings now
  start at 131), the builder, and a pump that polls the slots with the
  display and feeds the display server.
- The display server: the `windows` capability, `WindowSubscribe`,
  `WindowUnsubscribe`, `WindowConfigure` and `WindowGone`, one surface per
  window (W1 to W3). The console viewer does not ask for `windows`.
- The tracked contract of version 2: `CONTRACT.md` (F11).

## Proof 1, the layout

- Unit tests of the reader with a writer in the same process
  (`vdisplay_windows::tests`, 5 tests): the header, a claim, frames with
  damage, a size change with new extents, two slots, a free, a slot reused
  for a new window, the retry path and its count, each wrong field of L5
  refused and counted once, reset and restore with the host epoch.
- Display server tests (`vmlab-hv-display/tests/windows.rs`, 5 tests, no
  clock): one surface per window, damage, a new surface on resize,
  `WindowGone`, a subscription that waits for its window, a client that gets
  only what it subscribed to, three held frames per window and the skip with
  full damage, a client without the capability, the limits. The four new
  messages have pinned layouts in `tests/wire.rs`.
- The seam test (S1) `vmlab-hv/tests/window_display.rs`, with a Linux guest
  as the fake helper (`guest_window_display.py`): two slots, a claim, damage,
  a size change to 1920x1080 with new extents, the second slot as a second
  surface, every wrong field of L5 refused with its diagnostic in the
  hypervisor log, a free, an online restore (host epoch 2, table empty, the
  window ended) and a guest reset (host epoch 3, the same). It needs KVM and
  is ignored in `just ci::check`. Run on helios on 2026-11-29 with the
  debian-13 template and the host's edk2 firmware:
  `cargo test -p vmlab-hv --test window_display`, 1 passed, in 23.7 s.

## Proof 2, the guest facts

The machine: the `x86_64/windows-11@26100.1742` template (Windows 11
Enterprise Evaluation, build 26100), on vmlab-hv from this branch, through
vmlab with a test launcher that adds `window_display` to the generated
machine description, the release bundle's `OVMF_CODE_4M.secboot.fd` with
`OVMF_VARS_4M.ms.fd`, and a TPM. No GPU.

| Step | Result |
|---|---|
| Secure Boot on | yes: `Confirm-SecureBootUEFI` is `True` |
| Test Mode off | yes: `bcdedit /enum {current}` has no `testsigning` |
| The window device in the guest | yes: `PCI\VEN_1AF4&DEV_1110&SUBSYS_11001AF4&REV_01`, "PCI standard RAM Controller", before any driver |
| The package's catalog | `Valid`, signer `CN="Red Hat, Inc."`, thumbprint `66ED6843B0F6DC9B636C6814E53A26983EF32B4E`, the pin of `install.ps1` |
| `pnputil /add-driver ivshmem.inf /install` | exit 0, published as `oem13.inf`, installed on the device |
| **The driver loads** | **no.** The device is "IVSHMEM Device" with status `Error`, problem code 52 (`CM_PROB_UNSIGNED_DRIVER`). The `ivshmem` service is `STOPPED`, exit code 1077. Code Integrity event 3004: "Windows is unable to verify the image integrity of the file `\Windows\System32\drivers\IVSHMEM.sys` because file hash could not be found on the system." Virtualization-based security is not running, so this is the plain kernel-mode signing rule of Secure Boot. |
| A standard user maps the BAR, a second map is refused, capture from the SYSTEM agent with the user token | not run: they need the driver (Q7) |

The driver is the binary of virtio-win `0.1-161` "prewhql" (version
100.76.104.16100). Its catalog is signed by Red Hat alone. Windows accepts
that catalog for a user-mode check (`Get-AuthenticodeSignature` says
`Valid`), but with Secure Boot on the kernel loads only drivers signed through
Microsoft (WHQL or attestation). The earlier runs of `guest/vdisplay-windows`
(`TESTING.md`) had Test Mode on and Secure Boot off, which is why they loaded
it.

## The options of R1, for the operator (Q7)

- **O1. A Microsoft-signed build of the same driver.** The virtio-win
  releases that Red Hat signs through Microsoft may carry an IVSHMEM driver
  that loads under Secure Boot. Unproven: which release has one, its
  version, and whether its ioctls are those of `ivshmem.h`. Cost: a pin
  change in `dependencies.json` and a run of this table.
- **O2. A vmlab-signed driver with an attestation signature.** G6 allows it
  as an option (Q7). It needs an EV certificate and a Partner Center
  account, and a driver of vmlab's own or a rebuild of the upstream source.
- **O3. Another transport.** The pixels go through a path that needs no
  kernel driver of vmlab's, at the cost of D6.

Recommendation: O1 first, because it changes nothing in the design and one
run of the table above settles it.

## How the checks were run

The guest steps ran through `vmlab exec --user SYSTEM` in an isolated vmlab
runtime under `b1309` on helios. The probe program for the later steps
(`map`, `spawn`, `capture`) was built but not run, because its first step
needs the driver.
