---
slug: phase-asahi-z13-f3
kind: verification
created: 2026-12-03
card: 1555
---

# Z13's F3: the port controllers' interrupt, for a hot-plugged USB adapter

Finding F3 of `Z13-REPORT.md` said that the type C port controllers'
interrupt was wired to nothing: the Linux tree puts it on pin 106 of
`pinctrl_ap`, level low, and the pin controller was a register file with no
interrupt model. Linux found the device of each port at its probe and never
learned of a change. Z14's Open section said the same of its USB network
adapter: it had to be in its port from power-on. This card gives the pin
controller its interrupts, gives the port controllers a plug that changes,
and lets the control socket unplug the adapter and plug it back. Every
number is measured on helios on 2026-12-03 at the commits of the branch
`card-1555`.

## What the card built

Each part has its mark (S1): E with the guest that exercises it, or D for
a part known from documentation only.

- **The interrupts of `pinctrl_ap`** (`vmlab-hv-devices/src/apple/
  pinctrl.rs`, `Pinctrl`), at `0x2_3c10_0000` in place of its register
  file. Every register still keeps what is written. A pin that a device
  drives is an open-drain line with a pull-up, low while any of its
  sources asserts. Its data bit reads that level while the pin is not an
  output (E). A driven pin in an interrupt mode sets its pending bit at
  `0x800 + 0x40 * group + 4 * (pin / 32)` in the group its register names:
  level modes while the level holds and again after a clear (E: level
  low), edge modes at the edge (D). The mode off sets none. A write of one
  clears a pending bit (E). Group `g` drives AIC IRQ `190 + g`, the
  parents of the node in `t8103.dtsi` (E: group 0). A reset clears the
  registers and keeps the levels, which are the devices'. The other three
  pin controllers stay register files.
- **The port controllers' interrupt** (`Cd321x::set_irq`): an event under
  its mask drives the controller's own source of pin 106. Both
  controllers share the pin, as in `t8103-jxxx.dtsi` (E).
- **A plug that changes** (`Cd321x::set_attached`): with no device the
  status, the power status and the data status read 0 (D for the values:
  no plug, no connection, no data role). A plug or an unplug raises the
  plug event and the three status updates (E: what `cd321x_interrupt`
  reads). Whether a device is in the port belongs to the machine: a reset
  keeps it, an empty port raises no event at power-on, and a snapshot
  keeps it. A section of card Z13, which has no plug field, loads with a
  device in the port.
