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

## YC2. The callbacks a display firmware leads with (card #2771)

The row YC2: the model can make the callbacks of YD4 a, b, c and h, and a
list in the machine description says which and in what order. No boot of
macOS was needed and none was made. Every fact marked *measured* is from
helios on 2026-12-19, as the account vmlab, in the checkout
`co/card-2771` at `b5807dff9` and the work folder `b2771`.

### What was built

- **Y2B1. 31 more callbacks.** The model made 5 (`D120`, `D126`, `D127`,
  `D128`, `D589`). It can now make 36, each under T2's tag and name
  (`V13_5.callbacks` of `apple/iomfb.rs`, the packets in
  `apple/iomfb/lead.rs`):

  | Group of YD4 | Callbacks | New |
  |---|---|---|
  | a, the services | `D108` to `D113`, `D100`, `D206`, `D207` | 9 |
  | b, the boot and the power | `D000`, `D001`, `D002`, `D121`, `D122`, `D574`, `D577`, and `D120` | 7 |
  | c, what is published | `D552`, `D561`, `D563`, `D565`, `D567`, `D102`, `D104`, `D107`, `D413`, `D414`, `D415`, `D404`, `D406`, `D300`, and the transfer `D126` to `D128` | 14 |
  | h, hotplug | `D576` | 1 |
  | f, the end of a swap | `D589` | 0 |

- **Y2B2. The list.** `dcp_callbacks` of the machine description
  (`vmlab-hv-proto`, `MachineDescription`): the tags of the callbacks, in
  the order in which the model makes them inside `A401`. Empty is the
  default and stays off the wire, so the description and the snapshot
  digest of a machine from before the card are what they were. Validation
  refuses, by name, a tag the model cannot make, a tag named twice, and a
  transfer that is not `D126`, `D127`, `D128` side by side. A machine
  that is not `apple` refuses the setting. The list is the machine's and
  not the snapshot's: a snapshot is restored against the same list, as
  against the rest of the description. Both coprocessors take the same
  list.
- **Y2B3. The default is today's.** With no list the model makes the 5
  callbacks with the packets it always sent, byte for byte: the seams of
  `asahi:` below ran with no test changed.
- **Y2B4. When each is made.** Every callback of the list is made once
  inside `A401`, at its place in the list, as `D120` always was. Five
  belong to an event:

  | Callback | When |
  |---|---|
  | `D001` did_power_on_signal | Inside `A401` when the display is on, and after every `A472` that turns it on |
  | `D002` will_power_off_signal | After every `A472` that turns it off |
  | `D577` powerstate_notify | Inside `A401` and after every `A472`, with the power |
  | `D563` setProperty_int | Inside `A401` and after every `A412` that names a mode, with the timing mode ID |
  | `D589` swap_complete_ap_gated | At a vertical blank, for a swap. A list without it completes no swap |

  The callbacks of an event follow the ack of their call, one at a time
  on the asynchronous context, where `D589` goes. A snapshot keeps the
  ones that wait, and a new conversation drops them.
- **Y2B5. With no display** (the second DCP of YC3) groups c and h are
  not made: no dictionary, no property and no hotplug. The services, the
  boot and the power are made as on the first.
- **Y2B6. The log.** A machine with a list says so once for each
  coprocessor ("leads with 36 callbacks" and the tags). Each ack of a
  callback is a debug line with the tag, T2's name and the first bytes of
  what the AP answered. A callback that an open client answers with true
  warns when the answer is false.

### What each packet carries

The layouts are T2's (`ipc.py` at 13.5): a key is 0x40 bytes with a
terminator, a dictionary is 0x1000 bytes of the `0xd3` format, the object
of a service property is a four-character code with its bytes reversed,
and a pointer argument adds one byte, after all the arguments, that says
whether it is null. Each side is padded to four bytes.

| Callbacks | The input | Mark |
|---|---|---|
| `D000`, `D001`, `D002`, `D100`, `D108` to `D113`, `D121`, `D122`, `D206`, `D207` | Nothing | from T2 |
| `D574` powerUpDART | One bool: true | D |
| `D577` powerstate_notify | Two bools: the power, and false | D |
| `D576` hotPlug_notify_gated | The number 1, connected, and the block of 0x4c bytes as zeros | D: no text describes the block |
| `D563` setProperty_int | The key `DPTimingModeId` and the timing mode ID | from T2's experiment, which waits for it |
| `D552`, `D561` setProperty_dict | The key `DisplayAttributes` and the dictionary that `D126` to `D128` carry under that key | D |
| `D413` sr_setProperty_dict | The object `IOMF`, then as `D552` | D |
| `D565`, `D415`, `D104` | The key `vmlab,connected` and true (`D415` behind the object) | D |
| `D102`, `D414`, `D404`, `D406` | The key `vmlab,modes` and the count of modes (the last three behind the object) | D |
| `D567` setProperty_str | The key `vmlab,display` and the string `vmlab` | D |
| `D107` removeProperty | The key `vmlab,removed` | D |
| `D300` pr_publish | Property 0 with the value 0 | D |

One key of group c is a firmware's: `DPTimingModeId`. No text names
another, so the others are ours, and a key of ours starts with `vmlab,`
so that nothing reads it as a fact of a firmware. The record of YC5 has
the names that replace them.

### Findings

- **Y2F1. Linux has a handler for all 36** (T4, the table of
  `iomfb_v13_3.c`) and checks no length (`dcpep_handle_cb` of `iomfb.c`
  says so in a comment). Two handlers call back before they ack: `D100`
  makes `A374` and `D206` makes `A131`, both answered by the model.
- **Y2F2. The five lengths of Y1F5 are decided.** A list is a firmware's
  side of the conversation, so with a list every callback has T2's
  lengths, the five of today too: `D120`, `D126`, `D127` and `D128` an
  output of four bytes, `D589` an input of 0x6f0. With no list they keep
  Linux's (one byte, 0x6d7). The seams ran under both.
- **Y2F3. Every packet is well formed against Linux** (*measured*). With
  the full list on, the desktop of `asahi:Z30` and the six seams of Z24
  to Z29 pass, Linux names no callback unknown, no callback that an open
  client answers with true came back false, and no call of Linux had a
  length that is not the table's.
- **Y2F4. A callback inside `A472` hangs Linux after an unbind**
  (*measured*). The first build made the power's callbacks inside the
  call, before its ack. With the full list the seam of Z27 then hung in
  1 run of 2: Linux's `iomfb_shutdown` sends `A472` and tears RTKit down
  without waiting, the callback inside stays unanswered, the ack of
  `A472` never comes, and after the bind Linux reports "unexpected busy
  command channel" and swaps nothing. So the callbacks of an event are
  made after the ack (Y2B4). T4's one sentence on the order agrees: the
  firmware issues its hotplug callbacks "after" the calls that set the
  power. T2's experiment polls between its mode set and its look at the
  property. With the change the seam of Z27 passed 6 runs of 6 with the
  full list on.
- **Y2F5. The first hotplug changes nothing for Linux.** `D576` inside
  `A401` makes Linux log `cb_hotplug() connected:1`. It then counts the
  connector connected from the modes, as before.

### The proof

P3, as scripts through the coprocessor's registers
(`apple/iomfb/tests/lead_tests.rs` of `vmlab-hv-devices`). The AP's side
answers each callback as Linux's handler of 13.5 does.

| Test | What it holds |
|---|---|
| `a_list_names_the_callbacks_of_the_model_and_their_order` | No list is the 5 of today. The full list is the model's 36, each once. The count of each group. The three refusals by name |
| `the_packets_of_the_card_have_t2s_layouts` | For each of the 31: the bytes of the arguments, a byte for each pointer and the padding give the table's lengths on both sides |
| `linux_answers_every_callback_of_the_full_list` | `A401` makes the 37 packets of the full list in its order with T2's lengths, `A374` nested in `D100`, `A131` in `D206`, the six calls in `D120`. The content of each packet. Then the calls after the boot, a mode set and its `D563`, power off and on with their signals, and a `D589` of 0x6f0 bytes |
| `the_list_says_which_callbacks_and_in_what_order` | A list of three makes those three in its order, and the other way round. No `D589` in the list: no swap is completed and none is owed. The five as a list have T2's lengths, and with no list today's |
| `the_second_dcp_leads_with_the_services_and_the_boot_alone` | Y2B5 |
| `a_boot_with_the_display_off_makes_no_power_on_signal` | A new conversation on a display that is off: no `D001`, and `D577` says off |
| `the_callbacks_of_an_event_follow_the_ack_one_at_a_time` | Y2B4 and Y2F4: the call is acked at once, its callbacks wait behind an unacked `D589` and behind each other, a snapshot keeps them, a new conversation drops them |
| `a_snapshot_inside_the_lead_finishes_it_after_a_restore` | A snapshot inside `D100` restores into a DCP with the same list, which makes the rest in order |
| `dcp_callbacks_names_callbacks_of_the_model_on_an_apple_machine_alone` (`vmlab-hv-vmm`, `apple`) | Y2B2: the machine with the full list assembles, the refusals, another machine's refusal, the digest, the wire without a list |
| `dcp_callbacks_default_to_none_and_keep_their_order` (`vmlab-hv-proto`, `wire`) | The field on the wire |

