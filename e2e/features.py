"""Every user-facing vmlab feature the end-to-end run accounts for.

A scenario reports each one as passed, failed or skipped with a reason.
Anything left unreported is a gap in the suite and fails the run.
"""

FEATURES: dict[str, str] = {
    # -- templates ---------------------------------------------------------
    "template.build.qcow2": "build a template from a cloud qcow2 source",
    "template.build.layered": "build a template layered on another (`source \"template\"`)",
    "template.list": "`vmlab template list`",
    "template.export": "`vmlab template export`",
    "template.import": "`vmlab template import`",
    "template.rm": "`vmlab template rm`",
    "template.clean": "`vmlab template clean` (dry run and apply)",
    "template.registry.login": "`vmlab template login` against a registry",
    "template.registry.push": "`vmlab template push` to an OCI registry",
    "template.registry.pull": "`vmlab template pull` from an OCI registry",
    "template.registry.search": "`vmlab template search --registry`",
    "template.registry.search-latest": "`vmlab template search` shows the version `latest` names over a higher stale tag",
    "template.registry.list-remote": "`vmlab template list --remote`",
    "template.registry.config": "`vmlab template registry add/list/remove`",
    "template.registry.lab-ref": "a lab VM referencing a registry template pulls it on `up`",
    "template.event": "the `template.built` event",
    "template.variant.build": "build a template definition with variants: the base, then each variant on it",
    "template.variant.select": "lab VMs select the default variant, a named `#variant`, and are refused `#base`",
    "template.variant.rebuild": "`vmlab template build <name> --variant <v>` rebuilds one variant, leaving the others",
    "template.shared.modes": "what one member of the group puts into the shared store has the owner, group and modes of the design with each umask, and the other member reads and removes it",
    "template.shared.together": "two members pull one version at once, and a removal does not disturb a build of another member",
    "template.shared.break": "a pull that is killed halfway shows no half template, and the daemon of another member removes its rest",
    "template.shared.private": "without a store of the machine the store is as before, and with one the private template of an account stays beside it and is marked",
    "template.shared.refused": "an account outside the group, a daemon older than the membership and wrong modes each get their own text",
    "template.shared.lab": "a member runs a machine on a template that belongs to another member",
    "template.shared.link": "a link that another member puts in place of a file or a folder of a template is refused, by `up` and by an export",
    "template.shared.backing": "a template disk that names a private file is refused, before the clone and after it at the next start, with both image tools",
    "template.shared.script": "a first-boot script of another member runs only after `vmlab template trust`, and asks again after a change",
    "template.shared.uses": "a template that a stopped lab of another account needs is not removed, pruned, replaced or built again, and the refusal names the account only",
    "template.shared.uses.kept": "a break before the clone, a lab that was moved, deleted or restored by hand, a restored snapshot and a deleted account lose no protection, and each mark can be cleared",
    # -- lab lifecycle -----------------------------------------------------
    "lab.validate": "`vmlab validate` accepts a good lab",
    "lab.validate.reject": "`vmlab validate` rejects a bad lab with a named error",
    "lab.up": "`vmlab up` brings the lab up",
    "lab.up.partial": "`vmlab up <machine>` brings up one machine",
    "lab.depends_on": "`depends_on` orders machine start",
    "lab.depends_on_provision": "`depends_on_provision` holds a machine's provisions until another's have finished",
    "lab.provision.parallel": "machines nothing orders provision in parallel, each line led by the machine's name",
    "lab.status": "`vmlab status` and `status -v`",
    "lab.down": "`vmlab down`",
    "lab.up.reload": "`vmlab up` after `down` runs the edited lab file; an edit over a running machine leaves it pending until `vm restart`",
    "lab.reload.stopped": "an edit to a stopped machine while others run is reloaded, and `up` boots it on the new declaration",
    "lab.reload.network": "a segment change while the lab runs is refused, naming the segment",
    "lab.up.template-changed": "`vmlab up` refuses a VM whose template changed while its clone is kept",
    "lab.destroy": "`vmlab destroy`",
    "lab.pull": "`vmlab pull` fetches registry templates and images only",
    "lab.list": "`vmlab lab list`",
    "lab.info": "`vmlab lab info`",
    "lab.stop": "`vmlab lab stop`",
    "lab.down.release": "a full `vmlab down` releases the lab name, so another checkout declaring it can `up`",
    "lab.down.isolation": "a full `vmlab down` leaves a guest in another lab running",
    "lab.instances.isolation": "the start of one instance, after its lab daemon was killed, ends no process of another instance nor vmlabd",
    "lab.instances.destroy": "destroying a stale instance whose lab daemon died ends its orphans and no process of another instance nor vmlabd",
    "daemon.restart": "a vmlabd that gets SIGTERM leaves every lab running, and the next one manages them again",
    "lab.move": "`vmlab lab move` hands a stopped lab's clones to another checkout declaring its name, and refuses while it runs",
    "lab.status.conflict": "`vmlab status` (and `down`) in a checkout whose lab name is registered from another root exit 5 naming it",
    "lab.restart": "`vmlab lab restart` (and its refusal while running)",
    "lab.destroy.named": "`vmlab lab destroy <lab>`",
    "daemon.lifecycle": "`vmlab daemon start/status/stop`",
    # -- vm power and hardware ---------------------------------------------
    "vm.start": "`vmlab vm start`",
    "vm.stop": "`vmlab vm stop` and `--force`",
    "vm.restart": "`vmlab vm restart`",
    "vm.destroy": "`vmlab vm destroy`",
    "vm.ip": "`vmlab vm ip` and `--nic`",
    "vm.sleep": "a guest that suspends to RAM reports `suspended`, agent verbs refuse by name, `vm start` wakes it",
    "vm.prevent_sleep": "`prevent_sleep = true` wakes the guest the moment it suspends, recorded as `vm.woken`",
    "vm.hw.cpus-memory": "declared cpus and memory reach the guest",
    "vm.hw.disk": "an extra `disk` block with a size",
    "vm.hw.disk-from": "a `disk` built from a folder (FAT)",
    "vm.hw.cdrom": "a `cdrom` attachment",
    "vm.hw.floppy": "a `floppy` attachment",
    "vm.hw.tpm": "`tpm = true` (swtpm)",
    "vm.hw.firmware": "`firmware` selection (OVMF)",
    "vm.boot_logo": "`boot_logo` shows a custom image in place of the vmlab logo at a SeaBIOS boot",
    "vm.boot_logo.snapshot": "a snapshot restore brings back the boot logo the VM had, after the file changed",
    "vm.boot_logo.ovmf": "`boot_logo` shows in place of the vmlab logo at an x86_64 OVMF boot, read from fw_cfg",
    "vm.boot_logo.ovmf.default": "an OVMF VM without `boot_logo` shows the vmlab logo compiled into the firmware",
    "vm.boot_logo.aavmf": "`boot_logo` shows in place of the vmlab logo at an aarch64 AAVMF boot, read from fw_cfg",
    "vm.hw.secure_boot": "`secure_boot = true`",
    "vm.hw.nested": "`nested = true`",
    "vm.hw.tsc": "`tsc = \"host\"` pins an invariant TSC through the selected hypervisor",
    "vm.hw.gpu": "`gpu {}` passthrough / virgl",
    "vm.hw.audio": "`audio = true` gives a vmlab-hv VM an HDA sound card on its own host node; QEMU refuses it by name",
    # -- host USB passthrough (§5.2.1) ---------------------------------------
    "usb.list": "`vmlab usb list` (and `--json`) lists the host's devices, or says it has none",
    "usb.controller": "`usb = true` boots the VM with an xHCI controller; a VM without it gets none",
    "usb.refusals": "`vmlab usb attach` refuses a VM without `usb = true`, a container, a bad selector and an unknown device, by name",
    "usb.attach": "`vmlab usb attach`/`detach` pass a host device through and back",
    "vm.scratch": "a `template = \"scratch\"` VM",
    "vm.media.iso": "`media` built from a folder as an ISO",
    "vm.media.floppy": "`media` built from a folder as a floppy",
    # -- guest agent -------------------------------------------------------
    "agent.exec": "`vmlab exec` with exit code and output",
    "agent.exec.timeout": "`vmlab exec --timeout`",
    "agent.shell": "`vmlab shell` over the agent (pty)",
    "agent.cp.push": "`vmlab cp` host to guest",
    "agent.cp.pull": "`vmlab cp` guest to host",
    "agent.tail": "`vmlab tail`",
    "agent.osinfo": "`vmlab osinfo`",
    "agent.stats": "`vmlab machine stats`",
    "agent.capabilities": "`vmlab machine capabilities`",
    "agent.clipboard": "`vmlab clipboard set/get`",
    "agent.rehandshake": "an agent restarted inside the guest is handshaken again: status names the new one",
    "agent.update": "`vm start` refreshes a stale guest agent before reporting ready, marks the machine diverged, and status names the running agent",
    "agent.repair": "`vmlab machine repair-agent` and the diverged mark",
    "agent.eventlog": "`vmlab eventlog` (Windows event log)",
    # -- logins ------------------------------------------------------------
    "login.default": "`exec` runs as the declared default login",
    "login.user": "`exec --user <label>` and `--user root`",
    "login.password": "`exec --user --password` for an undeclared account",
    "login.elevated": "`elevated` Windows logins",
    # -- display and vision ------------------------------------------------
    "vision.screenshot": "`vmlab vm screenshot`",
    "vision.ocr": "`vmlab vm ocr` and `--region`",
    "vision.find-image": "`vmlab vm find-image`",
    "vision.sendkeys": "`vmlab vm sendkeys`",
    "vision.mouse": "`vmlab vm mouse-move/click/drag`",
    "console.tcp": "`vmlab console --tcp` serves VNC",
    "console.viewer": "`vmlab console` launching a GUI viewer, `gui = true`",
    # -- console recording (§11.1) ------------------------------------------
    "record.status": "`vmlab record status` and the RECORDING section of `vmlab status`",
    "record.up-from-boot": "`vmlab up --record` captures from the firmware's first frame",
    "record.probe": "ffprobe reads h264, 1920x1080 and a duration near wall time",
    "record.timeline": "`--timeline` lists the inputs sent, in video time",
    "record.ocr": "typed text is legible in a frame after typing",
    "record.ripple": "a click ripple at the click point",
    "record.compress-idle": "`--compress-idle` shortens an idle wait",
    "record.webm": "a .webm path yields VP9 at `--size`",
    "record.refusals": "conflict, no display and .gif refusals",
    "record.restart": "`vm restart` mid-recording yields one continuous file",
    "record.script": "`vmlab script --record` finalises on a failing script",
    "record.wscript": "`m.record`, `Recording.stop()`, and a handle left open",
    "record.sound": "a recording has the guest's sound, whole and in step with the picture",
    "record.sound.off": "`--no-audio` leaves the sound out",
    "record.sound.restart": "the sound is in step after a reboot, a `vm restart` and a restore",
    "record.sound.compress-idle": "`--compress-idle` cuts sound and picture at the same places",
    "record.sound.windows": "a Windows guest's sound is whole and in step, with and without idle cuts",
    "record.sound.hosts": "the sound is the same on a host with PipeWire, PulseAudio only and neither, at any volume",
    "record.sound.virtio": "the sound of an aarch64 guest's virtio-snd is whole and in step",
    # -- networking --------------------------------------------------------
    "net.dhcp": "DHCP leases on a segment",
    "net.static-ip": "a static `nic { ip }`",
    "net.dns.records": "DNS names for machines and `record` blocks",
    "net.dns.sinkhole": "`sinkhole` blocks",
    "net.dns.verb": "`vmlab dns`",
    "net.nat": "NAT egress from a segment",
    "net.nat.bulk": "a long NAT download keeps its throughput while the guest's receive window closes and reopens",
    "net.isolated": "`nic { isolated = true }`",
    "net.forward": "segment `forward` to a machine port",
    "net.forward.bind": "a forward declaring `bind = \"127.0.0.1\"` answers on loopback, is refused on the host's own address, and `status --json` names the address",
    "net.forward.provisioned": "segment `forward` to a machine `up` provisions, installed and logged as `forward.installed`",
    "port.verb": "`vmlab port` prints a forward's bound host port (and `--json` its status entry) as `status --json` reports it, and fails naming the installed forwards",
    "net.routes": "daemon routing between `routes_to` segments (source kept, rules applied, the rest isolated) and `route` blocks",
    "net.l3.block": "`block` rules",
    "net.l3.redirect": "`redirect` rules",
    "net.mtu": "segment `mtu`",
    "net.global": "`global = true` segments shared between labs",
    "net.example.macos-m1": "the `sinkhole` and `block` lines of examples/macos-m1 on Linux guests, against stand-ins",
    "net.peer": "cross-host `connect {}` trunks between supervisors",
    "net.fastpath": "`vmlab fastpath` reports the selected tier",
    "net.fastpath.kernel": "the afxdp / sockmap kernel tiers",
    # -- shares ------------------------------------------------------------
    "share.virtiofs": "`share` over virtiofs",
    "share.smb": "`share` over SMB",
    "share.smb.windows": "SMB shares mounted as SYSTEM on a new Windows Server 2025 clone, on a folder and on a drive letter",
    # -- the daemon of each user as a unit of the machine --------------------
    "daemon.unit.none": "without systemd 20 first commands give one daemon, and `vmlab daemon status` says what started it",
    "daemon.unit.boot": "after a start of the machine without a login each member of the group has one daemon, and another account has none",
    "daemon.unit.race": "20 first commands and the unit at the same moment give one daemon, and all succeed",
    "daemon.unit.stop": "a stop and a restart of the unit leave the daemon and a running lab as they are",
    "daemon.unit.group": "a new member gets the daemon with the new group after the printed steps",
    "daemon.unit.takeover": "`vmlab server pair` replaces the units of an older vmlab with the unit of the machine, and keeps one that the user wrote",
    # -- one install for the whole machine ----------------------------------
    "machine.install": "install.sh as root with one command: a member starts an x86 VM on the fast path without root, and another account is refused",
    "machine.upgrade.link": "`vmlab account upgrade` with a template folder that is a link to one of another account: it names the real folder, moves only the own template, and the lab starts",
    "machine.update": "install.sh over an install with running labs of two accounts: both go on, and each changes with `vmlab daemon stop`",
    "machine.uninstall": "`install.sh --uninstall` removes nothing without a yes while daemons run, and keeps templates and labs",
    # -- server mode (PRD §23, unfinished) ----------------------------------
    "server.install": "`vmlab server install` sets the port service up once, names what it makes and the firewall port",
    "server.status": "`vmlab status` against a server gives the server's output, for two commands at once and two accounts",
    "server.restart": "after a restart of the server `vmlab status` works again with nobody logged in there",
    "server.messages": "a server that is unreachable, unknown or without the account's daemon, and a removed client, each say so",
    "server.up": "`vmlab up` and `validate` run a lab on a server with the files of the client, by F10 and without a state folder there",
    "server.away": "an `up` that needs a file after the client has gone stops, and names the client and the file",
    "server.template": "`vmlab template build` on a server builds a template of the client, over links in an import and in its folders",
    "server.commands": "each command that works with a server gives the same output, errors and exit code there and through the connection",
    "server.others": "the commands for machines, the debugger, templates, playbooks and the host work through the connection or say why they never will",
    "server.shell": "`vmlab shell` through a server has the size of the window and Ctrl-C, also beside a large output",
    "server.cut": "after a cut the machines and `vm stop` go on, and each command says what goes on at the server",
    "server.console": "`vmlab console` through a server shows a Linux and a Windows machine and takes keys, asks for its password, opens no port on the server, and works again after a cut",
    "server.console.native": "`vmlab console` through a server shows both machines in the native viewer, which takes keys, sends Ctrl+Alt+Delete from its menu, shares text both ways with `--clipboard`, keeps its window during a cut, says that it waits and closes with the machine",
    "server.sound": "a Linux guest on a server plays at the client, without a break or a click and in step with its picture, while the server records it, with PulseAudio and with PipeWire there",
    "server.sound.cut": "the sound at the client comes back by itself after a cut of the connection, and is not late",
    "server.sound.microphone": "the guest hears the microphone of the client only after the user turned it on in the window, which says so, and never when it is off for the server",
    "server.sound.windows": "a Windows guest on a server plays at the client and hears its microphone as the Linux one does, also after a cut",
    "server.client": "a lab with a Linux and a Windows machine runs for a client: up, status, exec, shell, logs, a snapshot and its restore, down, destroy",
    "server.client.cut": "the connection is cut during `up`, during `exec` and while the lab only runs: the machines go on, and the client comes back by itself",
    "server.client.second": "a second client of the user controls the lab by its name while the first one is switched off",
    "server.share": "a Linux guest on a server and the client see each other's changes in a shared folder within seconds, and links in it work",
    "server.share.readonly": "a read-only share of the client is not changed by the guest, and the client refuses the same to its server",
    "server.share.cut": "a cut loses no write that the guest has seen end well, and no program of the guest hangs",
    "server.share.update": "an update of vmlab on the server does not disturb a guest with a share, and a new link daemon loses no finished write",
    "server.share.swap": "a guest that swaps a folder of its share for a link makes no program of the server open another file",
    "server.forward": "the port forwards of a lab on a server open on the client for TCP and UDP, and the server opens no port for them",
    "server.forward.taken": "a port that a program of the client has is named by `up`, `port` and `status`, stops no lab, and opens when it is free",
    "server.forward.cut": "the forwards stay on their ports after `up`, over a cut, a restart of the machine and a new client program",
    "server.forward.speed": "one large transfer, 200 short connections and datagrams through a forward of a client work, measured beside a local one",
    "server.windows": "a Windows guest, a Linux guest and the client see each other's changes in one folder, and a read-only share stays as it is",
    "server.windows.files": "names, long paths, times, locks and open files in a share of a Windows guest on a server are as in a local one",
    "server.windows.cut": "a cut loses no write that a Windows program has seen end well, and the share gives an error and comes back",
    "server.windows.swap": "a folder that changes its place with a link makes the Samba server of a Windows guest open no file of the server",
    "server.uninstall": "`vmlab server uninstall` takes the port service, its account and the user units away",
    "share.readonly": "`share { readonly = true }`",
    "share.smb1": "SMB1 shares for legacy guests",
    "share.unmountable": "`vmlab up` warns, before saying the lab is up, about a share that will not mount",
    # -- containers --------------------------------------------------------
    "container.up": "an OCI container runs as a micro-VM",
    "container.workdir": "a missing container `workdir` is created at launch",
    "container.idle": "`mode = :idle`",
    "container.env": "container `env`",
    "container.volume": "container `volume` (host path and named)",
    "container.port": "container `port` published on the host",
    "container.healthcheck": "container `healthcheck` and `container.unhealthy`",
    "container.exec": "`vmlab container exec`",
    "container.logs": "`vmlab container logs`",
    "container.shell": "`vmlab container shell` (pty)",
    "container.power": "`vmlab container start/stop/restart/ip/destroy`",
    # -- snapshots ---------------------------------------------------------
    "snapshot.vm.online": "online snapshot of a running VM, create and restore",
    "snapshot.vm.offline": "offline snapshot of a stopped VM",
    "snapshot.lab": "`vmlab snapshot create` for the whole lab",
    "snapshot.list-delete": "`vmlab snapshot list` and `delete`",
    "snapshot.container": "snapshots of a container",
    "snapshot.clock.set": "an online restore sets the guest clock to the host's time (VM and container)",
    "snapshot.clock.kept": "`clock = \"snapshot\"` keeps the time a restored guest was captured at",
    "snapshot.clock.fixed": "a fixed `clock` starts the guest at the declared date",
    # -- worktree labs (§21) -----------------------------------------------
    "worktree.isolation.status": "`vmlab status` (and `--json`) in a frozen family says the main and the worktree lab run under worktree isolation",
    "worktree.isolation.forward": "under worktree isolation a forward binds 127.0.0.1: reachable on loopback, not on the host's address",
    "worktree.isolation.nat": "a worktree guest is refused (RST) the main lab's forward and any other host address through NAT",
    "worktree.isolation.global": "a worktree lab joins its global segment as `<segment>@<worktree>`, with its own DNS, the main lab keeping the plain name",
    "worktree.ports.shift": "a fixed `host_port` binds exactly in the main lab and one up in the first worktree lab, both answering on 127.0.0.1; `up` says so and `status` shows the declared port",
    "worktree.ports.stable": "a worktree lab keeps its shifted port across `down` and `up`",
    # -- scripting and events ----------------------------------------------
    "script.run": "`vmlab script` runs a Jarrah script against the lab",
    "script.provision": "`provision` scripts run on `up`",
    "script.as_login": "Jarrah `as_login` / `as_account`",
    "script.segment-api": "Jarrah segment API (dns_set, block, forward, route_to/unroute_to)",
    "script.vision-api": "Jarrah screenshot / OCR / wait_for_text",
    "script.terminal": "Jarrah `terminal()` send / expect",
    "script.snapshot-api": "Jarrah snapshot / restore",
    "events.handlers": "`on` handlers fire for lab and machine events",
    "logs.streams": "`vmlab logs` events, serial, qemu and console streams",
    "logs.follow": "`vmlab logs -f`",
    # -- playbooks ---------------------------------------------------------
    "playbook.up": "a `playbook` block applied on `up`",
    "playbook.list": "`vmlab playbook list`",
    "playbook.check-apply": "`vmlab playbook check` and `apply`",
    "playbook.timeout": "a run past its `timeout` fails, and the next run is refused until what it started has finished",
    # -- dev machines ------------------------------------------------------
    "dev.sync.host-to-guest": "workspace host edits reach the guest",
    "dev.sync.guest-to-host": "workspace guest edits reach the host",
    "dev.sync.modes": "executable bits travel both ways",
    "dev.sync.status-flush": "`vmlab dev sync status` and `flush`",
    "dev.sync.conflict": "a conflict halts, `dev sync diff` shows it, `resolve` clears it",
    "dev.select": "`dev sync` machine selection (argument, VMLAB_DEV_MACHINE)",
    "dev.snapshot-bracket": "snapshot capture flushes; restore re-seeds and `--discard-guest-changes`",
    # -- shared apps -------------------------------------------------------
    "app.x11": "`vmlab app run` on an X11-only host picks X11 and shows the guest window there",
    "app.interrupt": "Ctrl-C on `vmlab app run` exits 130 and kills the guest program",
    "app.exit-code": "`vmlab app run` exits with the guest program's code",
    "app.waypipe": "`vmlab app run` over waypipe on a Wayland host",
    "app.console": "`vmlab app run` with no `--via` takes the console path on a Windows 11 guest whose profile gives it the window device by default (AC11) and shows its windows through it: title and picture, typed text, a click, a second surface, the clipboard both ways and the exit code",
    "app.console.p2": "the console path's P2 (AC9): a host resize sizes the guest window, a resize past the guest desktop is taken back, and a context menu shows as a popup at its place against its window and takes a click",
    "app.console.restore": "the first console app launched immediately after an online restore shows its window (C6)",
    # -- worktree labs -----------------------------------------------------
    "worktree.clone": "`up` in a linked worktree clones each machine from the main checkout's freeze",
    "worktree.clone.macs": "a worktree machine keeps the frozen MACs, and the main and worktree labs run at once",
    "worktree.base": "export a frozen VM, import it into a second store and boot the imported main lab and a linked clone",
    # -- architectures -----------------------------------------------------
    "arch.emulated": "aarch64 and riscv64 guests under emulation: vmlab-hv's, or QEMU's TCG for aarch64 on a QEMU run",
    "vm.legacy.freedos": "FreeDOS 1.3: agent, exec, disk roundtrip, display and stop",
    "vm.legacy.windows98": "Windows 98 SE: agent, exec, disk roundtrip, display and stop",
    "vm.legacy.windows7": "Windows 7 7600.0.1: agent, exec, disk roundtrip, display and stop",
    "vm.legacy.templeos": "TempleOS: HolyC agent, exec, disk roundtrip, display and stop",
    "vm.legacy.server2016": "Windows Server 2016: exec after agent readiness and online restore",
    "vm.macos": "macOS Tahoe on the `macos` profile: the selected hypervisor, agent, exec, display and stop",
    "vm.raspi": "a Raspberry Pi 4B built from Raspberry Pi OS Lite reaches agent ready and runs `apt update` through NAT",
    "vm.asahi": "an Apple M1 machine (`board = \"j274\"`) boots its m1n1 Mach-O, reaches agent ready on the second serial port and `vmlab exec` runs",
    "vm.asahi.gpu": "an Apple M1 machine with `gpu { mode = \"agx\" }` reaches agent ready, and the pictures of the GLES 2 scene and of the GLES 3.2 scene of compute, transform feedback and tessellation that `vmlab exec` runs are in `vmlab vm screenshot`",
}

