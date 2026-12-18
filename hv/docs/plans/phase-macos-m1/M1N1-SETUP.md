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