`cargo test -p vmlab-hv-devices --lib apple::` gave 735 passed, 0 failed,
1 ignored at `b5807dff9`.

### Seam: the fork's Linux with the full list on

The full list of the seam is the 36 tags in an order of ours
(`DCP_FULL_LIST` of `s1_apple.rs`): the services, the boot and the power,
the dictionaries, hotplug, what is published, then the two that only an
event makes.

**The desktop of `asahi:Z30`** (`just asahi-z30`, built in the work
folder, 2 passed and none skipped):

| Test | List | Result |
|---|---|---|
| `a_wayland_desktop_on_the_dcp_flips_both_planes_through_the_matrix_once_for_each_d589` | none, unchanged | 240 page flips, 240 `D589`, 240 swaps, 16.9 ms a flip |
| `a_wayland_desktop_on_the_dcp_with_every_callback_a_firmware_leads_with` | the full list | 240 page flips, 240 `D589`, 240 swaps, 16.7 ms a flip, and the screenshot as before |

The second is the proof of the row. Linux boots to the desktop, sets
1280x720, and the compositor flips both planes 240 times. The acks in
the DCP's log, by callback: 1 each for the services, `D121`, `D122`,
`D574`, `D120`, `D000`, `D576` and thirteen of the published ones, 2 each
for
`D001`, `D577`, `D563`, `D126`, `D127` and `D128`, and 245 for `D589`.
`D002` has none there: the desktop never powers the display off.

**`D002` under Linux** is in the seam of Z27, run once more with the
DCP's debug log kept: power off by DPMS, by the unbind and by
`iomfb_shutdown`. Acks: `D002` 3, `D001` 4, `D577` 8, `D563` 5, `D576` 2
(one for each bind). 23 callbacks went out on the asynchronous context.
No answer of false and no length that disagrees.

**The boots of `asahi:` pass unchanged, and with the full list.** On a
release build of `b5807dff9`, with the inputs of the cache of
`ci::hv-gate`, each seam of `s1_apple` 1 passed and none skipped, one at
a time. No test was changed for the first column. The second has
`VMLAB_HV_TEST_APPLE_DCP_CALLBACKS=full`, which gives every machine of
these tests the full list.

| Seam | Row | No list | The full list |
|---|---|---|---|
| `the_dcp_binds` | Z24 | passed | passed |
| `the_dcp_boots_iomfb` | Z25 | passed | passed |
| `the_dcp_sets_the_mode` | Z26 | passed | passed |
| `dpms_and_an_unbind` | Z27 | passed | passed, 6 runs of 6 |
| `the_dcp_serves_afk` | Z28 | passed | passed |
| `m1n1_sets_the_mode_through_the_dcp` | Z29 | passed | passed |

### Open

- **Y2O1. The order and the time of each callback are ours.** No text
  records a firmware's order before and inside the boot (YU4). The list
  lets YC7 try orders without a change of code, and YC5 records the real
  one. What the list cannot move is Y2B4: the five callbacks of an event,
  and the context they go out on.
- **Y2O2. The published keys and values are ours** but one. YC5 records
  the names, and YU2 and YU3 say which Apple's driver needs.
- **Y2O3. The block of `D576`** is zeros. YU7 asks whether Apple's
  driver needs it to count the display connected.
- **Y2O4. Hotplug is made at the boot alone.** The display of the model
  never goes away, so there is no later `D576`. T4 says a firmware of a
  machine with a panel makes one after each call that sets the power.
- **Y2O5. Groups d, e, f and g are not built**: what the firmware asks
  for, the memory, the other completions and the default framebuffer.
  They are not in this row. A list that names one of them is refused by
  name.
- **Y2O6. vmlab cannot set the list yet.** `dcp_callbacks` is a field of
  vmlab-hv's machine description, and vmlab's own description of a
  `j274` machine leaves it empty. YC7 sets it by hand on its boots.

### Sources read

T2, m1n1 v1.9.9 (MIT): `proxyclient/m1n1/fw/dcp/ipc.py` (the layout of
each callback at 13.5), `manager.py` (what an open client answers),
`proxyclient/experiments/dcp.py` (the property it waits for) and
`fw/common.py` (the key, the code and the dictionary as fields). T4 at
`asahi-7.3.4-2`: `drivers/gpu/drm/apple/iomfb_v13_3.c` (the handler of
each tag), `iomfb_template.c` (the handlers, the hotplug, the shutdown)
and `iomfb.c` (the dispatch of a callback, the busy check of a flush).
The model: `apple/iomfb.rs`, `iomfb/table.rs`. No Apple file was opened.

## YC3. The second display coprocessor (card #2762)

The row YC3: `dcpext`, `dispext0` and their two DARTs on the map as a
second instance of the same model, with no display connected and no mode
(YD7, YA3). No boot of macOS was needed and none was made. Every fact
below is *measured* on helios on 2026-12-18, as the account vmlab, in the
checkout `co/card-2762`.

### What was built

- **YB1. The map.** The machine `apple` places three more devices
  (`apple::map`, `display_parts` and `second_dcp` of `vmlab-hv-vmm`). The addresses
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
- **YB5. The two DARTs are those of card #2757 (MC6v).** That card
  landed while this one was open and places `dart-dcpext` and
  `dart-dispext0` with the first pair, with what iBoot leaves in them
  under a macOS kernel collection. On the m1n1 path they hold the state of
  a power-on. This card adds the coprocessor behind them and takes its
  DMA from stream 0 of `dart-dcpext`.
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
- **YO4.** The getters that YC1 answers from the mode (`A442`, `A443`,
  `A444`, `A414` and the others of YD3) answer on the second DCP as on
  the first: the size of the preferred mode, though no display is
  connected. The merge of the two cards changed neither. What a firmware
  with no display answers there is in no text, and YC7 settles it.

### Sources read

T4 at `asahi-7.3.4-2`: `arch/arm64/boot/dts/apple/t8103.dtsi` (the four
nodes of the second display, their `reg` and interrupts) and
`t8103-pmgr.dtsi` (the two power states). T2, m1n1 v1.9.9: `src/kboot.c`
(`dt_reserve_dcpext_firmware`, the reserved regions of `dcpext`),
`src/display.c` and `src/dcp_iboot.c` (the service name of the display
interface is the same on a `dcpext`). The model: `apple/iomfb.rs`,
`afk.rs`, `afk/disp0.rs`, `asc.rs`, `rtkit.rs`, `dart.rs`. No Apple file
was opened.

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

## YC7. The DCP under Apple's driver on the 13.5 kernel (card #2804)

Unlike YC1 to YC4, this card boots the kernel collection of 13.5 on the
model: the RAM disk of MS4, 8 vCPUs, with dcp and dcpext as YC1 to YC4
built them. Every boot ran on helios under the work folder `b2804`. What
follows holds names, tags, counts, kinds and offsets only.

### The start, before any fix

Apple's display drivers match and start: RTBuddy of DCP and of DCPEXT,
AppleDCPExpert twice and the IOMobileFramebuffer driver of each DCP. No
ASC of a DCP is touched. The framebuffer driver of DCP sleeps on a mutex
in its family, waiting on RTBuddy. No thread sleeps in ApplePMGR or waits
on PMP, so nothing here is for #2802.

### The stops of the chain

Each stop is one commit with its test, in this order. The kernel times
are all in the first 10 to 40 s of host time of each boot.