# -- hypervisor scope (PRD §22) --------------------------------------------
#
# Each feature carries the vmlab-hv phase that makes it applicable: a run on
# `vmlab` reports a feature past the phases delivered as skipped, whatever its
# scenario did, because a lab mixing kinds still runs its VMs on QEMU and a
# pass there says nothing about vmlab-hv. `host` marks a feature no hypervisor
# takes part in (the template store, validation, the supervisor); it runs on
# both. Phase 2's sub-phases (2a platform and SeaBIOS, 2b frames, 2c OVMF, SMM,
# TPM and Windows, 2d GPU, 2e virtio-fs and audio, 2f USB and vfio) land in
# order. On a vmlab-hv run delivered through 2a or 2b the suite builds its VM
# template from Alpine's BIOS image on SeaBIOS (`scenarios/template.py`); from
# 2c it boots the UEFI one again. A feature is tagged 2a or 2b only where its
# scenario's labs declare nothing a later phase brings. A feature that touches
# a VM and a container is tagged by the VM.

HOST = "host"

# Phase order for the historical coverage cutoff.
PHASE_ORDER: tuple[str, ...] = (HOST, "1", "2a", "2b", "2c", "2d", "2e", "2f", "3", "4")

# Phase 4 is delivered independently of TCG in phase 3.
VMLAB_DELIVERED = "4"

