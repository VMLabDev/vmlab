---
slug: phase-asahi-z28
kind: verification
created: 2026-12-07
card: 1720
---

# Z28 of phase asahi: AFK and the EPIC services of the DCP

The verification report of row Z28 of `DESIGN.md` (I4 and I7). The codes
are those of the design. Every number is *measured* on helios on
2026-12-07 at commit `0fbbb3e7` of the branch `card-1720`, unless it says
otherwise.

## What the card built

- **AFK on the DCP's endpoints `0x20` and `0x28`**
  (`vmlab-hv-devices/src/apple/afk.rs`, `Asc::dcp`). At `INIT` the DCP
  answers `INIT_ACK` and asks for a buffer of 32 KiB with `GETBUF`. At
  `GETBUF_ACK` it writes two ring headers of 16 KiB each into the AP's
  buffer, the AP's ring to the DCP first, and names them with `INIT_TX` and
  `INIT_RX`. At `START` it answers `START_ACK`, which ends the driver's
  wait in `afk_start`, and announces its service on channel 0. It reads
  the AP's queue entries at each `SEND`, moves the read pointer, and
  writes its own entries with `RECV`, both with the wrap of an entry that
  does not fit before the end (a second queue entry at the start).
  `SHUTDOWN` is answered with `SHUTDOWN_ACK`, and the DCP forgets the
  buffer. The buffer and the command buffers are read and written through
  `dcp_dart`, the reader and writer of IOMFB. E: the fork's `apple-dcp`.
- **The system service** on `0x20`, announced as `system` with no
  properties, matched by that name (`systemep.c`). It takes every command
  with a return code of 0 (the driver sends one only with
  `enable_verbose_logging`). Mark D.
- **The DP-AV service** on `0x28`, announced with the properties
  `EPICName = dcpav-service-epic`, `EPICUnit = 0` and `EPICProviderClass =
  vmlab-hv,dcpav` in the `0xd3` format of Z25, so that the driver matches it
  by its name and enables it (`dcpavserv_init`). Its service call of group
  1 and command 7 copies the EDID: the answer echoes the buffer's size,
  gives the size used (8 leading bytes and the EDID), 8 zero bytes and the
  EDID. Every other call, a call without its magic, an answer that does
  not fit the AP's buffer and a buffer over 64 KiB get the return code
  `0xe00002c7` and nothing written. Mark D for the codes and the leading
  bytes.
- **The EDID of ours** (`afk/edid.rs`): one base block of EDID 1.4, vendor
  `VML`, digital with 8 bits per colour, Z25's image size of 53 by 30 cm,
  sRGB, 1024x768 at 60 Hz among the established timings, 1280x720 and
  1920x1080 at 60 Hz among the standard timings, a detailed timing for
  each of Z25's modes with the preferred 1024x768 first (65.00, 74.25 and
  148.50 MHz), the monitor name `vmlab-hv`, no extension. The values are
  vmlab-hv's own (V3 source 4, I14).
- **Snapshots**: each endpoint's buffer address, both pointers, whether it
  started and its sequence number are in the DCP's section (`afk`). A
  section from before this card has none and restores with both endpoints
  at their reset state. A reset forgets them.
- **`just asahi-z28`** in `hv/` builds the input of Z24 and runs the seam.
  `ci::hv-gate` already passes `VMLAB_HV_TEST_APPLE_Z24_LINUX`, so it runs
  the new seam beside those of Z24 and Z25.

## Findings

- **F1. A command's payload is 30 bytes.** The driver's `struct epic_cmd`
  is packed: the return code, the two buffer addresses, the two lengths
  and two cookies of one byte. The first build counted 34 and refused the
  command, and `copy_edid` failed with -110 in the seam.
- **F2. The DP-AV service is matched by `EPICName`, the system service by
  its 32-byte name.** The DP-AV endpoint sets `match_epic_name`, and the
  driver reads the properties only when there are more than 36 bytes of
  them. The system endpoint matches `EPICProviderClass` when properties
  come, so the model sends none there.
