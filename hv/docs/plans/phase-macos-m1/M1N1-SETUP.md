---
slug: phase-macos-m1-m1n1-setup
kind: method
created: 2026-12-18
card: 2732
---

# M1N1-SETUP: m1n1 v1.9.9 on a boot volume of its own on the J293 Mac, and its proxy host on zeus

The method of card #2732 (MC6m), for the operator's answer Q20 = O1: m1n1
runs on the Mac `m1` (MacBookPro17,1, board J293, macOS 26.6, the account
`vmlab`) from a boot volume of its own with a permissive policy for that
volume only, as a proxy over the USB-C cable to `zeus`. The reading of
card #2730 (the words +0xa000 to +0xa0fc of the four planes of the memory
controller) then runs from zeus.

The codes of `DESIGN.md` hold. This note adds `MP` (a fact of the Mac),
`MZ` (a fact of zeus), `MA` (an assumption of the card that is not exact),
`MC` (a fact of the cable and the port), `S` (a step of the operator),
`MR` (a risk) and `D` (a decision of the overseer, in this note only).

Every fact is *measured* on 2026-12-18 over the connections `m1` and
`zeus`, unless it is marked *read* (in a source of "Sources"), *inferred*
or *not tested*. This note holds names, sizes, offsets, versions and hashes of
our own build. It holds no serial number, ECID, MAC address or UUID of the
Mac, and no byte of an Apple file.

## The state

- **Done on m1, without root:** the folder `~/m1n1-stub` with the Asahi
  installer, the pinned m1n1 as its boot object, and one script that
  starts it. No disk, volume, policy or setting of the Mac was changed.
- **Done on zeus, without root:** the folder `~/m1n1-2732` with m1n1
  v1.9.9 built from source, its proxy client, and the read script,
  tested as far as it goes without the Mac.
- **Not done, and why:** the first step that changes the disk of the Mac
  is S1, the installer's first step, and it needs root. The overseer
  allowed root on m1 for this card through a factory secret (mail 1828)
  and the shrink of the macOS container (D1). The first pass of this card
  did not read those notes and wrote that S1 was blocked on a password:
  that was wrong. The overseer then decided that the operator runs S1 at
  the Mac (D2), so the factory did not run it. The Recovery step is S4.
  On zeus the serial device of the proxy needs one command as root (S6).
