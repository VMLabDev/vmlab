---
slug: phase-asahi-z27
kind: verification
created: 2026-12-07
card: 1739
---

# Z27 of phase asahi: the DCP's power and teardown

The verification report of row Z27 of `DESIGN.md` (I7 and R5). The codes
are those of the design. Every number is *measured* on helios on
2026-12-08 (host time) on the branch `card-1739`, unless it says
otherwise.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, D for a
choice of ours where the driver does not say what the firmware does.

- **The power calls of I7** (`vmlab-hv-devices/src/apple/iomfb.rs`).
  DPMS off is the driver's `iomfb_poweroff`: a swap that clears every
  surface to a black background, `A467` abort_swaps_dcp, `A457`
  last_client_close and `A472` set_power_state with `unklong` 0. DPMS on
  is `iomfb_poweron`: `A410` set_display_device with the handle 2 of an
  external display, `A441` set_parameter_dcp and `A472` with 1. The model
  keeps the power of the last `A472`. While it is off the display shows
  black at the mode's size (D: no signal), and the scene comes back as it
  was when it is on again. `A467` answers the client as it came with a
  return of 0 and drops the swaps still owed a `D589` (D: the driver waits
  for none of them). `A410`, `A441` and `A457` are answered with zeros, as
  before. E: the fork's `apple-dcp`, `dcp_poweroff() done` and
  `dcp_poweron() starting` with no timeout.
- **The unbind of `apple-drm`**. `drm_atomic_helper_shutdown` powers off
  as DPMS does, then `dcp_comp_unbind` shuts AFK down on `0x20` and
  `0x28` and sends `A472` with 0 once more (`iomfb_shutdown`). It shuts
  nothing of RTKit down: the RTKit instance is freed with the component's
  resources. E.
- **The RTKit restart of R5** (`rtkit.rs`). The bind makes a new RTKit
  instance, and its `apple_rtkit_wake` sends `INIT` to a coprocessor that
  is on. Linux's wake refuses to run while its own instance thinks the
  coprocessor runs, so such an `INIT` comes from a new instance of the
  AP's side, which waits for the endpoint map. The coprocessor starts the
  conversation again with `HELLO`, its context lost (D). Before this card
  it answered `ON` at once, and the driver would wait 1 s for an `EPMAP`
  and fail its bind with "Failed to boot RTKit" (F1). A wake from `IDLE`
  is still only acknowledged.
- **The IOMFB state across the restart** (`Rtkit::epoch`,
  `Asc::follow_epoch`, `Iomfb::forget_conversation`). Each loss of
  RTKit's context counts up an epoch: a start or stop of the CPU, a
  `HELLO` after a wake, `SLEEP`, `QUIESCED` and `OFF`. When the epoch
  changes the DCP's IOMFB ends its conversation: the shared memory, the
  calls in progress, the swaps owed and the `D589` in flight go, so that
  nothing is written into memory the AP freed. The display's power, mode,
  scene and last swap ID stay. AFK's endpoints forget theirs. The next
  `SET_SHMEM` starts a new conversation on the same display. E.
- **The teardown of AFK's service** (`afk.rs`). At `SHUTDOWN` the DCP
  posts a teardown report (`TYPE_NOTIFY`, `CAT_REPORT`, sub type `0x32`)
  on the service's channel before `SHUTDOWN_ACK`, so the driver's
  `dcpavserv_teardown` forgets the DP-AV service and the bound driver
  takes the next announce (F2). E.
- **The snapshot.** The power is in IOMFB's section. A section from before
  this card restores with the display on. RTKit's epoch is in its section,
  and a section without it restores as 0.

## Findings

- **F1. An unbind sends no RTKit shutdown.** `dcp_comp_unbind` frees the
  RTKit instance without `apple_rtkit_shutdown`, and the bind's
  `apple_rtkit_wake` sends `INIT` while the model is `ON`. The model's
  answer of `ON` without `HELLO` would leave the new instance waiting for
  the endpoint map.
- **F2. AFK has to tear its service down.** The first seam run passed but
  logged "DCPAVSERV: unit 0 already exists" and "copy_edid failed: -110"
  after the bind: `dcp->dcpavserv` outlives the component and is cleared
  only by a teardown report of the firmware. Without it the bound driver
  ignores the new announce and waits 1 s for the EDID. The second run, with
  the teardown, logs neither.
- **F3. The power off needs its clear swap answered at once.** The driver
  waits 50 ms for the acks of the clear swap's `A407` and `A408` and marks
  the DCP crashed otherwise. The model acks each call in the write that
  sends it, so the wait never runs out.

## The proofs of the row

### P3: the power calls, the restart and the state through the DCP's registers

`vmlab-hv-devices`, the AP's side held as the driver holds it:

- `apple::iomfb::tests::dpms_off_blacks_the_display_and_on_brings_the_picture_back`:
  `A472` with 0 makes the display black at 1280x720 and keeps the scene,
  which `A472` with 1 shows again. Then the driver's power off with a swap
  owed: `A467` answers the client and drops it, and no `D589` follows. The
  driver's power on, and the next flush brings the surface back and
  completes at the blank.
- `apple::iomfb::tests::an_unbind_and_a_bind_restart_rtkit_and_keep_the_display`:
  the power off, `iomfb_shutdown`, a swap owed of the old conversation,
  then `RUN` written again and `INIT`: the DCP answers `HELLO`, its epoch
  counts up, IOMFB has no shared memory, no call and no swap owed, keeps
  mode 2 and stays off, and a blank writes nothing into the old memory.
  RTKit boots again, `SET_SHMEM`, the power on and a flush bring the
  picture back in mode 2, and its swap completes.
