---
slug: phase-macos-m1-ms6
kind: verification
created: 2026-12-18
card: 2762
---

# MS6 of phase macos-m1: the display under Apple's driver

The report of the cards YC1 to YC9 of the section "MC16" of `DESIGN.md`.
Each card adds its section. The codes are those of the design.

By V6 and MD10 this report holds names, counts, addresses of the model's
map and interrupt numbers of the open trees. It holds no value of a
property of the user's tree and no byte of an Apple file.

## YC3. The second display coprocessor (card #2762)

The row YC3: `dcpext`, `dispext0` and their two DARTs on the map as a
second instance of the same model, with no display connected and no mode
(YD7, YA3). No boot of macOS was needed and none was made. Every fact
below is *measured* on helios on 2026-12-18, as the account vmlab, in the
checkout `co/card-2762`.

### What was built

- **YB1. The map.** The machine `apple` places three more devices
  (`apple::map`, `second_display_parts` of `vmlab-hv-vmm`). The addresses
  and the interrupts are those of T4 (`t8103.dtsi` at `asahi-7.3.4-2`:
  `dcpext`, `dcpext_mbox`, `dcpext_dart`, `dispext0_dart`).

  | Device | Address | AIC interrupts | Model |
  |---|---|---|---|
  | `dcpext`, the ASC and its mailbox at +0x8000 | 0x2_71c0_0000 | 466 to 469 | `Asc::dcp_without_display` |
  | `dart-dcpext` | 0x2_7130_c000 | 481, shared | `Dart`, stream 0 is the coprocessor's DMA |
  | `dart-dispext0` | 0x2_7130_4000 | 481, shared | `Dart` |

  `dispext0` itself is the display pipe behind `dart-dispext0`. As for
  `disp0`, the model has no register block for it: the display is what
  the coprocessor's IOMFB shows, and here that is nothing.
- **YB2. The check of the user's tree (V4).** `model_map` expects
  `/arm-io/dart-dcpext` and `/arm-io/dart-dispext0` at their addresses, as
  it does for the first pair. The two coprocessor nodes are not checked,
  for `dcpext` as for `dcp`: which entry of their `reg` is the ASC is in
  no open text for the ADT. YC6 checks the names against the user's tree.
- **YB3. The second instance.** `Asc::dcp_without_display` is `Asc::dcp`
  with one fact changed, `Iomfb::without_display`. RTKit, the mailbox, the
  four endpoints (`0x20`, `0x23`, `0x28`, `0x37`), AFK and the snapshot
  are the same code. The system log line of the coprocessor says "the
  second DCP", so a kernel log tells the two apart.
- **YB4. What "no display" changes** (all mark D: no text records a real
  firmware with nothing connected):
  - IOMFB's boot is `D120` with its nested calls and then the ack of
    `A401`. No `D126` to `D128`, so no mode, and no hotplug.
  - `A412` names no mode and returns 1. `A408` refuses a swap with status
    1, keeps no scene and owes no `D589`. Nothing is sent at a vertical
    blank.
  - The scanout is empty, with the power on or off. The machine wires it
    to no display.
  - `disp0-service` on `0x23` answers the hotplug question with not
    connected, no timing mode and no colour mode, and refuses a mode set,
    a surface and a swap with the EPIC error.
  - The DP-AV service on `0x28` is announced and has no EDID: the copy
    call gets the EPIC error.
- **YB5. The DARTs hold the state of a power-on.** The boot stage leaves
  no stream of the second pair translating and writes no table for them.
  What the DART driver of 13.5 asks of the four display DARTs is YC6
  (YA1, YD6), where the boots stop today.
- **YB6. Our own ADT is unchanged.** The tree of the m1n1 path does not
  name the four nodes. m1n1 v1.9.9 reads `/arm-io/dcpext` when the Linux
  tree has the alias `dcpext` (`dt_reserve_dcpext_firmware` of
  `src/kboot.c`), reserves firmware memory from the node and bails when
  that fails. So adding the nodes there would change the boots of
  `asahi:`, which the row forbids. On the macOS path the user's tree
  names the nodes, and the devices answer at the addresses it gives.

### The proof

P3, as scripts through the coprocessor's registers, with the AP's side
held as Linux's `apple-dcp` holds it (the harness of `asahi:Z25` and
`asahi:Z28`):

