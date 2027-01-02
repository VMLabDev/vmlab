# End-to-end suite

This suite exercises every user-facing vmlab feature through the `vmlab` CLI. It runs inside a Docker container that holds vmlab built from this checkout and every host tool vmlab drives.

```sh
just e2e::run                        # every scenario, about 16 minutes
just e2e::run --only core guest      # named scenarios only
just e2e::run --only dev --keep      # leave the labs up for inspection
just e2e::run --list                 # scenario names
just e2e::run --hypervisor qemu      # explicit QEMU coverage
```

The host needs Docker and a usable `/dev/kvm`. The container runs privileged, with a 24 GiB memory limit and no swap. The playbook scenario mounts `VMLAB_CONFIG_WEAVE_DIR` when set, otherwise `/usr/local/lib/vmlab/current/config-weave` or the per-user `~/.local/share/config-weave/bin` if present. GPU rendering is skipped unless `VMLAB_E2E_RENDER_NODE` names a host render device designated for testing, such as `/dev/dri/renderD128`. The suite never selects a host GPU automatically.

The image recipe first builds the release toolchain image from `build/Dockerfile`, using `VMLAB_BUILD_IMAGE` or `vmlab-build`. The firmware stage inherits those toolchains and `VMLAB_BUILD_ENV=1`. It copies only the firmware scripts, patches, regression check, Secure Boot manifest and lockfile, iPXE pins and configuration, SeaBIOS inputs, and OVMF bitmap. Docker reuses that stage when unrelated source files change. Verified downloads and Python dependencies use BuildKit caches. The iPXE checkout stays in the firmware layer so a changed pin gets a fresh checkout.

The main build sets `VMLAB_SKIP_FIRMWARE=1` for `build-asset.sh` and builds only the kernel/initramfs and agent. The final image copies firmware directly from the firmware stage. The skip is opt-in; `guest-install`, release bundles and CI retain their normal firmware build. The runtime carries the same branded OVMF variants, Secure Boot VARS, SeaBIOS and iPXE ROMs as `just guest-install`, plus AAVMF and the riscv64 bundle (OpenSBI and EDK2 `RISCV_VIRT`) for `arch.emulated`.

## How a run works

- **Base template.** `templates/alpine` builds `x86_64/e2e-alpine` from Alpine's NoCloud cloud image. The build adds the vmlab agent and nothing else: no package installs and no updates. A build takes about 45 seconds once the image is cached.
- **Download cache.** The Docker volume `vmlab-e2e-cache` keeps vmlab's downloaded artefacts between runs. `just e2e::cache-clean` drops the volume.
- **Registry.** A plain registry runs on `localhost:5000` inside the container for push and pull. vmlab speaks plain HTTP only to `localhost`.
- **Scenarios.** Each scenario in `scenarios/` copies its lab from `labs/` into the container, drives it, and destroys it afterwards. `run.py` runs the scenarios in the order listed in its `SCENARIOS`. When `template` is not selected, the runner builds the base template first.
- **Results.** Each scenario reports every feature it covers against the catalogue in `features.py` as pass, fail, or skip with a reason. A feature that no scenario reported counts as missing, and a missing feature fails the run.
- **Output.** A run writes to `e2e/results/`:
  - `results.json`: one row per feature, naming the hypervisor the run used.
  - `junit.xml`: the same rows as JUnit XML, one test case per feature, for `terrarium test push`. A failed or missing feature is a failure, a skipped one is skipped.
  - `e2e.log`: every command the run executed, with its output.
  - `registry.log`: the registry's log.

## Hypervisors

A run defaults to `--hypervisor vmlab` (PRD §22). QEMU runs no x86 guest (§22.4), so `--hypervisor qemu` runs only `arch.emulated`, its aarch64 guest alone, and skips every other feature with the reason `QEMU runs no x86 guest (PRD §22)`. The image builds `vmlab-hv` and its protocol crates from this checkout's in-tree `hv/` workspace, so the binary always speaks the protocol this vmlab was built against. Its virtio-gpu needs virglrenderer 1.3, newer than Debian trixie's, so the image builds that from source under `/opt/virgl` and `vmlab-hv` finds it by rpath; QEMU keeps the distro's. It is built without PipeWire, so an audio VM plays into vmlab-hv's null sink: `vm.hw.audio` checks the guest's sound card and the node vmlab names, and the host stream is a live check.

A vmlab run writes no hypervisor setting: automatic selection puts every x86 VM, every container and the aarch64 and riscv64 guests on vmlab-hv. A QEMU run pins the containers and the aarch64 guest to QEMU and starts no riscv64 guest.