- **The control socket.** `device_del` with the id `typec0` or `typec1`
  unplugs the USB network adapter of that type C port (Z14's N20). The
  xHCI core sees the device leave its first USB 2 root port, the port
  controller sees the unplug and raises its interrupt, and the server
  confirms with `device_deleted`. `device_add` with the same id and the
  driver `typec-adapter` plugs the same adapter back, with its MAC, its
  switch socket and the state of its function. The host fields of
  `device_add` (`hostbus`, `hostaddr`, `hostport`) are now optional in the
  protocol, as this driver has no use for them. A port without an adapter
  is `device_not_found`, an adapter that is already where it is asked to
  go is `invalid_state`. A reset of the machine keeps the adapter where it
  is. The capability `hotplug` is not advertised: it stands for vmlab's
  USB passthrough, which this machine does not have.

## The proofs

### P3, unit tests in `just ci::check`

- `vmlab-hv-devices`, `apple::pinctrl::tests`: a level-low pin through
  Linux's start, mask, acknowledgement and unmask; the wired-OR of two
  sources and the data bit; an edge latched once and the group field
  picking the parent; a pin no device drives keeps what is written; a
  snapshot and a reset.
- `vmlab-hv-devices`, `apple::cd321x::tests`: an unplug and a plug raise
  the interrupt through Linux's handler sequence and the status follows;
  an empty port stays empty across a reset and a snapshot, and a section
  of card Z13 loads with a device.
- `vmlab-hv-vmm`, `apple::tests::the_control_socket_unplugs_and_plugs_the_adapter_and_the_port_controller_interrupts`:
  on the assembled machine with a LAN7800, through `ControlHandler`, the
  root port, the status over I2C, the pin, the pending bit and AIC IRQ
  190, the refusals, a `device_add` without the host fields, and a reset.

### The seam S1 on the test kernel

`s1_apple.rs`, the proof of row Z14, now unplugs and plugs the adapter
after its transfers. `linux-z14.config` gains the I2C controller and the
type C class with the port controllers' driver of `linux-z13.config`, so
the test kernel has `tipd`. The run: `scripts/asahi-linux.sh <dir>
<gate m1n1.macho> z14` and `cargo test --release -p vmlab-hv-tests --test
s1_apple usb_network_function -- --nocapture --test-threads 1` with
`VMLAB_HV_TEST_APPLE_Z14_LINUX` set, at commit `ab9fcc1e`. Exit 0,
`1 passed`, 14.15 s:

```
the lease after 3.1 s
unplugged: eth0 and the partner of port 0 gone after 12.8 s
[   12.323652] usb 3-1: new high-speed USB device number 3 using xhci-hcd
asahi z7: eth0 has 10.42.0.50 from 10.42.0.1
the lease after 13.6 s
== the port controller's interrupt ==
0 before, 2 after
[   11.407915] usb 3-1: USB disconnect, device number 2
```

The test asserts that `eth0` and one of the two type C partners leave
after `device_del`, that both come back after `device_add` with the
adapter's MAC, that udhcpc gets the lease again, that the row `0-0038` of
`/proc/interrupts` counted at least two interrupts, and that the kernel
logged the disconnect. The `lan78xx` lines `kevent 1 may have been dropped`
and `Failed to read register ... ret = -19` around the disconnect are the
driver's own on a surprise removal: the device is gone while its work
items run.

### The seam S1 on Fedora Asahi Remix

`s1_apple_acceptance.rs`, RO7 4, now unplugs and plugs the adapter after
agent ready and the first lease. The run: `cargo test -p vmlab-hv-tests
--test s1_apple_acceptance -- --nocapture --test-threads 1 fedora` with
the gate's terms (debug test binary, release `vmlab-hv`) and the gate's
cached disk and Mach-O of `asahi-g1/fedora` (kernel
`7.3.4-401.asahi.fc44.aarch64+16k`), at commit `4e808ace`. Exit 0,
`1 passed`, 269.96 s, every item of Z16 and RO7 still there:

```
RO7 4: both PHYs and both DWC3s bound with no error line, the adapter on lan78xx behind 382280000.usb, the lease acknowledged at 93.6 s
RO7 4: the adapter unplugged, its interface gone at 94.1 s
RO7 4: the adapter plugged back and leased again at 99.5 s: lan78xx, /sys/devices/platform/soc/382280000.usb/xhci-hcd.0.auto/usb1/1-1/1-1:1.0
the port controllers' interrupts before: 84:          0          0 ...  Apple-GPIO    106 Level     0-0038, 0-003f
after: 84:          2          0 ...  Apple-GPIO    106 Level     0-0038, 0-003f
RO7 8: the copy ended with the right sum after the save and after the load
RO7 7, P6: the reboot came back to the agent at 262.7 s, and the file kept its sum
RO7 7: the power-off ended the machine at 269.8 s
```

The kernel names the interrupt `Apple-GPIO 106 Level`, shared by
`0-0038` and `0-003f`: the pin controller's interrupt of this card. The
test asserts that the interface with the adapter's MAC leaves after
`device_del`, comes back on `lan78xx` behind `382280000.usb` after
`device_add`, that NetworkManager logs one more `new lease` for it, that
the row counted at least two interrupts, and that no driver of the type C
ports prints an error line after the plugs. The lines of `lan78xx` with
-ENODEV (-19) are allowed: as on a real unplug, the driver reads its
registers and sends once more while the device is gone. The first two
runs failed on exactly those lines (`Failed to read register index
0x00000120. ret = -ENODEV`, then `failed to tx urb -19`), with the plug
itself working. The snapshot, the reboot and the power-off after the
plugs pass as before.

## Findings

- **F1. The probe raised no interrupt on the test kernel.** The row of
  the port controller in `/proc/interrupts` read 0 before the unplug, so
  the events of power-on were no longer pending when Linux wrote its mask.
  The card did not trace which write of the boot cleared them. The first
  interrupt is the unplug.
- **F2. A snapshot keeps the plug, and a load needs the same topology.**
  The xHCI core's snapshot names the devices in its root ports and a load
  refuses a different set (`USB snapshot topology differs`). A snapshot
  taken with the adapter out of its port therefore loads only while it is
  out, and the other way round. Nothing in the card changes that rule.

## Open

- vmlab's side (#1576): `vmlab usb detach <vm> typec0` unplugs the
  configured USB network adapter of the J274 VM. `vmlab usb attach <vm>
  typec0` plugs it back with its original MAC address.
- The partner identity and power delivery of the port controller: D, no
  guest of this card uses them (Z13).

## Sources read

- W4: Linux 6.18.36's `drivers/pinctrl/pinctrl-apple-gpio.c` (the pin
  register, the modes, the pending registers, the start, mask, unmask and
  acknowledgement of an interrupt, the parent per group),
  `drivers/usb/typec/tipd/core.c` (`cd321x_interrupt`, `cd321x_connect`,
  `cd321x_update_work`, the shared one-shot interrupt of the probe), and
  `arch/arm64/boot/dts/apple/t8103.dtsi` and `t8103-jxxx.dtsi` (the node
  `pinctrl@23c100000` with AIC IRQs 190 to 196, the interrupts of
  `usb-pd@38` and `usb-pd@3f`). Read for facts, nothing copied.