| Stop | What stopped, and where | Fix (commit subject) | Test |
|---|---|---|---|
| D1 | `RTBuddy(DCP)` firmware load: the nub does not say that iBoot loaded its firmware, a REQUIRE fails | V3ac: `iop-dcp-nub` and `iop-dcpext-nub` take pre-loaded, running, segment-names and segment-ranges of a firmware the boot stage keeps in IbootMemory (`DCP_FIRMWARE_PAGES`) | `the_nubs_of_the_display_coprocessors_say_that_their_firmware_is_loaded` |
| D2 | dart-dcpext: a panic on an unexpected remap of the streams | The DART takes the remap that its node's `remap` names, at every power-on (`Dart::set_boot_remaps`, `apple::dart_remaps`) | `a_boot_remap_is_in_the_remap_registers_at_every_power_on`, `the_remap_of_a_display_dart_node_is_in_its_remap_registers` |
| D3 | `RTBuddy(DCPEXT)` managed state: no answer in 20 s | Both DCPs run, parked, at the handover of a kernel collection, and answer the wake with HELLO (`Asc::running_at_handover`) | `a_dcp_that_runs_at_the_handover_answers_the_wake_with_hello` |
| D4 | `RTBuddy(DCPEXT)`: the DART gives a DVA of 0 | The boot tables of stream 0 of dart-dcp and dart-dcpext map the firmware's code and data pages from bus address 0 | `the_display_darts_hold_the_tables_that_the_tree_names` (extended) |
| D5 | the DCP's syslog write misses: the 13.5 kernel maps pages without an invalidate, so the window of the model has no PTE; the DCP then sends crash_hard (0x22 on endpoint 1) and the kernel panics on a DART error | The DCP, its surfaces and dcpext reach memory by a walk of the DART tables at each access (`DisplayDma::Walk`), as the xHCI and AES already do | `the_dcp_runs_at_the_handover_and_writes_through_the_tables_as_they_are` |
| D6 | the AFK endpoint of the driver panics: the IOP's INIT_ACK names version 0, the kext sends a non-zero version | INIT_ACK echoes the version of the INIT (`afk::INIT_VERSION`) | `init_ack_names_the_protocol_version_of_the_init` |
| D7 | open, see below | none | none |

### D7: the first entry of the RX ring

After D6, RTKit of both DCPs is ON, AFK starts on endpoints 0x20, 0x23
and 0x28, and IOMFB on 0x37 gets its shared memory (offset 0x28000). The
driver then reads the first entry the DCP writes to an RX ring (the
announce of the service) and aborts on the ring buffer check of
AppleDataQueue. Four layouts of the entry failed: the word at +4 of the
header as the buffer size, as 8, as the ring size, and the size of the
entry with its header counted.

A scratch build with no announce at all (not committed) passes the
abort. With the full callback list (36 tags) and all eleven endpoints of
YC4 it runs, for each DCP:

| Tag | Seen on dcp | Seen on dcpext | Answer |
|---|---|---|---|
| A401 start_signal | 4 | 4 | leads the callbacks |
| D108 to D111 | 4 each | 4 each | acked with 1 |
| D112 create_backlight_service | 4 | 4 | acked with 0 |
| D113 | 3 | 4 | acked with 1 |
| D100 | 2 | 3 | the AP answers with A374 |
| A374 vi_set_temperature_hint | 1 | 3 | acked |

It then stops in `rpc_caller_gated` on a link failure of the callee.
That build does not count as a fix: a service that never
announces itself is not the protocol.

The mailbox of the scratch run with the full lists, by device, direction, endpoint and
kind (RTKit type on the system endpoints, AFK type on 0x20 to 0x2d, the
low nibble on 0x37), counts only:

- system endpoints, dcpext: 0x0 from the AP 2/5/6/8/0xb (1, 7, 1, 2, 1),
  to the AP 1/7/8/0xb (1, 1, 2, 1); 0x1, 0x2 and 0x4 one or two each way.
- AFK, each of 0x20, 0x23, 0x28 on dcpext and 0x28 to 0x2d on dcp: from
  the AP INIT 0x80, GETBUF_ACK 0xa1, START 0xa3 once each; to the AP
  START_ACK 0x86, GETBUF 0x89, INIT_TX 0x8a, INIT_RX 0x8b, INIT_ACK 0xa0
  once each.
- IOMFB 0x37: dcp to the AP 1 and 7 of kind 2; dcpext from the AP 1 of
  kind 0 and 8 of kind 2, to the AP 1 and 8 of kind 2.

### The parts marked TR

From traces of the running kernel, not from an open text: the four nub
properties that RTBuddy needs (D1), that dart-dcpext checks the remap of
its node (D2), that the DCP must answer a wake at the handover (D3), that
the firmware must sit at bus address 0 of stream 0 (D4), and the
protocol version the kext sends (D6). The firmware pages and their bus
addresses are values of the model (D), chosen for it.

### Open, for YC8

- **D7.** The layout of a ring entry that Apple's reader takes is in no
  open text (an ST2-kind stop). The operator question: record the real
  firmware's first ring entry on the J293 (YR2 said no recording), go on
  with tries of the fields, or take it from a protocol trace.
- Management message type 0xf, which the DCP flooded at D5, is in no
  open text either.
- The second block of dart-disp0 at 0x231300000 is not modelled; the
  kernel touched it at D5.
- YU1 and YU4 have partial evidence only (the table above). YU2, YU3,
  YU5 and YU6 wait on D7. dcpext gives no display.

### Sources read