`core` runs three labs in sequence on vmlab-hv; its four-machine `core-lab` was the QEMU run's. Normal cleanup keeps at most two VMs running at once. `core-hv` covers lifecycle, hardware and parallel provisions with two machines. `core-hv-provision` checks a provision dependency with two machines. `core-hv-scratch` checks the blank-disk boot and forced stop with one machine. The labs reuse `core-lab`'s media and provision script. Both floppy features keep their phase-4 skip reason. Reload checks edit memory. They check the live launch and the guest, including a pending edit, restart, a stopped-machine rebuild, and an unchanged peer PID. `core-unmountable` runs on both hypervisors.

`admin` first brings up its aarch64 `admin-lab` on its own for `arch.emulated`, and destroys it. On a vmlab run automatic selection puts it on vmlab-hv's emulated `virt` machine: the check reads its machine description, waits for AAVMF's banner on the serial console, and takes a screenshot of its virtio GPU. Its second VM, `arm16`, has 16 vCPUs: the check reads `"gic": "v3"` in its description and waits for AAVMF's banner on its serial console. Its third VM, `rv01`, is riscv64: the check reads its description (`riscv_virt` firmware with the bundled `RISCV_VIRT_CODE.fd` and OpenSBI `fw_dynamic.bin`, a `virtio-gpu` display, the tablet and the USB keyboard), finds no `qemu-system-riscv64` process, waits for OpenSBI and `Shell>` of the UEFI shell on its serial console, and takes a screenshot of its virtio GPU. On a QEMU run `arm01` alone is started, pinned to QEMU, and the check takes a screenshot: QEMU's `virt` argv has the GICv2, which takes 8 vCPUs at most. It then uses the x86_64 scratch VM in `admin-hv` on vmlab-hv for the administration checks. `admin-roots` runs on vmlab-hv. Process checks identify a live QEMU by its lab name or a live vmlab-hv by its exact `--machine` path, so a leftover description file cannot pass a shutdown check.

`core-admin-coverage.md` lists the 33 formerly suppressed features, their original labs, and the reason each was skipped.

The suite's VM template is Alpine's UEFI image, except on a vmlab run delivered through 2a or 2b, where it is Alpine's BIOS image with `firmware = "seabios"`.

Every feature in `features.py` carries a phase tag in `PHASES`:

- `host`: no hypervisor takes part, such as the template store, validation or the supervisor. The feature runs on both.
- `1`: container micro-VMs.
- `2a` to `2f`: modern x86_64 VMs: the q35 platform on SeaBIOS (2a), the native frame protocol (2b), OVMF, secure boot, the TPM and Windows (2c), GPU (2d), virtio-fs and audio (2e), USB and vfio (2f).
- `3`: TCG guests on vmlab-hv; no feature carries it now.
- `4`: the legacy PC.

`EVERY_RUN` lists the features in scope on every run, each with its reason: `arch.emulated`, whose aarch64 and riscv64 guests vmlab-hv emulates on a vmlab run, and whose aarch64 guest QEMU runs on a QEMU run. The x86 features only QEMU ran, `vm.hw.qemu_args` and the external-virtiofsd checks, were removed with QEMU's x86 support.

The default `vmlab` run covers phases 1, 2a through 2f, and 4. No feature is tagged phase 3: its one feature, `arch.emulated`, is in scope on every run. Use `--vmlab-phase` to select an earlier cutoff.

An out-of-scope feature is reported as skipped with the reason `vmlab-hv phase N`. A pass from a VM that ran on QEMU says nothing about vmlab-hv. A scenario with no feature in scope does not run. Every feature still passes, fails or skips with a reason, and each row in `results.json` names the run's hypervisor. vmlab-hv's parity gate for a phase is a `--hypervisor vmlab` run that passes every feature in that phase.

## Adding coverage

To cover a new feature, add it to `features.py` and tag its phase, then report it from a scenario with `h.ok`, `h.check` or `h.skip`. `features.py` refuses to load while a feature has no tag. `harness.py` documents the API.

Run `python3 -m unittest discover -s e2e -p 'test_*.py'` to check hypervisor routing and result accounting without booting VMs.

Keep labs small: 1 CPU, 512 MiB to 1 GiB of memory, and the e2e template or small container images. `vmlab up` returns once machines have started, before they are ready. Call `h.wait_ready` before talking to a guest.

The `example_macos_lines` scenario takes the `sinkhole` and `block` lines out of `examples/macos-m1/vmlab.wcl` and puts them on Linux guests, on a segment with `nat` and on a global one, on the afxdp and the userspace tier. It sends nothing outside: the container routes the blocked range to its own loopback, and a stand-in answers the names. A guest without the lines shows that the stand-ins see what the lines keep in.

