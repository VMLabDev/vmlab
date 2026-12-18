---
slug: phase-macos-m1-ms6
kind: verification
created: 2026-12-18
card: 2761
---

# MS6 of phase macos-m1: the display coprocessor under Apple's driver

The report of stage MS6, a section for each card of the MC16 list in
`DESIGN.md` (YC1 to YC9). By V6 and MD10 it holds names, tags, counts and
sizes. No Apple file was opened for any of it, and macOS was not booted.

## YC1. The whole IOMFB table of 13.5 (card #2761)

**What was built.** `hv/crates/vmlab-hv-devices/src/apple/iomfb/table.rs`
holds every method that T2 names at 13.5: 53 calls of the AP and 74
callbacks of the DCP, each with its tag, T2's name, the object of the
firmware that owns it and the lengths of its input and its output. The
model in `iomfb.rs` reads it for three things:

- **Y1F1. The log names every call.** Each call is a debug line with its
  tag, its name and both lengths. The callbacks the model makes and the
  acks carry the name too. This is the tag log that YU5 and YU6 ask for.
- **Y1F2. A length that disagrees is logged.** A call whose input or
  output length is not the table's gets one warning for each tag in a
  conversation, with both pairs of lengths. The answer does not depend on
  it: the call is answered as before.
- **Y1F3. A named call with no answer.** A call that T2 names and the
  model has no answer for gets zeros and one warning with its name. A tag
  outside the table gets zeros and the warning it had before. One line for
  each tag, since a swap comes 60 times a second.

**The source and how to read it again.** T2 is m1n1 v1.9.9 (MIT),
`proxyclient/m1n1/fw/dcp/ipc.py`, at its default version 13.5. The sizes
are *measured* by loading the module and taking the size of the input and
the output layout of each method (the Python package `construct`). The
file pads each side of a packet to four bytes. The six methods of
`MemDescRelay` appear a second time under a class method of the module:
they are counted once. The sums over the table are 14,848 and 7,616 bytes
(calls, input and output) and 19,936 and 1,032 bytes (callbacks), and a
test pins them.

```sh
git clone --depth 1 --branch v1.9.9 https://github.com/AsahiLinux/m1n1.git m1n1
# With m1n1/proxyclient on the module path and `construct` installed:
#   from m1n1.fw.dcp import ipc
#   for each class of ipc that is an IPCObject, for each attribute that is
#   an ipc.Method and whose name is a tag: in_struct.sizeof(), out_struct.sizeof()
```

**The getters of YD3.**

| Tag | T2's name | The answer | Mark |
|---|---|---|---|
| `A442` | display_width | The active width of the mode | from the mode |
| `A443` | display_height | The active height of the mode | from the mode |
| `A444` | get_display_size | The width, then the height | from the mode |
| `A414` | get_display_area | The width in the low half of its eight bytes, the height in the high half, a return of 0 | D: no text gives the layout |
| `A413` | get_digital_out_state | 1 while the display is on, 0 after an `A472` with 0, a return of 0 | D: no text gives the values |
| `A353` | get_system_type | 0 | D: no text gives a value |
| `A473` | isKeepOnScreen | false | D: no text gives the meaning |
| `A037` | get_dfb_info | Zeros | D: the model has no default framebuffer surface |
| `A038` | get_dfb_compression_info | Zeros | D: as `A037` |

The mode is the one of the last `A412`, and the preferred mode before it.
The scene has the mode's size (`Iomfb::set_mode`), so the mode is the one
source. The card asked for all nine "from the mode and the scene". For
the last four that is not possible: T2 and T4 give each a name and a
layout and no meaning, and neither the mode nor the scene holds a system
type or a default framebuffer. They answer zeros on purpose and without a
warning. The trace of YC7 (YU6, YU8) is what can correct the five rows
with mark D.

**The return codes.** `A410` set_display_device returns 0: T2's
experiment asserts 0 for an external display and 2 for a panel, and the
display of the model is external (`A411` answers 0). `A419`
get_gamma_table returns 2 after the table, which comes back as it went:
the experiment asserts 2 for both kinds of display and gives the code no
name.

**Findings.**

- **Y1F4. T2 and T4 agree on the lengths of every call that Linux
  makes** (*measured* on helios on 2026-12-18). Three boots of the fork's
  Linux (the seams of `asahi:` Z25, Z26 and Z27) with vmlab-hv's own log
  kept: no warning of a length and no call without an answer.
- **Y1F5. The model's own callbacks differ from T2 in five lengths.**
  `D120`, `D126`, `D127` and `D128` have an output of one byte, which is
  what Linux reads, where T2 has four after its padding. `D589` has an
  input of 0x6d7 bytes, Linux's record, where T2 has 0x6f0. This card
  leaves the callbacks as they are, so that the packets under Linux do not
  change. YC2 owns the callbacks and should decide the five. A test names
  them, so a change of either side shows.