- **F3. Both waits of I7 are gone.** "DCP booted" comes at 1.99 s of the
  kernel's clock (Z25's report: 4.57 s), and the shell after 3.1 s and
  3.4 s in two runs (Z25's report: 5.8 s and 5.4 s). Z25's seam on the
  same build reached the shell after 3.5 s.
- **F4. DRM keeps the modes of IOMFB.** `dcp_get_modes` adds the modes of
  Z25 and gives the EDID to `drm_edid_connector_update`, which sets the
  connector's `edid` and its display information. The modes in sysfs are
  the same three, the preferred first.

## The proofs of the row

### P3

`vmlab-hv-devices`, `apple::afk::tests`, through the DCP's registers after
RTKit's boot. The AP's side holds the conversation as the driver does
(`afk_start`, `afk_getbuf`, `afk_init_rxtx`, `afk_recv`,
`afk_recv_handle_init`, `afk_send_epic`, `afk_send_command`,
`afk_service_call`, `dcpavserv_copy_edid`), with the driver's sizes:

- `linux_starts_both_endpoints_and_copies_the_edid_of_ours`: both endpoints
  start, the system service is matched by name, the DP-AV service by its
  `EPICName` at unit 0, and the EDID the driver's checks accept is
  `edid::edid()`, twice.
- `the_edid_agrees_with_the_mode_list`: the header, the checksum, the
  version, the image size, each mode of `iomfb::MODES` decoded back from a
  detailed timing, the preferred first, the name, the established and
  standard timings.
- `both_rings_wrap_and_every_command_is_answered`: 300 commands on the
  system endpoint and 200 copies of the EDID go round both rings more than
  once.
- `a_call_the_service_does_not_serve_is_refused_and_the_ring_goes_on`.
- `an_entry_without_its_magic_is_skipped`.
- `a_shutdown_forgets_the_buffer_and_init_starts_again`.
- `a_snapshot_keeps_the_rings_and_a_section_without_afk_restores`.

The `apple::` unit tests of `vmlab-hv-devices`: 142 passed, 0 failed.

### Seam: the EDID reads back from sysfs, and the two timeouts are gone

`the_dcp_serves_afk_and_the_edid_of_ours_reads_back_from_sysfs`
(`s1_apple.rs`), as a release build, with m1n1 v1.9.9 and the fork at
`asahi-7.3.4-2` with the tree of the stage `z24`, on `cpu_model =
"apple-m1"` at 8 vCPUs. It passed. Linux:

```
[    1.969830] apple-dcp 231c00000.dcp: AFK[ep:20]: new service system on channel 0
[    1.977926] apple-dcp 231c00000.dcp: AFK[ep:28]: new service vmlab-hv,dcpav on channel 0
[    1.985251] apple-dcp 231c00000.dcp: DCP booted
```

The log has no "Failed to start DPAVSERV endpoint", no "Failed to start
system endpoint" and no "copy_edid failed". In the shell, after `detect`:

```
card0-HDMI-A-1 connected
EDID=00ffffffffffff0059ac28000100000000240104a2351e7806ee91a3544c9926...0057
```

The 128 bytes equal `afk::edid::edid()`. vmlab-hv's log has no warning of
AFK and no undefined register. The seams of Z24 and Z25 passed on the same
build.

## Shared interfaces changed

- `vmlab-hv-devices`: the module `apple::afk` (with `edid`) is new, and
  `Asc::afk` was added. `Asc::dcp` keeps its arguments.

## Open

- Card Z29 puts m1n1's `disp0-service` on this AFK (I12), on endpoint
  `0x23`, which the model does not serve.

## Sources read

W5 at `asahi-7.3.4-2`: `drivers/gpu/drm/apple/afk.c`, `afk.h`,
`systemep.c`, `epic/dpavservep.c`, `epic/dpavservep.h`, `dcp.c`
(`dcp_start`, `dcp_recv_msg`), `dcp-internal.h`, `iomfb.c`
(`dcp_get_modes`) and `parser.c` (`parse`, `parse_epic_service_init`).
The VESA E-EDID standard, release A2. Read for facts under D3, nothing
copied. No Apple file and no Apple device tree (C2).