## Legacy PC gate

The `store_accounts` scenario makes the group `vmlab`, its shared template store and four accounts inside the container. Two members pull, build, remove and break off at the same time, and a third account outside the group is refused. The fourth joins the group while its daemon runs. One member also puts links, a disk that names a private file and a first-boot script into a template that the other one uses. A fifth account is deleted while the store still has its mark. It removes the accounts, the group and the store at its end.

The `machine_install` scenario packs the programs of the image as a release, signs nothing, and serves it on the loopback of the container. `install.sh` as root makes one install for the whole machine from it. A member then starts an x86 VM on the fast path without root, and an account outside the group is refused. Before the install, the template folder of one member is a link to the folder of another one: the upgrade moves the template of that member alone. An update runs over running labs of two accounts, which go on, and an online snapshot from before it restores after it. At the end `--uninstall` removes nothing while a daemon runs, and keeps the templates and the labs. The container has no systemd, so a daemon starts with the first command. Real machines, a restart without a login and the signature are not in it. It runs last, because it moves the programs of the image away for its time.

The `legacy` scenario boots FreeDOS 1.3, Windows 98 SE, Windows 7 7600.0.1 and
TempleOS sequentially. It checks agent readiness, exec, a disk write/read,
a PNG screenshot and emulator exit status zero after `vm stop`. Windows 98
may reach the emulator-quit rung after ignoring guest shutdown. That is a
flushed emulator exit, not proof that Windows shut itself down.
The scenario also checks Windows Server 2016 exec before and after an online
snapshot restore. The `core` scenario checks raw and folder-built floppies
on vmlab-hv using FreeDOS, and `unsupported` checks SMB1 using Linux.

The scenario uses these installed templates and disables automatic agent
refresh:

```text
x86/freedos-1.3@1.3.0
x86/windows-98-se@4.10.2222.5
x86_64/windows-7@7600.0.1
x86_64/templeos@5.03.2
x86_64/windows-server-2016@14393.0.1
```

If a template is missing, its check reports the missing reference as a failure
on vmlab-hv or a skip on QEMU.
`VMLAB_E2E_LEGACY_STORE` can name a populated source store. The scenario copies
only the required template versions into the run's store, using sparse files and
reflinks where available. With `just e2e::run`, set `VMLAB_E2E_LEGACY_STORE` on
the host to the source store; the recipe mounts it read-only at `/legacy-store`
and sets the variable to that path inside the container, so the source is never
written. The recipe's 24 GiB container limit applies.
`--only legacy` does not build the unrelated Alpine base template.

Before each boot, the scenario waits until fewer than two project VMs run on
the host, excluding `qemu-system-* -avd` Android emulators. Containers need
`--pid=host` for that count. On a shared development host, run the VM-owning
processes inside `systemd-run --user --scope -q -p MemoryMax=24G -p MemorySwapMax=0`.

The `apps_windows` scenario boots `x86_64/windows-11@26100.1742.11#standard`
with `secure_boot = false` and an autologon default login, which its
provision creates. It does not declare `window_device`: the `windows-11`
profile gives the VM the window device by default (AC11). It copies the template from
`VMLAB_E2E_LEGACY_STORE` as the legacy scenario does, and fails both of its
features on vmlab-hv without it. `app.console` installs the IVSHMEM driver
(the image carries the pinned Red Hat build), runs a WinForms program through
`vmlab app run --clipboard` with no `--via` on Xvfb, where `vmlab-hv-viewer`
renders with lavapipe, checks that the console path was taken (the viewer
runs), and checks the window's title and colour, text typed
with xdotool, a click, a second window, the clipboard both ways and the exit
code. `app.console.p2` opens the program's context menu, which
must show as a popup host window within 4 pixels of the click and take a
selection. It repeats that check in the bottom-right corner, where the X11
popup must extend past both edges of the parent. The scenario then resizes
the host window, which the guest window must follow, and resizes it past the
guest desktop, which the guest clamps and the host window takes back.

The `shares_windows` scenario boots a new clone of
`x86_64/windows-server-2025@26100.1742.9` with no `login {}` and two SMB
shares, one on a folder and one on a drive letter. As SYSTEM it reads a file
of the host through each. It copies the template from
`VMLAB_E2E_LEGACY_STORE` as the legacy scenario does, and fails without it.

