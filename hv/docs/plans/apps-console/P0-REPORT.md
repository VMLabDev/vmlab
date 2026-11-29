---
slug: apps-console
kind: report
created: 2026-11-29
card: 1310
---

# P0 report: the capture spike and its numbers (AC2)

This is P0 proof 3 of `DESIGN.md`, measured on helios on 2026-11-29 with the
tools under `measure/` (`measure/README.md`). The raw numbers of every run
are in `measure/results/`. The codes `D`, `F`, `H`, `L`, `R`, `U`, `W`, `Q`
are the design's. The new codes of this report are `M` (measurements), `K`
(findings) and `O` (options for the operator).

## Result

**The gate of P0 is not passed, and P1 waits.** Two reasons:

- **K1. R1 happened.** On Windows 11 with Secure Boot on and Test Mode off,
  the pinned Red Hat IVSHMEM driver does not load. This is the stop of Q7. The
  card rule says: stop and report. The options are in section 5.
- **K2. The win3d guest misses its bar by half.** On a win3d guest the
  synchronous capture reaches 28.6 frames per second for a 1080p window, not
  60, and the helper uses 0.84 of a guest core. The cause is the readback
  through the guest GPU driver (M5).

On the 2D guest, with Secure Boot off so that the driver loads, the whole
path of P0 meets the 2D bar of Q5, with a small margin on the frame rate:

| Bar of Q5, 2D guest, 1080p moving window | Measured (M3) | Holds |
|---|---|---|
| at least 30 frames per second | 31.1 | yes, by 1.1 |
| at most 50 ms from present to display client | p50 13.6 ms, p95 21.5 ms, max 24.3 ms | yes |
| at most one guest core for the helper | 0.098 core | yes |
| win3d guest: at least 60 frames per second | 28.6, guest side only (M5) | no |

The 2D numbers count only with Secure Boot off, which the design does not
allow (G6, D3). So they say that the path is worth a signed driver on 2D
guests. They do not open P1.

## 1. What was built

- **The capture program** (`measure/capture/`, Rust with the `windows`
  crate, 358 400 bytes). `capture capture` takes one window with
  `GraphicsCaptureItem` from `IGraphicsCaptureItemInterop::CreateForWindow`,
  a free-threaded frame pool of two frames on a D3D11 device, the cursor left
  out (`IsCursorCaptureEnabled = false`) and no border
  (`IsBorderRequired = false`). Each frame goes `CopyResource` to a staging
  texture, `Map`, a row compare against a copy of the last frame in process
  memory (H3), and a copy of the rows that the back buffer has not seen into
  slot 0 of the version-2 region, then the publication of L4 and the
  doorbell. `capture mover` is the test window: a 1920x1080 borderless window
  redrawn at 60 Hz, the whole picture moving (`full`) or a 256x256 box
  (`box`), with the mover's QPC in a stamp in each frame. `capture probe`
  maps each IVSHMEM interface and tries a second map (F5).
- **The host reader** (`measure/reader/`). It maps the region of the running
  vmlab-hv from `/proc/<pid>/fd`, and reads slot 0 as the AC1 reader will:
  the sequence, the fields, every check of L5, the copy of the front buffer
  into a memfd of its own (W6), the sequence again, three tries (L4). It
  polls the sequence every 200 µs, because the doorbell's eventfd belongs to
  vmlab-hv.
- **The clock.** The reader writes its `CLOCK_MONOTONIC` into a spike-only
  page of the region every 20 µs. The capture program reads it when a frame
  arrives and writes, per frame, the present time in host time. So the
  latency from the app's draw to the end of the host copy is measured on one
  clock, with an error of about 20 µs plus the poll of 200 µs.