- **After S5 (card #2737):** m1n1 runs on the Mac, and its USB device
  does not show on zeus. The cause is not named by the texts. The
  reading goes over the Mac's screen: "The USB fault, and the reading on
  the screen", with the steps V1 to V9. V1 and V2 are done: the page
  build is on the Mac (Q21 = O1). V3 to V9 are the operator's.

## What the Mac has (MP)

- **MP1.** The internal disk has three partitions and no free space
  between them: the iSC container (524.3 MB), the macOS container
  `disk0s2` (494.4 GB, synthesized as `disk3`) and the Recovery container
  (5.4 GB).
- **MP2.** The macOS container holds `Macintosh HD` (System, sealed),
  `Preboot`, `Recovery`, `Data`, `VM` and the volume `Ventura`
  (`disk3s7`, no role, 880.6 KB used, mounted at `/Volumes/Ventura`, with
  no file of a user in it). 45.7 GB of the container are in use and
  448.7 GB are not allocated. The one volume group of the container is
  `Macintosh HD` with `Data`.
- **MP3.** `diskutil` gives the limits of a resize of `disk0s2`: a
  minimum of 49.6 GB, a recommended minimum of 60.3 GB.
- **MP4.** System Integrity Protection is enabled. `vmlab` is in the
  group `admin`. `sudo` takes the password of `vmlab`, which the factory
  holds as a secret and never shows. A user is logged in at the console.
- **MP5.** The Mac has no developer tools: `git`, `clang`, `make` and
  `python3` are the stubs that ask to install them. So m1n1 is not built
  on the Mac. Three of our commands ran such a stub (`xcode-select -p`,
  `python3 -V`, `strings`), and macOS may show a dialog that offers the
  install on the Mac's screen. Cancel it.

## The assumptions of the card that are not exact (MA)

- **MA1. The volume `Ventura` cannot be the stub.** A boot volume with a
  policy of its own is a volume group (System and Data) with its own
  files in the `Preboot` and `Recovery` volumes of its container. In the
  macOS container those two are the volumes of macOS 26.6, which the
  card forbids to write. The Asahi installer does not offer an install
  into an existing container either: the action is in its code and
  switched off (*read*, `src/main.py`).
- **MA2. "The free space" is inside the macOS container.** There is no
  free space in the partition table (MP1). A container of its own for the
  stub needs a shrink of the macOS container `disk0s2`. That is the Asahi
  installer's path. The card's text forbids a resize, and the overseer
  allowed this one: D1. The stub's container is 2.5 GB, and the shrink is
  3.4 GB (494.4 GB to 491 GB): the installer asks for the new size of
  the macOS container, and 491 GB is a round size that leaves the 2.5 GB
  with a margin for the alignment of the resize. The 0.9 GB that the stub
  does not take stay free in the partition table, and the undo gives
  all of it back.
- **MA3. Apple's tools write the stub's policy to the iSC volumes.** The
  card forbids writing them. `bless`, `bputil` and `kmutil` keep every
  volume group's policy there, and no step of ours writes there by
  itself. Q20 = O1 cannot be done without that.
- **MA4. The way back to macOS 26.6 needs a hand on the Mac.** The
  `bless` of macOS 26.6 has no option for one boot only (its help text
  lists none). m1n1 as a proxy does not change the startup disk. So the
  reading needs no visit, and the return to macOS after it needs the
  power button once (S8).

## The plan, written before any change

1. Stage the Asahi installer on m1 as `vmlab`, and put the pinned m1n1
   v1.9.9 in the place of the m1n1 that it ships. Done.
2. Build m1n1 v1.9.9 and set up its proxy client and the read script on
   zeus, in one folder. Done.
3. As root on m1, run the installer in expert mode: shrink the macOS
   container by 3.4 GB, and install its entry `Tethered boot (m1n1, for
   development)` into the free space as the stub `m1n1 proxy`. The
   installer makes an APFS container of 2.5 GB with the volumes `m1n1
   proxy` (System), `m1n1 proxy - Data`, `Preboot` and `Recovery`, fills
   them from the macOS 13.5 restore image that it downloads from Apple,
   puts our m1n1 there as `boot.bin`, and makes the stub the startup
   disk. Not done: the operator runs it at the Mac (D2). S1.
4. In the stub's own Recovery, the installer's second step sets the
   permissive policy of the stub and names `boot.bin` as its boot object.
   Not done: the operator's visit. S2 to S5.
5. The Mac then starts m1n1, which finds no payload and runs its proxy on
   the USB-C ports. zeus reads. S6, S7.

Nothing in the plan erases a volume, and nothing writes `Macintosh HD`,
`Data`, `Preboot`, `Recovery`, `VM` or `Ventura` of the macOS container
beyond the files of `~/m1n1-stub` in the home of `vmlab`. The policy of
macOS 26.6 and its System Integrity Protection are not touched: the
second step names the stub's volume group in `bputil -v` and the stub's
volume in `kmutil -v`.

## What is on m1

The folder `/Users/vmlab/m1n1-stub`, 97 MB:

| File | What it is |
|---|---|
| `installer-v0.9.2.tar.gz`, `installer.version` | the Asahi installer's package as its site serves it, and its version |
| `installer/` | the package unpacked, with `installer_data.json` of the installer's data repo. Its list of systems has the entry `Tethered boot (m1n1, for development)`, which the installer shows in expert mode |
| `installer/boot/m1n1.bin` | m1n1 v1.9.9, our build of zeus (MZ2). The installer writes this file into the stub as `boot.bin`. The entry adds no variable and no payload, so m1n1 runs its proxy |
| `installer/boot/m1n1.bin.installer` | the m1n1 that the package shipped (it names itself v1.6.1), kept for the undo |
| `m1n1-v1.9.9.bin`, `m1n1-v1.9.9.bin.sha256` | the same build and its SHA-256, which begins `1ad585ba` |
| `stub-install.sh` | checks for root and for the hash of `boot/m1n1.bin`, sets `EXPERT=1`, leaves `REPORT` unset so that the installer sends no install report, and starts `installer/install.sh` |

`stub-install.sh` was run once as `vmlab`: it refuses with `run it with
sudo`, exit 1. The installer itself was not started.

## What is on zeus

The folder `/home/wil/m1n1-2732`, 774 MB. Nothing is installed outside
it: the Rust toolchain, cargo's files, uv's cache and the Python
environment are inside the folder.

- **MZ1.** `m1n1/`: the m1n1 repo at the tag `v1.9.9` (commit
  `809541515659`), with its submodules, the working tree clean.
- **MZ2.** `m1n1/build/m1n1.bin` (3,866,624 bytes, SHA-256
  `1ad585ba1efab18cfb3184ac7815b0966eecd16085a22bbeac48e51b846a6d29`) and
  `m1n1.macho`, built with `make RELEASE=1 USE_CLANG=1 TOOLCHAIN=/usr/bin/
  LLDDIR=/usr/bin/`, the clang 22.1.8 and lld of zeus, and rustc 1.100.1
  with the target `aarch64-unknown-none-softfloat` under `rustup/`. The
  build names itself `v1.9.9`. The copy on m1 has the same hash.
- **MZ3.** `venv/`: Python 3.14 with pyserial 3.5 and construct 2.10.70,
  which the proxy client of `m1n1/proxyclient` needs.
- **MZ4.** `mccplanes.py`: the read script, below.
- **MZ5. The serial device.** m1n1 shows itself on USB as a CDC ACM
  device with the vendor 0x1209 and the product 0x316d and two serial
  ports (*read*, `src/usb_dwc3.c`). On zeus they are `/dev/ttyACM0` (the
  proxy) and `/dev/ttyACM1`. No such device is there today. The kernel
  has the module `cdc_acm`, and ModemManager is not active. The account
  `wil` is not in the group `uucp`, which owns serial ports there (mode
  0660), and `sudo` asks for a password: S6.

### The read script

`mccplanes.py [--device /dev/ttyACM0] [--dcs]`. It opens the proxy with
m1n1's own client, refuses a chip that is not 0x8103, and reads 64 words
of 4 bytes in each of the 4 planes: `0x2_0000_0000 + plane × 0x40000 +
offset`, offset 0xa000 to 0xa0fc. With `--dcs` it also reads the two
registers at +0xdc4 and +0xdbc of the 8 DCS blocks from `0x2_0020_0000`
on, 0x40000 apart (the check of the method of MC6k O1). It writes no
register of the Mac. Each read runs under m1n1's exception guard, so a
word that faults prints `fault` and is not taken as a value. It prints
one line of chip and aperture, and then lines such as `plane 0 +0xa010
0x........` and `dcs 0 +0x0dc4 0x........`: offsets and values only. It
asks m1n1 for no device tree and no identity value.

To run it:

```
cd ~/m1n1-2732
PYTHONPATH=$PWD/m1n1/proxyclient venv/bin/python mccplanes.py --dcs
```

Tested without the Mac, on zeus:

| Test | Result |
|---|---|
| no device at `/dev/ttyACM0` | `no m1n1 proxy device at /dev/ttyACM0`, exit 2 |
| a serial port that `wil` may not open (`/dev/ttyS0`) | `no read and write access to /dev/ttyS0`, exit 3 |
| a pseudo terminal that nobody answers | the client starts, sends, and ends with its own `UartTimeout`, exit 1 |

*Not tested:* a read through a running m1n1. The first run on the Mac is
the test of the read loop.

## The steps of the operator

S1 needs root in macOS 26.6. The operator runs it (D2), in Terminal on
the Mac, or over `ssh -t` from their own terminal while a user is logged
in at the Mac's screen. S2 to S5 are at the Mac. Do not copy the
installer's output into a card or a mail: it shows identity values of
the Mac.

- **S1. Install the stub.** First the conditions of D1:
  `sudo diskutil verifyVolume disk3` must end without an error, and
  `diskutil list` shows the map before (the map of 2026-12-18 is in the
  worklog of the card). If the verify reports an error, stop here. Then
  `sudo ~/m1n1-stub/stub-install.sh`, with the answers below. If the
  resize fails, stop and report: no second try and no forced resize.
  After the installer's last question, and before the Enter that shuts
  the Mac down, `diskutil list` in a second terminal shows the map after:
  `disk0s2` at 491.0 GB and a new APFS container of 2.5 GB with `m1n1
  proxy`. The answers:
  1. Enter at the welcome. `Enable expert mode?` `y`.
  2. `Choose what to do`: `r` (resize). The partition: the APFS container
     with `Macintosh HD` (`disk0s2`). `New size`: `491GB`. The installer
     warns that this is not enough for an OS install: `Continue?` `y`.
     Enter after `Resize complete`.
  3. `Choose what to do`: `f` (install into free space). The OS: the
     number of `Tethered boot (m1n1, for development)`. The name: Enter
     (`m1n1 proxy`). The version for boot firmware: `13.5`.
  4. The name and the password of the macOS account when it asks (for
     `bless`). Enter at `Press enter to shut down the system`.
- **S2.** Wait 25 seconds after the screen goes dark. Press the power
  button and hold it until `Loading startup options` shows.
- **S3.** Choose `m1n1 proxy` and Continue. If it asks `Select a volume
  to recover`, choose `Macintosh HD`, Next, and give the password.
- **S4. The Recovery step.** The screen `Asahi Linux installer (second
  step)` opens by itself. If it does not, open Utilities, Terminal, and
  run `"/Volumes/m1n1 proxy/Finish Installation.app/Contents/Resources/step2.sh"`.
  Press Enter, and give the name and password two times, with `y` to the
  questions of `bputil`. It runs these two commands, for the stub only:

  ```
  bputil -nc -v <the volume group of "m1n1 proxy">
  kmutil configure-boot -c boot.bin --raw --entry-point 2048 \
      --lowest-virtual-address 0 -v "/Volumes/m1n1 proxy"
  ```

  If it says that this is not the right recoveryOS or not 1TR, it shuts
  the Mac down: do S2 again, in one long press.
- **S5.** Enter at `Press enter to reboot`. The Mac starts m1n1: its logo
  and its text on the screen. Leave it on, on its charger.
- **S6. The cable and the port.** Leave the cable to zeus where it is,
  on port 1 of the Mac, and the charger on port 2: no port change (MC1,
  MC2). On zeus, `ls /dev/ttyACM*` shows two ports within some seconds
  of m1n1's logo. Then, as root, for the time that the device stays
  connected: `sudo setfacl -m u:wil:rw /dev/ttyACM0 /dev/ttyACM1`. If
  no port shows on zeus, the cable or the role of zeus's port is the
  cause (MC3, MC4): use a USB-C to USB-A cable with data wires (USB 2.0
  is enough, not a charge-only cable), its USB-C end in port 1 of the
  Mac and its USB-A end in a USB-A port of zeus.
- **S7.** Tell the leader that m1n1 runs. The reading of #2730 runs from
  zeus with the command of "The read script".
- **S8. Back to macOS 26.6,** after the reading. Hold the power button 10
  seconds until the Mac is off. Press and hold it again until `Loading
  startup options`. Select `Macintosh HD`, hold Option, and click `Always
  Use`. macOS 26.6 is the startup disk again.

## The cable and the port (MC)

- **MC1. m1n1 offers its proxy on every USB-C port of the Mac.** Its
  `usb_init` powers up each port controller (`hpm`) of the device tree
  and brings up the PHY of every `/arm-io/usb-drd<n>`, and
  `usb_iodev_init` registers a proxy device for each, from index 0 on in
  a build without `DEBUG_USB`, which ours is (*read*, `src/usb.c`). The
  J293 has two ports, so port 1 serves the proxy and so does port 2.
- **MC2. The Mac is a USB 2.0 device there.** m1n1 sets the controller
  to high speed and its descriptors name USB 2.0 (*read*,
  `src/usb_dwc3.c`). The proxy needs the two USB 2.0 data wires and the
  CC wire of the cable, and nothing of USB 3 or Thunderbolt.
- **MC3. The cable that is attached now: the CC wires work, the data
  wires are not tested.** The overseer's read-only check (mail 1835)
  shows the connection active on port 1 of the Mac with the transport CC
  only, the Mac in the data role host, and nothing new on zeus. Two USB
  hosts show each other nothing, so this neither proves nor rules out
  the data wires. Every USB-C to USB-C cable that is not charge-only has
  them, the 40 Gb/s cable of before included. The proof is S6.
- **MC4. The data role is the open point of a USB-C to USB-C link**
  (*inferred*). m1n1 sends its port controller the power-up command and
  no command that swaps the data role (*read*, `src/tps6598x.c`,
  `src/usb.c`). If the port of zeus takes the device role against the
  Mac, as it has now under macOS, zeus has no host on those wires and
  sees no device. A USB-A port is always a host, which is why the cable
  of S6's last sentence is the sure one. No new cable is needed before
  S6 shows that the attached one fails.

## To start the stub again, and to come back

- **Into m1n1, at the Mac:** hold the power button from off until the
  startup options, choose `m1n1 proxy`, Continue.
- **Into m1n1, from macOS over ssh, as root** (*not tested*): `diskutil
  list` names the System volume of the stub, then `sudo bless --setBoot
  --device /dev/<that volume> --user <account> --stdinpass` (the
  installer's own command) and `sudo shutdown -r now`. The stub is then
  the startup disk until S8.
- **Back to macOS 26.6:** S8. There is no way without the power button
  (MA4).

## How to undo it

1. S8, so that macOS 26.6 is the startup disk.
2. In macOS 26.6, as root: `diskutil list` names the APFS container of 2.5
   GB that holds `m1n1 proxy`. `sudo diskutil apfs deleteContainer
   <that container>` removes the stub. `sudo diskutil apfs
   resizeContainer disk0s2 0` gives the macOS container the freed space
   back. Check the container's name twice: the macOS container is the one
   of 491 GB with `Macintosh HD`.
3. On m1: remove the folder `/Users/vmlab/m1n1-stub`.
4. On zeus: remove the folder `/home/wil/m1n1-2732`. The access of S6
   ends when the device is unplugged.

The stub's policy stays in the iSC volumes as a record of a volume group
that no longer exists. The policy of macOS 26.6 was never changed, so
there is nothing to put back.

## Risks (MR)

- **MR1. The build is not tested on the hardware.** m1n1 v1.9.9 ran in
  vmlab-hv's model in phase asahi (`asahi:W2`). This build of it has not
  started on a Mac, and the system firmware of the Mac is that of macOS
  26.6, newer than the tag. If m1n1 does not start, the Mac shows no
  logo: S8 brings macOS back, and nothing of macOS depends on the stub.
- **MR2. What m1n1 reads is the state that iBoot leaves for the stub.**
  The stub's boot firmware is that of macOS 13.5, the version of the
  guest of this phase (MD1), under the system firmware of 26.6. Its
  policy is permissive with the kernel's CTRR off, and its boot object is
  not a kernel. If iBoot fills the words of +0xa000 only for a kernel, or
  the kernel fills them itself, the reading shows zeros, and that is a
  result too. m1n1 at v1.9.9 writes no register of the planes before its
  proxy runs: its T8103 code reads the tree, and the cache enable is in
  the path that boots Linux (*read*, `src/mcc.c`, `src/kboot.c`).
- **MR3. The shrink of the macOS container.** An APFS resize of a live
  container is what every Asahi install does, and it changes the
  partition table. 448.7 GB of the container are free, and the new size
  is far above the limits of MP3.
- **MR4. One listing in the worker's session showed identifiers of the
  APFS containers and of the volume group of the Mac** (a filter missed
  them). They are in no file, log, card or report.
- **MR5. The attached cable may not carry the proxy** (MC3, MC4). S6
  names the cable that does.

## Decisions of the overseer (D)

- **D1. The shrink of the macOS container is allowed** (mail 1834, the
  hand-off document of the card): by the space that the stub needs, with
  `diskutil apfs resizeContainer` as the Asahi installer runs it. Its
  conditions: `diskutil verifyVolume` on the container first, the
  partition map recorded before and after, and on a failure stop and
  report, with no forced retry. The data of the macOS 26.6 volume is not
  touched. The empty volume `Ventura` may be deleted if that helps. It
  does not help (MA1), and it stays. S1 carries the conditions.
- **D2. The operator runs S1 at the Mac** (mail 1840). The earlier note
  that asked the factory to run S1 over ssh (mail 1837) is withdrawn, so
  the installer was not run by the factory, and the verify of D1 is the
  first line of S1. The map before is in the worklog of the card.

No question is open.

## The USB fault, and the reading on the screen (card #2737, MC6o)

S1 to S5 are done: m1n1 v1.9.9 (MZ2) runs on the Mac as the stub `m1n1
proxy`, with the boot firmware of 13.5 under the system firmware of macOS
26.6. S6 failed: zeus sees no USB device. This section says what is known
of the cause, why no newer m1n1 is the fix, and how the reading of card
#2730 is taken from the Mac's own screen with no USB. Its codes are `U` (a
fact of the fault), `K` (a candidate cause), `P` (a fact of the screen
page) and `V` (a step of the next visit). The facts of the Mac's screen
and of zeus are the operator's (mail 1846, through the overseer). This
card did not use m1 or zeus: in its first pass the Mac was in m1n1 with
no ssh, and the worker had no lease of zeus. The Mac was then started
into macOS 26.6 again, and the overseer did V2 (mail 1855).

### What was seen (U)

- **U1.** The Mac's screen shows `No valid payload found`, `USB0:
  initialized`, `USB1: initialized`, `Running proxy...` and the display
  line `Internal display on t8103 or t8112 with Sequoia SFW`.
- **U2.** zeus sees no connect event at all: with several cables, both
  ports of the Mac, the Thunderbolt USB-C port and a USB-A port of zeus,
  and after a reboot of zeus. A USB-A to USB-C data cable was proven with
  a phone on a USB-A port of zeus (a serial device showed) and then moved
  to the Mac: nothing. So MC4's "sure cable" fails too, and the fault is
  on the Mac's side of the cable.

### What the texts say (U)

- **U3. Both ports are set up, and the port and the cable are not the
  fault.** MC1 and MC2 hold: the tag walks every port controller under
  the I2C bus (`hpm0`, `hpm1`), brings up the PHY of `usb-drd0` and
  `usb-drd1`, and registers a proxy device for each (*read*,
  `src/usb.c`, `src/tps6598x.c`). The Asahi documentation asks for any
  USB-C cable, or a USB-C to USB-A cable with the A end on the host, on
  any Thunderbolt port (*read*, T1 `sw/tethered-boot.md`,
  `sw/m1n1-user-guide.md`). The port of `hpm0` is the DFU port, which is
  the rear left one on a MacBook (*read*, T1 `platform/dev-quickstart.md`).
- **U4. m1n1 asks the port controller for power and for nothing else.**
  For each controller it reads the power state (register 0x20), sends
  the command `SSPS` with the state 0 when the state is not 0, saves the
  interrupt mask and clears it. No code of the tag sends a command that
  sets or swaps the data role. The role is the controller's own choice
  from the cable. The Linux driver of the same controller has the two
  swap commands `SWUF` and `SWDF`, for a partner that speaks USB PD
  (*read*, `drivers/usb/typec/tipd/core.c`).
- **U5. The line `USBn: initialized` shows that the USB controller of
  the SoC runs.** m1n1 prints it only after the DWC3 gave its ID, came
  out of its soft reset, took two device commands and the endpoint
  configuration, and after m1n1 set its run bit (*read*,
  `src/usb_dwc3.c`, `usb_dwc3_init`). From then on the controller pulls
  D+ up, and a host on the wires sees a connect even if nobody handles
  the events. The PHY bring-up before it writes its registers in full
  and checks no result: a failure there prints nothing (*read*,
  `src/usb.c`, `usb_phy_bringup`).
- **U6. No newer m1n1 changes this path.** From the tag to the main
  branch at `1c6e5d89` (121 commits, with the tags v2.0.0 and v2.0.1)
  `src/usb_dwc3.c` changes only in its licence line, the PHY bring-up
  does not change, and the commands to the port controller do not
  change. What changes: the debug USB of the DFU port is switched on at
  run time when the stub's policy has the authenticated root off, the
  proxy then starts at the second port, and its commit message says that
  the debug USB makes USB 2.0 unusable on that port (`1a0e81f9`,
  `7bd12d86`, `5130a9ad`). That is no fix. The main branch is under the
  GPL v2 since `ce2b8a43`. The tag is MIT.
- **U7. No issue and no page names this fault.** The issues and pull
  requests of m1n1 were searched for USB, proxy, ttyACM, tps6598x, hpm,
  Tahoe and Sequoia. The nearest are #101 of 2021 (the power-up of
  `hpm1` failed now and then on a MacBook Pro, with no serial device on
  the host in some boots, and a line `tps6598x_powerup failed` on the
  console. It was closed as fixed) and #683 (the controllers on SPMI of
  the M3, fixed in v1.9.9). The tag's table of firmware versions has
  26.6 (`src/firmware.h`), and no code of the USB path reads the
  firmware version. The Asahi documentation at `91f1406` has no note on
  USB with a system firmware version.
- **U8. So the card's two leads are not there:** the texts have no known
  fault with the newer system firmware and no release that fixes one.

### The cause: what is known (K)

The cause is not named by the texts. What is known: the USB controller
runs (U5), both ports are set up (U3), and the host sees no pull-up on
any cable (U2). What is between them is the PHY's power and the port
controller: its power state, what it sees on the CC wire, and whether it
connects the USB 2.0 wires of the connector to the SoC. The port
controller's firmware comes with the system firmware (*inferred*). Only
a reading on the Mac says which part it is. The screen page reads it:

| Code | Candidate | What the page shows if it is the cause |
|---|---|---|
| K1 | The port controller does not reach the power state 0, or is not in its application mode | `pwr` is not `00` in the line `after`, or `mode` is not `20505041` (the text `APP `) |
| K2 | The port controller sees no cable, or takes the host role | `st` has bit 0 clear (no plug), or bit 6 set (the data role host) |
| K3 | The port controller has a connection and does not connect USB 2.0 | `ds` has bit 0 set and bit 4 clear |
| K4 | The port controller is right and the PHY or the wires are not | `st` and `ds` show a device connection with USB 2.0, and `dsts` shows no link |
| K5 | The bus works and the fault is on the host after all | `dsts` shows a link: its bits 21 to 18 and 2 to 0 change with the cable |

The bits are those of the Linux driver's header (*read*,
`drivers/usb/typec/tipd/tps6598x.h`: status bit 0 plug present, bits 3 to
1 the connection state, bit 5 the power role, bit 6 the data role, bits
21 and 20 VBUS. Data status bit 0 a data connection, bit 4 USB 2.0, bit 5
USB 3, bit 7 the data role. Power status bit 0 a connection, bit 1 source
or sink). In the model of vmlab-hv a port with nothing attached reads
`st 0010006d`, `ps 0001`, `ds 00000011`, and `pwr` goes from `03` to
`00` over `usb_init` (P4).

### The fix

No fix is built. A newer m1n1 is not one (U6), and a change of ours to
the USB path would be a guess before the page is read. The page costs
one visit, gives the reading of #2730 without USB in the same boot, and
names the candidate. A fix for K1 to K4, if the reading of a later card
still needs the proxy, is then a change of a few lines against a known
value.

### The screen page (P)

- **P1. A patch of ours to m1n1 v1.9.9**, in the repo with its reason:
  `hv/scripts/m1n1-screen/vmlab-screen-page.patch` (one new file,
  `src/vmlab_screen.c`, with its header, and 34 lines in six files of
  the tag). With the
  build option `VMLAB_SCREEN=1`, m1n1 samples the port controllers
  before `usb_init()`, runs `usb_init()` and `usb_iodev_init()` as the
  tag does, waits 3 seconds, samples again, clears the screen, widens
  its console to the whole screen and prints the page. Then it runs its
  proxy as before, so the USB device is still offered. Without the
  option the build runs the code of the tag.
- **P2. What the page holds**, 42 lines of at most 91 columns, and
  m1n1's own `Running proxy...` after them. On the panel of 2560 by 1600
  the widened console has 46 lines of 152 columns, so nothing scrolls
  (*computed* from `src/fb.c`, not seen on a panel):

  ```
  vmlab MC6o screen page, chip 8103, 152 columns. hpm: mode pwr status powerstatus datastatus
  hpm0 before: mode ........ pwr .. st ........ ps .... ds ........
  hpm0 after : mode ........ pwr .. st ........ ps .... ds ........
  hpm1 before: (the same)
  hpm1 after : (the same)
  usb0 dsts,dctl,gctl: ........ ........ ........  phy +0,+4,+8: ........ ........ ........
  usb1 dsts,dctl,gctl: (the same)
  p0 a000: ........ ........ ........ ........ ........ ........ ........ ........
  (8 lines for each of the planes p0 to p3: +0xa000, +0xa020, to +0xa0e0, 8 words a line)
  dcs dc4: (8 words: +0xdc4 of the DCS blocks 0 to 7)
  dcs dbc: (8 words: +0xdbc of the DCS blocks 0 to 7)
  end of page
  ```

  A plane's word is at `0x2_0000_0000 + plane × 0x40000 + offset`, a DCS
  word at `0x2_0020_0000 + block × 0x40000 + offset`: the addresses of
  `mccplanes.py --dcs`. The `usb` lines are the DWC3's device status,
  device control and global control, and the first three words of the
  USB 2.0 PHY.
- **P3. It writes no register, and it shows no identity value.** Each
  word of the memory controller, of the DWC3 and of the PHY is read
  under m1n1's exception guard, silent, with a wait for an SError: a
  word that faults prints `--fault-`. A register of a port controller
  that cannot be read prints `--`. The five registers of the port
  controller are state only. The page prints no property of the device
  tree, and the screen is cleared before it, so that the photo holds
  the page and nothing of m1n1's earlier text.
- **P4. Tested in the model, not on a Mac.** The patched build ran on
  the Apple M1 machine of vmlab-hv on helios (the test
  `m1n1_prints_its_banner_and_runs_its_proxy_which_reads_and_writes_memory`
  of `s1_apple`, 1 passed, with the Mach-O of the patched build): the
  serial log holds the 42 lines and then `Running proxy...`, the first
  line says `120 columns` (the model's screen is 1024 wide), `pwr` is
  `03` before and `00` after, the 256 words of the planes read 0, and
  the DCS words read `0813057f` and `01800180`, the values of the
  model's row H9. The text on a screen was not looked at: the console
  that draws it is the tag's own.
- **P5. The build.** Built on helios, in
  `/home/vmlab/src/stc/b2737/m1n1-1.9.9`, from the tag's source archive
  (sha256 `8a0dc272`, the pin of `hv/scripts/asahi-m1n1.sh`) with the
  patch: `make RELEASE=1 VMLAB_SCREEN=1 USE_CLANG=1 BUILDSTD=1
  ARCH=aarch64-linux-gnu-`, clang 23.1.4, the Rust toolchain
  `nightly-2026-07-21`. `build/m1n1.bin` is 3,866,624 bytes, SHA-256
  `3598a840e4a50cfa10329ac2c4d46fa7388454fa8ba309e73b7dda8e61ce20f4`.
  **It is not built on zeus:** the card asks for that, and the worker
  had no lease of zeus. The same build on zeus, in a new folder beside
  `~/m1n1-2732`:

  ```
  mkdir ~/m1n1-2737 && cd ~/m1n1-2737
  git clone --recursive --branch v1.9.9 https://github.com/AsahiLinux/m1n1.git
  cd m1n1 && git apply <the repo>/hv/scripts/m1n1-screen/vmlab-screen-page.patch
  RUSTUP_HOME=~/m1n1-2732/rustup CARGO_HOME=~/m1n1-2732/cargo \
      make RELEASE=1 VMLAB_SCREEN=1 USE_CLANG=1 TOOLCHAIN=/usr/bin/ LLDDIR=/usr/bin/
  ```

  (*not run*. The two variables name the toolchain of MZ2, whose folder
  names are an assumption.) **Decided, Q21 = O1** (the overseer, mail
  1855): the build of helios is the boot object, and the build on zeus
  is not needed.

### The steps of the next visit (V)

The Mac sat in m1n1 with no network, so the new boot object needed one
start of macOS 26.6 to reach the Mac (V1 and V2, done), and now needs one
visit to the stub's Recovery (V3 to V9, the operator's, which the
overseer gives them). Nothing here changes the startup disk: the stub
stays it. The photo of V7 goes into card #2730.

- **V1. Start macOS 26.6 once** (the operator). **Done.** Hold the power button 10
  seconds until the Mac is off. Press and hold it until `Loading startup
  options`. Select `Macintosh HD` and click `Continue`. Do not hold
  Option and do not click `Always Use`: the stub must stay the startup
  disk for V4. Log in. Tell the leader.
- **V2. Copy the boot object** (the factory). **Done** by the overseer
  (mail 1855, Q21 = O1), not by this card. `m1n1.bin` of P5, the build
  of helios, SHA-256
  `3598a840e4a50cfa10329ac2c4d46fa7388454fa8ba309e73b7dda8e61ce20f4`,
  is on the Mac in two places, each with its hash checked:

  1. `/Users/Shared/m1n1-screen.bin`, on the Data volume of macOS 26.6.
  2. `m1n1-screen.bin` at the root of the volume `m1n1 proxy - Data`,
     the stub's Data volume.

  The stub's System volume `m1n1 proxy` is read-only from macOS, so the
  copy beside the boot object of S4, which the first text of this step
  planned with `mount -u -w`, was not made. FileVault is off, so both
  copies can be read from Recovery without a volume password.
- **V3. Shut the Mac down** (the operator): Apple menu, Shut Down. Wait
  25 seconds after the screen goes dark. Leave the charger on, and plug
  the cable to zeus into the port nearest the hinge.
- **V4. Into the stub's Recovery.** Press the power button and hold it
  until `Loading startup options`. Select `Options` and `Continue`. If
  it asks for a volume or a user, choose `Macintosh HD` and give the
  password. Open Utilities, Terminal.
- **V5. Name the new boot object.** In Terminal:

  ```
  diskutil mount "m1n1 proxy - Data"
  kmutil configure-boot -c "/Volumes/m1n1 proxy - Data/m1n1-screen.bin" \
      --raw --entry-point 2048 --lowest-virtual-address 0 \
      -v "/Volumes/m1n1 proxy"
  ```

  (*not tested*: the path under which Recovery mounts the stub's Data
  volume is an assumption. `diskutil mount` prints it, and `ls
  /Volumes` shows it.) If the file is not there, the second copy of V2
  is on the Data volume of macOS 26.6: `ls /Volumes` names it (`Data`
  or `Macintosh HD - Data`), and the `-c` argument is
  `/Volumes/<that name>/Users/Shared/m1n1-screen.bin`. If the volume
  `m1n1 proxy` is not under `/Volumes`, run `diskutil mount "m1n1
  proxy"` first.
  Give the name and the password
  when it asks. It is the command of S4 with another file, for the stub
  only. If `kmutil` says that this is not the paired recoveryOS or not
  1TR, shut down and do V4 again in one long press. If that fails
  twice, the stub is not the startup disk (the Recovery of `Options` is
  the one of the startup disk: *read*, the installer's `step2.sh`):
  stop and report. In macOS 26.6, `sudo bless --setBoot --mount
  "/Volumes/m1n1 proxy"`, the installer's own command, makes the stub
  the startup disk again.
- **V6. Start the page.** In Terminal: `reboot`. The Mac starts m1n1.
  Some seconds after its logo the screen clears and shows the page,
  white text on black, with `end of page` and `Running proxy...` as its last
  lines.
- **V7. The photo.** Take one photo of the whole screen, straight on,
  with no flash and no reflection, and check on the phone that every
  digit of the first and the last line can be read. If the page is
  cut off or wraps, take the photo all the same and say so. The page
  holds offsets and register values only (P3), so the photo may go into
  a message: put it into a message to the overseer as an image. The
  worker of #2730 reads the words from it.
- **V8. A second photo for the cause, if there is time.** The page
  shows the state with the cable of V3 in the port nearest the hinge.
  For the other port: hold the power button 10 seconds until the Mac is
  off, move the cable to the other port and the charger to the first,
  press the power button, choose nothing (the stub is the startup
  disk), and take a photo of the new page. Say which photo is which
  port, and whether zeus showed a device (`ls /dev/ttyACM*`).
- **V9. Leave the Mac in m1n1, or go back** to macOS 26.6 with S8. The
  boot object of the stub stays the page build until a later card
  names another. The undo is unchanged.

### Risks of the page (MR)

- **MR6. The page build has not run on a Mac.** It ran in the model
  (P4). If the Mac shows no page, m1n1's text, or a black screen, V1
  brings macOS 26.6 back, and the boot object of S4 (`boot.bin`, in
  `/Volumes/m1n1 proxy/Finish Installation.app/Contents/Resources`) can
  be named again with the command of S4.
- **MR7. The reading has the limit of MR2:** it is the state that iBoot
  leaves for a boot object that is not a kernel.
- **MR8. The two reads of the port controllers add I2C traffic before
  `usb_init()`.** They are reads of five registers, on the bus that
  `usb_init()` uses right after. If they changed the fault, V8's cable
  check on zeus would show it.
- **MR9. A photo can be misread.** 272 words of 8 digits: the worker of
  #2730 reads each word twice, and a word that cannot be read is asked
  for again and not guessed.

## Sources

m1n1 v1.9.9 (T2, MIT), read and built: `Makefile`, `src/main.c`,
`src/mcc.c`, `src/kboot.c`, `src/usb.c`, `src/usb_dwc3.c`,
`src/tps6598x.c`, `src/iodev.h`, `src/exception.c`,
`src/proxy.c`, `proxyclient/m1n1/proxy.py`, `proxyutils.py` and
`setup.py`. The Asahi installer (MIT), a source that the design's list
does not have, read at `0259acb983e7` of 2026-11-24 and staged as the
package v0.9.2: `src/main.py`, `src/stub.py`, `src/osinstall.py`,
`src/m1n1.py`, `src/system.py`, `src/reporting.py`, `src/install.sh`,
`src/step2/step2.sh`, `scripts/bootstrap-prod.sh`, and
`installer_data.json` of its data repo. Nothing of either is copied but
the two command lines of S4. No Apple file was downloaded or opened.

For card #2737 (MC6o), read on 2026-12-18 and allowed by the card beside
the design's list: m1n1 at the tag v1.9.9 and to the main branch at
`1c6e5d89` (`src/usb.c`, `src/usb_dwc3.c`, `src/usb_dwc3_regs.h`,
`src/tps6598x.c`, `src/i2c.c`, `src/main.c`, `src/fb.c`,
`src/display.c`, `src/exception.c`, `src/proxy.c`, `src/firmware.h`,
`src/memory.c`, `config.h`, `Makefile`, and the log of the 121 commits
between them), the m1n1 issues #101, #636 and #683, the Asahi
documentation at `91f1406` (`sw/tethered-boot.md`,
`sw/tethered-boot-macos-host.md`, `sw/m1n1-user-guide.md`,
`platform/dev-quickstart.md`, and a search of all pages for firmware
versions), the Asahi installer's `src/step2/step2.sh` and `src/stub.py`
on its main branch (MIT), and the Linux driver of the port controller
in the Asahi tree (`drivers/usb/typec/tipd/core.c` and `tps6598x.h`,
GPL-2.0: register numbers, bit positions and command names only).
Nothing is copied but the command line of V5. The patch holds the lines
of m1n1 v1.9.9 (MIT) that its hunks need as context.
