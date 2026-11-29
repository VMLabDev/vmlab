---
slug: phase-raspi-rc18
kind: verification
created: 2026-11-29
card: 1333
---

# RC18 of phase raspi: `dtparam` and `dtoverlay` in the firmware stage

The verification report of row RC18 of `DESIGN.md`. The codes are those of
the design. Every number is *measured* on helios on 2026-11-29 unless it
says otherwise.

## What the card built (RF7)

`vmlab-hv-firmware/src/raspi/overlay.rs`, called by the stage after it
reads the tree and before its own edits (RF5, RF6), as the firmware of a
board applies overlays before it edits the tree.

- **The lines.** `config.rs` keeps each `dtoverlay` and `dtparam` line
  (and the older names `device_tree_overlay` and `device_tree_param`) in
  order, after the filters, as a `Directive`. A `dtparam` line after a
  `dtoverlay` line gives parameters of that overlay. `dtoverlay=` with no
  name ends them, and the `dtparam` lines after it are the base tree's
  again.
- **The parameters** of a tree are its `/__overrides__`. Each entry is a
  phandle and a string. The forms: a string (for `status` a truth becomes
  `okay` or `disabled`), cells of 8, 16, 32 and 64 bits at a byte offset
  (`.`, `;`, `:`, `#`), a truth that sets or removes an empty property
  (`?`, and `!` for the inverse), a byte string (`[`), a literal
  (`spec=value`), a lookup table (`spec{key=value,...}`), and phandle 0
  for the fragments of an overlay (`+n`, `-n`, `=n`, `!n`, which rename
  `__overlay__` and `__dormant__`). A string for `bootargs` is added to
  its end.
- **The merge.** The overlay's own phandles are moved above the base
  tree's largest (`__local_fixups__` gives where the overlay refers to
  them), `__fixups__` take the base tree's phandle of each label in its
  `__symbols__`, each fragment's `__overlay__` merges into its `target`
  (a phandle) or `target-path` (a path or an alias), a base node keeps
  its own phandle, and the overlay's `__symbols__` join the base tree's
  at the paths where their nodes now are. An overlay is read from
  `<os_prefix><overlay_prefix><name>.dtbo` (`overlay_prefix` defaults to
  `overlays/`). `overlay_map.dtb` in the same directory, when present,
  gives the file of a renamed overlay (`renamed`) and of one that the
  BCM2711 has under its own name (a string `bcm2711`).
- **Never applied.** `vc4-kms-v3d` and `vc4-fkms-v3d` (with every name
  that starts with them, so `vc4-kms-v3d-pi4` too), every other
  `vc4-kms-` overlay (DSI and DPI displays on the HVS), and the camera
  sensors that `camera_auto_detect` loads (`imx*`, `ov5647`, `ov7251`,
  `ov9281`, `ov64a40`, `irs1125`, *from memory*). The check is made on the
  name of the line and on the mapped file name. `camera_auto_detect` and
  `display_auto_detect` are logged as loading nothing: the machine has no
  camera or display to find. Without `vc4-kms-v3d` the kernel keeps the
  firmware framebuffer of the base tree (RC4).
- **Failures.** As on a board, an overlay that is absent, is no tree, or
  names a label that the base tree lacks, and a parameter that the tree
  does not have, is one line of the log, and the boot goes on without it.
  A failed merge leaves the tree as it was. The `dtparam` lines of an
  overlay that is not applied are named and not applied.

- **Hostile input** (review F1 and F2). The guest can write the overlays,
  the overlay map, the tree and `config.txt` before a reset, and the stage
  reads them again then. A fixup must land inside the cell that dtc
  wrote. A parameter's cell may start inside its property or right at its
  end, and never leaves a gap. Every offset sum and every phandle move is
  checked, and `0xffffffff` is no phandle. A byte string must be ASCII.
  Each refusal is an error, so it becomes one line of the log, and the
  tree stays as it was. It is never a panic or a large allocation.
  `hostile_offsets_and_phandles_are_refused` covers each case, with the
  failure case of the review among them.

Shared interfaces changed: `Config` has the field `overlays`. The test
tree of `raspi::testing::pi4_tree` has phandles, `__symbols__` and
`__overrides__` now, which the machine tests of `vmlab-hv-vmm` also read.

## Measured inputs