The `record_sound` scenario boots `x86_64/ubuntu-26.04@26.04.3` with
`audio = true`, because the kernel of the Alpine image has no sound driver. The
guest plays a tone and paints the screen white at marks in it, and the scenario
measures in the recordings that the tone has no break and that sound and
picture are at most 80 ms apart. `VMLAB_E2E_SOUND_SECS=310` makes the tone long
enough to show that after five minutes. The container has no sound server, so
nothing plays on a real device. It records through a reboot, a `vm restart` and
a snapshot restore, and with `--compress-idle`. It copies the template from
`VMLAB_E2E_LEGACY_STORE` as the legacy scenario does, and fails without it.

The `record_sound_windows` scenario measures the same on
`x86_64/windows-11@26100.1742.11#standard` with the Intel HDA and an autologon
default login: a tone with marks for 20 s, and two tones with silence between
them under `--compress-idle`. It fails without the template too.

The `record_sound_hosts` scenario records the Ubuntu guest on each kind of host:
with PipeWire, with PulseAudio only, and with neither. The servers run in the
container with one null sink and no driver for a real sound card. While the guest
plays, the scenario turns the volume of the VM's node down and mutes it. The sink
follows that, and the recording stays as loud as the guest plays.

The `record_sound_virtio` scenario measures a tone from the virtio-snd of an
emulated `aarch64/alpine-3.23@3.23.10`, whose kernel has the driver. Both need `VMLAB_E2E_LEGACY_STORE`.

The `server` scenario boots two clones of `x86_64/debian-13@13.20261001.1`,
because a server of server mode (PRD §23, unfinished) needs systemd: a server
with two accounts and a client machine. It installs the port service, compares
`vmlab status` over the server with the one on the server, writes another unit while
a lab runs and without one, restarts the server
and asks again with nobody logged in, reads the message for each reason that a
server is not there, and takes the installation back. It copies the template
from `VMLAB_E2E_LEGACY_STORE` as the legacy scenario does, and fails without it.

The `daemon_unit` scenario lays vmlab out as an installation for a whole machine in a clone of
`x86_64/debian-13@13.20261001.1`, with two accounts in the group `vmlab` and one outside of it. It
restarts the machine and looks for the daemon of each account with nobody logged in, starts 20
first commands together with the unit, stops the unit while a lab runs, adds an account to the group, and lets
`vmlab server pair` take over the units of an older vmlab. In the suite's own container,
which has no systemd, it starts 20 first commands too. It copies the template from
`VMLAB_E2E_LEGACY_STORE` as the legacy scenario does, and fails without it.

The `server_commands` scenario runs the port service, an account of the server
and a client in the suite's own container, with two container machines and a VM
without a system. The client starts the lab with its own files: a script behind
a link and an ISO image outside of the lab folder. The client also has the Alpine
template built there, with links in an import and in the media folder. It compares
output, errors and exit code of each command that works with a server, takes a template to the client and back and
through the registry of the suite, reads the reason of each command that is refused for good, checks `vmlab shell` with a resize beside a large output,
and cuts the connection: the machines and `vm stop` go on, and an `up` that
still needs a file stops with a message. It needs no template in the store.

The `server_client` scenario is the proof of the first step of server mode, in the
same kind of setup. A client runs a lab with a Linux and a Windows machine on the
server, `x86_64/debian-13@13.20261001.1` and
`x86_64/windows-server-2025@26100.1742.9`, with an ISO image of its own. The
connection is cut during `up`, during `exec` and while no command runs. The scenario
reads both consoles with its own small VNC client (`rfb.py`) and shows them in the native
viewer on Xvfb, types at one, unlocks Windows from the menu of the viewer, shares the
clipboard with it both ways, restores a snapshot, and then a second client works on the lab by its name while the first
one is off. It copies the templates from `VMLAB_E2E_LEGACY_STORE` as the legacy
scenario does, and fails without them.

The `server_sound` scenario listens to an Ubuntu guest on the server at the client, in the
same kind of setup. The user of the client has a sound server with virtual devices only, first
PulseAudio and then PipeWire. The guest plays the tone with marks of `record_sound` while the server
records it. At one clock the scenario takes what the sound card of the guest plays, what the client hears and what
its window shows, and there must be no break and no click. Then somebody speaks at the client: the
guest hears nothing before the microphone is on in the menu of the window, and nothing after it is
off again or refused for the server. It cuts the connection during a tone. `VMLAB_E2E_SOUND_SECS` is the
length of the tone, and `VMLAB_E2E_SOUND_LINK` makes the connection a slow one, in the words of
`tc netem`. Other work on the host can make gaps in the sound, so a failure on a busy host
says little. `server_sound_windows` does the same with `x86_64/windows-11@26100.1742.11#standard` and
PulseAudio. Both need `VMLAB_E2E_LEGACY_STORE`.

