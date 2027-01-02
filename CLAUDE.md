# CLAUDE.md

Project context for Claude Code.

## Project Purpose

**vmlab** is a VM lab management tool written in Rust. This is a fresh
rewrite; the product requirements live in `docs/vmlab-prd.md` — read that first;
it is the source of truth for design and scope.

Many earlier attempts are archived under
github.com/wiltaylor/.graveyard-private — notably `vmlab_qemu` (QMP/QGA
driver crate), `vmlab_oci` (OCI registry client for VM disk images), and
`vmlab_floppy` (pure-Rust FAT for floppy images), all buried 2026-06-12.
Consult them for prior art only — the PRD overrides anything they did.

## Status

PRD implemented (M1–M6). **The browser console (`vmlab-web`, `web-ui/`, the
`web {}` block) and the official runtime container image (§14) were removed
before the first release** — the CLI is the only front end, and a native
install beside QEMU the supported path; OCI *template* distribution and
`container {}` machines stay. **§19 (Dev machines) is partly built** — the
workspace syncer's later halves are spec only; implementation is tracked by
#78–#98. The **workspace syncer syncs both ways** (#93, #94): the ledger, the
layered ignores, the size guard, the two watchers' per-path debounce and
temp-then-rename applies on either side, as the machine's default login.
Guest changes arrive by draining the agent's dirty set into the ledger, under
a host-computed **prune list** the guest is handed rather than asked about;
the **stat-walk** runs on a watch discontinuity and nowhere else — first sync,
ledger loss, overflow, a dropped channel — and an overflow warns, forces the
walk and **blocks both directions until it completes**. So are the **Windows
preconditions** (#95): the NTFS case-sensitivity flag on every directory the
syncer creates including the workspace root, the collision refused by name
where the flag cannot be set, the symlink attempted and warned about, the
guest's `core.autocrlf` turned off, and the two degradations an
`elevated = false` login brings, said up front. So is **the conflict halt**
(#96): a conflict stops the whole workspace, both directions, on **one**
machine, naming every path in the batch — scan-then-halt, because a host-side
`git pull` collides in batches — writing no conflict copy, keeping the watch
running, and leaving both copies exactly where they were. A **marker file** at
the guest's workspace root is the only signal that side of ADR-0013's invariant
can get; resolution is host-side necessarily, through `vmlab dev sync
status/flush/diff/resolve`, with `--host`/`--guest`/`--all` and a free third
route — make the two sides identical by hand — that needs no verb. With it the
**guest→host bulk-delete guard** (a proportion with a floor, counted over one
run of guest deletions and not one pass, with a mass past the floor held until
the guest stops deleting; host→guest deletes stay unguarded), the **unwitnessed-absence rule** (#190: after a break in the
watch a path the guest lacks is never deleted on the host — an unconfirmed
agreement is copied again, a confirmed one halts on that path), the
**volume warning** that names a subtree and never halts,
and the `.git` **lock deferral** that clears itself. So is **snapshot
bracketing** (#97): vmlab performs a
restore, so it brackets it — capture **pre-flight flushes and refuses with no
escape flag** where the guest holds work the canonical copy has never seen, and
restore takes the syncer off the workspace, rewinds, and puts it back owing a
**re-seed**: a host-only, **digest-based** reconcile that emits no guest→host
action at all, completes **before the watch reopens**, and replaces the
stat-walk rather than following one; the first pass under the reopened watch
lists the guest tree by name, for what the guest made while the re-seed ran.
The note that a re-seed is owed, and the
halt a restore refuses on, both ride the **ledger**, because a restore does not
need a running machine. Restore's refusal has the one escape flag in §19.6
(`--discard-guest-changes`); capture's has none. **A stop takes a last pass**
(#695): `down` flushes each syncer ahead of its machine and writes on the
ledger what that pass **left owed** (a forced `down` takes none and records
that), a restore of the stopped machine refuses on the record, and every
`destroy` verb refuses, under the same flag, while a workspace holds guest
work the host has not taken. Every surface that takes or
restores one says **snapshots are not a workspace backup**. The `@dev`
declaration (#80) and both
agent vocabularies (§19.5) are built: `watch` (#86) and
`fileops` (#84) — the handle-based, offset-addressed, pipelined file RPC
session that **replaced** the whole-file push/pull pair outright, carrying
`vmlab cp`, Jarrah push/pull and tree pushes. So is
machine-level `login {}` (#81) on both guest families: the **Windows logon it
mints** (#82) — the wire's per-open `logon`,
`LogonUser`/`LoadUserProfileW`/linked-token minting, the (account, secret,
machine) cache and `exec`/`shell`'s `--user`/`--password` — and the **Linux
session** (#83): `su -l` where the guest has PAM, `setuid` where it does not,
plus the container floor. `vmlab machine repair-agent` pushes the host's shipped
agent into a running machine and marks it **diverged**; `up` and `vm start` run
the same push on a stale agent by default (`agent_update = false` opts out),
and it is meaningless on a container, which it says. **The worked example runs end to
end** (§19.8): `examples/dev-container`, a Linux container micro-VM with a
synced workspace and a `login "dev"` whose home is provisioned **before that
user has ever logged on**, through the **Jarrah rung** of §19.2's ladder —
`m.as_login(label)` / `m.as_account(user, password)`, a second handle onto the
same machine whose every call (exec, `copy_to`, terminal) lands under that
identity — and through `provision {}`, never `playbook {}`, which has no rung
on the ladder at all. **The SSH editor-attach surface was removed before the
first release**: the host-side SSH facade (ADR-0012, superseded), `vmlab ssh`,
`ssh-config` and `ssh-proxy`, the managed `~/.ssh/config` block, `dev attach`
and `dev use`, `attachable`, and the agent's `tunnel` vocabulary. A dev
machine is reached with `vmlab shell` and `vmlab exec`.
**vmlab-hv runs every machine** (§22, ADR-0021). **QEMU runs no machine**
(§22.8, phase 3d C16): its adapter, the QMP client, its argv builders and the
TCG fallback (`plan_accel`) are gone, `hypervisor = "qemu"` and a host default
of `qemu` are errors from validation, `up` and `vm start` naming the
replacement (`config::hypervisor::qemu_refusals`), `qemu_args` is refused on
every VM, an existing QEMU identity of any arch moves to vmlab-hv at its next
start; `qemu-img`, the `qemu/` module name of the shared launch code and
the orphan reaping of a QEMU an older release left running stay. Every
x86 and x86_64 VM and every container runs under KVM; what vmlab-hv refuses is
an error with no fallback; a host without usable `/dev/kvm` fails with `KVM is
required`. **aarch64 VMs run on
vmlab-hv's emulator** (§22.5, phase 3d): the `virt` machine on AAVMF, a 2D
virtio-gpu (`virtio-gpu-pci`) and an xHCI with the USB tablet and keyboard
(#1225), USB passthrough on that xHCI, a virtio-snd and CD-ROMs on an AHCI
that eject (#1226), in-process virtio-fs shares and TAP queues served in userspace, never
vhost-net (#1227), devices in QEMU's `virt` slots (`describe::virt`), existing QEMU
identities migrating at the next start, and what vmlab-hv refuses of one
fails `up` or `vm start` naming each device,
with no fallback (#1224). **Raspberry Pi machines are declarable** (§22.6, phase raspi RC8, RC13, RC17):
`board = "pi4b" | "pi400" | "cm4"` (group B2), `"pi3b" | "pi3bplus" |
"pi3aplus" | "cm3" | "cm3plus" | "zero2w"` (group B1, the boards without a
wired network given a USB network adapter) or `"pi5" | "pi500" | "cm5"`
(group B3, RP1's GEM and `uart0`) on a VM or template is
vmlab-hv's `raspi` machine of the board, booted by its firmware stage from the VM's one disk as
the SD card, its agent on the board's UART (`agent_transport =
"board-uart"`, the `raspios` and `ubuntu-raspi` profiles), and a template
starts from the published image (`source "image"`, `.img.xz`) with the agent
written to its boot partition as cloud-init first-boot files
(`template/sdcard.rs`).
**The Apple M1 machine is declarable** (§22.9, phase asahi Z15): `board =
"j274"` with `m1n1 = "<Mach-O>"` on a VM is vmlab-hv's `apple` machine,
its boot stage loading that m1n1 Mach-O with its payloads, the CPU
`apple-m1`, the one disk the ANS2's namespace, and the agent on the second
serial port (`com2`, the `asahi` profile), which the image names through
m1n1's variable `chosen.vmlab,agent-uart`. A `j274` **template** (#1676)
names its `m1n1` and a raw GPT disk (`source "image"`); the build writes the
agent into the image's btrfs root with guestfish (`template/asahi.rs`) and
seals the Mach-O beside the disk (`store::M1N1_FILE`), which a clone boots
unless it names its own.
**macOS on the M1 boots, to the desktop with `gpu { mode = "agx" }`** (phase
macos-m1, MC14, card #3019: `describe.rs` adds the display coprocessor's
callbacks and endpoints with the GPU, and nothing without it): a
`j274` machine on the `macos-m1` profile boots its template's macOS boot
set (`template/macos.rs`), its build takes that set out of the user's
restore image and composes the disk with the disk composer of B6b
(`apfs::write::disk`) from the image's UDIF `OS` member, read through the
UDIF reader (`apple::udif`, MC12-u). With a `login` and that `gpu` on the
template the build boots macOS (`template/macos_setup.rs`, card #3275): the
first-boot work and the account, then the first login, each boot on an
overlay that a failed try throws away (for 27.3.1, card #3172, it reads and
answers the pages of the setup with tesseract and draws blank Dock icons
again, `macos_setup/screen.rs`),
and the record's mark `apple-derived` (`store::APPLE_DERIVED_FILE`) bars
push, export and release.
`sep_session` on such a VM or template of 27.3.1 (card #3694) is the user's
file of the fields that the SEP gives for a session
(`vmlab_hv_proto::sep_session`); it stays beside the disk as `sep-session`,
no error or log quotes it, and vmlab ships none. Its line with the word
`password-label` (card #3759) is what Passwords and Keychain Access need
(`apple/sep/credentials.rs`), and its lines with the words `block-...` (card
#3859) what the password of a new user needs (`apple/sep/key_bags/verifiers.rs`).
The host driver's compiled shaders are in `shaders/<gpu>[-<NVIDIA version>]` of
the data directory, and vmlab-hv fills them in the background from
`shader-list`, the programs that guests needed there (card #3698, `agx/shader_list.rs`,
`agx/vulkan_fill.rs`); neither leaves the machine.
`audio = true` on such a VM is a USB sound device behind the hub of the
keyboard and the tablet (card #3429, `AudioDevice::Usb`), playback only.
**riscv64 VMs run on vmlab-hv's emulator** (§22.7, phase 3b C11): the
riscv64 `virt` machine (`describe::riscv_virt`), OpenSBI in M-mode and then
vmlab's own EDK2 `RISCV_VIRT` with the vmlab logo and the UEFI shell, both
bundled under `firmware/riscv64/` (`guest/fetch-firmware.sh riscv64`,
`guest/build-riscv-virt.sh`, `firmware::Sources::sbi`), virtio disks,
CD-ROMs and NICs on INTx in QEMU's slots, a 2D virtio-gpu and the xHCI
of the USB tablet and keyboard on INTx after them (#1442), one to eight
vCPUs, what it refuses failing `up` by name with no fallback, and existing QEMU identities migrating at the next
start.
**Guest RAM merging** (§5.2) is off unless a VM or container sets `ksm = true`.
The host can merge anonymous RAM on KVM and emulated machines. The daemon
warns by name for shared memfd RAM and VFIO. Keep KSM off in untrusted labs.
VMs opt into free page reporting with `balloon = true` (KVM only, no
VFIO). `vmlab vm balloon <vm> <size>` requests RAM to keep between
`memory_min` (default 1 MiB) and boot RAM. See `status --verbose` or
`status --json` for live progress and driver statistics.

On KVM machines with a balloon, vmlab-hv advertises `balloon` for
`set_balloon_target` (MiB to keep) and `balloon_stats`. The device reports
guest size changes through `balloon_changed` (see `hv/docs/control-protocol.md`).
**Existing x86 QEMU identities migrate at the next start** (§22.3), including
identities inferred from old disks and inherited by clones from frozen worktree
generations. Explicit machine and host settings still take precedence. Machine
status shows the selected vmlab-hv before the switch is saved. The start
reports any vmlab-hv refusal and keeps the old identity on refusal. After
the checks pass, `up` saves the identity before boot and announces the switch
once. Offline snapshots carry over. `snapshot list` names unrestorable online
QEMU snapshots, and restore refuses them with offline conversion instructions.
The removal warning of §22.2 is gone with the removal it announced. Phase 1
runs container micro-VMs; phases 2a to 2f a
modern VM on q35, SeaBIOS or OVMF with secure boot, a TPM and Hyper-V, Linux
or Windows (`vmlab_hv/describe.rs` places every device where QEMU's q35 would;
a guest reset happens in place, readiness dropping until the rebooted
guest's agent answers), its screen, input and recording over vmlab-hv's
native frame protocol (`src/hvdisplay.rs`, `vmlab_hv/display.rs`) with RFB on
`vnc.sock` for viewers; a `gpu {}` (virgl and Venus on the render node the
host GPU pick resolves, with the host GPU's `qemu_binary` and `qemu_env` ignored with a warning
each, and a second warning when the Venus render server is not the bundle's;
passthrough as a vfio device vmlab-hv takes only pre-bound, with the card's
other `vfio-pci` functions at the same guest slot — `passthrough_functions`
on the host GPU names them instead), virtio-fs shares
it serves in process (no virtiofsd; the share plan asks each machine what
serves its virtio-fs), `usb = true` (attach/detach as `device_add` and
`device_del`, waiting on `device_deleted`), and **guest audio** — `audio` and
`microphone` on a VM (§11, hv-audio D7), an HDA on the host node
`vmlab.<lab>.<machine>`. A pinned TSC uses `vmlab-hv --probe`
at the first KVM start, keeps `tsc-hz`, and passes `invtsc` and `tsc_khz`
in the machine description. N6-N8 networking supplies offloaded multiqueue
virtio-net streams and passed TAP/vhost-net descriptors; the e2e `fastpath`
scenario follows the selected hypervisor. Kernel tiers still require host
capabilities. A macOS guest runs too, with the `macos` profile's VMware SVGA, USB
keyboard, Skylake model, MSR table (`hv/docs/macos-msrs.md`) and an Apple SMC whose key reaches
vmlab-hv through a mode-600 pipe, never a file or an argv. Everything else —
`accel = "tcg"`, `qemu_args`, hosts without KVM — is refused from one list
naming the phase that brings it, and for an x86 guest that refusal means it
does not run. Snapshots
record their hypervisor and an online one refuses to restore under the other;
a vmlab-hv VM with a GPU takes none (HV D9).
**The legacy agent tier is built** (#125–#131): `agent_transport` on the
profile, `windows-xp` and `windows-9x` on `isa-serial`, the C agent under
`guest/agent-legacy` serving `exec` and `set_time` only over COM1, the bootstrap ISO's
`legacy/` builds and install scripts, and the Rust agent's own serial fallback
for old Linux. Verified live on FreeDOS; the NT build is verified under Wine,
and the 9x build live on Windows 95 (950, OSR2, OSR2.5) and 98 (FE, SE).
**The macOS agent is built** (Intel, §7.4): the Rust agent cross-built for
`x86_64-apple-darwin` with cargo-zigbuild (no Apple SDK) and ad-hoc signed,
serving terminal, exec, fileops, tail, metrics, set_time and the console
user's pasteboard over `/dev/cu.vmlab.agent.0` — no watch, tree or apps —
logins through `su -l`/`pam_launchd`, installed offline from the Recovery
Terminal by the bootstrap ISO's `macos/install.sh`, which also arms a
one-shot first-boot `sysadminctl` administrator. Verified live on Tahoe 26.7.2.
**Shared apps are built** (§20, ADR-0016): `vmlab app run` puts one guest
program's windows on the host desktop: waypipe or X11 from a Linux guest,
carried on the agent channel, and from a Windows guest the **console path**
(apps console, ADR-0016's amendment), its windows captured in the console
session into vmlab-hv's window device and shown by `vmlab-hv-viewer`. RDP
RemoteApp and FreeRDP were removed (AC12). **USB passthrough is built** (§5.2.1):
`usb = true` boots a VM with a hot-plug xHCI (`usbx`), and `vmlab usb
list/attach/detach` (Jarrah surface 3) hand it host USB devices at runtime —
runtime-only attachments in the lab daemon, holders gathered by the
supervisor's `usb.list` from every lab, unplugs swept from sysfs, online
snapshots refused while any are attached. **Worktree labs are built** (§21,
ADR-0019, #174–#178): `vmlab worktree freeze <snapshot>` in the main checkout
makes each disk read-only at an offline snapshot under `.vmlab/freeze/<n>/`
and puts the main lab back on its current state as an overlay written by copy
plus safe `qemu-img rebase` (only the post-snapshot delta); `.vmlab/worktree.json`
names the newest generation. A linked worktree's `up` clones each matching
machine from it, carrying MACs, firmware variables, TPM state, volumes and the
freeze-point record, and owing an `@dev` re-seed. Snapshots taken before the
freeze are **locked** until `thaw`; restoring the freeze point resets a lab
and keeps later offline snapshots. A frozen family runs under **worktree
isolation**: NAT refuses host addresses, forwards bind loopback, and a
worktree's global segments join `<segment>@<worktree>`.

Module map under `src/`:

- `config/` — WCL schema, typed model, §5.1 validation, host config, profiles;
  `projection.rs` reflects `schema.wcl` into the Schema projection (ADR-0005);
  `hypervisor.rs` is which hypervisor a machine runs on (§22, ADR-0021) — its
  explicit settings, persisted VM identity, then automatic selection — and
  `vmlab_refusals`, the one list of what vmlab-hv cannot run yet, read by
  validation and again by the lab daemon.
- `fuzzing.rs` — the bodies of the cargo-fuzz targets under `fuzz/` that
  reach private modules (guest frames, registry documents), compiled under
  `--cfg fuzzing` only; `docs/reviews/fuzz-coverage.md` lists every parser of
  hostile input and its target.
- `own_parts.rs` — the parts of this vmlab's own install (§4): `guest/`,
  `hv/bin/` and `config-weave/` beside the `bin/` of its real path, which come
  before the places outside of it, the text for a vmlab-hv that is missing, and the warning when `vmlab_hv` names a
  vmlab-hv of another version. Every lookup of vmlab-hv goes through its
  `hypervisor`.
- `instance.rs` — lab instances (ADR-0011's amendment, PRD §3.2): the
  effective name `<declared>-<instance>` a directory runs its lab under, from
  `--instance`, `VMLAB_INSTANCE` or the linked git worktree, slugged to a DNS
  label; the CLI applies it on load, and the lab daemon `adopt`s the name it
  is started with.
- `freeze/` — worktree labs (§21, ADR-0019): the freeze layout, the
  `worktree.json` record and how a lab root finds its main checkout or its
  linked worktrees without the git binary (`mod.rs`); freeze, thaw and
  freeze-point restore planned as step lists with undos (`plan.rs`) run by one
  rolling-back executor (`steps.rs`); the facts and dependants they need, and
  `worktree status` (`inspect.rs`).
- `dev/` — dev machines (§19.1): who carries `@dev`, which one is the lab's
  default, and the `@dev` > profile > floor resolution of its arguments —
  deliberately separate from the hardware resolver ADR-0008 owns. `select.rs`
  is the fixed ladder a `vmlab dev` verb picks its machine by (§19.7):
  argument, `VMLAB_DEV_MACHINE`, the default `@dev`, else an error listing
  the candidates.
- `profiles/` — guest OS profiles (WCL data, user-overridable).
- `qemu/` — the launch code shared by every machine, named for QEMU before
  its removal: hardware resolution (VM>template>profile), the launch inputs
  (`cmdline.rs`'s `VmPaths`, `container.rs`'s `ContainerVmPaths`, §18),
  firmware lookup, process management; `hostgpu.rs` picks a VM's host GPU and its
  emulator environment, `gpu_ram.rs` judges whether that GPU imports an Apple M1
  machine's RAM (udmabuf limit, else a host pointer), and `vk_layer.rs` embeds the Vulkan PCI filter
  (`vk_pci_filter.c`, compiled by `build.rs`) that leaves a Venus guest only
  that GPU (§5.2); `keepawake.rs` embeds `vmlab-gpu-keepawake`
  (`gpu_keepawake.c`, also compiled by `build.rs`), the helper the
  supervisor's `supervisor/keepawake.rs` runs to hold a host GPU out of
  runtime suspend between labs (ADR-0018).
- `appshare/` — shared apps (§20): the CLI-side host end, because only the
  user's desktop session reaches the compositor. `select_mode` picks the
  protocol from the guest family and the host session; `waypipe.rs` drives
  the host client, `x11.rs` is the cookie-checking X11 proxy, and a console
  session runs `vmlab-hv-viewer`.
  `cli/app.rs` is the `vmlab app` verb over it.
- `template/` — store (`place.rs` decides which one: the shared one of a group with
  the account's private one beside it, or the private one alone, ADR-0024;
  `trust.rs` keeps which scripts of a shared one the account agreed to), qemu-img, builds, artefact cache, registry catalog
  search; `cli.rs` is the `vmlab template` surface, a pure protocol client
  since the supervisor took ownership of the store (ADR-0010);
  `store/uses.rs` is which versions the disks of this account need: the private
  list and the marks in a shared store (section 5 of the machine-install design),
  which `labd/template_uses.rs` writes before each disk on a template;
  `store/moving.rs` moves an account's own versions into the shared store, each
  with a link at its old place, and ends a move that a break stopped.
- `oci/image/` — standard container-image pull: docker/OCI manifests,
  layer flatten (whiteouts → squashfs via sqfstar), digest-addressed cache.
- `guest_asset.rs` + `guest/` — the container micro-VM kernel/initramfs:
  `vmlab-cinit` (guest PID 1), `cinit-proto` (host↔init contract, shared
  crate), `build-asset.sh` (pinned Alpine, rootless build).
  The initramfs loads `virtio_balloon`. For templates, `template/agent_install.rs`
  checks `modprobe virtio_balloon` on x86 `linux-modern` guests during agent
  verification. The Windows Server 2025 example stages Balloon and checks
  `blnsvr.exe` in `unattend/balloon.ps1`.
- `guest/fetch-firmware.sh` — the UEFI firmware vmlab ships (§5.2): Debian's
  OVMF/AAVMF variable stores, plain and with keys enrolled, pinned by version
  and sha256 into `guest/dist/firmware/<arch>/`; `build-ovmf.sh` and
  `build-aavmf.sh` build the branded CODE images beside them from one pinned
  edk2 source. `qemu/firmware.rs` prefers the
  host config's `firmware_dir`, then these, then the host distro's.
- `guest/agent-legacy` + `guest/build-agent-legacy.sh` — `vmlab-agent-legacy`,
  the C89 agent for guests with no virtio-serial (§7.4's legacy tier: NT4
  through XP/2003, Windows 9x/ME, DOS), speaking the same protocol over a
  16550 on COM1 (`agent_transport = "isa-serial"`) and advertising `exec`
  and `set_time` only; one polling loop (`agent.c`) behind three adapters (`plat_win32.c`,
  `plat_dos.c`, `plat_posix.c`). Conformance runs the POSIX build through
  the daemon's own client in `src/labd/legacy_agent_tests.rs`. Staged on
  the bootstrap ISO under `legacy/` with an install script each.
- `guest/agent-templeos` — `VmlabAgt.HC`, the same agent for TempleOS in
  HolyC (the guest compiles it). A command is HolyC source run through
  `ExePrint`; it reaches the guest by being typed at its shell
  (`vmlab::templeos_agent_script`), TempleOS reading no ISO 9660. Output
  is captured by a hook in the kernel's StdOut key-device chain that claims
  what the agent's own task prints while a command runs.
- `agent_asset.rs` + `guest/agent`, `guest/agent-proto` — `vmlab-agent`, the
  in-guest agent on the `vmlab.agent.0` virtio-serial port: interactive
  terminals (PTY/ConPTY), streaming exec, tail, metrics, clipboard, the
  handle-based file RPC session every transfer runs over (`fileops.rs`,
  §19.5), the recursive tree `watch` backing the workspace syncer
  (`watch/`, §19.5; Linux and Windows only) and the shared-app sessions
  (`app.rs`, §20.3: waypipe and X11 connections parked and announced on
  Linux, console sessions captured by `windows/appwin`) — none of it touches
  the guest network. `spawn.rs` is
  the one seam every guest process is created through, and that a file
  session borrows
  its identity from (ADR-0015); each platform half mints §19.2's declared
  logins behind it:
  `windows/logon.rs` a token and a loaded profile, `unix/login.rs` a real
  login (PAM via `su -l`, else `setuid`) and the container floor. `unix/` is
  the one half Linux and macOS share (PTY, exec, logins, port), with what
  differs in `unix/linux.rs` (`/proc`, `/sys`, systemd, the features only
  Linux serves), `unix/macos.rs` (Mach host, `getmntinfo`, `settimeofday`,
  the directory service, `pthread_setugid_np`, the console pasteboard) and
  the Linux-only `unix/container.rs` and `unix/shepherd.rs`; `darwin.rs` is
  the macOS policy as values, compiled on every test host. Baked into
  templates by
  `template/agent_install.rs`; spawned by cinit inside container micro-VMs;
  `labd/vm_agent.rs` is the host-side client; `build-agent.sh` builds the
  per-target binaries (musl, windows-gnu, and apple-darwin through
  cargo-zigbuild and rcodesign).
- `linkd.rs` — the link daemon of server mode (§23.2, unfinished),
  `vmlab __linkd`: registers its account at the port service, takes over the
  connections of its clients, answers `status` channels, runs the commands
  of `command` channels, mounts the files of `files` channels (`client_mount/`) and
  carries the VNC socket of a machine over `vnc` channels (`cli/console.rs` is the
  client's end).
  `cli/daemon_unit.rs` is `vmlab-daemon.service`, the unit of the machine that
  starts the supervisor of each user (`docs/plans/machine-install/DESIGN.md`
  section 7; its text is `build/vmlab-daemon.service`), and whether it starts
  with the machine.
  `cli/account.rs` is `vmlab account upgrade` (section 10 of the same design),
  which `install.sh` runs last, as the account: what an older install.sh put into
  the home (`account/find.rs`), the variables of a login shell (`shell.rs`), what
  runs and its end after a yes (`daemons.rs`) and the `vmlab_hv` lines of the host
  configuration (`hypervisor.rs`).
  `cli/server.rs` is `vmlab server`; `cli/server_setup.rs` its `install` and
  `uninstall` (section 10), the units of each account and the server half of
  `status`.
- `clientd.rs` — the client program of server mode (P5 of the design,
  unfinished), `vmlab __clientd`: one for each user, started by the first
  command that needs a server, with one connection to each server that comes
  back by itself (W2). The CLI reaches it at `client.sock`.
- `wsl.rs` and `windows/` — vmlab in WSL 2 (`docs/plans/windows-install/DESIGN.md`,
  unfinished). `windows/` is `vmlab.exe`, a crate of its own that hands words, folder and
  handles over to vmlab in WSL. `wsl/hold.rs` keeps the distribution running while a machine
  runs: each machine has a `Lease` at the supervisor, whose `Hold` runs `vmlab __wsl-hold`
  through `wslg.exe`. `wsl/words.rs` translates the folder and the words that are paths, from
  one table that a new argument with a path belongs in, and `wsl/ports.rs` asks whether a program
  of Windows has a forwarded port. `clientd` starts itself by the same ways.
- `client_files/` — the files of a client for a server (§23.4, unfinished; section 6
  of the design), inside of `clientd`: the list of allowed paths from the lab file
  (`list.rs`), the paths that the user accepted (`accepted.rs`, asked for by
  `cli/accept.rs`), the labs in use on disk (`served.rs`), what they say about a
  path (`tree.rs`), the messages (`message.rs`) and the file server, which walks
  each path itself, follows no link and keeps the open files and answers of a session
  over a cut (`server.rs`). `watch.rs` tells the server about changes.
- `host_devices.rs` — which device nodes this process may open (`/dev/kvm`, the render nodes
  and others) and the command that gives a missing right. The supervisor answers
  `host.devices` with it, and `vmlab doctor` asks, because the daemon can have other groups
  than the shell. `just ci::fastpath-accounts-test` tests it and the owners of taps with real
  accounts in a throwaway container.
- `client_paths.rs` — the paths of a client on its server (§23.4, section 6.2 of the
  design, unfinished): whose lab a root is, by its text alone, the one resolver that turns
  a path which a user wrote into the real one in the mount, where the state of such a lab is,
  the stand-in for a folder with links, and the paths of the client in messages.
  `config/host_paths.rs` lists each path of the host that a lab file has, for the
  resolver and for the client's list. A new field with such a path belongs there.
- `client_mount/` — the files of a client as a FUSE mount on the server (sections 6.5 to
  6.7 of the design, unfinished), made by `linkd`, one for each client: the mounts and the
  removal of those left over (`mod.rs`), numbered requests that go out again after a cut and
  the limit of 20 s (`remote.rs`), what is known and which of two facts is newer
  (`tree.rs`), what programs do with files, with writes behind (`files.rs`), the only
  place that uses `fuser` (`fuse.rs`), and the requests without an answer, which the log
  names after 60 s (`pending.rs`). `tests.rs` works with real mounts and skips without
  `/dev/fuse` or `fusermount3`.
- `client_ports/` — the port forwards of a client (§23.8, unfinished; section 6.8 of the
  design): what crosses the connection and the datagrams on a stream (`mod.rs`), the end at
  `clientd`, which decides what may open and keeps the ports over a cut (`client.rs`), the
  end at `linkd` (`link.rs`) and the question whether Windows reaches a port of WSL
  (`windows.rs`). `labd/client_ports.rs` is the lab daemon's half: a private socket for each
  forward, the list of them, and what the client said.
- `remote_console/` — the console of a machine on a server in the native viewer of the
  client (section 6a of the design, unfinished): the messages of the channels `picture`,
  `input` and `clipboard` (`message.rs`), what changed in a picture and the check of each block before it is
  unpacked (`picture.rs`), the server's end at the machine's `display.sock` (`server.rs`) and
  the client's end, which serves a `display.sock` to the viewer (`client.rs`), and both ends of
  the clipboard (`clipboard.rs`), and of the channels `sound` and `microphone` (`sound.rs`),
  which the viewer reads at a socket of its own (`--sound`) and plays itself. `measure.rs`
  has ignored tests that measure it.
- `remote_command.rs` — a vmlab command over a `command` channel (section 8.2
  of the design), both ends: the messages, the filter for output on a terminal,
  and the program on the server, which gets its words on a pipe (`vmlab
  __command`). `cli/remote.rs` decides which server a command runs on and has
  the table of the commands that may (X1, X2).
- `known_servers.rs` — the client's side of a pairing (§23.3, unfinished): the
  folder of each server below `~/.config/vmlab/servers` with the private key
  for it, `vmlab server add` up to the first connection.
- `server/link/` (crate `vmlab-link`) — the encrypted connection of server
  mode (§23.1, unfinished; `docs/plans/server-mode/DESIGN.md`): the key pair and
  its file (`key.rs`), TLS 1.3 with raw public keys that each side pins
  (`tls.rs`), the first bytes and the version check (`hello.rs`), the frames
  (`frame.rs`) and the channels with their windows, order, limits and signs of
  life as a state machine without I/O (`mux.rs`), the tokio task over a stream
  (`conn.rs`), every number (`limits.rs`) and the socket between the port
  service and the accounts (`accounts.rs`). It uses no other crate of vmlab,
  because the port service links it alone.
- `server/port/` (crate `vmlab-port`) — the port service of server mode, a
  program of its own without root rights: the limits for unknown connections
  (`gate.rs`), the accounts and clients on disk (`list.rs`), both sockets
  (`service.rs`) and the copying of the bytes (`relay.rs`).
  `tests/measure.rs` is an ignored test that measures speed, delay and
  processor time; `just ci::server-accounts-test` runs it all with real
  accounts in a throwaway container. `hv-lint` and `hv-test` cover both
  crates, as members of the workspace.
- `media/` — folder → ISO/floppy with content-addressed cache.
- `vision/` — screenshot, template matching, OCR.
- `hvdisplay.rs` — vmlab-hv's native frame protocol as vmlab consumes it
  (§22, phase 2b): one-shot captures, the input connection and the
  recorder's `NativeStream` and `SoundStream`, all on a VM's `display.sock`; `hvdisplay/fake.rs`
  is vmlab-hv's own server core behind a test-painted frame source.
- `record/` — console recording (§11.1): the pure core (`core.rs`: framebuffer
  rectangles, cursor shapes and the inputs vmlab sent in; letterboxed frames
  on a constant clock, the pointer at the last position vmlab sent, click
  ripples, idle cuts and the timeline out), the encoder plan (`encoder.rs`:
  ffmpeg discovery against the host config `ffmpeg` key and the argv for
  `.mp4`/`.webm` as values), the guest's sound on the clock of the video
  (`sound.rs`, pure too), and the executor (`executor.rs`: the RFB read
  loop over the VM's VNC socket that reconnects across a `vm restart` or a
  restore, the ffmpeg child and the clock); `labd/record.rs` the lab daemon's
  registry and verbs (one recording per machine, armed in the paused window
  of a boot, finalised by whoever ends the machine or the run); `cli/record.rs`
  the `vmlab record` verb and the `--record` flags on `script`, `up`,
  `vm start` and `vm restart`.
- `usb/` — host USB passthrough (§5.2.1), pure over its inputs: the sysfs
  scan (root injectable), selectors and their resolution, and `plan_attach`,
  every attach refusal plus the `device_add` arguments as a value (ADR-0003).
- `net/` — userspace fabric: frame codecs, L2 switch, DHCP, DNS, gateway,
  NAT engine, L3 rules; `nat/guard.rs` is worktree isolation's host-address
  filter (§21.4).
- `proto/` — JSON-lines daemon wire protocol (client + server). `vocab.rs`
  holds the typed request vocabulary every surface constructs through
  (ADR-0007) and `error.rs` the error codes replies carry; `report.rs`
  generates `docs/protocol.md` from them (`just proto-generate`).
- `supervisor/` — `vmlabd`: lab registry, global segments, watchdogs;
  `templates.rs` runs lab-scoped builds/pushes as background operations
  (`vmlab template build` rides it) and `store.rs`
  the store- and registry-scoped operations behind every `vmlab template` verb
  (ADR-0010); `backing.rs` walks every lab disk's whole backing chain, frozen
  generations and unregistered worktrees included, for the store's in-use
  check (§21.5).
- `labd/` — per-lab daemon: lifecycle, snapshots, network assembly, events,
  SMB integration, the lab runtime the Jarrah host binds to;
  `hypervisor/` is the Hypervisor seam (ADR-0001, ADR-0020): it receives a
  typed `Launch` (resolved machine plus runtime paths) and hands back a
  `Process` and a `Control`, whose capabilities — snapshots, input, frames,
  hot-plug, media — are reported or `None`; `host.rs` is the swtpm, virtiofsd
  and hypervisor process as a `Process`;
  `vmlab_hv/` is the production adapter (§22, ADR-0021) — `describe.rs`
  composes vmlab-hv's `MachineDescription` from a container or VM launch,
  `control.rs` is its control protocol as a `Control` (two connections, one
  for commands and one read for events; hot-plug among its capabilities) — built per machine by
  `for_machine`; and `fake.rs` is the in-memory adapter the lifecycle tests
  drive, which can also put the vmlab-hv control client in front of a fake
  protocol server;
  `provisioning.rs` is §7.2's per-machine provisioning: each machine's steps
  run in parallel once it is ready, gated by `depends_on_provision`, with
  machine-prefixed output and the first failure cancelling the rest (Jarrah
  provisions stop at their next host call through `scripting/cancel.rs`);
  `worktree.rs` runs freeze, thaw and freeze-point restore under the state
  lock (§21.1, §21.3), `freeze_clone.rs` plans and makes a worktree machine's
  clone from the freeze (§21.2), and `isolation.rs` decides worktree isolation
  once at daemon start (§21.4);
  `container.rs`/`container_ctl.rs` run OCI containers as micro-VMs (§18);
  `app_share.rs` is `machine.app_open` (§20.3), the broker that opens a
  shared app's agent session and hands the CLI its control and connection
  sockets;
  `boot_clock.rs` is the guest-clock check every fresh agent handshake runs
  under `clock = "host"` (§7.3, #186): `get_time`, and `set_time` past 2 s;
  `macos_network.rs` has macOS on the M1 look for its network port at the
  first handshake of a start, so a disk made without a `nic` gets a lease;
  `start_gate.rs` keeps a start from running behind a stop or a destroy: a
  `down` makes the starts asked for before it stale, a destroy holds the
  machine until its disks are gone, and a lab that is going away takes none;
  `boot_id.rs` is the per-family boot identity read over the agent's `exec`
  and the loop `wait_rebooted` waits on it with (§10.3);
  `usb.rs` is USB passthrough's lab-wide half (§5.2.1) — selector resolution
  against the host, who else holds a device (via the supervisor), the
  `usb.*` events and the sysfs watch that drops unplugged devices; each
  machine attaches and tracks its own (`Machine::usb_*`);
  `agent_repair.rs` is `machine.repair_agent` (§19.4), the plan for replacing
  a guest's agent binary over its own channel and the divergence it records;
  `workspace/` is the workspace syncer (§19.6, ADR-0014) — the layered
  ignore rules and the prune list they yield (`ignore.rs`), the host-side sync
  ledger (`ledger.rs`), the one bidirectional reconciliation as a value
  (`plan.rs`), the three walks (`scan.rs` — the host descent, the guest probe
  and the stat-walk) over the one guest-side seam (`guest.rs`),
  temp-then-rename applies on both sides (`apply.rs`), the host watcher and
  the per-path debounce both directions use (`watcher.rs`), §19.6's three
  Windows actions as a value computed before the loop (`windows.rs`), the
  halt and the guest marker file it writes (`halt.rs`), `.git`'s mutable set
  and the deferral a held lock buys it (`locks.rs`), the two copies
  `dev sync diff` brings together (`diff.rs`), what a **snapshot restore** does
  instead of a reconciliation (`reseed.rs` — the host-only, digest-based
  reconcile that carries a rewound guest back to the canonical copy and cannot
  emit a guest→host action), what capture and restore **refuse** and the words
  they refuse in (`bracket.rs`), and the lab-daemon-owned loop
  (`syncer.rs`), which drains the guest's dirty set, holds the rescan and
  re-seed barriers and the halt, serves the `dev sync` verbs, and is the one
  piece of vmlab's machinery running as the machine's default login.
  Decisions the runtime used to make mid-flight are values computed before
  execution (ADR-0003): `plan.rs` (wave ordering), `share_plan.rs` (share
  transports, gateway rules, the smbd port), `forward_plan.rs` (every port
  forward), `pull_ledger.rs` (deferred download lifecycle).
- `scripting/` — Jarrah host module (lab/VM/segment API), provisions, handlers;
  `as_login`/`as_account` are §19.2's Jarrah rung, a second `MachineHandle`
  carrying a resolved logon so a provision can write into a login's home
  before that account has ever logged on (§19.8).
- `smb/` — bundled-smbd shared folders; `steps.rs` owns the guest-side mount
  plan (virtiofs + SMB, per guest OS) the lab runtime only executes.
- `oci/` — OCI registry push/pull (chunked, multi-arch).
- `cli/` — the `vmlab` verb surface; `dev.rs` is `vmlab dev` (§19.7), which
  holds only what is meaningless for a machine that is not `@dev` — the
  `sync` verbs a halt is resolved through (§19.6), which live here because
  ADR-0013 leaves no guest→host control path to offer them from. `usb.rs` is
  `vmlab usb` (§5.2.1): `list` from the supervisor (or sysfs alone when none
  runs), `attach`/`detach` to the VM's lab daemon. `worktree.rs` is `vmlab
  worktree freeze/thaw/status` (§21); `status` reads files only and needs no
  daemon.

The user manual is a wdoc book at `docs/manual/` (`just manual-build`,
`just manual-serve`; audited with `/technical-book audit`, whose surface
extractor is `scripts/manual-surface.py`). The website entry is `docs/main.wcl`
(`just docs-build` renders the landing page and the manual under `/manual/`).
The factory runs `just docs-deploy` on helios after each merge into `main`.

`docs/vmlab-prd.md` remains the binding contract; section refs (`§N`) appear
throughout the code and commit messages.

## Conventions

- Changes land on a branch and merge to `main` via a pull request.
- **just** as command runner: `just build` / `just test`, and `just ci::check`
  for the merge bar — the `ci` module (`.just/ci/mod.just`) is the single
  definition of what a change must pass. Justfile follows the norms in the justfile skill
  (groups, doc comments, `[private]`, noun-verb naming, the norm-14 gate).
- Standard Rust toolchain: `cargo build`, `cargo test`, `cargo clippy`,
  `cargo fmt`.
- `just e2e::run` is the end-to-end suite: every feature in
  `e2e/features.py`, driven through the CLI inside a privileged container
  with /dev/kvm (`e2e/README.md`). It sits outside the merge bar.
  `--hypervisor vmlab`, the default, runs it on vmlab-hv, skipping each
  feature past the phase vmlab-hv has delivered (its tag in `features.py`).
  QEMU runs no machine (§22.8), so `--hypervisor qemu` has nothing left to
  run.
- `install.sh` has two layouts. The signed list of a release decides: with
  `vmlab-system-<version>.tar.gz` in it, one install for the whole machine
  (`docs/plans/machine-install/DESIGN.md`, section 9), else the install per user.
  What root runs is one text in the script (`root_text`), which gets no file, path or
  variable from the account. `scripts/test_machine_install.py` runs it in `bwrap`
  in the merge bar, and `just ci::install-accounts-test` with real accounts on five
  distributions, outside of it.
- `install.ps1` is the installer for Windows (`docs/plans/windows-install/DESIGN.md`, sections 6 to 10,
  unfinished): it turns WSL 2 on, makes the distribution `vmlab`, runs `install.sh` in it and puts
  `vmlab.exe` on Windows. The same line updates both, upgrades an older vmlab in a distribution of the
  user after a copy of it, and `-Uninstall` removes them (section 10). `just ci::windows-install-test`
  checks its pins and its form, and, where `pwsh` is installed, the functions that decide
  (`scripts/test_windows_install.ps1`). The steps are tested in a Windows VM with a copy from
  `scripts/windows_install_copy.py`, which alone can go on without `/dev/kvm` or end after a step.
- `just release::local` builds one version on the build host (helios) into a
  release directory — the seven assets, `SHA256SUMS`, `provenance.json` and the
  signature of `scripts/release-sign.sh` — and `just release::publish` uploads
  it with `gh release create`. GitHub Actions builds and publishes no version
  (`docs/agents/release-gate.md`). cosign runs in the `vmlab-build` image
  (`scripts/release-cosign.sh`), and the release key reaches it from two
  environment variables, never from a file; `release::keygen`, `release::trust`
  and `release::doctor` make the pair, turn its public half on and say what a
  build machine lacks. The public half is on: `build/release-signing.pub` and
  `RELEASE_KEY` of `install.sh` hold the operator's key.
- `just buildbox::dist` builds every release artefact (binary, strict guest
  bundle, BPF objects) into `target/dist/` inside the `vmlab-build` container
  (`build/Dockerfile`, toolchains from `scripts/guest-toolchains.sh`), as the
  host uid; `buildbox::shell` runs `just ci::check` there (`build/README.md`).

## Agent skills

### Issue tracker

Issues live in GitHub Issues on `VMLabDev/vmlab`, driven via the `gh` CLI.
See `docs/agents/issue-tracker.md`.

### Triage labels

The five canonical triage roles, each label string equal to its name
(`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`,
`wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` + `docs/adr/` at the repo root.
See `docs/agents/domain.md`.