T2 m1n1 (`fw/asc/crash.py`, `fw/asc/mgmt.py`, the DCP firmware
reservation from the nub's segment-ranges), the Linux `apple-dcp` driver
for the AFK types, and the YC2 and YC4 tables.

## YC7b: the chain from stop D7 toward the framebuffer service (card #2812)

The 13.5 kernel on the RAM disk of MS4, 8 vCPUs, on helios. Each stop
below has one commit with a test (P3, made-up values). Times are host
time from the start of `vmlab-hv` to the stop. The kernel's own clock was
below 10 s at D7 and was not read at the later stops. The order of the
callbacks was found by tries (YR2 = O2), and the answers follow KX1.

| Stop | What stopped, and where | Host time | Cause and fix | Mark | Test |
|------|-------------------------|-----------|---------------|------|------|
| D7 | The kernel aborts the ring to the AP at the first announce. Its reader loads the 8 bytes at header +0, the write pointer at +0x80 and 4 bytes of the entry, then aborts before it loads the entry's size | 10 to 20 s | The word at header +4 was 0. m1n1 `fw/afk/rbep.py` shows two halves there, 6 and 7. The upper half must be 7 (1 to 6, 8 and 0xf abort). The lower half 0, 1 or 6 passes. `afk::RING_FORMAT` at `RING_FORMAT_AT` | TR for "required", the values from m1n1 | `each_ring_header_names_the_format_of_its_entries` |
| D8 | The IOMFB driver fails its first call inside `D120` (`A373`, context 0, offset 0x10) with a link failure of the callee | 10 s | The model's ack carried the offset and the length above the context, and the driver's code in the panic was that number. An ack names its context and nothing else, as m1n1 and Linux ack. The output is written where the AP wrote the call. `iomfb::ack` | TR | `the_ack_of_a_call_names_its_context_and_nothing_else` |
| D9 | RTBuddy's NMI watchdog on DCPEXT, after 10 warnings of a ping timeout | 37 s | RTBuddy sends management type 3 with a value about 2 s after the start. The model had no answer. Type 3 (PING) is answered with type 4 (PONG) and the same value (types from m1n1 `fw/asc/mgmt.py`) | D for the echo of the value | `a_ping_is_answered_with_a_pong_of_the_same_value` |
| D10 | At `D574` (powerUpDART) the DART driver stops on dart-disp0: the lock configuration is not valid. It reads PARAMS1 once and PARAMS2 twice before | 10 s | PARAMS2 bit 1, the lock of CONFIG (#2775), on dart-disp0 and dart-dispext0. With the bit on the DARTs of the two DCPs as well, the driver stops on dart-dcpext (instance not locked), so those two stay without it. `apple::DISPLAY_DARTS_WITH_LOCK` | TR | `the_dart_of_each_display_subsystem_says_the_lock_of_config` |
| D11 | `D552`, `D561` and `D413` (a dictionary argument) stop the kernel: the dictionary does not deserialize | 11 s | The driver reads the null byte after the 0x1000 bytes and then one byte at the start of the dictionary, and gives up with no call into the kernel, on the same path for the first bytes 0xd3, 0xd4, 0 and `<`. m1n1 `fw/common.py`, class `OSObject`, names a second format for these arguments: one letter for each value, no header word. `dict::letters`, used for the three callbacks | TR for the read, the format from m1n1 | `the_format_of_letters_has_a_letter_a_count_and_no_header`, `the_dictionary_of_a_property_callback_is_in_letters` |

### Where the chain stands: stop D12, open

With D7 to D11 fixed the kernel runs 95 s of host time with no panic,
with the default lists and with the full lists (the 36 callbacks of YC2
and the 11 endpoints of YC4). The kernel's log holds, once for each DCP,
the IOMFB driver's line that it starts and its line of the commit. With
the full lists every callback is answered: `D110` and `D120` false, the
others true or void. `D111` (create_iomfb_service) is answered true.
Inside `D120` the driver calls `A373`, `A445`, `A103`, `A444`, `A104`,
`A105`, `A029`, `A466`, `A036` and `A000`, inside `D100` `A374`, and
inside `D206` `A131`.

D12 is what comes next and is not fixed:

- After the ack of `A401` each driver calls `A500` (4 bytes in, 0 out)
  and makes no further call. `A500` is in no open source that we read.
  The model acks it with nothing.
- The restore tool still reports that it gets no framebuffer. So the
  pass line of YC7 (the framebuffer service of `dcp` started) is not
  shown: the driver's start line is in the log, a service that a client
  can open is not.
- About 60 s after the AFK start the AP sends a message of type 0xa4 on
  the system endpoint of each DCP. The type is in no open source that we
  read. The model logs it as unknown and does not answer.
- Of the 11 endpoints of `dcp`, 9 are started and unserved, among them
  dcpexpert, dptxport, dpdev, dpsac, av and cb-ap-to-dcp-service.

The design that D12 needs, short: the 13.5 driver most likely waits on
the display link, which on the J274 is the DP link of `dcp` behind the
unserved endpoints, and the 0xa4 message is probably the driver's own
timeout on the system endpoint. The next card should serve dcpexpert and
dptxport to the 13.5 driver (their calls are in m1n1 and in Linux's
`dptxep.c`), find by tries what the driver expects of 0xa4, and add
`A500` to the table with a name of ours. This is a build of several
services and was not started in this card.

No display driver waited on the PMP, the PMGR or the GPU model in these
runs, so nothing here touches #2806.

### What changed in the model

- The D8 ack and the D11 format change what Linux sees too. Linux's
  `apple-dcp` reads neither the upper bits of an ack nor the dictionary
  of a property callback (its handlers answer true without a parse), and
  the script `linux_answers_every_callback_of_the_full_list` passes with
  both. The Linux desktop tests of S1 (Z30) were not run in this card.
- D7 closes the open point "D7" of section YC7. Management type 0xf and
  the second block of dart-disp0 stay open as written there.

### Sources read (YC7b)

m1n1: `fw/afk/rbep.py`, `fw/afk/epic.py`, `fw/common.py`,
`fw/dcp/dcpep.py`, `fw/dcp/ipc.py`, `fw/asc/mgmt.py`, `hv/trace_dcp.py`.
Asahi Linux: `drivers/gpu/drm/apple/afk.c`, `afk.h`, `iomfb.c`,
`parser.c`, `drivers/soc/apple/aop.rs`. XNU xnu-8796.141.3:
`libkern/c++/OSSerializeBinary.cpp`. Read for facts, nothing copied. The
parts marked TR come from the guest trace (`hv/docs/guest-trace.md`):
which bytes the kernel loads, at which offset and of which size.

## YC7c: stop D12, and the chain to stop D17 (card #2821)

The 13.5 kernel on the RAM disk of MS4, 8 vCPUs, on helios, with all 36
callbacks and all 11 endpoints listed and the GPU model on. Each fix has
one commit with a test (P3, made-up values). Times are host time from the
start of `vmlab-hv`. The kernel's own clock was not read. The order was
found by tries and by the guest trace (YR2 = O2).

### What D12 was

The driver was not idle after `A500`. Its start had failed, and the
kernel had taken the driver off `disp0` and `dispext0`:

- `A500` (4 bytes in, none out) is the call that the driver makes when
  its start fails, before it unmaps through the DART. It asks for no
  answer of the display.
- The AFK message 0xa4 (no payload) comes about 60 s later from a timer
  of the DCP driver that runs when no client holds the coprocessor.
- The unserved endpoints were not the cause. No driver was waiting on
  one: the registry, read from the RAM of the stopped machine, showed
  `disp0` and `dispext0` with no driver, and every EPIC service a nub
  with no driver.

The trace of the start showed three answers of the model that the driver
reads as a failure. The registry reader and the trace print names,
counts and offsets only.

| Fix | What the driver read | Fix | Mark | Test |
|-----|----------------------|-----|------|------|
| 1 | `A000` late_init_signal answered false, and the kernel log named the failure | The answer is true. m1n1 `fw/dcp/ipc.py` types it as a bool | T2, TR for "required" | `late_init_signal_answers_true` |
| 2 | `A463` setDisplayRefreshProperties answered false inside `D120` | The answer is true (a bool in m1n1) | T2, TR | `set_display_refresh_properties_answers_true` |
| 3 | `A401` start_signal answered 0. The driver then calls `A500` and returns false from its start | The answer is 1. Linux's `dcp_started` reads no answer | TR | `start_signal_answers_that_the_start_worked`, and the three tests that read the answer of `A401` |

With the three fixes the IOMFB driver stays on `disp0` and on `dispext0`
(state 0x1e, 24 and 16 properties). The restore tool no longer reports
that it has no display list and no framebuffer. It finds two displays,
reads the state of each (`A413` on both at 37.5 s), asks for the power of
the display port, and after 10 s reports that it waited for the AV
controller service in vain. `A444` and `A410` follow on dcpext at 47.7 s.
No swap comes.

### Stop D13: the proxies of the AV services did not start

Where: 10 s, at the announces of the EPIC services. The proxy drivers of
the DP-AV family and of the DPTX port match a service by `EPICName`, then
read the property `EPICLocation` of the service and end their start
without it (guest trace of the start, mark TR). The model now names the
property in every announce that has properties (`afk::EPIC_LOCATION`).
The value is a word of ours (mark D): the proxies start with a made-up
value too (run e1). Linux skips the key. Test:
`an_announce_with_properties_names_the_location_of_its_service`.

The value decides more than the start of the proxies: see stop D15.

With the fix each proxy sends a report (type 0, category 0, sub type
0x12, 8 bytes). dpavctrl gets a service call of group 0, command 12 with
0x20 bytes of zeros (buffers of 0x60 bytes). dpdev gets an entry of type
7, category 0x30, sub type 0xc0 with a command of 0x1e bytes and buffers
of 0x70 bytes, which the model does not answer.

### Stop D14: the controller proxy was not in the power plane

Where: 9 to 11 s, and again in each cycle. The kernel panicked in the
driver of the DP to HDMI converter, and the watchdog reset the machine
under 4 s later (a cycle of about 14 s). The boot set is the J274's, whose
HDMI port is behind that converter, so the converter's node belongs to
this machine and stays announced.

What was measured:

- The panic followed the service call 0/12 of dpavctrl in every cycle
  (11.5 s and 26.5 s in run b11), with a refusal (run b8) and with the
  zeros sent back (run b9).
- The trace at the panic (run c4): the converter's driver calls
  `IOService::registerInterestedDriver` on the controller, which returns
  at once, and then stops the kernel. That function returns at once for a
  service that never called `PMinit`.
- m1n1's tracer names a call of this service
  `getParticipatesPowerManagement` (`hv/trace_dcp.py`, group 0, command 14
  on the firmware it traced). The first run of this card wrote that m1n1
  does not drive dpavctrl. That was wrong: `fw/dcp/dcpav.py` and the
  tracer do.

The fix: the call 0/12 is that question on the 13.5 kernel, and the model
answers the request back with a 1 after 16 bytes, where m1n1's `setPower`
and `getPower` of the same service hold their value
(`afk::unserved_call`, `PARTICIPATES_IN_POWER`, mark TR for the number 12
and for the place, T2 for the name). With it the kernel runs 115 s with
no panic (run h1), the controller proxy and the converter's driver stay,
and a call 0/13 follows that the model refuses. Test:
`the_av_controller_says_that_it_takes_part_in_power_management`.

### Stop D15, open for a decision: the location of the AV services

Where: 46 s (run h1, the tip). The restore tool waits 10 s for an IOKit
service with `IOAVControllerUserInterfaceSupported`, one value of
`Location` and `Unit` 0 (the dictionary it prints), and times out. With
the word of ours in `EPICLocation` each proxy publishes another value of
`Location` (registry read from RAM), so no service matches.

A scratch build with the tool's word in `EPICLocation` passes the stop
(runs i1 to p2). It is not committed, and this report does not print it:
the hand-off of this card says to keep `vmlab-hv`, because the first run
took the word from the kernel's match table. The word has an open source
as well: DDC tools for macOS match `DCPAVServiceProxy` by that value of
`Location`, and the tool prints it at run time. The worklog of the card
names it. The decision is the leader's: `afk::EPIC_LOCATION` is the one
line, and the test
`an_announce_with_properties_names_the_location_of_its_service` reads the
constant.

Everything below this line was measured on that scratch build.

### After D15: the first swap of Apple's driver (YC8 evidence)

The tool finds the controller (calls 0/6 and 0/7 on dpavctrl, refused),
then calls `A410`, `A412` (the mode 1280 wide at 60 Hz), `A456`, `A472`
setPowerState, `A407` and `A408`. The swap request has the size of 13.5
(0x1884 bytes) and names two surfaces of 1280 by 720, `ARGB`,
premultiplied, at bus addresses 0 and 0x388000 of `dart-disp0`, with the
mask 7. The kernel writes STREAMS_ENABLE of that DART (streams 0 and 4)
at `D574`, so the display reads them through stream 0 as it does under
Linux. The frame source then holds a frame of 1280 by 720 with 4722
pixels that are not black, in 198 colours (counts only; the picture stays
on helios). That is the first picture from Apple's driver.

The tool takes the first display it finds. In 6 of 13 boots that was
`dcp`, in the others `dcpext`, which has no display, and then no swap
comes. What orders the two is not measured.

### Stop D16: the kernel unmapped the surfaces after 2 s

Where: 2.0 s after `D589` of swap 1 (33 to 35 s host). The kernel took
the page entries of both surfaces out of `dart-disp0` while the display
still read them. The model's read missed, the DART reported the fault,
the kernel panicked on it and the watchdog reset the machine.

The cause, by tries on the record of `D589`: its bool after the swap ID
(`unkBool` in m1n1's `fw/dcp/ipc.py`, `unkbool` in Linux) was 0. With 1
the surfaces stay mapped (runs n1, o1, p2). The model now sets it
(`scanout::COMPLETE_SHOWN`, mark TR). Linux reads no field of the record
but the ID. Tests: `a_completed_swap_says_that_it_was_shown`, and the two
tests that read the record.

With D14 and D16 fixed and the word of D15, a boot runs 107 s with no
panic and no reset, and the picture of swap 1 stays in the frame source
to the end (run p2).

### Stop D17, open: the client closes after 12 s

Where: 12.0 s after swap 1 (runs o1, p2). The client closes the
framebuffer: `A467` abort_swaps, `A468` remove_gain_maps (no answer of
ours, zeros) and `A457` last_client_close. No second swap comes. Not
analysed in this card. No display driver waited on the PMP, the PMGR, the
GPU model or user space at D12 to D16.

### Where YC7 and YC8 stand

At the tip (the word of ours) the chain stops at D15: the framebuffer
service of `dcp` is started, the restore tool has a display list, and it
does not get its AV controller. With the tool's word YC7 is done and
YC8 has its first picture for as long as the client holds the
framebuffer. Open after that: D17, the order of the two displays, the
calls 0/6, 0/7 and 0/13 of dpavctrl, and the type 7 entries of dpdev.

The endpoints are opt-in (`apple_dcp_endpoints` is empty by default), so
a boot that lists none reaches none of these stops. A boot that lists
them no longer ends in the panic cycle of D14.

### Other work found

A boot of this kernel without the GPU model resets about every 38 s
since #2437: the kernel panics in the power state code of the GFX
coprocessor's RTBuddy. The runs of this card set the GPU model on. Not
fixed here.

### Sources read (YC7c)

m1n1: `fw/afk/rbep.py`, `fw/afk/epic.py`, `fw/dcp/ipc.py`,
`fw/dcp/dcpav.py`, `hv/trace_dcp.py`. Asahi Linux `drivers/gpu/drm/apple`: `afk.c`, `afk.h`,
`av.c`, `dptxep.c`, `systemep.c`, `epic/dpavservep.c`,
`iomfb_template.c`, `parser.c`. XNU: the layouts of `IORegistryEntry`,
`OSDictionary`, `OSArray` and `OSString`, for the registry reader. Read
for facts, nothing copied. The parts marked TR come from the guest trace
(`hv/docs/guest-trace.md`) and from tries.

## YC8: the first picture at the tip, and the MS6 pass line (card #2828)

The 13.5 kernel on the RAM disk of MS4, 8 vCPUs, on helios under the work
folder `b2828`, with all 36 callbacks and all 11 endpoints listed and the
GPU model on. Each fix has one commit with a test (P3, made-up values).
Times are host time from the start of `vmlab-hv`. The kernel's own clock
was not read. What follows holds names, tags, counts, sizes and offsets
only. The picture itself stays on helios (C2).

**MS6 is reached by the pass line of YR3**: after Apple's driver has
started the DCP, the model's display shows a frame that this driver put
there by a swap, and vmlab's frame protocol delivers it.

### The stops

| Stop | What stopped, and where | Host time | Cause and fix | Mark | Test |
|------|-------------------------|-----------|---------------|------|------|
| D15 | The restore tool waits 10 s for an AV controller at one `Location` and unit 0, and gives up | 46 s (YC7c) | `afk::EPIC_LOCATION` is `External`. The boot set is the J274's, a Mac mini: its display is behind the HDMI port, outside the machine (leader decision on Q35). The word is the one that the open DDC tools m1ddc and MonitorControl (`Arm64DDC.swift`) match the proxy of the DP-AV service by. Taken from no Apple file | T for the word, D for giving it to every service | `an_announce_with_properties_names_the_location_of_its_service` |
| D15b | In about half of the boots the tool takes `dcpext`, which has no display, and sends no swap | 30 to 34 s | The tool calls `A413` get_digital_out_state on both DCPs within 30 ms and takes the display whose answer says 1 first. `dcpext` answered 1, the power of the model, with nothing connected. `A413` now answers 0 with no display connected | D, TR for what the tool reads | `the_digital_out_of_a_dcp_with_no_display_is_off` |
| D17 | 12 s after swap 1 the client closes the framebuffer: `A467`, `A468`, `A457`. No second swap | swap 1 at 35.1 s, the close at 47.4 s (run e1) | Not a stop of the display. See below. `A468` remove_gain_maps now has an answer of ours, the client as it came and a return of 0, as `A467` (T2 types both alike), and the scene stays | D | `the_picture_stays_when_the_client_closes` |

### D15b: which display the tool takes

Measured in 7 boots before the fix (runs a1, b1 to b6): the display
that gets `A410` is the one whose `A413` was answered first, 6 times
`dcp` and once `dcpext`. The two `A413` calls come 10 to 30 ms apart, in
either order, which is why the choice looked random (6 of 13 boots in
YC7c). With the fix, 5 of 5 boots of a scratch build took `dcp` (runs c1
to c5), 3 of them with the `A413` of `dcpext` first. No open text says what a real J274 answers with nothing on its
second port. The value 0 for a DCP with no display is ours (mark D), and
it agrees with what the model already says of that DCP: no mode, no
hotplug, a mode set refused.

The test of the card, 10 boots in a row of the pushed commit of that fix
(runs d1 to d10): 10 of 10 take `dcp`, set the mode with `A412` and complete swap 1
between 31 and 46 s. None takes `dcpext`. In 4 of the 10 the `A413` of
`dcpext` came first, the case that went wrong before.

### D17: why the client closes, and what `A468` waits for

Between `D589` of swap 1 and `A467` the AP makes no call on IOMFB and
sends no entry on any EPIC endpoint, for 12.3 s (run e1, the debug log of
every display device). So the display owes the driver nothing in that
time.

The guest console names the cause, in user space. The restore tool draws
the logo and the progress bar once (swap 1). Its next step is the USB
side of a restore: it waits four times for the IOKit service
`AppleUSBDeviceMux`, reports that it cannot find it, fails that step,
and exits. The exit of the process closes its framebuffer
client, and that close is `A467` abort_swaps, `A468` remove_gain_maps and
`A457` last_client_close within 10 ms.

- `A468` waits for nothing. It is the second call of a client that
  closes. The model answered it with zeros and a warning, and the close
  went on all the same.
- No second swap is owed. The tool draws when its progress changes, and
  its progress ends at the USB step. A second swap of this tool needs the
  machine's USB port in device mode with a restore host on the cable,
  which is B6c of `DESIGN.md` (XL, ST3 by construction). That is an
  operator decision and not a part of the display path.
- The picture stays. The scene of the last swap is on the display after
  the client is gone, to the end of the run.

No display driver waited on the PMP, the PMGR, the GPU model or user
space before swap 1. After swap 1 the display waits on user space, as
above.

### The MS6 pass line (YR3)

Run f2, a build of the commit of the D17 fix (the commits after it change
a test and this report only), 80 s, no panic, no failed read of a surface
and no watchdog reset. The frames were taken on helios through the native
frame protocol of `vmlab-hv` on the machine's `display.sock`, with a
client of `vmlab_hv_display` (the work tool `shot` in `b2828/tools`).

| When | Frame | Pixels not black | Colours |
|------|-------|------------------|---------|
| 15 s, before the swap | 1024 by 768, the boot framebuffer with the kernel's console | 56248 | 2 |
| 36 s, 3 s after swap 1 (swap 1 completes at 32.7 s) | 1280 by 720 | 4722 | 198 |
| 50 s, 5 s after the close of the client | 1280 by 720, the same bytes | 4722 | 198 |
| 77 s, the end of the run | 1280 by 720, the same bytes | 4722 | 198 |

The pixels that are not black lie in the box x 600 to 676, y 313 to 482,
about the middle of the screen: by the tool's own log, a logo and a
progress bar. The files are PPM images in `b2828/shots` on helios (mode
700) and go nowhere else (C2).

This answers two open points of the design:

- **YU7.** Apple's swap path needs `D589` alone to complete a swap, with
  its bool after the swap ID set (D16). `D576` is in the list that these
  boots lead with.
- **YU8.** Between its start and the first client the driver draws
  nothing: the frame protocol shows the boot framebuffer until swap 1.
  The first picture is a swap of a user client, not the default
  framebuffer path of group g.

### YC9, as far as the run went

- **A snapshot after the picture.** At the model, the test
  `the_picture_stays_when_the_client_closes` saves the DCP after the
  close, restores it into a new one and finds the picture, then resets it
  and finds none. Live (runs g1 to g3, a blank qcow2 as the namespace of
  the ANS2, marked `vmstate`): `snapshot_save` 5 s after the close
  answers ok in 2.5 to 4.2 s, `snapshot_load` in a new paused process
  answers ok, and the frame through the frame protocol is the picture
  again, byte for byte.
- **Stop Y9-1, open, not of the display.** Within 30 ms of the resume
  after the load the AP sends 0x22 on endpoint 1 of a coprocessor
  (`dcpext` in g2, the GPU's in g3), a core takes an Undefined
  Instruction exception, the AP then sends management type 0xf to the
  GPU's coprocessor, the PMP and both DCPs, and the watchdog resets the
  machine within 10 s. The panic region is empty 0.4, 1.5 and 2.5 s after
  the resume. A snapshot taken at 20 s, before any swap, fails the same
  way (g3). So the cause is the restore of the 13.5 machine as a whole,
  not the state of the display. PRD §22.9 refuses an online snapshot of a
  macOS machine today (A7), and that refusal stays right.
- **The reset.** After the watchdog reset of run g2 the frame protocol
  shows the boot framebuffer at 1024 by 768 again: a reset takes the
  scene off the display, as the model's test says.
- **Not done: the manual, PRD §22.9 and the profile.** The picture
  needs the two opt-in lists of the machine description (`dcp_callbacks`,
  `apple_dcp_endpoints`), the GPU model and the RAM disk of a restore
  image. vmlab's `macos-m1` profile sets none of them and declares no
  display, so it reaches no display today and its texts stay true. To
  give the profile a display is a decision of its own (which lists become
  the default of a macOS machine, and Y9-1 first).

### Where MS6 stands

YC7 and YC8 are done at the tip: the framebuffer service of `dcp` starts,
the restore tool takes `dcp` in every boot, sets the mode, swaps once, and
the frame is in the frame source and in the frame protocol. Open after
this card: stop Y9-1 for YC9, the calls 0/6, 0/7 and 0/13 of dpavctrl and
the type 7 entries of dpdev (unanswered, and the tool goes on without
them), and what a second swap needs (B6c).

### Other work found

The kernel still resets about every 38 s without the GPU model (YC7c).
Swap 1 comes at 31 to 46 s, so the runs of this card set the GPU model
on. MS6's pass line needs no GPU work of the display, but today's boots
need the GPU coprocessor to answer RTBuddy.

### Sources read (YC8)

m1n1: `fw/dcp/ipc.py` (the types of `A413`, `A467`, `A468`, `D589`),
`hv/trace_dcp.py`. Asahi Linux `drivers/gpu/drm/apple`: its 13.5 table
uses neither `A413` nor remove_gain_maps. m1ddc (`sources/ioregistry.m`)
and MonitorControl (`Arm64DDC.swift`) for the word of D15. Read for facts,
nothing copied. The parts marked TR come from tries and from the log of
`vmlab-hv`'s own model. The guest console was read on helios with hex,
numbers and paths masked.

## Y9-2: the restart of the RAM disk system (card #2838)

The 13.5 kernel on the RAM disk of MS4, 8 vCPUs, the GPU model on, all
36 callbacks listed, on helios under the work folder `b2838`. Each fix
has one commit with a test (P3, made-up values). Times are host time from
the start of `vmlab-hv`. What follows holds names, counts, sizes, offsets
and times only. The guest console was read on helios with hex, numbers
and paths masked, and the call chains of the stopped machine were read
from its RAM as the names of the kernel's entries with offsets (the tool
`stk.py` of YC7c), no instruction read.

### What the RAM disk system does with a disk

The restart is the restore tool's own choice, and the disk form does not
change it. In every boot the tool fails its USB step (`enable_usb`, no
`AppleUSBDeviceMux`, as D17 of YC8) and exits with a reboot request.
Its monitor then writes its exit status and waits for the NAND service.

- Without a disk on the ANS2 the NAND service never comes, and the
  monitor waits for it to the end of the run. That is why the RAM disk
  "runs on" without a disk.
- With a disk the monitor goes on: it syncs, unmounts and ejects the RAM
  disk, and `launchd` calls `reboot(2)` for `restored_external`. Measured
  with a blank raw disk of 1 GiB (runs c2 of #2833, a1, r2), a raw disk of
  1 GiB with an empty GPT (gp1) and a reflink copy of the composed disk
  of 40 GiB of MC12 (cd1): the reboot request comes at 78 to 95 s in all
  of them.

So no disk form keeps the RAM disk system up once a disk is there. The
display and restore runs need a restart that works, and with the fixes
below they have one: each boot draws the picture again.

### The stops of the restart

| Stop | What stopped, and where | Host time | Cause and fix | Mark | Test |
|------|-------------------------|-----------|---------------|------|------|
| Y2a | The kernel writes `MBSE` = `rest` and then nothing happens for 29 s; then the panic Halt/Restart Timed Out of `IOPlatformExpert` (c2, a1) | rest at 78 to 87 s | The shutdown notification waits for the gate of `AppleDCP`. A timer thread of `AppleDCP` holds it and sleeps in `AppleFirmwareKit` below `RTBuddy`: the idle timer of `dcpext`, which 60 s after the start calls `A500` and sends type 0xa4 to the AFK system endpoint, unanswered. The answer is type 0x87 (`afk::STOP_ACK`): after it the driver sends 0xa4 to the next endpoint (system, then disp0, then DP-AV). 0x84 and 0x88 are not taken | TR | `stop_is_acknowledged_and_start_takes_the_rings_up_again` |
| Y2b | After the last endpoint the kernel polls `CPU_STATUS` of the ASC and panics that the DCP did not come to idle; the status read 0x2c (t87) | 26 ms after the last 0x87 | The model never set bit 0, which m1n1's `hw/asc.py` names `RUNNING` (bit 5 is its `IDLE`). With bit 0 set while the CPU runs the status reads 0x2d, and the kernel stops the CPU (`CPU_CTRL` 0) | T for the bit, TR for what the kernel tests | `the_cpu_is_stopped_until_cpu_start_and_its_status_says_so` |
| Y2c | At the reboot the kernel starts the CPU of `dcpext` again, answers `HELLO` and the endpoint map, and then waits; 20 s later it panics that `RTBuddy` of `DCPEXT` got no response (t87 runs) | 0.1 s after rest | The kernel's replies to the endpoint map name the endpoints that it still counts as started (the map's bits are set in the reply), and it sends no `STARTEP` and no buffer. The coprocessor keeps its context across such a stop: RTKit keeps the started endpoints and their buffers (`Rtkit::stop_keeping`) and takes back those that the replies name, and the DCP keeps IOMFB's conversation and its AFK endpoints with them. The kernel then sends `START` to the three AFK endpoints, turns the display off (`A472`), calls `A500`, stops each endpoint and the CPU again, within 20 ms. Linux and m1n1 set no bit of the map in their replies and boot as before; a machine reset forgets what was kept | TR | `a_start_after_an_idle_stop_takes_back_the_endpoints_that_the_replies_name`, `a_start_whose_replies_name_no_endpoint_forgets_what_the_stop_kept`, `an_idle_stop_of_the_cpu_keeps_the_conversation_for_the_restart`, `a_reset_forgets_what_an_idle_stop_kept` |
| Y2d | Halt/Restart Timed Out again, 28.8 s after rest (d1) | rest at 74 s | Open, see below. The shutdown handler of `DCPDPDeviceProxy` (`dcp`, endpoint `dpdev`) waits in `IOCommandPool::getCommand` of `AppleFirmwareKit` (d2). Its start never ended: its first call, a command of queue type 7 with service call 0/13 at 0.8 s of the boot, has no answer of the model. The registry read from the RAM of d2 shows the proxy unregistered and its nub busy | - | - |

### Y2d, open for a decision

Every answer of ours to that call (reply types 4, 5, 6, 7 and 8; the
return code of the protocol, or the request sent back with return code
0) ends the start of `DCPDPDeviceProxy`. Then `AppleDCPDPTXProxy` starts
and the kernel panics with a data abort at a fault address below 64 KiB,
11 to 16 s after the start (e4, e8, f1, g5 to g7), also with `dptxport`
left out of the list (k1). So the call needs an answer with content that
no open text gives, and the proxy behind it needs the DP link of `dcp`
(`dptxport`, the build that YC7b sized at several services). That is no
fault of the restart path, and it is larger than this card.

What works today: without `dpdev` in `apple_dcp_endpoints` the reboot
completes (h1, h2, h3, r2, gp1, cd1). The kernel wakes `dcpext`, turns
both displays off, stops the CPUs of `dcpext`, the PMP and the GPU, and
writes `MBSE` = `phra` 0.13 s after `rest`. The SMC resets the machine
(`apple: the SMC restarts the machine`), and the next boot starts its CPUs
9 s later.

- O1: a card that serves `dpdev` and `dptxport` to the 13.5 driver, after
  which `dpdev` goes back into the lists.
- O2: the display and restore runs list the other ten endpoints and leave
  `dpdev` out until O1. Recommended now: MS6's pass line does not use
  `dpdev` (r2 below).

### The reset, and the 13.5 kernel after it

The SMC's `phra` is a reset of the machine in place: every vCPU parks,
the machine's counter starts at 0, every device of the machine's reset
lists takes its reset (the ASCs of the SMC, both DCPs, the PMP and the
GPU, the ANS2 and its SART, every DART, the watchdog, the PMGR, the AIC),
the boot images are written into RAM again and CPU 0 starts at the entry.
What a DCP's idle stop kept is forgotten at that reset (fix of Y2c).

Run r2 (blank disk of 1 GiB, `dpdev` left out, frames through the native
frame protocol on `display.sock`, kept in `b2838/shots` on helios):

| When | Frame | Pixels not black | Colours |
|------|-------|------------------|---------|
| 3 s after swap 1 of boot 1 (44 s) | 1280 by 720 | 4722 | 198 |
| 3 s after the reset (90 s) | 1024 by 768, the boot framebuffer | 56185 | 2 |
| 3 s after swap 1 of boot 2 (133 s) | 1280 by 720, the same box x 600 to 676, y 313 to 482 | 4722 | 198 |

Run h3 (330 s) went through three reboots, and the DCP set the mode in
each of the four boots. No panic came in r2, h3, gp1 and cd1 and no
watchdog reset.

### Other work found

- `dcpext` calls `A500` before each idle stop, so `A500` is the driver's
  call before it puts a DCP to idle, not only the call of a failed start
  (D12 of YC7c).
- The 13.5 kernel announces each AFK service again at each `START` after
  an idle stop, and the kernel took the second announce without a
  complaint in these runs.

### Sources read (Y9-2)

m1n1 v1.9.9: `proxyclient/m1n1/hw/asc.py` (the bits of `CPU_STATUS`),
`proxyclient/m1n1/fw/afk/rbep.py` and `fw/afk/epic.py` (the AFK message
types and the EPIC types, none of them 0xa4, 0x87 or 7). Asahi Linux
`drivers/gpu/drm/apple/afk.h`. XNU: `IOPlatformExpert.cpp` for the
timeout of a halt or a restart. Read for facts, nothing copied. The parts
marked TR come from tries and from the log of `vmlab-hv`'s own model.

## YC9: stop Y9-1, and the acceptance of MS6 (card #2833)

The machine of YC8 on helios, under the work folder `b2833`: the 13.5
kernel on the RAM disk of MS4, 8 vCPUs, the 36 callbacks, the 11 endpoints
and the GPU model, with a blank qcow2 as the namespace of the ANS2, marked
`vmstate`. Times are host time. What follows holds names, counts, sizes,
bit numbers and times only.

**Y9-1 is closed, and it was no coprocessor.** The card's assumption was
that the restore leaves out state of a coprocessor model. It does not. A
saved CPU lost one bit of PSTATE.

### Y9-1: what was measured

| Question of the card | Answer | How |
|----------------------|--------|-----|
| Which core takes the Undefined Instruction | A core of the AP (vCPU 2 in run h1, vCPU 3 in the load of h5 on the build without the fix), not a coprocessor's CPU: the coprocessor models have no CPU that runs code. The instruction is the trap of the kernel's own debugger entry, which a panic runs. It is an effect of the panic | `vmlab-hv`'s log names the word, the same in every run |
| Why the AP sends 0x22 on endpoint 1, and type 0xf | The panic path. A panicking kernel sends one message to endpoint 1 of each coprocessor (the GPU's, `dcpext`, the PMP, `dcp`, 1 s apart) and then management messages of type 0xf. The models answer neither | The order and the times of run h1, and the same order in the control run c2, which panics for another reason and was never restored |
| What the panic is | A check of the open XNU where a thread hands its stack over (`pcb.c`): PSTATE.PAN must be set, and it was clear | The panic region, read 4.25 s after the resume: 12832 bytes that are not zero. YC8 read it 0.4, 1.5 and 2.5 s after the resume, before the kernel had written it, and found it empty |
| What the restore left out | PSTATE.PAN and PSTATE.UAO of every CPU. `SavedCpu` of `vmlab-hv-vmm/src/virt/snapshot.rs` kept the level, SP, DAIF, IL, bit 13, DIT, SSBS, BTYPE and NZCV, and no PAN and no UAO, so each CPU came back with both clear | The code, and the comparison below |

The comparison of the card, before the save against after the load (run
h5): the registers of the 8 vCPUs, read through the debug port at the
pause before `snapshot_save` and again after `snapshot_load` in a new
paused process. 315 fields a vCPU, every field that `read_registers`
gives, 2520 in all.

| Build | Fields that differ | Which |
|-------|--------------------|-------|
| Without the fix | 16 of 2520 | PSTATE on 8 of 8 vCPUs, in bit 22 (PAN) alone; the count of instructions on 8 of 8, which is the process's and no state of the guest |
| With the fix | 8 of 2520 | The count of instructions alone |

No device model was changed: with the PAN bit back the restored machine
runs on. The ASC mailboxes and their fill, RTKit, the DART streams, the
AIC, the PMP and the GPU's coprocessor model were each already a section
of the snapshot with a snapshot test of their own (in the tests of
`mailbox`, `rtkit`, `asc`, `dart`, `aic`, `pmp`, `agx`, `iomfb`, `afk`,
`smc` and `sep`), the timers and the counter are in the CPU's and the
clock's sections, and no stop of this card came from one of them. So the
card's "a test per model" adds one test, at the place of the fault.

The 20 s snapshot of YC8's run g3 failed the same way: PAN is set by
then. No Linux guest was seen to fail on it. By the architecture a CPU
whose SCTLR_EL1.SPAN is clear sets PAN at each exception entry to EL1, so
a kernel without such a check gets the bit back by itself. Not measured
here.

### The fix

| Stop | What stopped, and where | Host time | Cause and fix | Mark | Test |
|------|-------------------------|-----------|---------------|------|------|
| Y9-1 | The restored 13.5 kernel panics at a switch of stacks | 23 ms after the resume (the first message of the panic path), the panic text complete after 4.1 s, the watchdog reset after 4.4 s (run h1) | `SavedCpu` keeps `pan` and `uao`, each restored where the CPU model has the extension. A snapshot from before has neither field and restores as it did, with both clear | E (the architecture's PSTATE) | `a_saved_cpu_keeps_pan_and_uao` |

The fix is in the snapshot of every emulated aarch64 machine, not of the
Apple machine alone.

### The restored machine runs on

| Run | Snapshot taken | After the load | Result |
|-----|----------------|----------------|--------|
| h3 | 20.3 s, before any swap; the frame is the boot framebuffer, 1024 by 768 | `A410` 11.8 s after the resume, swap 1 complete at 12.5 s, the close at 24.3 s | 75 s after the resume: the picture, 1280 by 720, 4722 pixels not black, 198 colours. No panic, no watchdog reset, no failed read of a surface |
| h6 | 20.4 s, as h3 | `A410` at 18.0 s, swap 1 complete at 19.3 s, the close at 33.3 s | 75 s after the resume: the same picture. No panic, no watchdog reset, no failed read |
| h5 | 53.9 s, 5 s after the close of the client, the picture on the display | The frame of the paused machine is the picture | 20 s after the resume: the picture. No panic, no watchdog reset, no failed read |
| h2 | 51.9 s, as h5 | The picture, then the guest's own restart (below) 28.5 s after the resume | A panic of the restart 57.4 s after the resume, the watchdog reset at 61.8 s, then the boot framebuffer |

The picture of h3 and h6, which the restored machine drew, is byte for
byte the picture of h2 and h5, which a machine that was never restored
drew: one SHA-256 over nine frames of the four runs. So the acceptance line of the card
holds: a 13.5 machine restored from a snapshot runs on with no reset for
60 s (75 s, twice), and a snapshot taken before the picture is followed by
the mode set, the swap and the picture in the restored machine.

**A later swap** cannot come from this guest: its one client swaps once
and closes (D17 of YC8). It is proven at the model, where a test can make
the second swap: `a_snapshot_after_the_picture_restores_it_and_a_later_swap_still_comes`
saves a DCP with the picture and its swap still owed, restores it into a
new one, takes the `D589` of the owed swap, makes a second swap, finds the
next swap ID, the new surface on the display and its `D589`, and then
finds no scene after a reset.

**The reset.** `vmlab-hv`'s control protocol has no reset command: a
reset of this machine is the guest's or the watchdog's. After the
watchdog reset of run h2 the frame protocol shows the boot framebuffer,
1024 by 768 in 2 colours, as after the one of YC8's run g2. The model's
test above checks the same at the DCP.

### Y9-2, not of the restore: the restart of the RAM disk's system

In run h2 the guest restarts itself 28.5 s after the resume: its
processes are ended, its volumes unmounted, and the kernel writes `rest`
to the SMC's key `MBSE`. That is 80 s after the machine's start. The
control run c2, the same machine with the same blank disk and no
snapshot, does it at 78.3 s. The control run c1, with no disk on the
ANS2, does not do it in 150 s and waits for the storage service instead.
So the restart is the decision of the restore system once the machine has
storage, and no effect of the restore.

The restart does not complete, with or without a snapshot: 29 s after
`rest` the kernel panics with a timeout of its halt and restart path
(`IOPlatformExpert.cpp` of the open XNU), 107.4 s in c2, and the watchdog
resets the machine. The write of `phra`, at which the SMC model resets
the machine, never comes. What the kernel waits for in those 29 s is not
measured. It is a stop of the machine's restart under the 13.5 kernel,
the same in a machine that was never restored, and work for a card of its
own.

### vmlab: the manual, PRD §22.9 and the profile

- **The refusal.** A `display` on a `macos-m1` VM, template or variant is
  refused by name (`macos_display_refusal` of `src/config/validate.rs`,
  with tests in the two macOS tests of that file). The board has one
  display, its boot framebuffer, and the profile does not reach a picture
  of Apple's driver: that needs the two opt-in lists, the GPU model and
  the RAM disk of a restore image, none of which the profile sets.
- **The texts.** The profile's comment and description, the two profile
  tables and the paragraphs on macOS of the manual
  (`guide/profiles.wcl`, `guide/templates.wcl`,
  `reference/profiles.wcl`) and a new item of PRD §22.9 say what the
  screen of a macOS machine is (the boot framebuffer with the kernel's
  console), what MS6 reaches and where, and what a snapshot and a reset do
  to the picture.
- **Not changed: the refusal of an online snapshot (A7).** Its reason,
  "until the state of every coprocessor model is in the snapshot", is met
  as far as this card can measure: the restore of the 13.5 machine runs
  on. The measurement is of the RAM disk's system at `vmlab-hv`'s control
  socket, not of a machine that booted from its template's disk through
  vmlab (MS5 is not reached). To lift A7 is an operator decision.

### Where MS6 stands

MS6 is reached and accepted as far as the chain rule allows: the pass
line of YR3 (YC8), the snapshot and the reset of the new state, the
texts. Open: Y9-2 (the restart of the RAM disk's system), the lift of A7,
a display for the `macos-m1` profile (which lists become its default),
the calls 0/6, 0/7 and 0/13 of dpavctrl and the type 7 entries of dpdev
(YC8), and what a second swap of the restore tool needs (B6c, ST3).

### Sources read (YC9)

The open XNU for the two panic sites by name (`osfmk/arm64/pcb.c`,
`iokit/Kernel/IOPlatformExpert.cpp`). Nothing copied. The panic region
and the guest console were read on helios with hex, numbers and paths
masked, and the register dumps of the comparison stay in `b2833` on
helios (mode 600) until the end of the card. The parts marked TR are none:
the fix follows from the architecture.

## MS6b: the DCP endpoints that held the registry busy (card #2878)

The composed disk of MC12 on helios, under the work folder `b2878`: the
display on, no `gpu`, the 36 callbacks of YC8, 8 vCPUs, the agent on
`com2`. The bisect of #2875 (GPU YC1) found that `hdcp` and the group
`av`, `dptxport`, `cb-ap-to-dcp-service`, `remotealloc` each end the boot
with the IOKit busy timeout. Each endpoint was booted alone beside the
five that boot (`test`, `dcpexpert`, `dpavctrl`, `dcpav-power`, `dpsac`),
and the waiting thread was read from the RAM of the paused machine with
the tools of YC7c (the registry by class name and state, the call chains
as the names of the kernel's entries with offsets, no instruction read).
`dpdev` stays out of the list (Y2d = O2). What follows holds names,
counts, offsets and times only. Times are host time.

| Endpoint | Boot alone, 180 s | What waits, and for what | Change | Test |
|----------|-------------------|--------------------------|--------|------|
| `hdcp` | busy timeout at 115.2 s (#2875 m5), 105.6 s (h10) | The nub `dcpdptx-hdcp-auth-session` busy, its proxy `AppleDCPDPTXRemoteHDCPAuthSessionProxy` not registered, its start (from `DCPAVFamilyProxy`) asleep in the kernel before it sends one entry (h1). Not the DPTX port: with `dptxport` listed the port's proxy registers and the session still waits (h3). Not `hdcp-parent` (the SEP) of the DCP nodes: without it the same (h4, h5). With the SEP model's endpoint `0x0e` named `hdcp` (the name of the console log of MC6 F9) the SEP's HDCP manager registers and sends the SEP messages that no open text describes, and the session still waits, also with its first message echoed (h6 to h10) | The endpoint leaves the DCP's map under a macOS kernel collection, with its reason in the boot log: `DCP_ENDPOINT_REMOVALS` of `vmlab-hv-vmm/src/apple.rs` (the card's fallback). Under m1n1 the list is kept | `a_macos_boot_leaves_the_removed_dcp_endpoints_out_of_the_map` |
| `av` | busy timeout at 114.4 s (s1) on `dcpav-audio-interface-epic` | The proxy `DCPAVAudioInterfaceProxy`, its start in `IOAVFamily` at `IODMAEventSource::dmaEventSource` and `IODMAController::getController` (t1): the DMA controller of the node that the DCP's property `audio` names, `dp-audio0` (`dp-audio1` for `dcpext`), whose `dma-parent` is the SIO coprocessor's DMA, which has no model. That is the cause of S29 (`uart2`) | Two `REMOVALS` rows take `audio` off `/arm-io/dcp` and `/arm-io/dcpext`: the proxy ends its start, the nub is registered and matched with no driver (t3). Without only `dma-parent` and `dma-channels` of the audio nodes the kernel stops with a data abort at 16.9 s (t2) | `the_fill_takes_the_audio_property_off_both_dcp_nodes` |
| `dptxport` | no panic (s3); s2 ended in a busy timeout of several entries that names no DCP service, a stop by timing | - | none | - |
| `cb-ap-to-dcp-service` | no panic (s4) | - | none | - |
| `remotealloc` | no panic (s5) | - | none | - |

So in the kernel of the composed disk `hdcp` waits for the SEP's HDCP service and `av`
for a DMA controller, and neither for an answer of the DCP. The three
other endpoints never held the registry. The `hdcp` row is a removal and
not a model answer: what the session needs is a protocol of the SEP that
no open text and no trace of this card shows.

### The end test

| Run | Build | Result |
|-----|-------|--------|
| e1 | `27af0b65a` | The 10 endpoints of next (all but `dpdev`) listed, `hdcp` left out of the map by the boot log, `audio` taken off both DCP nodes. No panic and no busy timeout up to 330 s. The agent answered on `com2` at 197 s, and `ps`, `launchctl` and `ioreg` ran through it |
| e2 | `27af0b65a` | The same, a second boot alone: no panic and no busy timeout up to 330 s, the agent at 234 s, the same jobs ran |

No new stop came in the end test.

### Open

- `hdcp` goes back into the map once the SEP model serves HDCP, and the
  DisplayPort audio once the SIO coprocessor has a model.
- `dpdev` (type 7, Y2d O1) stays deferred.

### Sources read (MS6b)

m1n1 v1.9.9 `proxyclient/hv/trace_dcp.py` (the service names of `hdcp`
and `av`, and their calls). The waits are named by the kernel's exported symbols
in the call chains (`IODMAController`, `IODMAEventSource`), no source was
read for them. Nothing copied. The parts marked TR are the two waits,
found by the trace above.
