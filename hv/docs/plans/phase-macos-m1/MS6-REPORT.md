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