The `server_ports` scenario runs a lab with port forwards for a client, in the same kind of
setup and with container machines only: TCP, UDP, a free port, a port that a program of the
client has, one for all addresses, one on a global segment and one of a script. All open on
the client, and the server must have no new port. They must be there again after a cut, a restart
of the machine and a new client program. Then it measures a large transfer, short connections and
datagrams beside a second lab whose forwards are local. It needs no template in the store.

The `server_shares` scenario gives a Linux guest on the server folders of the client,
in the same kind of setup, with `x86_64/debian-13@13.20261001.1`. It checks changes in both
directions, links, a share by SMB and a read-only share, which the client defends against its
server too. A guest writes files all the time while the connection is cut, the program of vmlab
is replaced and the link daemon starts again, and each file that it finished must be right at the
client. Then it swaps a folder for a link to a folder of the server for one minute, and inotify
must see no program open anything there. It fails without the template.

The `server_shares_windows` scenario gives a Linux and a Windows guest on the server the same
folder of the client, with `x86_64/debian-13@13.20261001.1` and
`x86_64/windows-server-2025@26100.1742.9`. The Windows guest has it through the Samba server that
vmlab starts. It checks changes in all directions, a read-only share, names that Windows does not
allow, long paths, times, locks between two programs, and a file that the client changes while the
guest has it open. In a cut each file that a Windows program saw end well must be right at the
client, also one that was written without a flush. Then the Linux guest and the client swap folders
for links, and inotify must see no program open anything in the folder of the server.

The `macos` scenario boots `x86_64/macos-tahoe` on the run's hypervisor
(`vm.macos`): `validate`, the hypervisor `status -v` names, agent readiness,
`sw_vers` over `exec`, a PNG screenshot and `vm stop`. It needs the Apple SMC
key from your own Mac in `VMLAB_E2E_APPLE_SMC_OSK` and skips without it. The
scenario writes the key into the run's host config, mode 600, and restores the
config afterwards. `just e2e::run` passes the variable by name, so the key is
never on a command line. A missing template is copied from
`VMLAB_E2E_MACOS_STORE`, mounted read-only at `/macos-store` like the legacy
store, and the scenario skips when neither has it.

The `asahi` scenario boots the Apple M1 machine (`vm.asahi`, phase asahi card
Z15): a `board = "j274"` VM on the `asahi` profile, `validate`, `up`, agent
readiness on the second serial port, and `exec` reading the model of the
guest's tree and the port that `/chosen/vmlab,agent-uart` names. Its m1n1
Mach-O comes from `VMLAB_E2E_ASAHI_M1N1`, mounted read-only at
`/asahi/m1n1.macho`; build it with `hv/scripts/asahi-linux.sh <dir>
<m1n1.macho> z15 <vmlab-agent>`, the m1n1 of `hv/scripts/asahi-m1n1.sh` and the
aarch64 agent of `guest/build-agent.sh linux-aarch64`. The scenario skips
without it.

The same scenario runs the machine with its GPU (`vm.asahi.gpu`, card GZ12 of
`hv/docs/plans/phase-asahi/GS1-GPU.md`): `gpu { mode = "agx" }` on the host
GPU of `VMLAB_E2E_RENDER_NODE`, which the scenario declares in the run's host
config. `exec` runs the GLES 2 program `gz11-scene`, and `vm screenshot` must
show its picture within the tolerance of GX5 against the reference. The
Mach-O comes from `VMLAB_E2E_ASAHI_GPU_M1N1` (`hv/scripts/asahi-linux.sh <dir>
<m1n1.macho> gz12 <mesa tree> <vmlab-agent>`, the tree of
`hv/scripts/asahi-mesa.sh`), mounted at `/asahi/gpu.macho`, and the reference
PPM from `VMLAB_E2E_ASAHI_GPU_REFERENCE` (`hv/scripts/asahi-gz11-reference.sh`),
mounted at `/asahi/gz11-reference.ppm`. In the same machine `exec` then runs
`gz20-scene` (card GZ20, the proof of GS2: a compute shader, transform
feedback and tessellation in OpenGL ES 3.2), and the next screenshot must
show its picture against the PPM of `hv/scripts/asahi-gz11-reference.sh
<dir> gz20` from `VMLAB_E2E_ASAHI_GPU_GZ20_REFERENCE`, mounted at
`/asahi/gz20-reference.ppm`. It skips without any of the four.