| Test | Crate | What it proves |
|---|---|---|
| `the_second_dcp_boots_its_rtkit_by_the_script_of_the_first` | `vmlab-hv-devices`, `apple::iomfb` | The RTKit boot: `HELLO`, the endpoint map, the buffers, the power states, the four endpoints started, its own line in the system log. No mode. |
| `the_second_dcp_boots_iomfb_with_no_mode_and_no_hotplug` | the same | The IOMFB boot: `A401`, `D120`, the six nested calls, the ack, and nothing after. `A412` returns 1, the swap is refused, four vertical blanks send nothing, the scanout stays empty, and a snapshot keeps the conversation. |
| `the_second_dcp_announces_its_services_and_reports_no_display` | `vmlab-hv-devices`, `apple::afk` | The three AFK services start and announce. No EDID, no hotplug, no modes, every set refused. |
| `the_second_dcp_waits_for_run_on_its_mailbox_behind_aic_irqs_466_to_469` | `vmlab-hv-vmm`, `apple` | The map: the ASC on its four AIC lines, the first DCP untouched, both DARTs at their addresses with no stream, the reset, the snapshot, and a snapshot from before the card. |
| `the_map_has_every_modelled_device_at_a_fixed_address` | `vmlab-hv-vmm`, `apple::macos_tree` | The two DART nodes are in the map that V4 checks. |

The four new tests and the changed one pass at `d18de94be`:
`cargo test -p vmlab-hv-devices --lib apple::` gave 717 passed, 0 failed,
1 ignored, and `cargo test -p vmlab-hv-vmm --lib apple::` gave 115 passed,
0 failed. `just ci::check` exited 0 on the same commit.

### Seam: the boots of `asahi:` pass unchanged

On a release build of `d18de94be`, with the inputs of the cache of
`ci::hv-gate` (m1n1 v1.9.9 and the kernels of Z17, Z23, Z24 and Z26),
each seam of `s1_apple` passed, one at a time:

| Seam | Row | Shell |
|---|---|---|
| `the_text_console_shows_on_the_boot_framebuffer_and_keys_typed_on_the_usb_keyboard_arrive` | Z17 | 3.0 s |
| `the_asahi_fork_kernel_reaches_the_shell_at_el2_with_the_dcp_disabled_under_the_13_5_identity` | Z23 | 3.1 s |
| `the_dcp_binds_and_boots_its_rtkit_behind_the_display_darts_and_memory_of_the_boot_stage` | Z24 | 3.7 s |
| `the_dcp_boots_iomfb_and_hdmi_a_1_is_connected_with_the_modes_of_ours` | Z25 | 3.3 s |
| `the_dcp_sets_the_mode_shows_the_console_on_appledrm_and_a_snapshot_restores_the_picture` | Z26 | 4.1 s |
| `dpms_and_an_unbind_and_bind_of_appledrm_each_return_the_picture` | Z27 | passed |
| `the_dcp_serves_afk_and_the_edid_of_ours_reads_back_from_sysfs` | Z28 | 3.6 s |
| `m1n1_sets_the_mode_through_the_dcp_and_linux_boots_the_dcp_after_it` | Z29 | 3.5 s |
| `linux_reaches_the_initramfs_shell_at_1_2_and_8_vcpus_and_a_watchdog_reboot_comes_back` | G1 | 2.5 s at 1 vCPU |

No test was changed for them. The seam of Z30 (the Wayland desktop) was
not run: its input is built by `just asahi-z30` and is not in the gate's
cache. It uses the first DCP alone, as the eight above do.

### Open

- **YO1.** Every answer of YB4 is ours. Whether Apple's driver goes on
  with a `dcpext` that sends no hotplug and no mode is YU1 and YU7, which
  YC7 settles on the trace of the booted kernel.
- **YO2.** The carveout that iBoot maps for `dcpext` (m1n1 names region
  73 for the T8103) is not built: `/chosen/carveout-memory-map` is still
  the pending row of V3l. It belongs to YC6 with the tables of the second
  pair.
- **YO3.** The second coprocessor's node is not in V4's map (YB2).

### Sources read

T4 at `asahi-7.3.4-2`: `arch/arm64/boot/dts/apple/t8103.dtsi` (the four
nodes of the second display, their `reg` and interrupts) and
`t8103-pmgr.dtsi` (the two power states). T2, m1n1 v1.9.9: `src/kboot.c`
(`dt_reserve_dcpext_firmware`, the reserved regions of `dcpext`),
`src/display.c` and `src/dcp_iboot.c` (the service name of the display
interface is the same on a `dcpext`). The model: `apple/iomfb.rs`,
`afk.rs`, `afk/disp0.rs`, `asc.rs`, `rtkit.rs`, `dart.rs`. No Apple file
was opened.