- **Y1F6. `A103` get_config_frame_size is a getter that YD3 does not
  list.** It answers zeros with the warning of Y1F3. By its name it reads
  back what `A104` set, which the model does not keep.

**Proof.** P3, in `iomfb/tests.rs`, through the DCP's registers as the
other scripts of the file:

| Test | What it holds |
|---|---|
| `the_whole_table_is_t2s_53_calls_and_74_callbacks` | The counts, the order, each tag once, the padding, the sums of T2's sizes, the lookup |
| `the_models_table_lies_inside_the_whole_one_with_t2s_sizes` | Every call and callback of the model is in the table, the model's layout sizes are T2's, and Y1F5 |
| `the_getters_of_the_size_answer_from_the_mode` | `A442`, `A443`, `A444`, `A414` before and after a mode set |
| `the_digital_out_state_follows_the_power` | `A413` over `A472` |
| `a410_returns_0_and_a419_returns_2_for_an_external_display` | The two return codes |
| `the_getters_with_no_fact_answer_zeros_without_a_warning` | `A353`, `A473`, `A037`, `A038` |
| `a_length_that_disagrees_and_a_call_with_no_answer_are_noted_once` | Y1F2 and Y1F3, and every call of the table answered with the output length it was given |

**The boots of `asahi:` G3 pass unchanged** (*measured* on helios on
2026-12-18, in the work folder `b2761`, no test changed). The seven seams
of `s1_apple` that boot the fork's Linux or m1n1 on the DCP, each 1
passed and none skipped: `the_dcp_binds` (Z24), `the_dcp_boots_iomfb`
(Z25), `the_dcp_sets_the_mode` (Z26), `dpms_and_an_unbind` (Z27),
`the_dcp_serves_afk` (Z28), `m1n1_sets_the_mode_through_the_dcp` (Z29)
and `a_wayland_desktop_on_the_dcp` (Z30, `just asahi-z30`). Z24 to Z29
ran on the built inputs of the gate (`asahi-g1.sh`), and Z30 was built in
the work folder.

## YC4. The EPIC endpoints of a DCP that the model lacks (card #2763)

Every fact is *measured* on helios on 2026-12-18, as the account vmlab,
in the work folder `b2763`, unless it says otherwise. No macOS was booted.

### What the card built

- **The list in the machine description.** `apple_dcp_endpoints`
  (`vmlab-hv-proto`, `machine.rs`) names the EPIC endpoints that the DCP
  has beside the four it serves. The values are the names that T2's tracer
  gives the eleven endpoints of YD2 that the model lacks: `test` (`0x21`),
  `dcpexpert` (`0x22`), `dpavctrl` (`0x24`), `dcpav-power` (`0x25`),
  `dpsac` (`0x26`), `dpdev` (`0x27`), `av` (`0x29`), `dptxport` (`0x2a`),
  `hdcp` (`0x2b`), `cb-ap-to-dcp-service` (`0x2c`) and `remotealloc`
  (`0x2d`). The list is empty by default and stays off the wire then.
  Validation refuses an endpoint named twice, a name outside the eleven
  (the four of the model included), and the list on a machine that is not
  `apple`. vmlab's composer writes an empty list: card YC7 turns endpoints
  on.
- **What a listed endpoint does** (`vmlab-hv-devices`, `apple/afk.rs`,
  `Service::Unserved`, and `Asc::dcp_with`). It is in the endpoint map
  that RTKit gives the AP. AFK starts on it as on the endpoints of
  `asahi:Z28`: `INIT`, `GETBUF`, the two rings, `START_ACK`. Then it
  announces one service on channel 0. Every command gets a reply with the
  return code `0xe00002c7`, the code that the other services of the model
  give for what they do not serve (mark D). The DCP reads and writes
  neither buffer of such a command. A command too short to name its two
  buffers gets a reply of the return code alone. `SHUTDOWN` gives the
  teardown report and `SHUTDOWN_ACK`, as on the other endpoints.
- **The name of the announce.** T2's tracer gives each endpoint a name,
  and on five endpoints it also names the service that it looks for, which
  it finds by the `EPICName` of the announce. On those five the model
  announces that service with `EPICName`, `EPICUnit = 0` and
  `EPICProviderClass = vmlab-hv,<endpoint>`: `dcpav-controller-epic` on
  `dpavctrl`, `dcpdp-device-epic` on `dpdev`, `dcpav-audio-interface-epic`
  on `av`, `dcpdptx-port-epic` on `dptxport` and
  `dcpdptx-hdcp-auth-session` on `hdcp`. On the other six the announce
  carries the endpoint's name and no properties, as the system service
  does. What the real firmware announces on those six is in no text (mark
  D, and a part of YU1).
