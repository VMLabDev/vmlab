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
- **After the page was read (card #2813):** neither port controller
  reported a data connection. A build of m1n1 that asks for the device role is
  made and tested in the model, and the next visit has the steps W1 to
  W9: "The device role of the USB-C ports, and the next visit". The Mac
  runs macOS 26.6 again and its startup disk is `Macintosh HD`.
- **Prepared for the install of macOS 13.7.8 (card #2813, MQ-T = O2):**
  the empty APFS volume `vmlab-ventura` is made in the container of
  macOS, and the installer on m1 is checked. The install is the
  operator's, at the same visit: "The install of macOS 13.7.8 (I)".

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

## The device role of the USB-C ports, and the next visit (card #2813, MC6p)

The page of card #2737 was read on 2026-12-18: after `usb_init()` the
data status of neither port controller shows a data connection (the card
of this section gives that reading; the values of the photo are not in
the repo). The reading of #2730 came from
the screen. A trace of the SEP (card #2815) needs the proxy itself, so
this section builds the fix that "The fix" above left open. Its codes
are `H` (a fact of the sources), `B` (a fact of the patch and its build),
`T` (a fact of the test in the model), `W` (a step of the visit) and `MR`
(a risk). The facts of the Mac are *measured* on 2026-12-19 over the
connection `m1`, read-only, apart from one empty file made and removed on
the stub's Data volume to see that it takes a write.

### What the sources say (H)

- **H1. No driver asks the port controller for a data role on a plain
  cable.** The Linux driver reads the status, the power status and the
  data status, and follows them: a USB 2.0 or USB 3 connection in the
  data status with bit 7 set is the device role, without bit 7 the host
  role (*read*, `drivers/usb/typec/tipd/core.c`, `cd321x_update_work`,
  and `tps6598x.h`). The role is the controller's own, from the CC
  wire. On a USB-C to USB-A cable the Mac can only be the device.
- **H2. The commands that change a role are swaps of USB Power
  Delivery.** `SWUF` makes the port the upstream facing port (the
  device), `SWDF` the downstream facing port (the host), `SWSk` and
  `SWSr` the power sink and source (*read*, `tipd/core.c`,
  `tps6598x_dr_set` and `tps6598x_pr_set`). The driver sends the 4
  bytes to register 0x08, polls it for 0 for at most 1 s, and reads the
  result in the low four bits of the first byte of register 0x09: 0
  done, 1 timeout, 3 rejected (`tps6598x_exec_cmd_tmo`). m1n1 has the
  same pair for the host direction in an experiment script
  (`proxyclient/experiments/i2c.py`: `SSPS`, then `SWDF` and `SWSr` on
  both controllers). A swap needs a partner that speaks Power Delivery:
  a USB-C port of a computer does, a USB-A port does not.
- **H3. The power state command is the only other one.** m1n1 and Linux
  both send `SSPS` with the state 0 when register 0x20 does not read 0
  (`src/tps6598x.c`, `tps6598x_powerup`. `tipd/core.c`,
  `cd321x_switch_power_state`). The Linux driver of the Apple
  controller sends nothing else at its start: its `init` and `reset`
  are empty.
- **H4. Linux brings the PHY and the USB controller up after the port
  controller reports a connection, m1n1 before.** The header of
  `drivers/usb/dwc3/dwc3-apple.c` gives the reason: the USB 2.0 wires
  go through a repeater that the port controller resets each time the
  CC wires connect or disconnect, and the PHY must then be reset to be
  in step with it. With the PHY and the controller left running, only
  the first connection is ever seen. m1n1 runs `usb_phy_bringup()` for
  every port inside `usb_init()`, right after the `SSPS` of the
  controllers, with no wait for a connection (`src/usb.c`).
- **H5. The device side of the PHY is what m1n1 writes.** Linux's
  `phy-apple-atc` forces the two VBUS signals of the USB 2.0 PHY on,
  takes it out of its resets and its power-down, sets the run value,
  and clears the three host bits of the signal register for the device
  mode (`drivers/phy/apple/atc.c`, `atcphy_usb2_power_on` and
  `atcphy_usb2_set_mode`). m1n1 writes that register with the VBUS
  bits set and the host bits clear. No mux register of the SoC is
  written for USB 2.0 by either: the Linux tree joins the connector's
  high-speed endpoint to the DWC3 directly (`t8103-jxxx.dtsi`).
- **H6. The ports of the J293.** `hpm0` at I2C address 0x38 is the
  port of `usb-drd0` and `atc-phy0`, `hpm1` at 0x3f that of `usb-drd1`
  and `atc-phy1` (`t8103-jxxx.dtsi`). `hpm0` is the DFU port, the one
  nearest the hinge (U3). m1n1 offers its proxy on both (MC1).
- **H7. So two things are left that m1n1 can do, and the texts cannot
  say which the Mac needs.** Ask for the device role with `SWUF` where
  a plug has no USB 2.0 connection in the device role (H2), and reset
  the PHY after the controller had time to connect (H4). A port with
  no plug at all (status bit 0 clear) has no command in any source.

### The patch (B)

- **B1.** `hv/scripts/m1n1-usb-role/vmlab-usb-role.patch`, on top of
  the screen page patch: one new file, `src/vmlab_usb_role.c`, with its
  header, and 31 lines in six files. Build option `VMLAB_USB_ROLE=1`,
  with `VMLAB_SCREEN=1`. Between `usb_init()` and `usb_iodev_init()`,
  for each port controller:
  1. wait up to 2 s, in steps of 100 ms, for the plug (H4: time for
     the controller after `SSPS`);
  2. with a plug, and a data status that does not have the bits 0, 4
     and 7 (H1), send `SWUF` with the limit of 1 s (H2) and wait up to
     2 s for those bits;
  3. after both controllers, run `usb_phy_bringup()` again for each
     port with a plug (H4), before its USB controller is started.
  A port with no plug gets no command and no second PHY bring-up.
- **B2. The page of this build** has 10 lines and m1n1's `Running
  proxy...`. The words of the memory controller are left out:

  ```
  vmlab MC6p role page, chip 8103, 152 columns. hpm: mode pwr status powerstatus datastatus
  hpm0 before: mode ........ pwr .. st ........ ps .... ds ........
  hpm0 after : (the same)
  hpm1 before: (the same)
  hpm1 after : (the same)
  hpm0 role  : wait .. st ........ ds ........ cmd SWUF res . st ........ ds ........ phy .
  hpm1 role  : (the same)
  usb0 dsts,dctl,gctl: ........ ........ ........  phy +0,+4,+8: ........ ........ ........
  usb1 dsts,dctl,gctl: (the same)
  end of page
  ```

  `before` is before `usb_init()`, `role` is step 1 and 2 (the wait in
  steps, the status and the data status before the command, the
  command and its result, both after it, and the return value of the
  second PHY bring-up), and `after` and the `usb` lines are 3 s after
  the USB controllers started. A role line of a port with no plug ends
  with `no plug, no command`. `cmd ---- res -` is a port that was a USB
  2.0 device already. `res` is 0 done, 1 timeout, 3 rejected (H2), -2 a
  failed register access, -3 no end within 1 s, -4 a command that the
  controller does not know.
- **B3. The build.** `hv/scripts/m1n1-usb-role/build.sh <directory>`
  takes the pinned source archive of `hv/scripts/asahi-m1n1.sh`,
  applies both patches and runs `make RELEASE=1 VMLAB_SCREEN=1
  VMLAB_USB_ROLE=1 USE_CLANG=1 BUILDSTD=1 ARCH=aarch64-linux-gnu-`.
  Built on helios in `/home/vmlab/src/stc/b2813/m1n1-1.9.9`, with the
  toolchain of P5: `build/m1n1.bin`, 3,866,624 bytes, SHA-256
  `1ce3620cb8567c1d5b89bc39a90273d7e39c4ca2f3685866359b3cff8d2cccfa`.
  zeus was not needed.

### The test in the model (T)

- **T1. What the model got.** The port controller of vmlab-hv's M1
  machine knows a port with a USB host on its cable: a plug, the port
  as the data host, and `SWUF` and `SWDF` (`apple/cd321x.rs`). The
  DWC3 of such a port has a device half: the device and endpoint
  commands, the event buffer, and a host inside the model that resets
  the bus and enumerates the device (`usb/dwc3/device.rs`). The
  machine description names the port (`apple_typec_host`), and the
  tree then has what m1n1 starts its gadget by. The host is a fake in
  the process of vmlab-hv: no USB device of helios is opened.
- **T2. The result.** The test
  `m1n1_with_the_role_patch_asks_for_the_device_role_and_a_host_enumerates_its_proxy`
  of `s1_apple` runs the build of B3 with the host on port 1 (1
  passed, on helios). The controller of port 1 gets `SSPS` and then
  `SWUF`, in that order and nothing else. Its role line reads `wait 00
  st 0010006d ds 00000011 cmd SWUF res 0 st 0010002d ds 00000091 phy
  0`: the values of the model. m1n1 prints `USB1: initialized`, and
  the host enumerates the device 1209:316d at address 1, configuration
  1 with 4 interfaces, from m1n1's own descriptors.
- **T3. What the test does not show.** The model's controller does what
  H1 and H2 say. Whether the controller of the Mac takes `SWUF`,
  and whether its data status then changes, is not known before W7.
  The model has no repeater and no PHY state, so step 3 of B1 is
  shown to run and not to be needed.

### The steps of the visit (W)

One visit at the Mac, with the cable to zeus. The steps W1 to W9
write nothing of `Macintosh HD`, its `Data`, `Preboot`, `Recovery` or
`VM`, and do not change the policy of macOS 26.6: the commands name the
stub's volume. The state now (*measured*): the Mac runs macOS 26.6, its
startup disk is `Macintosh HD`, the volumes `m1n1 proxy` and `m1n1
proxy - Data` are mounted, and the page build of V2 is still at both
places of V2.

The same visit installs macOS 13.7.8 (the operator's answer MQ-T = O2):
the steps I1 to I9 are after W9, in "The install of macOS 13.7.8 (I)".
**The order of the whole visit,** which ends with the Mac in m1n1 and
needs no step twice:

1. With the USB stick (path 1): I4 to I6, then W3 to W9.
2. With no stick (path 2, *untested*): W3 to W5, then I7 and I8 in the
   same Terminal, I6, and then W6 to W9. W6 then starts with one more
   step, which I8 names.

The install comes before the readings of m1n1 in both orders, because
an install makes its new volume the startup disk, and W3 to W6 make the
stub the startup disk again. If the install fails at any step, go on
with the W steps: they do not need it.

- **W1. Copy the boot object** (the factory, before the visit, no hand
  at the Mac). `m1n1.bin` of B3 from helios to the root of the volume
  `m1n1 proxy - Data` on the Mac, as `m1n1-role.bin`, and check its
  SHA-256 there (`shasum -a 256`): it begins `1ce3620c`. That volume
  takes a write as `vmlab` from macOS. It is not a volume of macOS
  26.6. **Not done by this card.**
- **W2. On zeus, before the visit:** `sudo dmesg -w` in one terminal,
  left open, so that a connect shows by itself. S6's `setfacl` line is
  for when the ports show.
- **W3. Make the stub the startup disk.** At the Mac: Apple menu, Shut
  Down. Wait 25 seconds after the screen goes dark. Press the power
  button and hold it until `Loading startup options`. Select `m1n1
  proxy`, hold Option, and click `Always Use`. The Mac starts the page
  build of V2 (the page of MC6o). That page shows that the stub is the
  startup disk. Needed because the Recovery of W4 is the one of the
  startup disk.
- **W4. Into the stub's Recovery.** Hold the power button 10 seconds
  until the Mac is off. Wait 25 seconds. Press the power button and
  hold it until `Loading startup options`. Select `Options` and
  `Continue`. If it asks for a volume or a user, choose `Macintosh HD`
  and give the password. Open Utilities, Terminal.
- **W5. Name the new boot object.** In Terminal:

  ```
  diskutil mount "m1n1 proxy - Data"
  kmutil configure-boot -c "/Volumes/m1n1 proxy - Data/m1n1-role.bin" \
      --raw --entry-point 2048 --lowest-virtual-address 0 \
      -v "/Volumes/m1n1 proxy"
  ```

  It is the command of V5 with the new file. The notes of V5 hold: `ls
  /Volumes` shows the names, `diskutil mount "m1n1 proxy"` if that
  volume is not there, and if `kmutil` says that this is not the
  paired recoveryOS or not 1TR, shut down and do W4 again in one long
  press.
- **W6. The cable, then the start.** The charger in the port away from
  the hinge. The cable to zeus in the port nearest the hinge (`hpm0`,
  H6), its other end in a USB-C port of zeus (the swap of H2 needs a
  partner that speaks Power Delivery). In Terminal: `reboot`. Some
  seconds after m1n1's logo the screen clears and shows the page of
  B2, with `end of page` and `Running proxy...` as its last lines. It
  comes some seconds later than the page of V6 did (MR13).
- **W7. The readings.** (1) One photo of the whole screen, as V7. The
  page holds register values of the port controllers and the USB
  blocks only, so it may go into a message to the overseer. (2) On
  zeus: whether `dmesg` showed a new USB device, and `ls
  /dev/ttyACM*`. Two ports there mean that the proxy works: run S6's
  `setfacl` line and tell the leader.
- **W8. If zeus shows nothing: the other cable and the other port,**
  one change at a time, each with a restart (hold the power button 10
  seconds, press it again, choose nothing) and a photo: (a) the same
  port with the USB-C to USB-A cable of S6 in a USB-A port of zeus,
  (b) the USB-C cable in the other port of the Mac, the charger in the
  first. Say which photo is which.
- **W9. Leave the Mac in m1n1 when the proxy works** (card #2815 reads
  from zeus). **To go back:** S8, which makes `Macintosh HD` the
  startup disk again. The boot object of the stub stays the role build
  until a later card names another, and the command of V5 names the
  page build again. The undo of the stub is unchanged.

### The install of macOS 13.7.8 (I)

The operator's answer of 2026-12-19 (MQ-T = O2, `DESIGN.md`): macOS
13.7.8 goes on a new APFS volume of m1 at this visit, and the SEP
trace of card #2815 runs it under the m1n1 hypervisor. Apple no longer
signs 13.5. The installer refuses to run on macOS 26.6 itself, so it
starts from a USB stick (path 1) or from a Recovery (path 2).

**What the install touches.** The target is the volume
`vmlab-ventura`, and nothing else is named in any command. The
installer makes that volume a pair of its own (`vmlab-ventura` and
`vmlab-ventura - Data`), and it adds a folder of its own to the
volumes `Preboot` and `Recovery` of the container, which all the
systems of one container share (*from memory*). It does not change,
erase or resize `Macintosh HD` or `Data`. **Never choose `Macintosh
HD` or `Data` as the target, and never use Disk Utility's `Erase` on
anything inside the Mac at this visit.**

- **I1. What the operator brings.** A USB stick of 16 GB or more
  (everything on it is erased), the cable and the charger of W6, and
  a network for the Mac (Wi-Fi or a cable): the installer asks Apple
  to sign the install for this Mac (*from memory*). The password of a
  user of macOS 26.6 is asked for in I5 and I7.
- **I2. Prepared by the factory over ssh (done, *measured*
  2026-12-19).** (a) `/Applications/Install macOS Ventura.app` is on
  m1, about 11 GB, with `createinstallmedia` and `startosinstall` in
  its `Contents/Resources`, and its list of assets names the version
  13.7.8. (b) The container of macOS has 413 GB free of 457. (c) The
  volume `vmlab-ventura` is made in that container (`disk4s8`), empty
  and mounted, with:

  ```
  diskutil apfs addVolume disk4 APFS vmlab-ventura
  ```

  It needed no root. An APFS volume takes its space from the free
  space of the container as it fills, so nothing was resized. The
  volume `Ventura` beside it (`disk4s7`, empty) is not of this card
  and was not touched. FileVault is off.
- **I3. The stick** (before the visit, at the Mac or over ssh, with
  the stick in a port of the Mac itself: through the hub the Mac
  showed no disk, overseer mail 2005):

  ```
  ls /Volumes
  sudo "/Applications/Install macOS Ventura.app/Contents/Resources/createinstallmedia" \
      --volume "/Volumes/<the name of the stick>" --nointeraction
  ```

  It erases the stick, takes some tens of minutes, and names the
  stick `Install macOS Ventura`. It is done when the command ends
  and the stick holds `Install macOS Ventura.app`. **Done, *measured*
  2026-12-19:** a stick of 31 GB is in a port of the Mac, a
  `createinstallmedia` that this card did not start ran onto it and
  ended, and the stick's volume `Install macOS Ventura` holds the
  app, 13 GB in all. The card left that run alone. Whether the stick
  starts is known at I4.
- **I4. Path 1: start the installer of the stick.** Apple menu, Shut
  Down. Wait 25 seconds after the screen goes dark. The stick in a
  port of the Mac itself. Press the power button and hold it until
  `Loading startup options`. Select `Install macOS Ventura` and
  `Continue`. Choose the network in the menu bar if it asks.
- **I5. The target.** `Install macOS Ventura`, `Continue`, agree to
  the licence. In the list of disks choose **`vmlab-ventura`** (if
  the list shows only one disk, click `Show All Disks`). Give the
  password of a user of macOS 26.6 if it asks for an owner of the
  disk. The install then runs by itself, with some restarts: 30 to 60
  minutes (*from memory*). The charger stays in.
- **I6. The first start of 13.7.8.** The Mac starts the new system
  and its setup assistant. Make one local user (write its name and
  password down for card #2815, and send them to nobody over the
  factory), no Apple ID, no migration, and take the other pages as
  they come. At the desktop: Apple menu, Shut Down. The startup disk
  is now `vmlab-ventura` (MR15). Take the stick out.
- **I7. Path 2, with no stick (*untested*, no source read says that
  it works).** After W5, in the Terminal of the stub's Recovery (the
  recoveryOS 13.5 that is paired with the stub):

  ```
  diskutil mount "Macintosh HD"
  diskutil mount "Data"
  diskutil mount "vmlab-ventura"
  ls -d /Volumes/*/Applications/"Install macOS Ventura.app"
  ```

  The last line prints where the installer is. The card names
  `/Volumes/Macintosh HD/Applications`, and from a Recovery it may
  be `/Volumes/Data/Applications` instead, because the apps a user
  installs are on the data volume (*from memory*). Then, with the
  path that `ls` printed:

  ```
  "<that path>/Contents/Resources/startosinstall" \
      --agreetolicense --volume /Volumes/vmlab-ventura
  ```

  If it asks for a user and a password, they are the ones of macOS
  26.6. It needs the network (Wi-Fi in the menu bar of Recovery).
  The mounts read the two volumes of macOS 26.6 and write nothing
  there.
- **I8. After I7.** If `startosinstall` ends with an error, write
  its last line down (it holds no value of the Mac's identity that
  the factory needs: do not send serial numbers), and go on with W6.
  If it restarts the Mac and installs: I6 follows, and then W6 with
  one step before it, because the startup disk is `vmlab-ventura`
  now: shut down, hold the power button until `Loading startup
  options`, select `m1n1 proxy`, hold Option, click `Always Use`.
  The Mac then starts the role build that W5 named, and W6 goes on
  at its cable.
- **I9. What to tell the leader.** Which path ran, whether 13.7.8
  reached its desktop, and the name of the volume it is on. The
  check from macOS 26.6 or over ssh, when the Mac next runs it:
  `diskutil list disk4` shows `vmlab-ventura` with a size of some
  GB.

What path 2 does not know (*untested*): whether a Recovery of 13.5
mounts the container that macOS 26.6 wrote, whether `startosinstall`
runs from a Recovery, and whether Apple signs an install that a 13.5
Recovery starts. If one of them fails, path 1 remains, with the stick
in a port of the Mac itself.

**To undo the install:** from macOS 26.6, `diskutil apfs deleteVolume`
of `vmlab-ventura - Data` and then of `vmlab-ventura`, by those names
only. To undo the preparation alone: `diskutil apfs deleteVolume
vmlab-ventura`.

### What each reading means

| The role line of the port with the cable | `dmesg` on zeus | Meaning |
|---|---|---|
| `no plug, no command` | nothing | The controller sees no cable (K2). No source has a command for that (H7). |
| `cmd SWUF res 0`, and the second `ds` has the bits 0, 4 and 7 | a device | The role was the fault, and the proxy works. |
| `cmd SWUF res 0` and that `ds` | nothing | The controller connects and the wires carry nothing (K4): the PHY or the repeater. `dsts` of the `usb` line says whether the controller saw a reset. |
| `cmd SWUF res 3` or `res 1` | nothing | The partner refused the swap, or is no Power Delivery partner: W8 (a). |
| `cmd SWUF res -4` | nothing | The controller of the Mac does not know the command. |
| `cmd ---- res -` | a device | The wait and the second PHY bring-up were enough (H4). |

### Risks of the role build (MR)

- **MR10. The build has not run on a Mac.** As MR6: if the Mac shows no
  page, S8 brings macOS 26.6 back, and the command of V5 names the
  page build again.
- **MR11. `SWUF` goes to every port with a plug and no USB 2.0 device
  connection,** so also to the port of the charger. A charger answers
  a data role swap with a refusal, and the page shows `res 3`. If the
  Mac lost its charge contract by it, the screen of the Mac would say
  so only by its battery: start the visit with a charged battery.
- **MR12. The second PHY bring-up repeats writes** that m1n1 made some
  seconds before, with the USB controller not yet started. It is the
  order of Linux (H4). If it were the cause of a new fault, the page
  would still print: it needs no USB.
- **MR13. The start takes longer:** up to 2 s for each port without a
  plug, and up to 3 s for a port whose `SWUF` changes nothing.
- **MR14. The Mac's startup disk changes in W3.** S8 puts it back. A
  start of the Mac by itself between W3 and S8 runs m1n1 and not
  macOS.
- **MR15. The install makes `vmlab-ventura` the startup disk**
  (*from memory*). W3 (path 1) or I8 (path 2) makes the stub the
  startup disk after it, and S8 makes it `Macintosh HD`. Neither
  changes a volume of macOS 26.6.
- **MR16. The install writes the shared `Preboot` and `Recovery`
  volumes of the container,** a folder of its own in each (*from
  memory*). A second container would avoid that and needs a resize
  of the container of macOS 26.6, which the operator ruled out.
- **MR17. An older macOS beside a newer one in one container.** The
  container was last written by macOS 26.6. Whether the installer of
  13.7.8 takes a volume of it is not known before I5. If it refuses,
  nothing was written, and the W steps go on.
- **MR18. A wrong target in I5 or I7 would destroy macOS 26.6.** The
  name `vmlab-ventura` is ours and is in every command. The installer
  does not erase a volume that it is not told to.

## The USB 2.0 path after the port controller, and later builds without a visit (card #2840, MC6q)

The pages of W7 and W8 (card #2840, overseer mail 2054 and the card's
worklog) were read on 2026-12-19. With the USB-C cable to a USB-C port
of zeus the data status of the port stayed clear after `SWUF`; with the
USB-A cable of W8 (a) the controller of the same port reported a USB 2.0
connection in the device role by itself, and zeus still saw no USB
event. The register values of the pages are in the card and its
worklog, not here (Q35 = O2): this section names bits. Its codes are `R`
(a reading of the pages), `L` (a fact of the sources), `N` (a fact of
the build), `X` (a fact of the test in the model), `J` (a one-time
step), `G` (a step of a later build) and `MR` (a risk).

### What the pages say (R)

Bits by `tps6598x.h` of the Linux driver (the TI layout, which the
driver uses for the CD321x) and `dwc3/core.h`.

- **R1. The data role was never the fault.** Status (0x1a): on both
  pages the port with the cable to zeus has the plug (bit 0), the
  connection state 6 (bits 3:1, a connection without Ra), the port role
  sink (bit 5 clear) and the data role clear (bit 6): the Mac's port is
  the upstream facing port, the device, before any command. `SWUF` on
  the first page had nothing to swap: it ended with 0 and changed
  nothing (H2 of MC6p).
- **R2. The first page: the controller made no data connection.** The
  data status (0x5f) of that port is clear before and after `SWUF`:
  no data connection (bit 0), no USB 2.0 (bit 4). The power status
  (0x3f) has a connection (bit 0) and a Power Delivery contract (bits
  3:2 = 3). So zeus's USB-C port was a Power Delivery source and gave
  the controller no USB data connection.
- **R3. W8 (a): the controller is satisfied.** The data status has a
  data connection (bit 0), the plug upside down (bit 1), USB 2.0 (bit
  4), USB 3 (bits 5 and 6) and the device role (bit 7), and the power
  status the default USB current (bits 3:2 = 0, no Power Delivery, as a
  USB-A port gives). That is what Linux's `cd321x_update_work` takes as
  a USB connection in the device role. The role build sent no command
  there (`cmd ---- res -`).
- **R4. The charger port on W8** has a data connection in the device
  role (bits 0 and 7) and neither USB 2.0 nor USB 3: a charger.
- **R5. The other fields.** Mode (0x03) is `APP `, the application
  firmware (`TPS_MODE_APP`). The system power state (0x20) is S0 after
  m1n1's `SSPS`. Some bits of the status, of the system power state
  before `SSPS` and of the power status are not explained by any source
  read. The pages are kept on the card's worklog, not here (Q35 = O2).
- **R6. The DWC3 never saw the bus.** `DSTS` on both pages and both
  ports: the link state (bits 21:18) 3, which in high speed is the
  suspend state; the start-of-frame number (bits 16:3) 0; the core idle
  (bit 23) and the receive FIFO empty (bit 17); not halted (bit 22).
  `DCTL` has the run bit (31), `GCTL` the port capability device (bits
  13:12 = 2). A device whose pull-up a host sees is reset by that host
  within about 100 ms and then gets a start of frame every 125 us; this
  one sat in suspend with no frame and no event: no host reached its
  wires.
- **R7. The USB 2.0 PHY words.** The page reads `USBCTL` (+0), `CTL`
  (+4) and `SIG` (+8). Some of their bits are not
  explained by any source read. The words are kept on the card's
  worklog, not here (Q35 = O2).

### The cause (L)

- **L1. The `ds 00000000` of the first page is the partner,** not a
  command that m1n1 lacks (R2, R3). The same port of the Mac makes a
  USB 2.0 device connection by itself with a USB-A host (W8 (a)).
  Linux sends the CD321x nothing but `SSPS` (`cd321x_switch_power_state`),
  no source read has a data control register or a mux command for it
  (`tipd/core.c` has none), and the commands `LOCK`, `DBMa` and `DVEn`
  of m1n1's later debug USB (upstream commits `04bad8c990` and
  `1a0e81f9dc`, after v1.9.9) route the DFU port to the SoC's debug USB,
  which is not the proxy. So the type C host needs a USB-C port of zeus
  that is a USB host on that cable, or the USB-A cable. The TI technical
  reference of the TPS65987 was not read.
- **L2. The fault is between the DWC3 and the connector** (R3, R6).
  The USB 2.0 wires run from the DWC3 through the USB 2.0 PHY of the
  type C PHY and an eUSB2 repeater that the port controller resets on
  each connection of the CC wires (`dwc3-apple.c`, its header). m1n1
  v1.9.9 and Linux bring that PHY up differently (`src/usb.c`,
  `usb_phy_bringup`; `drivers/phy/apple/atc.c`):

  | Step | m1n1 v1.9.9 | Linux |
  |---|---|---|
  | `SIG` | one constant, written over what was there | the four VBUS override bits set, read-modify-write; the host bits cleared for the device role (`atcphy_usb2_set_mode`) |
  | `CTL` | the two resets set and cleared; the APB reset (bit 2) left asserted | out of low power, out of both resets, the APB reset released (`atcphy_usb2_power_on`) |
  | `MISCTUNE` | one constant | the two clock gate bits cleared, read-modify-write |
  | The ATC core | not touched | its reset released and its two power states woken, its clamp cleared (`atcphy_power_on`) |
  | The DWC3's reset in the pipe handler | released | held and clamped while the PHY powers up, then released (`atcphy_dwc3_reset_assert` and `_deassert`) |
  | `GUSB2PHYCFG` | the soft reset alone | `SUSPHY` set before the gadget starts (`dwc3_apple_init`) |
  | When | at `usb_init`, before a connection | after the port controller reports one |

  m1n1's sequence is the one of the Asahi tethered boot over USB on M1
  machines (the Asahi pages of MC6o's sources), and the sources do not
  say which of these differences the J293 with this firmware needs.
  The two constants came from traces of iBoot (the commit `940439b9a4`
  of m1n1 named their bits after Linux's driver without changing them).
  The role build already repeated m1n1's bring-up after the connection
  (`phy 0` on both pages), so the order alone is not it.
- **L3. So the cause is named down to the PHY, not to one bit.** The
  next build tries each difference of L2 on the Mac and reports which
  one a host answers (N1).

### The build (N)

- **N1.** `hv/scripts/m1n1-usb-path/vmlab-usb-path.patch`, on top of
  the screen page patch and the role patch, build option
  `VMLAB_USB_PATH=1`. Before `usb_init()` it reads what iBoot left in
  the USB 2.0 PHY, the ATC core and the pipe handler. After the role
  step, for each port whose controller reports a USB 2.0 connection in
  the device role (data status bits 0, 4 and 7), it tries, each one on
  top of the one before, and stops at the first that a host answers:

  | Attempt | What |
  |---|---|
  | A0 `m1n1` | nothing changed (the control) |
  | A1 `linux` | the DWC3 held and clamped, the PHY powered off and on in Linux's order with the APB reset released, the device role, the DWC3 released |
  | A2 `iboot` | A1 with iBoot's `SIG` and `MISCTUNE` in place of m1n1's constants |
  | A3 `core` | A2 with the ATC core's power-up, each power state polled for at most 100 ms |
  | A4 `susphy` | A3 with `SUSPHY` set before the DWC3 runs |

  Each attempt starts the port's DWC3, watches it for 3 s for an event
  (a bus reset or a connect done) or a moving start-of-frame number,
  and stops it. `usb_iodev_init()` then starts the proxy on the state
  that the last attempt left. The ATC core is 0x570000 above the USB
  2.0 PHY block on both ports (`t8103.dtsi`); its words are read under
  the exception guard. The patch writes no register of the port
  controllers.
- **N2. The page** of this build (`vmlab MC6q path page`) has the lines
  of the role page and, for each port:

  ```
  usb0 iboot : usbctl ........ ctl ........ sig ........ tune same core pwr ........ st ........ misc ........ aon ........ mux ........
  usb0 path  : ds ........ host at A1 linux
  usb0 A0 m1n1  : ctl ........ sig ........ cfg ........ dsts ........ ev 0 sof still none
  usb0 A1 linux : ctl ........ sig ........ cfg ........ dsts ........ ev 2 sof still HOST
  ```

  `tune` says only whether iBoot's `MISCTUNE` is m1n1's constant
  (`same`, `differs`, `--fault-`), never its value. `cfg` is
  `GUSB2PHYCFG` before the run bit, `ev` the count of events, `sof`
  whether the frame number moved, `core` (A3 and A4) the result of the
  core's power-up (0, or -1 and -2 for the state that did not come).
  A port with no such connection reads `no USB 2.0 device connection,
  no attempt`. 15 s at most for a port with no host.
- **N3. `VMLAB_REBOOT_S=<n>`** (`M1N1_REBOOT_S=<n>` for `build.sh`):
  with no host in any attempt, m1n1 restarts the Mac n seconds after
  the page. With a host it stays in its proxy, which can restart the
  Mac itself. For the setup without visits (J, G).
- **N4. The build.** `hv/scripts/m1n1-usb-path/build.sh <directory>`
  (the page build) and `build.sh <directory> stage1 <uuid>` (N5).
  Built on helios in `/home/vmlab/src/stc/b2840/chain/page/m1n1-1.9.9`:
  `build/m1n1.bin`, 3,866,624 bytes, SHA-256 beginning `820d44f0`. The
  copy of J3 is checked against it.
- **N5. The stage 1** is m1n1 v1.9.9 as it is, built with
  `CHAINLOADING=1`, with the line `chainload=<uuid>;m1n1/boot.bin` and
  zero bytes after it. m1n1 reads such a line after its image
  (`src/payload.c`) and loads the file from the FAT partition with that
  partition UUID on the internal disk (`rust/src/chainload.rs`), which
  is what the Asahi installer writes (`src/m1n1.py`, `src/osinstall.py`).
  It starts no USB and no page of its own when the file loads; when it
  does not, it runs its own proxy.

### The test in the model (X)

- **X1. The gate.** The M1 machine of vmlab-hv got
  `apple_usb2_phy_gate`: with it, the USB 2.0 wires of the port of
  `apple_typec_host` carry the host only while that port's USB 2.0 PHY
  is in the state of Linux's power-on for the device role
  (`apple/atcphy.rs`, `Usb2Phy`). That is a Mac on which m1n1's own
  bring-up is not enough (mark D: whether the J293 is such a Mac is
  what the visit measures). Without it the machine is as before.
- **X2. The page build in the model** (`m1n1_with_the_path_patch_finds_
  the_phy_bring_up_that_a_host_answers`, `s1_apple`): A0 gets no host,
  A1 gets the bus reset and the connect done, the page says `host at
  A1 linux`, m1n1 starts its proxy on that state, and the host of the
  model enumerates 1209:316d. Port 0, whose controller is the data
  host there, gets no attempt.
- **X3. The stage 1 in the model** (`m1n1_stage_1_loads_the_path_
  build_from_a_fat_partition_of_the_disk`): the stage 1 of N5 with a
  partition UUID of ours finds the partition on the NVMe disk, reads
  `m1n1/boot.bin` and starts it, and the page build then does X2.
  `hv/scripts/m1n1-usb-path/chain-model.sh` makes its disk.
- **X4. What the model does not show.** Whether the J293 needs any of
  A1 to A4, and the eUSB2 repeater, which the model does not have. A
  stop that the model showed was its own: after a stop and a start of
  the gadget its DWC3 kept the write position of the event buffer
  (fixed, a soft reset starts it over).

### Does a new build need a visit?

**Once more, and then not.** The boot object of the stub can only be
changed by `kmutil configure-boot` from the stub's paired recoveryOS
(V5, W5): a person at the Mac. So the MC6q build needs one visit. That
visit also puts in a stage 1 (N5) as the boot object, and from then on
every later build is the file `m1n1/boot.bin` of a FAT partition of
the internal disk, which macOS (26.6 or 13.7.8) can replace over ssh
as root without writing a volume of macOS 26.6.

What is left for a person after that depends on one untested command
(MR19): whether macOS can make the stub the startup disk for the next
start alone (`bless ... --setBoot --nextonly`). If it can, a build runs
with no hand at the Mac: the factory copies the file, starts the stub
once, and either zeus sees the proxy, or the page stays for n seconds
(N3) and the Mac comes back to macOS by itself. Only a failed build
needs a photo of the page, from someone in front of the screen. If it
cannot, each build needs the startup picker at the Mac (hold the power
button, choose the stub, then later choose macOS): no Recovery and no
Terminal, two choices.

### The one-time steps, before and at the next visit (J)

The disk has 884 MB free after the stub's container (`disk0s3`) and
before the Apple recovery container (*measured*, `diskutil list
internal`, from m1 read-only). J1 to J4 need root on m1 and write
only that free space and the stub's Data volume.

- **J1. The FAT partition** (factory, over ssh, as root on m1, before
  the visit). Check that the identifier of the stub's container is
  still `disk0s3` in `diskutil list internal`, then, as the Asahi
  installer does:

  ```
  sudo diskutil addPartition disk0s3 %EFI% %noformat% 512M
  diskutil list internal
  sudo newfs_msdos -F 32 -v VMLABBOOT /dev/r<the new partition>
  diskutil info <the new partition> | grep 'Partition UUID'
  ```

  The new partition is the one after `disk0s3` (`disk0s5` or the next
  free number). Keep its partition UUID in lower case for J2, in the
  factory's secrets or the card's worklog, not in the repo (it is a
  value of the Mac). `diskutil addPartition` takes only the free space
  after the partition named; it does not resize a container.
- **J2. The builds** (factory, on helios):
  `hv/scripts/m1n1-usb-path/build.sh <dir>` for the page build and
  `hv/scripts/m1n1-usb-path/build.sh <dir> stage1 <uuid>` for the
  stage 1 with the UUID of J1.
- **J3. The files** (factory, over ssh, on m1): `stage1.bin` to the
  root of `m1n1 proxy - Data` as `m1n1-stage1.bin`; then mount the FAT
  partition (`sudo diskutil mount <the new partition>`), make the
  folder `m1n1` on it and copy the page build's `m1n1.bin` there as
  `boot.bin`. Check both with `shasum -a 256` against helios, and
  unmount the FAT partition.
- **J4. The test of the next start** (factory, before the visit, while
  macOS 26.6 runs; *untested*, MR19). With the stub's system volume
  from `diskutil list` (the volume `m1n1 proxy`):

  ```
  sudo bless --setBoot --nextonly --device /dev/<the stub's system volume> --user vmlab --stdinpass
  ```

  If `bless` takes it, the Mac starts the stub at its next start only,
  and the visit ends with macOS as the startup disk (V4). Do not
  restart for it now: the stub still holds the role build. If `bless`
  refuses, write its last line into the worklog: each later build then
  needs the startup picker (above).

### The steps of the visit (V)

The visit is short: one Recovery and one `kmutil`, then the page. The
operator brings nothing new: the USB-A cable of W8 (a) and the charger.

1. **The Mac into the stub's Recovery.** If macOS runs: Apple menu,
   Shut Down, wait 25 seconds. Press the power button and hold it until
   `Loading startup options`. If the stub is not the startup disk
   (`Macintosh HD` or `vmlab-ventura` is): select `m1n1 proxy`, hold
   Option, click `Always Use` (W3), let it start, then hold the power
   button 10 seconds until it is off, wait 25 seconds, and press and
   hold again until `Loading startup options`. Select `Options` and
   `Continue`. Choose `Macintosh HD` and give the password if asked.
   Utilities, Terminal.
2. **The stage 1 as the boot object.** In Terminal:

   ```
   diskutil mount "m1n1 proxy - Data"
   kmutil configure-boot -c "/Volumes/m1n1 proxy - Data/m1n1-stage1.bin" \
       --raw --entry-point 2048 --lowest-virtual-address 0 \
       -v "/Volumes/m1n1 proxy"
   ```

   The notes of W5 hold.
3. **The cable, then the start.** The charger in the port away from
   the hinge, the USB-A cable of W8 (a) from zeus port 3-7 in the port
   nearest the hinge (`hpm0`). In Terminal: `reboot`. The screen shows
   m1n1's logo, then the page `vmlab MC6q path page` with `end of page`
   and `Running proxy...` last. It takes up to 20 s longer than the
   page of W6.
4. **The readings.** (1) One photo of the whole page. (2) On zeus:
   `journalctl -k` since the start, and `ls /dev/ttyACM*`. What the
   lines mean is in the table below. If the proxy works, leave the Mac
   in m1n1. If it does not, and J4 worked: shut down, start macOS from
   the startup picker, choose it with `Always Use`, so that macOS is the
   startup disk and the next build runs by G1 to G4.
5. **If the page does not come** within a minute of the logo: hold the
   power button 10 seconds, start again with nothing chosen. A stage 1
   that cannot read `m1n1/boot.bin` runs its own proxy and shows no
   page (MR20); say which happened.

### A later build, with no visit (G)

When J4 worked and macOS is the startup disk:

- **G1.** The factory builds the page build on helios and copies its
  `m1n1.bin` over ssh to the FAT partition as `m1n1/boot.bin` (mount,
  copy, `shasum -a 256`, unmount), with `M1N1_REBOOT_S=300` so that a
  failed build comes back by itself.
- **G2.** `sudo bless --setBoot --nextonly ...` as in J4, then `sudo
  shutdown -r now`.
- **G3.** The overseer reads zeus's kernel log. A proxy device there
  is the result. Otherwise, if someone is at the Mac in the 5 minutes,
  a photo of the page.
- **G4.** After 5 minutes with no host the Mac restarts into macOS, and
  m1 answers over ssh again.

Without J4, G2 is the startup picker at the Mac, and G4 is the picker
again.

### What each line of the page means

| Line of the port with the host | zeus | Meaning, next step |
|---|---|---|
| `host at A0 m1n1` | a device | The port works with m1n1's own bring-up now: the cable or the host was the fault before. |
| `host at A1 linux` | a device | Linux's order with the APB reset released is the fix. Write it into m1n1's `usb_phy_bringup` for every later build. |
| `host at A2 iboot` | a device | m1n1's constants were the fault. Keep iBoot's two registers. |
| `host at A3 core` | a device | The ATC core's power was needed. |
| `host at A4 susphy` | a device | `SUSPHY` was needed. |
| `host at A<n>` | nothing | The DWC3 saw a host and zeus kept nothing: the enumeration failed (`dmesg` says why). |
| `no host in A0 to A4` | nothing | None of L2's differences reaches the wires: the eUSB2 repeater or something no source names. A trace of macOS's own USB bring-up under the m1n1 hypervisor needs a working proxy, so the next step is a card of its own. |
| `no USB 2.0 device connection` | nothing | The controller has no USB 2.0 device connection on that port (R2): a cable or a host port without USB data. |
| `core -1` or `core -2` | | The ATC core did not wake; A3 and A4 ran without it. |

### Risks of the MC6q build (MR)

- **MR19. `bless --nextonly` for the stub is not tested** (J4). Without
  it every later build needs the startup picker at the Mac.
- **MR20. A broken `m1n1/boot.bin`** (a bad copy) makes the stage 1 run
  its own proxy with no page; a build that hangs after the chainload
  needs the power button and the picker. The checksum of G1 guards
  the copy.
- **MR21. The attempts write the PHY, its core and the pipe handler**
  of a port with a USB 2.0 device connection only, in the order of
  Linux's driver, with the DWC3 held. Polls end after 100 ms. If a
  write were to hang the SoC, the page would not come (V5).
- **MR22. The FAT partition takes 512 MB of the 884 MB free.** It is
  outside every container; the undo is `sudo diskutil eraseVolume
  free none <the partition>` (*from memory*) and nothing else.
- **MR23. The partition UUID is a value of the Mac.** It goes into the
  stage 1 on helios and on the Mac, and nowhere in the repo.

## The one-time steps done (card #2845, MC6r)

J1 to J4 were done over ssh on 2026-12-20, with macOS 26.6 running and
no restart. The partition UUID is in the card's worklog only (MR23).

- **J1.** `diskutil addPartition disk0s3 %EFI% %noformat% 512M` made
  `disk0s6` (type EFI, 512.0 MB) right after the stub's container;
  372.0 MB stay free before the Apple recovery container. `newfs_msdos
  -F 32 -v VMLABBOOT` gave a FAT32 with 4096-byte sectors (the disk's
  own) and 124,724 clusters.
- **J2.** `build.sh <dir> stage1 <uuid>` on helios (`b2845/stage1`):
  `stage1.bin`, 3,870,781 bytes, SHA-256 beginning `0ee85ede`. The
  page build is the one of N4 (`820d44f0`), not built again.
- **J3.** `m1n1-stage1.bin` at the root of `m1n1 proxy - Data` and
  `m1n1/boot.bin` on `disk0s6`, both with the SHA-256 of helios; the
  FAT copy was hashed again after a read-only mount. The files went
  from helios to m1 through the factory's connections, gzip and base64
  in pieces: there is no direct path between the two machines. Copies
  are in `/Users/vmlab/m1n1-stub/b2845`.
- **J4.** `bless --setBoot --nextonly --device <m1n1 proxy> --user
  vmlab --stdinpass` ended with 0 and said nothing. `bless --getBoot`
  still names `Macintosh HD`. Whether the next start goes to the stub
  is seen only at that start (MR19 stays open until G2 is first run).
  Until the visit, a restart of the Mac lands once in the stub with
  the role build; the visit goes through the picker, so V1 to V5 do
  not change.

The visit is V1 to V5 as written. It was done on 2026-12-20; its page is
read in the next section (MC6s).

## The visit page read, the replug build, and tries with no hand (card #2857, MC6s)

The operator did V1 to V3 on 2026-12-20 (overseer, the worklog of
#2845). The page came, ended in `Running proxy...`, and zeus saw nothing:
no `ttyACM`, no USB event, port 3-7 empty. The register values of the
page are in that worklog and not here (Q35 = O2): this section names
bits and fields. Codes: `R` (a reading), `L` (a fact of a source), `N`
(the build), `X` (the test in the model), `J` (a one-time step), `G` (a
step of a later build), `MR` (a risk), continuing those of MC6q.

### What the page says (R)

- **R8. The port controller is satisfied, as at W8 (a).** `hpm0` (the
  port with zeus's USB-A cable) reads, before and after m1n1's `SSPS`,
  the application mode, the plug, a connection without Ra, and a data
  status with the data connection (bit 0), the plug upside down (bit 1),
  USB 2.0 (bit 4), USB 3 (bits 5 and 6) and the device role (bit 7). The
  system power state was not S0 before and is S0 after. The role step
  sent `hpm0` no command. So the path build ran its attempts on `usb0`.
- **R9. iBoot left the USB 2.0 PHY of `usb0` off and its ATC core
  down** (the `usb0 iboot` line, bits by Linux's `atc.c`): `USBCTL` the
  isolation value, `CTL` with both resets and `SIDDQ` set and the APB
  reset asserted; the ATC core's power control with the clamp alone (no
  sleep state up), its status and its reset word clear; the pipe
  handler's DWC3 reset asserted and its clamp set, and its mux on the
  dummy PHY for clock and data (the value m1n1 also writes). iBoot's
  `MISCTUNE` differs from m1n1's constant; `SIG` differs in the VBUS
  override bits only (iBoot: no override enabled). The same holds for
  `usb1`.
- **R10. No attempt reached the wires.** In A0 to A4 the DWC3 of `usb0`
  read, after 3 s each: the link state 3 (high-speed suspend), the frame
  number 0, the core idle, no event; `CTL` with the APB reset asserted
  in A0 and released in A1 to A4; `SIG` with all four VBUS overrides and
  no host bit; `GUSB2PHYCFG` without `SUSPHY` in A0 to A3 and with it in
  A4; A3 and A4 woke the ATC core (`core 0`). A2 read the same `SIG` as
  A1: its write of iBoot's `SIG` was overwritten by Linux's power-on,
  which sets the four overrides after it.
- **R11. The DWC3 of the port with the host reads as the DWC3 of the
  port with no cable.** `usb1` (no USB 2.0 device connection, no
  attempt, m1n1's own bring-up) ends the page running with the same
  link state 3, frame number 0 and no event as `usb0` had in every
  attempt. Meanwhile the PHY's clock ran: the DWC3's soft reset and its
  endpoint commands completed in each attempt, which they do not
  without the PHY's clock.
- **R12. `usb0` was not running at the end.** After the last attempt
  `usb_iodev_init()` brought `usb0` up again, yet the page's last lines
  read its `DCTL` without the run bit and `DSTS` halted with the link
  state 4, while `usb1` runs. So `Running proxy...` did not serve `usb0`
  on this page. Not explained (Q3); it does not change R10, which was
  read while each attempt ran.
- **R13. Two lines that no source explains.** (a) The `hpm1 role` line
  has the plug only after its wait of 2 steps, a `SWUF` rejected (result
  3), and then the data status of `hpm0`'s connection, while the `usb1
  path` line later reads no data status at all; the charger was on
  that port. (b) Two upper bits of `SIG`, which no source names, read
  differently at the end on `usb0` and `usb1`. Both stay as readings.

### What "sof still none" means for the USB 2.0 path (L)

Each item names the part of the path, what the page excludes, and the
source.

- **L4. The DWC3 and its PHY interface work.** The DWC3 ran (the run
  bit set), its soft reset and commands completed on the PHY's clock,
  and it reported a link state (R10, R11). `GUSB2PHYCFG` read the
  UTMI+ setup m1n1 programs, and with and without `SUSPHY` the result
  is the same (A3, A4). `dwc3/core.h` for the fields.
- **L5. The pull-up and the line state.** With the run bit set the
  DWC3 asks the PHY for its full-speed termination (the soft connect),
  and a device whose termination a host sees is reset by that host
  within about 100 ms (USB 2.0, chapter 7). The DWC3 went to suspend:
  that is the line state of a device whose pull-up nobody answers. A
  PHY whose output were cut off would more likely show a disconnect or
  a reset (*inferred*); it did not. So the DWC3 sees its own idle line, and the
  host is not on it.
- **L6. The USB 2.0 PHY of the ATC.** A1 to A4 powered it as Linux
  does, released the APB reset, used iBoot's `MISCTUNE`, woke the core,
  and held the DWC3 clamped meanwhile (`atc.c`, `atcphy_usb2_power_on`,
  `atcphy_power_on`, `atcphy_dwc3_reset_assert`). Linux's driver has
  no tunable for the USB 2.0 PHY: the tunables of the tree (`common`,
  `axi2af`, the lanes) are for the high-speed lanes, and its header says
  that USB 2.0 works without them. The PHY's own steps are therefore
  all tried.
- **L7. The pipe handler and the mux** carry the USB 3 pipe, not the
  USB 2.0 wires: in Linux's USB 2.0 mode the pipe handler stays on the
  dummy PHY, which is what iBoot left and m1n1 writes (`atc.c`,
  `atcphy_configure_pipehandler_dummy`, the mode table's
  `APPLE_ATCPHY_MODE_USB2`). Not the cause.
- **L8. The eUSB2 repeater: the next most likely cause.**
  `drivers/usb/dwc3/dwc3-apple.c`, the comment at its top: the USB 2.0
  wires of these ports pass a stateful eUSB2 repeater, which the port
  controller resets out of band each time the CC wires connect or
  disconnect, and the PHY must be reset after that to be in step with
  it; the same comment says that the PHY must get its role while it is
  still off. Linux always runs that order: on a CC connect the repeater
  is reset by the controller while the PHY is off (Linux turns
  everything off on a disconnect), then Linux powers the PHY. On the
  page the CC connection was made before m1n1 ran (the cable was in
  while macOS ran, then `reboot`), with the PHY in whatever state macOS
  and iBoot had, and nothing made a new one: every attempt reset the PHY
  against a repeater that had been reset long before. R11 fits: a PHY
  behind a repeater that passes nothing sees no host at all.
- **L9. The command that makes a new CC connection.** No source read
  has a command to reset the repeater alone. `Gaid` is the soft reset
  of the controller that m1n1 v1.9.9 itself sends to `hpm0`
  (`src/tps6598x.c`, `tps6598x_enter_kis`, when a command is stuck);
  Linux sends no reset to a CD321x (`tipd/core.c`, `cd321x_reset` is
  empty). That a soft reset drops and remakes the CC connection is
  *inferred*, not read: the build measures it (N6). The TI reference of
  the TPS65987 was not read. A cable pulled and put back while the page
  runs would do the same with a hand (G10).

### The build (N)

- **N6. `VMLAB_USB_REPLUG=1`** (`hv/scripts/m1n1-usb-path/
  vmlab-usb-replug.patch`, on top of the path patch; `build.sh <dir>
  replug`). It runs A0 and then, in place of A1 to A4, one attempt:

  | Attempt | What |
  |---|---|
  | A5 `replug` | the DWC3 held and clamped, the PHY off (Linux's power-off), iBoot's `SIG` and `MISCTUNE`, the command `Gaid` written to the port's HPM, then at most 5 s, every 10 ms: `MODE` and the data status, until the HPM was seen down (not `APP `, a failed read, or no connection) and then back with the USB 2.0 connection in the device role; `SSPS` to S0 (`tps6598x_powerup`); then the PHY on in Linux's order, the ATC core woken, `SUSPHY`, the DWC3 released and watched 3 s |

  The write of `Gaid` does not wait for the command to end: the
  controller restarts under it. A port whose HPM is not found gets no
  `Gaid` and runs as A4.
- **N7. The page** (`vmlab MC6s replug page`) has the lines of the MC6q
  page with A0 and A5 only, `run 1` or `run 0` (the run bit of `DCTL` at
  the end of each watch), and after A5:

  ```
  usb0 A5 hpm   : gaid 0 drop 0 ms back 40 ms ds ........ ssps 0
  ```

  `gaid` is the result of the write (0 or -1), `drop` and `back` when
  the HPM went down and came back (or `never`), `ds` its data status at
  the end of the wait, `ssps` the result of `tps6598x_powerup` (0, or -1
  when the state did not reach S0).
- **N8. The restart.** The build has `VMLAB_REBOOT_S=90`
  (`M1N1_REBOOT_S` of `build.sh`, 0 for none). With no host in any
  attempt the page has the line `restart in 90 s: no host in any
  attempt. A host that comes first calls it off.` after the attempts'
  lines, and after `end of page` the console says `vmlab: no host in
  any attempt, restart in 90 s`. During the 90 s
  m1n1 reads each running DWC3 every 10 ms; a moving frame number, or an
  event on a port with a USB 2.0 device connection, ends the wait
  (`vmlab: usbN: a host after N s, no restart`) and m1n1 goes on to its
  proxy. Otherwise `vmlab: restart now` and m1n1's `reboot()`, the
  watchdog (`wdt_reboot`). With a host found in an attempt it does not
  restart. 90 s is the time to take a photo of the page; the attempts
  take about 15 s before it.
- **N9. Built on helios** in `/home/vmlab/src/stc/b2857/replug/
  m1n1-1.9.9`: `build/m1n1.bin`, 3,866,624 bytes, SHA-256 beginning
  `4f9e9c38`. The compiler gave no warning for the files of the
  patches.

### The test in the model (X)

- **X5. The repeater gate.** The M1 machine of vmlab-hv got
  `apple_usb2_repeater_gate`: the USB 2.0 wires of the port of
  `apple_typec_host` also need its eUSB2 repeater in step with its USB
  2.0 PHY. The model's port controller (`apple/cd321x.rs`) takes
  `Gaid`: its power state, mask and events go back to power-on, `MODE`
  reads `BOOT` and the connection is away for five reads of `MODE`, then
  the connection is back with its data role and the plug events. That
  return puts the repeater in step when the port's PHY is off at that
  moment; a reset of the controller (and power-on) puts it out of step.
  Mark D: the J293's controller on `Gaid` is what the next try measures.
- **X6. The replug build in the model**
  (`m1n1_with_the_replug_patch_resets_the_port_controller_and_the_host_
  answers`, `s1_apple`, with both gates): A0 no host; A5 `gaid 0 drop 0
  ms back 40 ms ds 00000091 ssps 0` (the model's data status), `HOST`,
  the page `host at A5 replug`, no restart, and the host of the model
  enumerates 1209:316d.
- **X7. The restart in the model**
  (`m1n1_with_the_replug_patch_restarts_the_machine_when_no_host_comes`,
  no host on any cable): no attempt, the page has `restart in 90 s`,
  and m1n1 restarts the machine through the watchdog 90.1 s after
  the page (the model logs `the watchdog bit: the machine resets`).
  Both tests run the same `m1n1.macho` as the `m1n1.bin` of N9.

### The one-time step (J)

- **J5. macOS as the startup disk, once, by hand.** On 2026-12-20,
  after the visit, macOS 26.6 runs on m1, but `bless --getBoot` names
  the stub's system volume (`m1n1 proxy`): the stub is still the
  startup disk (it was chosen with `Always Use` at V1), and the variable
  of J4's one-time start is gone. A restart would start the stub, the
  page would restart the Mac 90 s later into the stub again, and so on
  (MR24). So, once, at the Mac: Apple menu, Shut Down, wait 25 s, hold
  the power button until `Loading startup options`, select `Macintosh
  HD`, hold Option, click `Always Use`. macOS starts, and the factory
  checks over ssh that `sudo bless --getBoot` no longer names `m1n1
  proxy`. (The same may be possible over ssh with `sudo bless --mount /
  --setBoot --user vmlab --stdinpass`; *not tested*, and it changes the
  startup disk of macOS 26.6, so it needs the operator's yes, Q1.)

### A later build (G), from now on

- **G5. Build** on helios: `hv/scripts/m1n1-usb-path/build.sh <dir>
  replug` (or the next build's mode), in the card's work folder.
- **G6. Copy** to m1 through the factory's connections (there is no
  direct path from helios): `gzip -9` and `base64` on helios, pieces of
  at most 18,000 characters per command (the connection cuts its output
  at about 20,000), appended to a file in `/Users/vmlab/m1n1-stub/
  b<card>/`, decoded with `base64 -D`, `gunzip`, `shasum -a 256` against
  helios.
- **G7. Write** the file as root: find the FAT partition by its name,
  not its number (it was `disk0s6` at J1 and is `disk0s4` since the
  restart: macOS renumbered the partitions), `diskutil list internal |
  awk '/ VMLABBOOT /{print $NF}'`; `diskutil mount`, copy to
  `m1n1/boot.bin.new`, `mv` over `m1n1/boot.bin`, `diskutil unmount`,
  `diskutil mount readOnly`, `shasum -a 256`, `diskutil unmount`. Log
  `BUILD READY:` with the hash.
- **G8. Check the startup disk**: `sudo bless --getBoot` must not name
  `m1n1 proxy` (J5). If it does, stop: MR24.
- **G9. Start the stub once**, only when the leader or the overseer
  says that someone watches the page or that zeus is read: `sudo bless
  --setBoot --nextonly --device /dev/<m1n1 proxy volume> --user vmlab
  --stdinpass` (J4), then `sudo shutdown -r now`. The page comes about
  30 s later; the attempts take about 15 s; the page then stands 90 s.
- **G10. The reading.** A photo of the whole page by the operator, or,
  with no one at the Mac, zeus's `journalctl -k` and `ls /dev/ttyACM*`
  over the factory (a device there is the result; the page itself
  needs the photo).
- **G11. Back to macOS by itself.** No host: the build restarts the Mac
  90 s after the page, the one-time start is used up, macOS starts from
  the startup disk, and m1 answers over ssh within about 2 minutes; the
  factory checks `uptime`. A host: the Mac stays in m1n1's proxy, which
  zeus drives (the proxy client can restart it), and then G11 holds.

**What still needs a person:** J5, once. Then, for each build, only
the photo of the page in G10 when its lines are wanted and zeus shows
no device; nothing else, if G9's `--nextonly` start works (MR19, first
run at G9). If it does not, G9 is the startup picker at the Mac (two
choices) and G11 still comes back by itself, because the picker's
choice without `Always Use` is for one start.

### What each line of the replug page means

| Line | zeus | Meaning, next step |
|---|---|---|
| `host at A5 replug`, `drop` and `back` in ms | a device | The repeater was out of step: the CD321x's new connection with the PHY off is the fix. Put `Gaid` (or the reconnect) with the PHY off into the bring-up of every later build, before `usb_iodev_init()` |
| `host at A0 m1n1` | a device | The port works with m1n1's own bring-up on this start: the connection of this start was made in step. Try again from a restart with the cable in |
| A5 `drop never` | nothing | `Gaid` did not drop the connection on the J293's controller: no new CC connection was made, and L8 is not tested. Next: G10 with the cable pulled and put back while the page stands (a hand), or a command of the TI reference |
| A5 `drop` in ms, `back never` | nothing | The controller dropped and did not report the USB 2.0 device connection within 5 s (`ds` says what it reports). Next: a longer wait, or the data role (`SWUF`) after the return |
| A5 `drop` and `back` in ms, `none` | nothing | A new CC connection with the PHY off did not reach the wires: L8 is not the cause, or the repeater needs more than a reset. Next: a trace of macOS's bring-up of the port under m1n1's hypervisor, which needs a proxy (a card of its own) |
| `gaid -1` | | The write of the command failed on the I2C bus: no `Gaid` reached the controller |
| `ssps -1` | | The controller did not come back to S0 after `Gaid` |
| `run 0` | | The DWC3 was not running at the end of the watch: the attempt did not test the wires |
| no page, no restart | | The SoC hung before the page (MR25): the power button, then the picker |

### Risks of the MC6s build (MR)

- **MR24. A restart loop** while the stub is the startup disk: each
  start runs the page and restarts after 90 s into the stub again. It
  ends at the startup picker (hold the power button, choose `Macintosh
  HD`). G8 checks for it before every start.
- **MR25. `Gaid` restarts the firmware of `hpm0`**, the port controller
  of the port with zeus's cable. The charger is on the other port, so
  the Mac's power does not depend on it. m1n1 v1.9.9 sends the same
  command to `hpm0` in its debug USB path. If the controller or its
  I2C bus did not come back, the reads fail for 5 s and the page still
  comes; a hang of the SoC would leave the Mac at the logo with no
  restart (the watchdog is not armed before the page).
- **MR26. A false host** would call the restart off and leave the Mac
  in m1n1. An event counts only on a port with a USB 2.0 device
  connection, so the charger's port cannot call it off; a moving frame
  number is a host's.
- **MR27. The partition number changes across restarts** (G7): a
  command with a fixed `disk0sN` could write the wrong partition. The
  name `VMLABBOOT` is used instead.

### The new build on m1 (task 5)

On 2026-12-20, with macOS 26.6 running on m1, the factory copied the
build of N9 to `/Users/vmlab/m1n1-stub/b2857/boot.bin` (SHA-256 equal
to helios) and wrote it to `VMLABBOOT` (`disk0s4`) as `m1n1/boot.bin`
by G7: the read-only mount gave the same SHA-256 (`4f9e9c38`). The old
file was the MC6q build (`820d44f0`). Nothing was restarted and no
`bless` was run: the startup disk is still the stub (J5, MR24).

## The chain over builds with a record, and the wires (card #2861, MC6t)

Try 1 of the MC6s replug build ran on 2026-12-20 at 08:18 (the
overseer's, #2857): the stub ran, the Mac came back to macOS by itself,
zeus saw no USB event, and the page was not read. This card made the
page readable from macOS (the record), and chained three builds over it
from 08:57 to 09:20, each started over ssh with no hand at the Mac. None
found a host. The page values of each try stay in the card's worklog and
on m1, not here (Q35 = O2). Codes: `R` (a reading), `C` (a cause), `T`
(a try), `RS` (a step of the record), `MR` (a risk), `Q` (a question),
continuing MC6s.

### The record (RS)

A build cannot reach the network, and its page stands on a screen that
nobody watches. So it writes the page where macOS reads it after the
restart: three blocks of 4096 bytes of a file `m1n1/rec.bin` on
`VMLABBOOT`.

- **RS1. The file.** macOS writes `rec.bin` once: three blocks, each
  starting with the 32-byte header `VMLABREC <tag> <nn>` (`<tag>`: 16 hex
  digits made for the file, `<nn>` the block's index, spaces, a newline)
  and zeros after it. The copy that resets it before each try is
  `/Users/vmlab/m1n1-stub/b2861/slot.bin`.
- **RS2. Its blocks.** As root, `dd` reads the raw partition
  (`/dev/r<VMLABBOOT>`, found by name) and `grep -aob` finds each header;
  the partition's offset from `diskutil info` plus that offset, in blocks
  of 4096, is the block number in the NVMe namespace 1. The FAT driver of
  macOS did not put the three blocks in a row, so the build takes three
  numbers (`M1N1_RECORD_LBAS=<a>,<b>,<c>`) and the tag
  (`M1N1_RECORD_TAG`). Both are the Mac's own: they are given in the
  environment of `build.sh` and are not in the repo.
- **RS3. The write** (`vmlab-record.patch`): m1n1's NVMe driver with a
  write command of ours beside `nvme_read`. It reads the three blocks
  first and writes nothing unless each holds its header, so a wrong
  number touches no other block (MR28); then the header and the next
  part of m1n1's console buffer (its last 8192 bytes, the page among
  them), a flush, and the controller shut down again. It writes when the
  90 s wait begins and again before the restart. With a host, the build
  serves the enumeration for 20 s, prints `vmlab: USB WORKS on usbN` when
  the host gave the device an address, writes the record, and restarts
  too, so a success does not stop the chain at the Mac.
- **RS4. The read**, after the Mac is back: the three blocks from the
  raw partition, the headers taken off, the zeros dropped
  (`/Users/vmlab/m1n1-stub/b2861/<build>.rec`). Every try of this card
  read 8192 bytes: the console from the display's start to `vmlab:
  record restart`.

### Each try (G12 to G16, in place of G7 to G11)

- **G12.** Build on helios with the block numbers and the tag, mode
  `record`, `cold` or `kis` (`build.sh`).
- **G13.** Copy as G6 (gzip, base64 in pieces of 18,000 characters);
  check the SHA-256 on m1.
- **G14.** One script on m1, as `vmlab` with `sudo -S`: the SHA-256 of
  the copy; `bless --getBoot` must not name the stub (MR24); mount
  `VMLABBOOT` by name; reset `rec.bin` in place (`dd conv=notrunc` of
  `slot.bin`); `boot.bin.new`, then `mv` over `boot.bin`; unmount; mount
  read-only and check the SHA-256 of `boot.bin`; unmount; read the
  header of each block of RS2 from the raw partition. Only then `bless
  --mount "/Volumes/m1n1 proxy" --setBoot --nextonly --user vmlab
  --stdinpass` and `shutdown -r now`.
- **G15.** Wait 4 minutes and ask ssh: every try answered by 4 min 10 s
  after its restart (T4 was back in macOS about 2 min 30 s after it, by
  the overseer's reading). Not back within 10 minutes: a host (the 20 s watch and
  the record ran, then a restart) failing to restart, or a hang (MR25);
  the operator is needed.
- **G16.** RS4, then the card's worklog.

J5 is not needed any more: on 2026-12-20 at 08:15 the overseer made
`Macintosh HD` the startup disk over ssh (`bless --mount / --setBoot`),
and G14 checks it before each try. **No step needs a person** while the
Mac comes back. zeus's kernel log is read over a lease of zeus, which the
overseer gives the worker (G10: `journalctl -k`, `lsusb`, `ls
/dev/ttyACM*`, read only).

### The tries (T)

| Try | Build (`m1n1/boot.bin`) | Cause tried | Result |
|---|---|---|---|
| T1, 08:18 | replug, SHA-256 `4f9e9c38` (#2857) | L8, the repeater out of step | Page not read; back by itself; zeus nothing (overseer) |
| T2, 08:57 | record, `3b741a1d` | L8 again, now read | A5: the controller dropped its connection after `Gaid` (10 ms) and was back with the same USB 2.0 device connection (170 ms), `SSPS` 0; no host in A0 or A5 |
| T3, 09:08 | cold, `1848b9ad` | C10, a restriction held in the controller's RAM | A6: `GAID`, the cold reset, dropped (10 ms) and came back after a whole boot (450 ms) with the same connection; no host |
| T4, 09:16 | kis, `3ebfb139` | C11, the wires from the port to zeus | A7: `LOCK`, `DBMa` and `DVEn` accepted, `MODE` read the debug mode: the DFU port's wires were on the controller's debug USB for 20 s, about 09:17:00 to 09:17:40 UTC; then `GAID` as T3; no host on the DWC3. zeus: nothing (the overseer, 09:19: `journalctl -k` from 09:11 to 09:19:18 has firewall lines only, no USB connect, no new device, no `ttyACM`) |

Each try's record shows the DWC3 of `usb0` in every attempt as on the
MC6s page (R10): the link in suspend, frame number 0, no event, the run
bit set. The builds that made the tries are in `b2861` on helios.

### What the tries and macOS say (R)

- **R14. The page of try 1 (task 1).** Read again by T2's record in the
  same build: `Gaid` does drop and remake the CC connection of `hpm0`
  with the PHY off, as L9 inferred, and the host still does not reach
  the DWC3. By the MC6s table ("drop and back in ms, none"), L8 is not
  the cause, or the repeater needs more than a new connection.
- **R15. A cold reset changes nothing** (T3). TI's host interface
  reference (SLVUBH2B, its 4CC table) has `Gaid` as the warm reset (the
  digital core only, the image in RAM kept) and `GAID` as the cold reset
  (the boot sequence again); the J293's controller took 450 ms for
  `GAID` and 170 ms for `Gaid`, so it did boot again.
- **R16. macOS restricts the port's data while nobody is logged in.**
  `ioreg` under macOS 26.6 with zeus on port 1: the USB2 and the USB3
  transport of `Port-USB-C@1` active, in the data role device, with
  `TRM_TransportRestricted`, authorization `Unauthorized`, the device
  locked, and the profile "Ask for New Accessories". macOS has a USB
  device controller driver on the port (`AppleT8103USBXDCI`) and an NCM
  function. So zeus seeing nothing while macOS runs is expected, and
  says nothing about the wires (C10). Whether that restriction is held
  in the port controller is what T3 tried: a cold reset of the
  controller did not bring a host, so if it is held there, it is not in
  its RAM.
- **R17. Why `usb0` was stopped at the end** (R12, MC6s Q3). The record
  has the console lines the page lacked: after the attempts,
  `usb_iodev_init()` brings `usb0` up again and m1n1's DWC3 driver times
  out on the endpoint command `SETEPCONFIG` of endpoint 0 (`DEPCMD`
  `CMDACT` never clears), the sign of a DWC3 with no PHY clock. So
  `Running proxy...` never served `usb0` on these pages, only `usb1`.
  The attempts themselves ran with the clock (their commands completed).
- **R18. The charger's port.** `hpm1`'s data status read the data
  connection in the device role on T2 and T3 and read clear on T4 (no
  data connection); the charger was not touched. Not explained; it is
  not the port of the tries.

### The causes (C), and the next one

- **C10.** macOS's accessory restriction, held in the port controller
  across the restart: the cold reset of T3 would have cleared it from
  the controller's RAM, and did not bring a host. Left open only if the
  restriction is kept outside its RAM (its flash, or the repeater),
  which no source read says.
- **C11. The wires** (the Mac's port, the cable, zeus's port 3-7): T4
  put the DFU port's USB 2.0 wires on the port controller's own debug
  USB device, with the SoC out of the path. **zeus saw nothing**: the
  overseer read its kernel log from 09:11 to 09:19:18 UTC, which holds
  T4's 20 s window (about 09:17:00 to 09:17:40), and found firewall
  lines only: no USB connect, no new device, no `ttyACM`. A new USB
  device there would have meant that the wires work. The operator then
  checked the cable by hand (09:2x UTC): it is seated in zeus's same port
  and in the Mac's port nearest the hinge, so it is not a loose cable.
- **The next cause is the wires or a port**: the Mac's DFU port, the
  cable, or zeus's port 3-7. The SoC side (C12, the ATC as Linux
  configures it for a USB 3 connection, `atc.c`, `atcphy_configure`)
  waits until a device reaches zeus through that path. What is left
  needs a hand, one step at a time, each followed by the kis build again
  (T4's build, read by zeus's kernel log and the record):
  - the cable in another USB-A port of zeus;
  - the cable and the charger swapped between the Mac's ports (MC6o's
    both-port test was with m1n1 v1.9.9 alone, not with the debug USB);
  - another cable, proven first with the phone on zeus as in MC6o.

### Risks of the MC6t builds (MR)

- **MR28. A write to the wrong block** of the Mac's disk. The record
  writes only blocks whose header it read first, with a tag made for the
  file; the test `..._writes_nothing_when_a_block_lacks_its_header`
  checks that one block without its header stops every write. Each try
  checks the headers from macOS before the restart (G14).
- **MR29. The debug USB stays on** after T4: the cold reset ends it in
  the same attempt, and T4's page read the application mode back after
  it. The port worked under macOS after T4 as before (R16 read again:
  the transports active).
- **MR30. The secret.** The m1 password reaches the scripts only as
  `secret_env` and goes to `sudo -S` and `bless --stdinpass`; it is
  never printed.

### What stays for the proxy (task 3)

USB did not work, so `#2815` stays on hold. When a try's record says
`vmlab: USB WORKS on usbN`, the proxy build is the same mode without
`VMLAB_REBOOT_S` (`M1N1_REBOOT_S=0` is refused for the record modes on
purpose: build the `replug` mode with the fix instead), copied by G13
and G14, and zeus runs the proxy client of MZ3 on `/dev/ttyACM0` as the
read script of "What is on zeus" does.

## The wire, the data role, and USB WORKS (card #2863, MC6u)

Card #2863, 2026-12-20. Codes continue MC6t: `T` (a try), `R` (a
reading), `C` (a cause), `MR` (a risk); `W` is the DFU test. The page
values of each try stay in the card's worklog and on m1
(`/Users/vmlab/m1n1-stub/b2863/`), not here (Q35 = O2).

### The DFU test (W)

- **W1.** The operator put the Mac in DFU mode (shut down, then the
  power button with the left Control, the left Option and the right
  Shift for about 10 s, then the power button alone), and a zeus reader
  ran `lsusb`, `lsusb -t` and `journalctl -k`, read only. The serial
  string of the DFU device holds identity values: it is never written
  down.
- **W2. On the USB-A to USB-C cable** (zeus port 3-7) zeus showed no
  Apple device and no USB kernel line; a phone on the same cable and
  port showed nothing either. **That path carries no data**, so tries 1
  to 4 (#2857, #2861) had no working wire.
- **W3. On a USB-C to USB-C cable** from the Mac's port nearest the
  hinge (`hpm0`, `usb0`) to zeus usb **3-6**, zeus enumerated the Apple
  DFU device at high speed. The wires of `hpm0` carry USB 2.0 data on
  that cable.

### The tries on the USB-C to USB-C cable (T)

| Try | Build (`m1n1/boot.bin`, SHA-256) | Cause tried | Result |
|---|---|---|---|
| T5, 11:29 (overseer) | kis, `3ebfb139` (#2861) | the wire alone | `hpm0`'s data status was the USB 2.0 device before m1n1 and the data host after `usb_init()`: no attempt (the gate wants the device role) |
| T6, 11:40 | swuf, `b35a5d6a` | C13, the data role | the role step's `SWUF` and three more of the swuf watch were rejected; the port stayed the data host; no attempt |
| T7, 11:54 | nos0, `4ef05eb4` | C14, power state 0 | `hpm0` stayed the USB 2.0 device; A0 (m1n1 as it is) got a bus reset at once; the host gave the device **address 11**; `vmlab: USB WORKS on usb0` |

Each try was copied, checked and started as G13 and G14 of MC6t, and
each came back to macOS by itself within 2 minutes.

### What the tries say (R, C)

- **R19.** Before m1n1's `usb_init()` the port controller of `hpm0` is
  the data device of zeus (data status bits 0, 4 and 7) on both
  cables. On the USB-C to USB-C cable, once `usb_init()` takes it to the
  system power state 0 (`SSPS`), it becomes the data host (status bit
  6 on, data status bit 7 off) within milliseconds. A USB-A cable has
  no power delivery partner to swap with, which is why tries 1 to 4
  kept the device role.
- **R20.** macOS 26.6 is the data host on the USB-C to USB-C cable too
  (`ioreg`, `Port-USB-C@1`, `DataRole` "Host", CC only), so the
  controller's power state 0 behaves as macOS's policy. R16 of MC6t
  (the device role under macOS) was read on the USB-A cable.
- **C13. The data role after power state 0.** `SWUF` (the swap to the
  upstream facing port of Linux's `tps6598x_dr_set`) is answered
  "rejected" on this link (T6), so the swap cannot be asked back.
- **C14. Keep `hpm0` out of power state 0.** With `usb_init()` sending
  `SSPS` to every controller but `hpm0` (`vmlab-usb-nos0.patch`), the
  port stays the data device, and m1n1's own USB path works with no
  other change: A0 is m1n1 v1.9.9's bring-up of the PHY and the DWC3.
  **The fix is C14 alone.**

### What this corrects in MC6s and MC6t

Every try before T5 ran with a cable that carries no data. So the
results of MC6q, MC6s and MC6t on the Mac ("no host", "sof still none",
the DWC3 in suspend with no event) say nothing about m1n1 or the SoC,
and their causes are not shown either way: L8 (the repeater, MC6s), C10
(macOS's restriction held in the controller) and C11 (the wires as far
as the Mac's port, MC6t) are withdrawn as conclusions. The model work
of those cards (the PHY and repeater gates, the record) stands as
model work. T7 shows that none of the attempts A1 to A7 is needed.

### The proxy setup

- **The wire.** A USB-C to USB-C cable from the Mac's port nearest the
  hinge (`hpm0`, the DFU port, `usb0`) to zeus usb 3-6; the charger in
  the other port. The USB-A cable of zeus 3-7 carries no data.
- **The build.** m1n1 v1.9.9 with `usb_init()` leaving `hpm0` in the
  power state iBoot left (`vmlab-usb-nos0.patch`, `VMLAB_USB_NOS0=1`).
  The `nos0` mode of `build.sh` is the try build: it records, watches
  the enumeration for 20 s and restarts the Mac. A build that stays in
  the proxy for #2815 is the same change without the record and the
  restart; that needs a hand at the Mac (or the proxy client's reboot)
  to get back to macOS, and it is not built by this card.
- **On zeus**, the device is m1n1's proxy (`ttyACM` and the USB id of
  m1n1's gadget); the proxy client of MZ3 runs on it as the read script
  of "What is on zeus" does. This card had no lease of zeus, so T7's
  enumeration is read from the m1n1 side only (the address the host
  gave).

### Risks of the MC6u builds (MR)

- **MR31. `hpm0` out of power state 0.** The controller stays in the
  state iBoot left while m1n1 runs; the charger is on `hpm1`, which
  still gets `SSPS`. The Mac came back to macOS normally after T7.
- **MR32. The swuf watch** sends at most three `SWUF` per port, and
  only on a port with a USB 2.0 connection without the device role.

## The proxy that stays up, and the setup of the SEP trace (card #2815, MC12h)

Card #2815, 2026-12-20. The trace of the real SEP under the m1n1
hypervisor needs m1n1's proxy to stay up while zeus drives it, the
guest's kernel on zeus, and a boot of macOS 13.7.8 that iBoot prepared.
Codes: `P` (a part of the setup), `B` (a blocker), `MR` (a risk),
continuing MC6t. The nos0 build and its patches come from card #2863
(MC6u), copied from its branch without a merge.

### The setup (P)

- **P1. The proxy build** (`build.sh <dir> proxy`, with the record's
  `M1N1_RECORD_LBAS` and `M1N1_RECORD_TAG` as for nos0): the nos0 build
  with `vmlab-usb-proxy.patch` and `VMLAB_USB_PROXY=1`. When the host
  gave the device an address in the 20 s watch, m1n1 writes the record
  and stays in its proxy, with the console line `vmlab: usbN: the proxy
  stays up, no restart`. A watch with no address, or no host at all,
  restarts the Mac as nos0 does. Built on helios in `b2815/prx1`:
  3,932,160 bytes, SHA-256 beginning `e6c7308e`; copied to m1 in
  `/Users/vmlab/m1n1-stub/b2815/prx1.bin`. Not started yet (B1).
- **P2. A copy from helios to m1 needs no base64 pieces.** m1 reads a
  file from a short-lived `python3 -m http.server` of the vmlab account
  on helios's LAN address (one minute, one file of our own build). The
  other way, macOS 26.6 has no working `python3` (no developer tools)
  and no `timeout`: m1 sends a file with `nc -l`, and zeus reads it with
  `nc -d`.
- **P3. The guest's kernel** (operator's answer to question 11: yes):
  the one kernel collection of `vmlab-ventura` in the shared Preboot,
  sent from m1 to zeus by P2, in `/home/wil/b2815/apple` only, its
  SHA-256 equal on both sides, the copy on m1 removed at once. On zeus
  `pyimg4` (in a venv of the work folder) takes the payload out of the
  Image4 file and decompresses it: an arm64 Mach-O file set. It is
  removed at the end of the trace.
- **P4. The tracer** (`/home/wil/b2815/tools` on zeus, not in the repo):
  `sep_trace.py`, loaded by `run_guest.py -m`, records every access to
  the page of the SEP's mailbox (`reg` 0 of `/arm-io/sep`, +0x8000 to
  +0x8fff) in sync mode into `raw/` of the work folder; `sep_sum.py`
  turns that log into the messages in their order (direction, endpoint,
  type, count) and the names of the discovery, and prints no data word
  but a name's four characters. The raw log stays in the work folder.

### What stops the trace (B)

- **B1. zeus does not let `wil` open the proxy.** With the nos02 build
  started once (12:11 UTC), `/dev/ttyACM0` and `ttyACM1` came 43 s after
  the restart as `root:uucp`, mode 0660, with no ACL for `wil` (S6 had
  the operator's `setfacl` each time). The card allows no sudo on zeus.
  The proxy build must not start before this is fixed: m1n1 would stay
  in its proxy with no client to restart it (MR33). Question 12 of the
  card asks for a udev rule for 1209:316d.
- **B2. m1n1 is the custom kernel of the stub only.** The stub (`m1n1
  proxy`, its own container) has a system of 4 MB. Started from it,
  iBoot hands over the stub's SEP firmware, trust cache and device
  tree, which name the stub's volume group, so 13.7.8 cannot mount its
  own sealed system and never reaches its data volume or the login
  window. The full trace needs m1n1 in the boot policy of
  `vmlab-ventura` (a visit: its paired recoveryOS, Permissive Security,
  `kmutil configure-boot` with the same stage 1). From the stub only the
  boot conversation and the discovery can be traced. Question 13.

Both are answered (card #2815, 2026-12-20 and 2026-12-21): a udev rule
on zeus gives the device 1209:316d's ttys to the operator's user, and
`vmlab-ventura` is Permissive with `m1n1-stage1.bin` as its custom
kernel, the startup disk staying `Macintosh HD`. m1's macOS 26.6 moved
from 10.3.0.117 to 10.3.0.143 at that visit.

### The runs (H)

- **H1. The steps** (2026-12-21, 07:29 UTC): the kernel collection sent
  again as P3 (25,613,998 bytes, the SHA-256 equal on m1 and zeus, the
  copy on m1 removed), taken from the boot directory of `vmlab-ventura`
  that holds the custom kernel; `prx1.bin` as `m1n1/boot.bin` on
  `VMLABBOOT` by G14 (its SHA-256 checked after the copy, `rec.bin` reset);
  `bless --mount /Volumes/vmlab-ventura --setBoot --nextonly`, with the
  owner's password through `--stdinpass`; a restart. The proxy came up on
  zeus 40 s later and stayed up. `run_guest.py` (no `-v`: that option is
  a 9P volume, not a verbose flag) loaded the Mach-O file set with the
  boot arguments `serial=3`, the SEP tracer of P4 and a PMP tracer
  (`pmp_trace.py`: endpoint 0x20 of `/arm-io/pmp`'s mailbox, with the
  `Configure_Ack` page and the `Configure` memory saved to the work
  folder when the acknowledgement arrives, for #2871).
- **H2. The guest stopped 6 s after its start.** The kernel wrote 133
  lines to the virtual UART (`ttyACM1`) and then nothing for 4 minutes.
  The hypervisor had started one CPU only, the guest's PC did not move
  across a resume, and the last trap before the stop was a write to
  `uart0` +0x20, the transmit register. Neither mailbox was touched: the
  SEP and PMP logs are empty.
- **H3. m1 came back, at its old address.** After `p.reboot()` from the
  hypervisor's shell (07:38) macOS 26.6 started at once (its uptime says
  so), but it took 10.3.0.117 again: zeus had no route to 10.3.0.143,
  and 10.3.0.117 answered ssh with 26.6's host key, not the one accepted
  for `vmlab-ventura`. The factory's connection reached it after about 25
  minutes. The kernel route of P3 then pulls from 10.3.0.117.
- **H4. Run 2, no boot arguments** (08:10): the same stop. The guest made
  the same few system register accesses of its first instructions, then
  no trap that the hypervisor logs, one CPU, no mailbox access, and its
  context the same across three resumes. So `serial=3` is not the cause.
- **H5. Run 3, one CPU in the tree** (`-C 0`, 08:18): the same stop, so
  the guest does not wait for a second CPU that the hypervisor fails to
  start.
- **H6. Where it stands.** In three boots the guest stops before its SEP
  driver sends a first message, so the trace of the card is not taken:
  no endpoint, no discovery name, no key store request, and no PMP page.
  Each run went back to macOS 26.6 by `p.reboot()`. What is left to try,
  each one boot: the kernel collection from the other boot directory of
  the volume group (the two differ by 125 bytes), m1n1's hypervisor from
  a newer m1n1 than v1.9.9, and a trace of the guest's stop by symbol
  names inside the work folder (MD2), which the run of card #2815 did not
  finish: `hv.bt()` in the shell needs the aarch64 cross compiler on zeus.
- **H7. The cause of the stop was a panic** (2026-12-21, card #2815,
  the next run of the card). The guest's console of run 1 (`raw1` in the
  work folder) ends with a panic log and the kernel's reboot line, not a
  wait: the kernel's `phystokv` refused a physical address in its early
  boot, and the guest then sat in its reboot path, where the
  hypervisor logs no trap. The address lies 0.7 MiB below m1n1's own
  image, in the data that iBoot placed between its `phys_base` and the
  image: the `segment-ranges` of the IOP nodes (`aop`, `sio`, `dcp`,
  `dcpext`, `ave`, `isp`, `ane`, `gfx-asc`) and the `/defaults`
  `pmap-io-ranges` point there. `load_raw` of m1n1 v1.9.9 (and of its
  main branch at `1c6e5d8`) gives the guest m1n1's heap top as its
  `phys_base`, so every address below it is illegal to the kernel. The
  release kernel collection has no symbols of the kernel's functions,
  so the panic's backtrace gave no names (MD2: none were sought by
  other means).
- **H8. Run 4** (08:45, all eight CPUs, `serial=3`): a script that
  drops the `AuxKC` entries of `/chosen/memory-map` below the base
  found none (all of `memory-map` is moved by `load_raw` or empty), and
  the same panic came. So the entries are not the cause.
- **H9. Run 5** (08:53) with `lowbase.py` (work folder, loaded by
  `run_guest.py -m`): the guest's boot arguments get iBoot's
  `phys_base` back (331 MiB lower), `mem_size` and `virt_base` to match
  (the virtual base keeps its relation to the physical one modulo
  32 MiB, as `load_raw` keeps it), the device tree's address is set
  again, and the stage 2 tables map the 37 MiB of iBoot's data below
  m1n1's image through to the guest. m1n1's image and heap stay
  unmapped. The panic is gone; the kernel runs on to its CTRR lockdown,
  whose `msr` to `CTRR_A_LWR_EL1` traps (`TRAP_CTRR`) and faults when
  m1n1 passes it through in GL2. The client then died: printing the
  guest's context disassembles its code, which needs a cross compiler
  that zeus does not have, and MD2 does not allow it anyway. A small
  client (`reboot.py`, the proxy's `reboot` alone) restarted the Mac.
- **H10. Run 6** (08:59) with `hvfix.py` before `lowbase.py`: an `msr`
  that m1n1 cannot pass through is kept in a shadow register for the
  guest (a write is stored, a read gives the stored value) with its name
  in the hypervisor's log, and the guest's context is printed without
  disassembly. Only the four CTRR registers went to the shadow:
  `CTRR_A_LWR_EL1`, `CTRR_A_UPR_EL1`, `CTRR_CTL_EL1` and
  `CTRR_LOCK_EL1`, one write each. The guest's text is then not locked
  by the hardware; no check of the guest is turned off (ST5), since the
  guest reads back what it wrote. **macOS 13.7.8 reached its login
  window** under the hypervisor: five minutes after the start, ssh to
  the guest answered with 13.7.8 and a running `loginwindow`. The SEP
  tracer took 2,113 accesses of the mailbox (600 messages over 372 s),
  the PMP tracer 651 lines with its two page reads. The trace is in
  `MC6-REPORT.md`, section MC12h.
- **H11. The end.** Ctrl-C into the hypervisor's shell, a late PMP read,
  `p.reboot()`: macOS 26.6 was back at 10.3.0.117 at 09:09 UTC. The
  kernel collection and its two unpacked forms were removed from zeus
  (Q11); the raw logs stay in `/home/wil/b2815/raw*` on zeus. Each run
  took about 6 minutes from `bless --nextonly` to the guest's start,
  and m1 kept its address.

### Risks (MR)

- **MR33. The Mac stays in m1n1.** The proxy build does not restart with
  a host, so only the proxy client (`p.reboot()`) or a hand at the Mac
  brings macOS back. It starts only when zeus can open the port.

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

For card #2813 (MC6p), read on 2026-12-19: m1n1 at the tag v1.9.9
(`src/tps6598x.c`, `src/usb.c`, `src/usb_dwc3.c`, `src/usb_dwc3_regs.h`,
`src/dart.c`, `src/main.c`, `proxyclient/experiments/i2c.py`), and Linux
at its main branch of that day (`drivers/usb/typec/tipd/core.c` and
`tps6598x.h`, `drivers/phy/apple/atc.c`, `drivers/usb/dwc3/dwc3-apple.c`,
`arch/arm64/boot/dts/apple/t8103-jxxx.dtsi`, GPL-2.0: command names,
register numbers, bit positions and the order of the bring-up only). The
USB 2.0 specification, chapter 9, for the host of the model. Nothing is
copied. The patch holds the lines of m1n1 v1.9.9 (MIT) that its hunks
need as context.

For card #2840 (MC6q), read on 2026-12-19 and 20: m1n1 v1.9.9 (`src/usb.c`,
`src/usb_dwc3.c`, `src/usb_dwc3_regs.h`, `src/tps6598x.c`,
`src/kboot_atc.c`, `src/main.c`, `src/payload.c`, `src/chainload.c`,
`src/exception.c`, `src/utils.c`, `rust/src/chainload.rs`, `Makefile`)
and the m1n1 commits `940439b9a4`, `04bad8c990`, `1a0e81f9dc` and
`7bd12d86c4` with the list of the issues of m1n1 that name USB; Linux at
its main branch of that day (`drivers/usb/typec/tipd/core.c` and
`tps6598x.h`, `drivers/phy/apple/atc.c`, `drivers/usb/dwc3/dwc3-apple.c`
and `core.h`, `arch/arm64/boot/dts/apple/t8103.dtsi`, `t8103-jxxx.dtsi`
and `t8103-j293.dts`, GPL-2.0: register numbers, bit positions and the
order of the steps only); the Asahi installer at its main branch (MIT,
`src/main.py`, `src/m1n1.py`, `src/osinstall.py`, `src/diskutil.py`)
for the stage 1, its variables and the FAT partition. Nothing is copied
but the command lines of J1 and J4, which are the installer's. The patch
holds the lines of m1n1 v1.9.9 (MIT) that its hunks need as context.

For card #2857 (MC6s), read on 2026-12-20: Linux at its main branch of
that day (`drivers/phy/apple/atc.c`, `drivers/usb/dwc3/dwc3-apple.c`,
`drivers/usb/typec/tipd/core.c` and `tps6598x.h`,
`arch/arm64/boot/dts/apple/t8103.dtsi`, `t8103-jxxx.dtsi` and
`t8103-j293.dts`, GPL-2.0: register numbers, bit positions, command names
and the order of the steps only); m1n1 v1.9.9 (`src/usb.c`,
`src/usb_dwc3.c`, `src/tps6598x.c`, `src/tps6598x.h`, `src/wdt.c`,
`src/start.S` for `reboot`) and m1n1 at its main branch with the
messages of the commits `04bad8c990` and `1a0e81f9dc`. Nothing is copied.
The patch holds the lines of our earlier patches that its hunks need as
context.

For card #2861 (MC6t), read on 2026-12-20: m1n1 v1.9.9 (`src/nvme.c`,
`src/nvme.h`, `src/iodev.c`, `src/iodev.h`, `src/tps6598x.c`,
`src/tps6598x.h`, `src/adt.h`, `src/usb_dwc3.c`, `src/main.c`, `Makefile`)
and the m1n1 commit `04bad8c990` (MIT, after v1.9.9: `tps6598x_enter_kis`,
its commands, key and VDM, which the kis patch follows and names); the
list of m1n1's commits of `src/usb.c` and its issues that name USB; Linux
at its main branch of that day (`drivers/usb/typec/tipd/core.c`,
`drivers/usb/dwc3/dwc3-apple.c`, `drivers/phy/apple/atc.c`,
`arch/arm64/boot/dts/apple/t8103.dtsi`, GPL-2.0: command names, register
names and the order of the steps only); TI's TPS65987DDH and TPS65988DH
host interface reference (SLVUBH2B, the 4CC commands `Gaid` and `GAID`)
and its E2E answers on them; the Asahi documentation `sw/tethered-boot`.
Nothing is copied but the four bytes of the VDM and the command names of
the m1n1 commit, in the kis patch. The patches hold the lines of m1n1
v1.9.9 (MIT) and of our earlier patches that their hunks need as context.