From the two images of RC3, with `mcopy` from the boot partition into
`b1333/rpi/` on helios (nothing committed):

| File | Raspberry Pi OS Lite 2026-10-06 | Ubuntu Server 26.04.1 |
|---|---|---|
| `overlays/disable-bt.dtbo` | `ea69d22d...` | the same file |
| `overlays/dwc2.dtbo` | `3e6f8e33...` | the same file |
| `bcm2711-rpi-4-b.dtb` | `75761b73...` | `91b4851e...` |

- `disable-bt` (`dtc -I dtb -O dts`): the mini UART off, the PL011 on with
  `pinctrl-0 = <&uart0_pins>`, the radio of the PL011 off, the properties
  of `uart0_pins` and `bt_pins` emptied, and `/aliases` with `serial0` the
  PL011 and `serial1` the mini UART. Five labels in `__fixups__`.
- `dwc2`: `/soc/usb@7e980000` on, `compatible = "brcm,bcm2835-usb"`,
  `dr_mode = "otg"`, three FIFO sizes, and the parameters `dr_mode`,
  `g-np-tx-fifo-size` and `g-rx-fifo-size` on a label of its own
  `__overlay__`, through `__local_fixups__`.
- The base tree has 62 parameters. The four of the images: `spi` and
  `i2c_arm` are `status` of `spi@7e204000` and `i2c@7e804000` (both
  disabled in the tree), `watchdog` is `early-watchdog?` of the power
  manager, and `audio` is a lookup table on `/chosen`:
  `bootargs{on='snd_bcm2835.enable_headphones=1 snd_bcm2835.enable_hdmi=1',off='...=0 ...=0'}`.
- That a string for `bootargs` is added to its end: the kernel command
  line in the `dmesg` of the operator's Pi 4B (PQ5) has the tree's
  `snd_bcm2835.enable_headphones=0` and later
  `snd_bcm2835.enable_headphones=1 snd_bcm2835.enable_hdmi=1`, where the
  tree has the first only.
- `overlay_map.dtb`: `vc4-kms-v3d` has `bcm2711 = "vc4-kms-v3d-pi4"`,
  `disable-bt` has an empty `bcm2711` (its own file), and
  `pi3-disable-bt` has `renamed = "disable-bt"`.

## The proofs of the row

### RO6 with overlays from the images

`vmlab-hv-firmware` `raspi::tests`, 22 tests (13 before), in
`just ci::check`. The new ones:

- `the_parameters_of_the_base_tree`: the four parameters of the images on
  the test tree, with the values of the image's tree, `on` and `off`, and
  every other form of an override.
- `a_parameter_turns_fragments_on_and_off`: `+`, `-`, `=` and `!` for a
  true and a false value, and a dormant fragment that is not merged.
- `disable_bt_gives_the_tree_that_rf6_gives` (below).
- `the_overlays_of_the_ubuntu_image`: the Ubuntu `config.txt`: the four
  parameters of the base tree, `vc4-kms-v3d` never applied, and `dwc2`
  merged from `current/overlays/` with the DWC2's phandle kept and its
  label added. Then `dtoverlay=dwc2,dr_mode=host` (the `[cm4]` line of
  that image), a `dtparam` of the overlay after it, one that is no
  parameter of the overlay, and `dtoverlay=` before a parameter of the
  base tree.
- `overlays_that_are_not_applied_are_named`: an absent overlay and its
  parameter, a file that is no tree, a fixup with a label that the base
  tree lacks, three never-applied overlays, a renamed overlay through the
  overlay map, and the log line of `camera_auto_detect`.
- `the_overlays_and_trees_of_the_images`: with `VMLAB_HV_TEST_RASPI_DT`
  naming the directory of the files above, for each image: the test's
  `disable-bt` and `dwc2` overlays are equal, node by node and property
  by property, to the image's files; the stage on the image's own tree
  with the Raspberry Pi OS `config.txt`, with and without
  `dtoverlay=disable-bt`, gives the RF6 fields below and adds the `audio`
  entry to the command line; `dtoverlay=dwc2,dr_mode=host` on the image's
  tree turns the DWC2 on in host mode. Without the variable it passes
  without running, as the S1 tests of RC3 do. On helios with the
  variable: passed (command below).

The test tree's overlays (`raspi::testing::disable_bt_overlay` and
`dwc2_overlay`) are written from the `dtc` dumps above. The last test is
what proves them equal to the files of the images.