- **An endpoint that is not listed** is not in the map. A start of it is
  refused by RTKit with a warning, and a message to it gets no answer.
  This is the behaviour of before the card.
- **The snapshot.** The DCP's section names the endpoint number of each
  AFK state (`afk_endpoints`). A restore puts each state on the endpoint
  of its number, and refuses a section with an endpoint that the
  coprocessor lacks. A section from before the card names none and
  restores by position, as before.

### What is not built, and why

- The list says which endpoints exist. It has no way to put an endpoint in
  the map without its announce. Whether Apple's driver goes on when an
  endpoint is in the map and announces nothing is YU1, and card YC7 can
  add that when a trace asks for it.
- No endpoint here serves a command. A command that Apple's driver needs
  an answer to shows in vmlab-hv's log at the level info, with the
  endpoint, the sub type and the two lengths.

### P3: the AFK conversation of `asahi:Z28` on each endpoint

The AP's side of `afk/tests.rs` is the one of `asahi:Z28`: it holds an
endpoint as Linux's `apple-dcp` does, through the DCP's registers. The
tests of this card use it on the listed endpoints. All run in
`just ci::check`.

| Test | What it proves |
|---|---|
| `each_listed_endpoint_starts_announces_its_service_and_refuses_every_command` (`afk/tests.rs`) | On each of the eleven: the start to `START_ACK`, the announce with the name above (and `EPICName` at unit 0 on the five), then seven commands of different sub types and buffers, each answered with the EPIC error under the command's tag, the AP's receive buffer untouched, and the short command answered with the return code alone. The DP-AV service still gives the EDID and the system service its announce beside them. |
| `the_map_holds_the_four_endpoints_unless_the_description_lists_more` | Without a list the map is `0x20`, `0x23`, `0x28`, `0x37`, and none of the eleven takes a start or answers `INIT`. A list of two, in any order and one named twice, gives those two. All eleven give the 15 endpoints of YD2. |
| `a_listed_endpoint_goes_on_through_the_ring_wrap_and_starts_again_after_a_shutdown` | 400 commands on one endpoint, so both rings wrap. `SHUTDOWN` gives the teardown and `SHUTDOWN_ACK`, and a new `INIT` gives a new announce. |
| `a_snapshot_keeps_each_listed_endpoint_by_its_number` | A section restores on a DCP of the same list and on one with more endpoints, each state on the endpoint of its number. A DCP that lacks an endpoint of the section refuses it. A section of before the card restores on a DCP with a list. |
| `apple_dcp_endpoints_stay_off_the_wire_when_empty_and_go_by_name` (`vmlab-hv-proto`, `tests/wire.rs`) | The field is absent when empty, each endpoint goes by its name, and the names of the four endpoints of the model are refused. |
| `the_dcp_maps_the_endpoints_that_the_description_lists` (`vmlab-hv-vmm`, `apple/tests.rs`) | Validation, and the assembled machine: the map that the DCP at its address gives over the bus holds the listed endpoints. |

The tests of `asahi:Z28` and `asahi:Z29` in the same file pass unchanged
but for two lines: the two tests that build a section of an older DCP now
also remove the new key `afk_endpoints` from it.

### The boots of `asahi:` G3

The six seams of the DCP (`asahi:` Z24 to Z29), `s1_apple.rs` on the
release build of commit `038b6005` with the built inputs of the gate
(`b2763/seams.sh`):

| Seam | Result | Result with all eleven endpoints listed |
|---|---|---|
| `the_dcp_binds` (Z24) | ok | ok |
| `the_dcp_boots_iomfb` (Z25) | ok | ok |
| `the_dcp_sets_the_mode` (Z26) | ok | ok |
| `dpms_and_an_unbind` (Z27) | ok | ok |
| `the_dcp_serves_afk` (Z28) | ok | ok |
| `m1n1_sets_the_mode_through_the_dcp` (Z29) | ok | ok |

The first column is the proof that the row asks for: the tests write the
description without the list, so the DCP is the one of before. The second
column is an addition. A wrapper in the work folder (`b2763/hv-list`) adds
the eleven names to the description that each test hands vmlab-hv, 6 times
in 6 runs. Linux's `apple-dcp` and m1n1 take the map of 15 endpoints,
start the ones they know and boot as before. This proves that the larger
map does no harm to the two open clients. It does not prove the eleven
services against a client, because no open client starts them: that is
card YC7.

The seam of `asahi:Z30` (the Wayland desktop) was not run. It needs a
build of its kernel and its user space, which the gate's inputs do not
hold, and its DCP is the same code as in the seam of Z26.

### `just ci::check`

The gate ran on helios through `stc check card-2763` on the last pushed
commit of the branch. The commit, the exit code and the pass counts are
in the result of the card, since a commit cannot name itself.