_GROUPS: dict[str, list[str]] = {
    HOST: [
        "template.list", "template.export", "template.import", "template.rm", "template.clean",
        "template.registry.login", "template.registry.push", "template.registry.pull",
        "template.registry.search", "template.registry.search-latest", "template.registry.list-remote",
        "template.registry.config", "template.event", "lab.pull",
        "lab.validate", "lab.validate.reject", "daemon.lifecycle", "daemon.unit.none", "usb.list", "net.fastpath",
    ],
    # Container micro-VMs.
    "1": [
        "container.up", "container.workdir", "container.idle", "container.env", "container.volume", "container.port",
        "container.healthcheck", "container.exec", "container.logs", "container.shell", "container.power",
        "snapshot.container", "snapshot.clock.kept", "snapshot.clock.fixed",
        "dev.sync.host-to-guest", "dev.sync.guest-to-host", "dev.sync.modes", "dev.sync.status-flush",
        "dev.sync.conflict", "dev.select", "dev.snapshot-bracket",
        "app.x11", "app.interrupt", "app.exit-code", "app.waypipe",
    ],
    # Modern x86_64 VMs on SeaBIOS: the q35 platform (2a), then the native
    # frame protocol behind vision, the console and the recorder (2b).
    "2a": [
        "agent.exec", "agent.exec.timeout", "agent.shell", "agent.cp.push", "agent.cp.pull", "agent.tail",
        "agent.osinfo", "agent.stats", "agent.capabilities", "agent.clipboard", "agent.rehandshake",
        "agent.update", "agent.repair", "login.default", "login.user", "login.password", "net.dhcp",
        "net.static-ip", "net.dns.records", "net.dns.sinkhole", "net.dns.verb", "net.nat", "net.nat.bulk",
        "net.isolated", "net.forward", "net.forward.bind", "net.forward.provisioned", "port.verb",
        "net.routes", "net.l3.block", "net.l3.redirect", "net.mtu", "net.global", "net.example.macos-m1",
        "snapshot.vm.online",
        "snapshot.vm.offline", "snapshot.lab", "snapshot.list-delete", "snapshot.clock.set",
    ],
    "2b": [
        "vision.screenshot", "vision.ocr", "vision.find-image", "vision.sendkeys", "vision.mouse",
        "console.tcp", "record.status", "record.up-from-boot", "record.probe", "record.timeline",
        "record.ocr", "record.ripple", "record.compress-idle", "record.webm", "record.refusals",
        "record.restart", "record.script", "record.wscript", "vm.boot_logo", "vm.boot_logo.snapshot",
    ],
    # Modern x86_64 VMs that need OVMF, a TPM, Windows, S3, or a lab that
    # declares one of them.
    "2c": [
        "template.build.qcow2", "template.build.layered", "template.registry.lab-ref",
        "template.variant.build", "template.variant.select", "template.variant.rebuild", "lab.up",
        "template.shared.modes", "template.shared.together", "template.shared.break",
        "template.shared.private", "template.shared.refused", "template.shared.lab",
        "template.shared.link", "template.shared.backing", "template.shared.script",
        "template.shared.uses", "template.shared.uses.kept",
        "lab.up.partial", "lab.depends_on", "lab.depends_on_provision", "lab.provision.parallel",
        "lab.status", "lab.down", "lab.up.reload", "lab.reload.stopped", "lab.reload.network",
        "lab.up.template-changed", "lab.destroy", "lab.list", "lab.info", "lab.stop", "lab.down.release",
        "lab.down.isolation", "lab.instances.isolation", "lab.instances.destroy", "daemon.restart", "lab.move", "lab.status.conflict", "lab.restart", "lab.destroy.named", "vm.start", "vm.stop",
        "vm.restart", "vm.destroy", "vm.ip", "vm.sleep", "vm.prevent_sleep", "vm.hw.cpus-memory",
        "vm.hw.disk", "vm.hw.disk-from", "vm.hw.cdrom", "vm.hw.tpm", "vm.hw.firmware", "vm.hw.secure_boot",
        "vm.hw.nested", "vm.scratch", "vm.media.iso", "agent.eventlog", "login.elevated", "console.viewer",
        "net.peer", "net.fastpath.kernel", "share.smb", "share.smb.windows",
        "daemon.unit.boot", "daemon.unit.race", "daemon.unit.stop", "daemon.unit.group", "daemon.unit.takeover",
        "machine.install", "machine.upgrade.link", "machine.update", "machine.uninstall",
        "server.install", "server.status", "server.restart", "server.messages", "server.uninstall",
        "server.up", "server.template", "server.commands", "server.others", "server.shell", "server.cut", "server.away",
        "server.console", "server.console.native", "server.client", "server.client.cut", "server.client.second",
        "server.sound", "server.sound.cut", "server.sound.microphone", "server.sound.windows",
        "server.share", "server.share.readonly", "server.share.cut", "server.share.update", "server.share.swap",
        "server.forward", "server.forward.taken", "server.forward.cut", "server.forward.speed",
        "server.windows", "server.windows.files", "server.windows.cut", "server.windows.swap",
        "worktree.isolation.status",
        "worktree.isolation.forward", "worktree.isolation.nat", "worktree.isolation.global",
        "worktree.ports.shift", "worktree.ports.stable", "worktree.clone", "worktree.clone.macs",
        "worktree.base",
        "script.run", "script.provision", "script.as_login", "script.segment-api", "script.vision-api",
        "script.terminal", "script.snapshot-api", "events.handlers", "logs.streams", "logs.follow",
        "playbook.up", "playbook.list", "playbook.check-apply", "playbook.timeout", "app.console",
        "app.console.p2", "app.console.restore", "vm.boot_logo.ovmf", "vm.boot_logo.ovmf.default",
    ],
    "2d": ["vm.hw.gpu"],
    "2e": ["share.virtiofs", "share.readonly", "share.unmountable", "vm.hw.audio",
           "record.sound", "record.sound.off", "record.sound.restart",
           "record.sound.compress-idle", "record.sound.windows", "record.sound.hosts",
           "record.sound.virtio"],
    # macOS is a phase of its own after 2 (PRD §22), delivered with 2f.
    "2f": ["usb.controller", "usb.refusals", "usb.attach", "vm.hw.tsc", "vm.macos"],
    # The legacy PC: floppy controller, SMB1 guests.
    "4": ["vm.hw.floppy", "vm.media.floppy", "share.smb1",
          "vm.legacy.freedos", "vm.legacy.windows98", "vm.legacy.windows7", "vm.legacy.templeos",
          "vm.legacy.server2016",
          # Phase raspi's Pi 4B on the emulator, delivered after phase 4,
          # and phase asahi's Apple M1 machine (card Z15).
          "vm.raspi", "vm.asahi",
          # Its GPU (GS1-GPU.md, card GZ12).
          "vm.asahi.gpu",
          # AAVMF on the emulated `virt` machine (card #2888).
          "vm.boot_logo.aavmf"],
}