### A `dtoverlay=disable-bt` line gives the tree that RF6 gives

`disable_bt_gives_the_tree_that_rf6_gives` runs the stage twice on the
same partition, without and with `dtoverlay=disable-bt`. Both trees have
the radio nodes and the radio's SD host disabled, the PL011 and the mini
UART `okay`, `serial0` the PL011, `serial1` the mini UART, and
`/chosen/vmlab,agent-uart` the mini UART, and the command lines are equal.
The overlay turns the mini UART off and RF6, which runs after it, turns it
on again for the agent. The overlay's other edits are the pins: the PL011's
`pinctrl-0` names `uart0_pins` alone, and both pin groups are empty. With
those seven properties put back, the two trees are equal as a whole. The
same fields hold on the trees of both images (the gated test).

```sh
VMLAB_HV_TEST_RASPI_DT=/home/vmlab/src/stc/b1333/rpi \
  cargo test -p vmlab-hv-firmware raspi -- --nocapture
# test result: ok. 21 passed; 0 failed
```

### S1: the unmodified images boot with their overlays

`just raspi-s1-firmware` (hv/) on the two images of RC3, at commit
`6e0d5099`: **7 passed** (the three boards with Raspberry Pi OS Lite, the
three online snapshots, and Ubuntu Server). The S1 test now also checks
the log of the stage: on Raspberry Pi OS, `dtoverlay=vc4-kms-v3d is never
applied` and `dtparam audio=on of the base tree`; on Ubuntu, `dtparam`
`spi`, `i2c_arm` and `watchdog` of the base tree, `dtoverlay=dwc2 merged
into /soc/usb@7e980000`, `vc4-kms-v3d` never applied, and the `audio` entry
in the kernel command line.

| Image | Power-on to the login | Keys to the kernel again | Keys to the second login |
|---|---|---|---|
| Raspberry Pi OS Lite, Pi 4B | 50.2 s | 3.8 s | 44.8 s |
| Raspberry Pi OS Lite, CM4 | 49.6 s | 3.8 s | 52.3 s |
| Raspberry Pi OS Lite, Pi 400 | 56.1 s | 4.3 s | 47.3 s |
| Ubuntu Server, Pi 4B | 66.8 s | 4.8 s | 176.8 s |

On Ubuntu the DWC2 that `dwc2` turns on is T3: its driver logs
`dwc2 fe980000.usb: Bad value for GSNPSID: 0x00000000` and gives up, and
the boot goes on. An earlier run at `58b4b517` booted the same seven to
the login and failed three tests only on the old log text
`is not applied`, which this card changed.

Ubuntu's second boot takes about 90 s longer than RC3 measured (87.3 s).
It is not this card: the Ubuntu test of `next` at `6f796087`, built from
a `git archive` into `b1333/next`, run at the same time as the card's on
the same host, gave 76.2 s, 4.8 s and **175.8 s**, and the card's 74.7 s,
4.8 s and 180.4 s. The serial log does not show where the time goes. A
later card can find it.

## Speed

The changed code runs only in the firmware stage of a `raspi` machine,
once at power-on and once at each reset. Nothing on the `virt` path or in
the emulator changed, so the boot row of the bench pin of #1205 (a `virt`
guest) was not run. The comparison on the changed path is the A/B above:
the card and `next` side by side, Ubuntu with its parameters and its
`dwc2` overlay, 74.7 s against 76.2 s to the first login.

## Sources read

The `dtc` dumps and `fdtget` values of the files above, as data (RS3).
The public Raspberry Pi documentation "Device Trees, overlays, and
parameters" *from memory*: the fragment format, `__dormant__`, the
override forms and the fragment controls, `dtoverlay=` with no name, and
the older key names. The Devicetree Specification 0.4. No firmware,
`dtoverlay` or Linux source was read, and no QEMU source.

## Left for later cards

`dtparam` keys that the firmware itself handles and that are no entry of
`__overrides__` are named as unknown parameters. The `{...}` table form
with a cell type, `overlay_map.dtb`'s `deprecated` and per-SoC refusals,
and the `target` of a parameter that retargets a fragment are not read.
The DWC2 that `dwc2` turns on is T3 on the Pi 4 machine (RC12 brings the
model on B1): its driver finds no core and gives up.