- **The region.** AC1 (#1309) ran at the same time, so the host has only the
  version-1 device. `measure/hv-launch.py` gives the machine that device with
  a 256 MiB region, and the capture program writes the version-2 header
  itself (`--standalone`). The version-1 reader of vmlab-hv stays idle.

## 2. The guest facts found on the way

These belong to P0 proof 2 (AC1). They are written here because the spike
met them first.

- **K1 in detail.** Windows 11 Enterprise 26100, template
  `windows-11@26100.1742.11#standard`, vmlab-hv, Secure Boot on
  (`Confirm-SecureBootUEFI` true), Test Mode off. `install-ivshmem.ps1`
  passes the Red Hat signer check and `pnputil /add-driver /install` succeeds
  (`oem13.inf`, driver 100.76.104.16100). The device then has problem code
  52. The System log has event 219, `The driver \Driver\IVSHMEM failed to
  load`, status `0xC0000428` (`STATUS_INVALID_IMAGE_HASH`), and the
  CodeIntegrity log has event 3004 for `IVSHMEM.sys`: the file hash is not
  found. No IVSHMEM interface appears. The driver is signed by Red Hat only,
  with no Microsoft signature, and Windows 11 with Secure Boot on loads no
  such kernel driver.
- **K3. No newer Red Hat build exists.** The newest virtio-win ISO
  (`archive-virtio/virtio-win-0.1.302-1`, sha256 `303f7ae4…949d`) has no
  IVSHMEM driver at all, and `upstream-virtio` lists no `prewhql` archive
  newer than 0.1-161, the one that the tree pins.
- **K4. With Secure Boot off the driver loads, without Test Mode.** The same
  guest with `secure_boot = false` (the firmware has no Secure Boot
  variables) and Test Mode still off: the device is `OK`, one interface, a
  256 MiB region that maps.
- **K5. A second map is refused.** A second `IOCTL_MAP` of the same interface
  from the same process fails with `0x80070224` ("already attached"). F5
  holds for this binary: one device, one mapping.
- **K6. A standard user maps the region.** The capture program ran as the
  standard user `spike` (members: Users only) in the console session,
  started by a scheduled task with an interactive principal from the SYSTEM
  agent (`measure/start-in-console.ps1`), and opened and mapped the
  interface. H4's inherited handle is not needed for the map.
- **K7. Windows.Graphics.Capture works on WARP.** On the 2D guest, D3D11 on
  the default adapter is the `Microsoft Basic Render Driver`, and capture
  delivers frames of a window of another process. Leaving out the cursor and
  the border both succeed on 26100. This answers the *unproven* of H2 and
  R2 for the 2D guest.

## 3. The measurements

The guests: Windows 11 26100 on vmlab-hv, 4 vCPUs and 8 GiB (2D), 6 vCPUs and
12 GiB with the win3d driver on the host's Radeon 610M through Venus (win3d).
Each run is 30 s of a 1920x1080 mover window. Times are medians, with the
95th percentile after a slash where it matters. "Rows" is the row compare of
H3; "BAR" is the copy into the region; "doorbell" is the publication with
the ring ioctl.

- **M1. 2D, guest side only, Secure Boot on** (`--memory`: the region is
  process memory, because no IVSHMEM device works, K1).

  | Run | fps | core | staging copy and map | rows | copy | total per frame | app draw to publish |
  |---|---|---|---|---|---|---|---|
  | `mem-full-2b` | 30.4 | 0.103 | 2.84 ms | 0.57 ms | 0.31 ms | 3.77 / 4.96 ms | 13.6 / 21.2 ms |
  | `mem-box-2b` | 30.5 | 0.098 | 2.88 ms | 0.63 ms | 0.08 ms | 3.65 / 5.06 ms | 13.7 / 21.4 ms |
  | `mem-full-nocmp` | 31.7 | 0.115 | 2.92 ms | none | 0.64 ms | 3.61 / 5.64 ms | 14.0 / 21.7 ms |

- **M2. 2D, the frame rate is the compositor's.** In every 2D run, frames
  arrive at 31.5 to 31.8 per second while the mover draws 60 per second
  (`*-mover.txt`: 3589 to 3600 frames in 60 s). The helper is busy about 3 ms
  of each 32 ms. So the limit is upstream of the helper: the desktop is the
  Red Hat VirtIO GPU DOD driver at 1024x768, and Windows reports it at
  "1 Hz". A mode of 1920x1080 is refused (`hd-full-2b`:
  `ChangeDisplaySettingsExW` returns -1), so the 1920x1080 window is larger
  than the desktop. Capture takes the whole window all the same.
- **M3. 2D, the whole path, Secure Boot off** (`--standalone`: the region is
  the BAR, the host reader reads it).

  | Run | guest fps | host fps | core | staging copy and map | rows | BAR | doorbell | present to host copy done | host copy full / damage | L4 retries |
  |---|---|---|---|---|---|---|---|---|---|---|
  | `bar-full-2b` | 31.1 | 31.1 | 0.098 | 2.37 ms | 0.50 ms | 0.22 ms | 53 µs | 13.6 / 21.5, max 24.3 ms | 0.63 / 0.28 ms | 0 |
  | `bar-box-2b` | 31.1 | 31.2 | 0.094 | 2.24 ms | 0.40 ms | 0.07 ms | 44 µs | 13.2 / 20.6, max 22.4 ms | 0.51 / 0.08 ms | 0 |
  | `bar-full-3b` | 31.1 | 31.1 | 0.103 | 2.31 ms | 0.48 ms | 0.25 ms | 51 µs | 13.7 / 21.1, max 31.3 ms | 0.58 / 0.28 ms | 0 |
  | `bar-full-nocmp` | 31.7 | 31.8 | 0.100 | 2.45 ms | none | 0.43 ms | 57 µs | 14.2 / 21.6, max 52.3 ms | 0.68 / 0.54 ms | 0 |
  | `hd-full-2b` | 30.7 | 30.7 | 0.110 | 2.43 ms | 0.46 ms | 0.20 ms | 53 µs | 14.1 / 21.7, max 57.5 ms | 0.64 / 0.30 ms | 0 |

  The host read every published frame (`missed` 0, `torn` 0, nothing
  refused by L5). From publication to the end of the host copy took 1.1 ms
  at the median, of which up to 0.2 ms is the poll.
- **M4. The cost of each step on 2D**, from M3, as the design asks:
  - GPU texture to BAR alone (staging copy and map, plus the BAR copy):
    2.6 ms per frame with the full picture moving, 2.3 ms with the box.
  - The row compare of H3: 0.4 to 0.5 ms per frame. On the guest it costs
    about what it saves in the BAR copy (0.43 ms without it, 0.22 ms with it
    when the whole picture moves, 0.07 ms with the box). Its gain is the
    damage it hands on: with the box the host copies 0.08 ms of damage
    instead of 0.54 ms, and 15 to 33 frames per run that had no change were
    not published at all.
  - The host copy of W6: 0.5 to 0.7 ms for a whole 1080p frame, 0.1 to
    0.3 ms for the damage.
  - The retries of L4: 0 in 4 669 frames, with two and with three buffers.
- **M5. win3d, guest side only** (`--memory`: vmlab-hv refuses the device
  beside Venus, K8).

  | Run | fps | core | staging copy and map | rows | copy | total per frame | app draw to publish |
  |---|---|---|---|---|---|---|---|
  | `w3-mem-full-2b` | 28.6 | 0.841 | 22.67 ms | 6.50 ms | 2.65 ms | 31.9 / 38.4 ms | 63.9 / 79.7 ms |
  | `w3-mem-full-nocmp` | 26.3 | 0.832 | 26.35 ms | none | 7.35 ms | 33.6 / 51.0 ms | 68.6 / 111.3 ms |

  The desktop is 60 Hz here (`Yttrium VirtIO GPU 3D controller`, 1024x768),
  so the helper and not the compositor is the limit. `CopyResource` and
  `Map` of one 1080p texture take 22 to 26 ms, and reading the mapped staging
  memory runs at about 1.1 GB/s (8 MB in 7.35 ms), so every read of it is
  slow: the compare and the copy each read the frame once.

## 4. The open points of the design that P0 settles

- **U2. Two buffers.** No retry in any run, with two or with three buffers
  (M4). The reader's copy (0.6 ms) is short against the frame time (32 ms),
  so a third buffer buys nothing. Keep two, as L3 has them.
- **U5. The `windows` crate.** The capture program with the `windows` crate
  0.62 (WinRT capture, D3D11, DXGI, GDI, the device calls) is 358 400 bytes.
  The same build of a program that uses only `std` is 266 240 bytes. So the
  crate and the capture code add about 90 KB, against 748 032 bytes of the
  Windows agent of today: about 12 percent. Hand-written COM for WinRT
  (activation factories, `IInspectable`, the event and async interfaces) is
  much more code to own than that. Use the `windows` crate in the agent, with
  only the features above.
- **K9. `SystemRelativeTime` is not the present time.** On both guests the
  frame's `SystemRelativeTime` is 13 to 20 ms earlier than the mover's own
  draw of the same frame (`wgc_to_publish` against `app_to_publish`). A
  helper cannot use it as the present time. The latencies of this report all
  come from the stamp in the picture.

## 5. Options for the operator

Q7 says that a vmlab-signed driver is one of the options. K1 and K3 make the
first option of R1, a newer signed build of the same driver, empty.

- **O1. A vmlab-signed IVSHMEM driver with an attestation signature.** The
  same small KMDF driver (its source is BSD-style, as
  `guest/vdisplay-windows/LICENSE-IVSHMEM.txt` says), signed
  through the Microsoft Hardware Dev Center. Windows 11 client loads an
  attestation-signed driver with Secure Boot on. It needs an EV code-signing
  certificate and a Partner Center account, and a new submission for every
  change. Windows Server 2022, the other guest of Q6, does not accept
  attestation signing and needs a full WHQL (HLK) submission. Recommended:
  it keeps the whole design and every number of M3.
- **O2. Another transport for 2D guests.** The pixels would go through the
  agent channel or the guest network, which D8 and G2 rule out today. Not
  recommended: it undoes D6 and costs the guest an encoder.
- **O3. For win3d guests, capture without the readback.** M5 shows that the
  readback, not the copy into the region, is the cost. Two ways to try in
  AC5, which this card did not build: map the staging texture of the frame
  before (a pipeline of two staging textures), which hides the stall but not
  the bandwidth of M5; or have vmlab's own win3d driver hand the window's
  texture to the host, which takes the pixels off the guest CPU entirely
  and needs no IVSHMEM at all. The second is the only one that can reach
  60 frames per second on the numbers of M5.

## 6. What this card did not do

- **K8. vmlab-hv refuses the device beside Venus.** vmlab-hv itself (not only
  vmlab's validation, F3) refuses the machine: `virtual_display requires q35,
  power-of-two memory sufficient for three 3840x2160 frames, and no
  virgl/Venus acceleration`. So on win3d only the guest side was measured.
  AC1 and AC4 must lift this for the window device, as L1 says.
- No host-side number with the version-2 device of AC1: the reader does what
  that device's reader will do, in a process of its own.
- No number for a virgl guest: Windows has no virgl driver.
- The 2D desktop stayed at 1024x768 (M2).
