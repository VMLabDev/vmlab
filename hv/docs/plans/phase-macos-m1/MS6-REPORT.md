---
slug: phase-macos-m1-ms6
kind: verification
created: 2026-12-18
card: 2763
---

# MS6 of phase macos-m1: the display under Apple's driver

The report of the cards of MS6, the rows YC1 to YC9 of the section "MC16"
of `DESIGN.md`. Each card adds its section. The codes are those of the
design. By V6 and MD10 this report holds names, counts, encodings and the
model's own values. It holds no byte and no string of an Apple file.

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