# Features in scope on every run, and why (PRD §22): the aarch64 guest runs
# on vmlab-hv's emulator on a vmlab run (phase 3d), and a QEMU run pins it to
# QEMU, the troubleshooting route. The riscv64 guest runs on vmlab-hv's
# emulator on a vmlab run (phase 3b) and on no QEMU run: no run starts a
# qemu-system-riscv64. QEMU runs no x86 guest, so on a QEMU run nothing else
# is in scope.
EVERY_RUN: dict[str, str] = {
    "arch.emulated": "aarch64 and riscv64 guests, which vmlab-hv emulates, and the aarch64 one on QEMU on a QEMU run",
}

# Why a QEMU run skips every other feature.
NO_X86_ON_QEMU = "QEMU runs no x86 guest (PRD §22)"

PHASES: dict[str, str] = {fid: phase for phase, ids in _GROUPS.items() for fid in ids}

_untagged = set(FEATURES) - set(PHASES) - set(EVERY_RUN)
_unknown = (set(PHASES) | set(EVERY_RUN)) - set(FEATURES)
_twice = sum(len(ids) for ids in _GROUPS.values()) + len(EVERY_RUN) - len(set(PHASES) | set(EVERY_RUN))
assert not _untagged and not _unknown and not _twice, (
    f"phase tags out of step with FEATURES: untagged {sorted(_untagged)}, unknown {sorted(_unknown)}, "
    f"{_twice} tagged twice"
)


def out_of_scope(feature: str, hypervisor: str, delivered: str = VMLAB_DELIVERED) -> str | None:
    """Why `feature` does not apply on `hypervisor` with phases through
    `delivered` landed, or None when it does."""
    if feature in EVERY_RUN:
        return None
    if hypervisor == "qemu":
        return NO_X86_ON_QEMU
    phase = PHASES[feature]
    if (phase == "3" and delivered != "3"
            or PHASE_ORDER.index(phase) > PHASE_ORDER.index(delivered)):
        return f"vmlab-hv phase {phase}"
    return None