- `apple::iomfb::tests::a_snapshot_keeps_the_power`: a DCP saved while off
  restores off and black, and a section without `off` restores on.
- `apple::rtkit::tests::a_wake_while_on_starts_the_conversation_again`:
  the test coprocessor answers a wake while on with `HELLO`, forgets its
  endpoints and buffers until the boot again, and the epoch counts the
  wake, sleep and a stop of the CPU, but not idle.
- `apple::afk::tests::a_shutdown_forgets_the_buffer_and_init_starts_again`
  (Z28's test, changed): the AP's worker sees the teardown of the DP-AV
  service before `SHUTDOWN_ACK`.

`cargo test -p vmlab-hv-devices --lib apple::` at `c4a3e28a` (before the
AFK teardown) on helios: 181 passed, 0 failed. The AFK change is covered by
the `just ci::check` of the last commit.

### Seam: DPMS off and on, and `apple-drm` unbound and bound again

`dpms_and_an_unbind_and_bind_of_appledrm_each_return_the_picture`
(`s1_apple.rs`, `just asahi-z27`), as a release build with m1n1 v1.9.9 and
the fork at `asahi-7.3.4-2` of the stage `z26` (Z26's input), on
`cpu_model = "apple-m1"` at 8 vCPUs with the display `apple-boot-fb`.
`DRM_APPLE` is built in, so `appledrm` is removed and loaded again as an
unbind and a bind of its platform driver `apple-drm` through sysfs: the
same `apple_platform_remove` and `apple_platform_probe` that a module's
removal and load run. The steps:

1. Two lines are written to `/dev/tty1` and read with `tesseract` from a
   1280x720 frame of the display socket.
2. `echo 4 > /sys/class/graphics/fb0/blank` (DPMS off through fbdev):
   the log gets `dcp_poweroff() done`, and the frame turns black at
   1280x720.
3. `echo 0 > /sys/class/graphics/fb0/blank`: `dcp_poweron() starting`,
   and the two lines are read again from the frame.
4. `echo soc:display-subsystem > /sys/bus/platform/drivers/apple-drm/unbind`:
   `fb0` is gone and the frame is black.
5. The same name to `.../bind`: "DCP booted" a second time, `fb0` is
   `appledrmfb` at `1280,720` again, and a line written to `/dev/tty1`
   after the bind is read from a 1280x720 frame.

The log has no "Failed to boot RTKit", "already exists", "copy_edid
failed", "Timed out shutting down AFK", "wait for power timed out",
"setPowerState(0) timeout", "swap failed", "swap_clear failed",
"set_digital_out_mode timed out" or unknown callback, and vmlab-hv's log no
undefined register or instruction. The test passed in 5.1 s at
`695156d5` (the branch's `dd5a4666` built from a clone on helios). Linux,
from that run:

```
[    2.236751] apple-dcp 231c00000.dcp: DCP booted
[    2.387747] apple-dcp 231c00000.dcp: dcp_poweron() starting
[    3.059787] apple-dcp 231c00000.dcp: dcp_poweroff() done
[    3.149597] apple-dcp 231c00000.dcp: dcp_poweron() starting
[    3.592488] apple-dcp 231c00000.dcp: dcp_poweroff() done
[    3.703489] apple-dcp 231c00000.dcp: DCP booted
[    3.850106] apple-dcp 231c00000.dcp: dcp_poweron() starting
```

Z26's seam, run beside it in the same build, passed too (both in 18.4 s).

## Shared interfaces changed

- `vmlab-hv-devices`: `apple::rtkit::Rtkit::epoch` and the field
  `RtkitState::epoch` are new. `apple::iomfb::Iomfb` has `powered()` and
  `forget_conversation()`, and the constant `ABORT_CLIENT` is new.

## Open

- `A422` set_matrix is still acked with zeros (Z30).
- A real suspend of the machine: the driver keeps the DCP's power domain on
  across a suspend (`device_set_wakeup_path`) and sends it nothing, so the
  model has nothing to do there yet.

## Sources read

W5 at `asahi-7.3.4-2`: `drivers/gpu/drm/apple/dcp.c` (`dcp_poweron`,
`dcp_poweroff`, `dcp_comp_bind`, `dcp_comp_unbind`, the platform remove,
shutdown, suspend and resume), `iomfb_template.c` (`iomfb_poweron`,
`iomfb_poweroff`, `iomfb_sleep`, `iomfb_shutdown`, `iomfb_flush`,
`dcpep_cb_swap_complete`), `iomfb.h` (`dcp_set_power_state_req`, `_resp`,
`iomfb_abort_swaps_dcp_req`, `_resp`, `io_user_client`,
`iomfb_last_client_close_req`, `dcp_set_parameter_dcp`), `apple_drv.c`
(`apple_crtc_atomic_enable`, `apple_crtc_atomic_disable`,
`apple_drm_uninit`, the driver's name), `afk.c` (`afk_shutdown`, the
teardown report) and `epic/dpavservep.c` (`dcpavserv_init`,
`dcpavserv_teardown`), and `drivers/soc/apple/rtkit.c` (`apple_rtkit_wake`,
`apple_rtkit_boot`, `apple_rtkit_free`, `apple_rtkit_shutdown`, the wait of
1 s). Read for facts under D3, nothing copied. No Apple file and no Apple
device tree (C2).
