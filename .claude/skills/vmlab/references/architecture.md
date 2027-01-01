# Architecture, paths, and the wire protocol

vmlab is a single-host lab orchestrator. A **lab** — machines and the virtual
networks between them — is declared in one file and booted on QEMU/KVM, driven
directly over QMP with no libvirt in between.

## Three processes

vmlab is a two-tier daemon system with a thin client in front of it. The
`vmlab` command is a client. It never runs a VM itself.

- **The supervisor, `vmlabd`.** One per user, started by the systemd user unit or on demand. It keeps the registry of running labs, owns the
  global segments that span labs (see networking.md), serialises every write to
  the template store (see templates.md), runs host-level watchdogs such as
  `host.disk_low`, and aggregates the event stream of every lab on the host.
  It runs in a session of its own, so closing the terminal that started it
  does not stop it or the labs it runs; `vmlab daemon stop` returns only once
  it has exited.
- **The lab daemon.** One per running lab, spawned by the supervisor on
  `vmlab up` and reaped on a full `down` (or `lab stop`) and on `destroy`, which
  releases the lab's name; when the lab file changed meanwhile, the next boot
  verb replaces a daemon that outlived a partial stop, or, while a machine runs,
  reloads the file into it machine by machine (`lab.reload`: stopped machines
  rebuilt, running ones pending until their next boot, network changes refused),
  so machines always boot from the file on disk. It owns everything lab-scoped:
  the QEMU processes, their QMP and agent channels, the lab's segments with
  their DHCP, DNS, NAT and rules, clones, snapshots, lab state, the Jarrah
  runtime, and the workspace syncer of any dev machine (see dev-machines.md).
- **The CLI.** It connects to the supervisor for discovery and host-scoped
  verbs, then talks directly to the lab daemon's socket for anything
  lab-scoped. Nothing proxies the hot path.

Topology:

```
vmlab CLI ──discover──> vmlabd (supervisor)
vmlabd ──spawn / reap──> lab daemon (lab A)
vmlabd ──spawn / reap──> lab daemon (lab B)
vmlab CLI ──lab ops──> lab daemon (lab A)
lab daemon (lab A) ──QMP──> QEMU per machine
lab daemon (lab B) ──QMP──> QEMU per machine
```

The split exists for fault and contention isolation. A lab daemon that dies
takes only its lab with it. The supervisor notices, emits `lab.daemon_crashed`,
and marks the lab failed. It does not restart the lab on its own. Other labs,
and the supervisor itself, are unaffected.

### A lab name is a host-wide identity

The supervisor's registry, the lab's runtime directory, its control socket and
its process markers are all keyed by the name the lab runs under, not by the
directory it lives in. Two directories that run a lab under the same name
cannot run at once on one host. On `up` of the second, the supervisor answers
with a `conflict` error naming the other root and the two remedies: stop that
lab, or rename this one. This rule is what makes a `[lab/]name` machine
reference unambiguous from any directory.

### Lab instances

The name a lab runs under is usually the one its `lab` block declares. A
directory can instead run its lab as an **instance**, under the effective name
`<declared>-<instance>`. The CLI picks the instance; the first that applies
wins:

1. the `--instance <ID>` flag, which every `vmlab` command takes;
   `--instance ""` means no instance;
2. the `VMLAB_INSTANCE` environment variable; set but empty means no instance;
3. the name of the linked git worktree the lab directory is in (its `.git` is a
   file `gitdir: <repo>/.git/worktrees/<name>`), read without the `git`
   binary. The main worktree, a submodule and a directory outside git have no
   instance.

The instance is lowercased and every run of characters other than letters and
digits becomes one `-`, trimmed at both ends: `--instance Feature/Login_Page`
gives `demo-feature-login-page`. An instance with no letters or digits is an
error. When the effective name would pass 63 characters the instance is cut
short and six hex characters of its hash appended; a declared name too long to
leave room for that is an error.

Everything keyed by a lab's name follows the effective name: the registry entry
and `vmlab lab list`, the runtime, state and log directories, sockets, process
markers, generated MAC addresses, guest DNS names (`<vm>.<lab>`) and events. A
`[lab/]machine` reference takes the effective name
(`vmlab exec demo-feat-x/box -- uname -a`). `vmlab validate` checks the
declared name and prints the effective one in its `ok: lab` line. The lab
daemon accepts only the declared name or `<declared>-<something>`.

An instance renames the lab, not what its file says. These still collide
between two instances of one lab file: a fixed `host_port` in a segment
`forward {}` or a container `port {}` (the second instance's bind fails; omit
the host port and each instance gets its own, see networking.md), an
explicit `nic { mac }` on a global segment, a GPU `passthrough` device, and
template builds the lab file declares. A global segment is shared by design and
both instances join it. Lab-local segments, subnets included, do not collide:
each lab's network runs in its own process.

A lab started from a linked worktree before instances existed keeps running
under its declared name; after the upgrade, commands in that worktree resolve
to `<declared>-<worktree>` and see it as not running. Stop it with
`vmlab lab stop <declared>`, or pass `--instance ""` to reach it.

#### Two worktrees of one lab

A repository whose `vmlab.wcl` declares `lab "demo"` runs from its main
worktree and a linked worktree `feat-x` at once, with no change to the file:

```sh
cd ~/src/app && vmlab up                 # lab "demo"
git worktree add ../feat-x
cd ../feat-x && vmlab up                 # lab "demo-feat-x"
vmlab lab list
```

```
NAME         STATE      DIRECTORY
demo         running    /home/wil/src/app
demo-feat-x  running    /home/wil/src/feat-x
```

Each worktree's `.vmlab/` holds its own clones, so the second `up` builds its
machines from the templates. When the main checkout's lab is frozen, the
worktree's machines are linked clones of its provisioned disks instead, and the two
labs run isolated from each other (worktrees.md). From `feat-x`, `status`, `exec box` and `down` act
on `demo-feat-x`; `vmlab exec demo/box` and `vmlab exec demo-feat-x/box` pick
one from anywhere. A clone outside git needs an instance named by hand, such as
`export VMLAB_INSTANCE=second`.

## What a machine is

A lab boots two kinds of machine. A **VM** is booted from a template: a sealed
qcow2 in the store (see templates.md). A **container** is booted from an OCI
image inside a micro-VM (see containers.md). Both attach to the same segments,
register in the same DNS, take the same snapshots and are driven through the
same agent. *Machine* means either.

### Linked clones

A VM's disk is a qcow2 **linked clone**: a copy-on-write overlay whose backing
file is the template's disk in the store. The template is never written to.
Clones live in `.vmlab/` and are disposable. `vmlab down` powers the lab off
and keeps them, `vmlab destroy` deletes them, and the next `up` makes fresh
ones. Because a clone leans on its template, removing a template still backing
a clone is refused unless forced.

### The guest agent

Every machine runs `vmlab-agent`, reached over one multiplexed virtio-serial
port named `vmlab.agent.0`. No guest network is involved. The agent is the
channel for readiness, streaming command execution, interactive terminals, file
operations, log tailing, metrics, clipboard, OS information, per-NIC address
reporting and graceful shutdown. Templates bake it in during the build.
Container micro-VMs get it from vmlab's own init, which spawns it beside the
workload.

A machine is **ready** when its agent answers the handshake. A lab is **up**
when every machine is ready and every provision script has completed. A VM
built without an agent still works for screen-driven automation (see
snapshots-vision.md), but it never reports ready, so scripts targeting it must
wait on the screen or on time.

**The host opens channels; the guest answers.** Every channel to a guest is
opened from the host side and answered by the agent. Nothing in a guest can
open a connection back to vmlab. This one rule is why a halted workspace can
only be resolved from the host, why the halt reaches the guest only as a marker
file, and why a guest with no network is still fully driveable.

## What happens on `vmlab up`

The CLI locates `vmlab.wcl`, validates it (see lab-file.md), and asks the
supervisor to ensure a lab daemon for that name. The supervisor pre-pulls any
registry templates or container images the lab needs, then spawns the daemon.
The daemon computes its plan as a value before it starts anything: the waves of
machines `depends_on` implies, the provisioning order `depends_on_provision`
implies, the share plan (see shares-media.md), and the
forward plan (see networking.md). It assembles the network fabric, creates the
clones, launches one QEMU per machine, waits for each agent, mounts shares,
runs each machine's provision steps in declaration order, machines in parallel,
and reports the lab up once every step has finished. Provision output streams
live to the terminal, prefixed with the machine's name, and into the lab log.

`down` walks the stop ladder on every machine — agent shutdown, then ACPI, then
an emulator quit that flushes the disks, then a kill after a timeout; a booting
guest is waited for until its agent answers, and one that ignores ACPI skips that
rung — and asks
the supervisor to release the daemon.
`destroy` does the same and then removes everything in `.vmlab/`.

## Where things live

vmlab follows the XDG base directory convention, and every path honours the
corresponding environment variable.

| Path | What is there |
| --- | --- |
| `<lab>/vmlab.wcl` | The lab definition. The CLI finds it by walking up from the current directory, the way git finds a repository. |
| `<lab>/.vmlab/` | Lab-local working data: linked-clone disks, snapshot data, built ISO and floppy images, TPM state, persisted lab state, the workspace sync ledger. Safe to delete when the lab is down. Gitignore it. |
| `/var/lib/vmlab/templates/` (shared), `~/.local/share/vmlab/templates/` (private) | The template store, laid out as `<arch>/<name>/<version>/`. |
| `~/.local/share/vmlab/oci/` | The digest-addressed cache of pulled container images. |
| `~/.local/state/vmlab/` | Daemon state, per-lab and per-machine logs as JSON lines, event history. |
| `~/.config/vmlab/` | The host configuration file and user profile overrides (see host-profiles.md). |
| `$XDG_RUNTIME_DIR/vmlab/` | `vmlabd.sock`, and `labs/<lab>/` holding each lab daemon's `control.sock` and its per-machine QMP, agent, NIC and VNC sockets. A lab or machine name too long for a socket path to fit is replaced in the path by a short hash. |

The runtime directory is created private to the user, because a client that can
reach a control socket can run scripts in the lab and read and write guest
files. Where `XDG_RUNTIME_DIR` is unset, as in a shell of `su` or `sudo`, vmlab uses
`/run/user/<uid>`. Where that is missing, as in some WSL setups, it falls back
to a uid-scoped directory under `/tmp` and refuses one owned by anyone else.

Set `VMLAB_WORK_DIR` to move every lab's `.vmlab/` under one base directory.
Each lab gets a subdirectory named after its root plus a short hash, so two
labs never collide. The lab file stays where it is.

## The four roots

| Root | Default | Override | Holds |
| --- | --- | --- | --- |
| Data | `~/.local/share/vmlab` | `XDG_DATA_HOME` | Private templates, the container-image cache, guest assets, build caches. |
| State | `~/.local/state/vmlab` | `XDG_STATE_HOME` | Daemon logs, per-lab logs and event history, the lab registry. |
| Config | `~/.config/vmlab` | `XDG_CONFIG_HOME` | The host configuration file, registry namespaces, profile overrides. |
| Runtime | `$XDG_RUNTIME_DIR/vmlab` | `XDG_RUNTIME_DIR` | Every control socket. When the variable is unset: `/run/user/<uid>/vmlab`, or `/tmp/vmlab-<uid>` where there is no such directory, as on some WSL setups. |

An XDG variable that is set but empty is treated as unset. `HOME` unset
resolves to `/`. The runtime root is created private to the user, mode 0700,
and vmlab refuses to put sockets into one owned by somebody else, because a
client that can connect to a control socket can run scripts in the lab and read
and write guest files. The data, state and config roots are not tightened,
since they hold no control interface and are legitimately shared in some
deployments.

### Data root

| Path | Holds |
| --- | --- |
| `templates/` | The template store, laid out as `<arch>/<name>/<version>/` with `disk.qcow2` and `template.wcl` in each, plus `variants/<variant>/disk.qcow2` per variant. See templates.md. |
| `templates/.lock` | The advisory lock every store mutation holds. |
| `templates/.oci-pull/` | Staging for a registry pull in progress. |
| `oci/` | The digest-addressed container-image cache: `blobs/sha256/`, `images/sha256/<manifest>/` with `manifest.json`, `config.json` and `rootfs.sqfs`, and `refs/<host>/<repo>/<tag>` recording the last digest a tag resolved to. See containers.md. |
| `guest/<arch>/` | The container micro-VM kernel and initramfs, `guest/agent/<os>-<arch>/` the guest agent binaries, and `guest/firmware/<arch>/` the UEFI firmware vmlab boots its VMs with, for a per-user install. |
| `cache/artefacts/` | Content-addressed downloads a template build's `source {}` fetched. |
| `cache/builds/` | Working directories of template builds. |
| `cache/oci-push/` | Working directory of a registry push. |
| `~/.local/share/config-weave/bin` | Fallback after host and environment overrides and the running build's `../config-weave`. See automation.md. |

### State root

| Path | Holds |
| --- | --- |
| `vmlabd.log` | The supervisor's log. |
| `labd-<lab>.log` | One lab daemon's log. |
| `labs.json` | The supervisor's lab registry. |
| `labs/<lab>/events.jsonl` | The lab's event history, one JSON object per line. |
| `labs/<lab>/lab.log` | Provision and script output. |
| `labs/<lab>/vms/<vm>/` | `serial.log`, `qemu.log` and `swtpm.log` for one VM. |
| `labs/<lab>/containers/<name>/console.log` | The micro-VM kernel log with the container's stdout and stderr. |

`events.jsonl` and `lab.log` roll over at 16 MiB, keeping one previous
generation as `<name>.1`. `vmlab logs` reads these files directly; there is no
daemon call for logs.

### Configuration root

| Path | Holds |
| --- | --- |
| `config.wcl` | The host configuration file. See host-profiles.md. |
| `registries.json` | The searchable OCI namespaces `vmlab template registry` manages. See cli-template.md. |
| `profiles/` | User overrides of the shipped guest OS profiles. See host-profiles.md. |
| `~/.docker/config.json` | Registry credentials, read and written Docker-style so an existing login works. `DOCKER_CONFIG` names a different directory. Credential helpers named there are invoked. |

### Runtime sockets

| Path | Holds |
| --- | --- |
| `vmlabd.sock` | The supervisor's control socket. |
| `labs/<lab>/control.sock` | One lab daemon's control socket. |
| `labs/<lab>/vms/<vm>/` | `qmp.sock`, `agent.sock`, `vnc.sock`, `tpm.sock`, one `nic<i>.sock` per NIC, one `vfs<i>.sock` per virtiofs share, and a `term-<id>.sock` per open terminal. |
| `labs/<lab>/containers/<name>/` | `qmp.sock`, `ctl.sock`, `agent.sock`, `nic<i>.sock`, `vfs<i>.sock` and `term-<id>.sock`. |
| `smb/<hash>/` | One lab's bundled smbd: its private, lock and pid directories, where it binds `msg.sock/<pid>` and `ncalrpc/`. Named by a hash of the lab's path so a socket path stays short however deep the lab sits, and removed when the smbd stops. |
| `global/<segment>.sock` | The trunk socket a lab daemon bridges to for a global segment. See networking.md. |

`<lab>` here and in the state paths is the name the lab runs under,
`<declared>-<instance>` for an instance. In the runtime paths, a lab or machine
name long enough that a socket below it would not fit in a unix socket path is
replaced by `_` and twelve hex characters of its hash.

## The lab directory

A lab is any directory holding a `vmlab.wcl`. Every lab-scoped verb finds it by
walking up from the current directory. Beside it, vmlab keeps `.vmlab/`, which
should be in the lab's `.gitignore`.

| Path under `.vmlab/` | Holds |
| --- | --- |
| `state.json` | Persisted lab state: snapshot records, pinned artefacts, agent repairs. |
| `vms/<vm>/` | `disk0.qcow2`, the linked clone; `OVMF_VARS.fd`; `tpm-state/`; `tsc-hz`, the TSC frequency a `tsc = "host"` VM was pinned at its first start; `firstboot.done` once the first-boot provision has run. |
| `containers/<name>/` | `scratch.qcow2`, the writable overlay, and `container.json`. |
| `media/` | ISO and floppy images built from `media {}` folders, content-addressed. See vm.md. |
| `volumes/` | Named container volumes. |
| `smb/` | The bundled smbd's configuration, passdb, log and persistent state; its sockets live under the runtime root's `smb/<hash>/`. See shares-media.md. |
| `workspace/<machine>.json` | The workspace syncer's ledger for one dev machine. See dev-machines.md. |
| `worktree.json` | In a main checkout frozen for worktree labs: the newest generation and the snapshot it was frozen at. Its presence turns on worktree isolation for the family. See worktrees.md. |
| `worktree-ports.json` | In a frozen main checkout: each worktree lab's port slot, keyed by the git worktree's name, and every fixed port each lab of the family has bound, the main lab's declared ones included. Locked exclusively for every change, released per worktree by `vmlab destroy` there, deleted by a thaw. |
| `freeze/<n>/<machine>/` | Generation `n` of the freeze: the machine's frozen disks, read-only, with copies of its `OVMF_VARS.fd`, `tpm-state/`, `tsc-hz`, `firstboot.done`, `clone-source` and `state.json` record. `freeze/<n>/volumes/` holds the named volumes. |
| `vms/<vm>/freeze-generation` | In a worktree lab: the generation the machine was cloned from. Beside a container's disk too. |
| `screenshots/` | Where `Machine.screenshot` writes when given no path. |
| `recordings/` | Where a console recording lands when given no path, as `<vm>-<UTC timestamp>.mp4`. See cli-machine.md (`vmlab record`). |

`VMLAB_WORK_DIR` relocates the whole directory: with it set, the lab's working
data lives at `$VMLAB_WORK_DIR/<lab-dir-name>-<hash>/`, where the hash is
twelve hex characters of the lab root's canonical path, so several labs can
share one base without colliding. The lab file itself stays where it is. This
keeps disk clones off a slow filesystem such as a bind mount.

## Environment variables

| Variable | Effect |
| --- | --- |
| `XDG_DATA_HOME`, `XDG_STATE_HOME`, `XDG_CONFIG_HOME`, `XDG_RUNTIME_DIR` | Move the four roots above. |
| `HOME` | The base of every default root. |
| `VMLAB_WORK_DIR` | Relocates every lab's `.vmlab/` under one base, as described above. |
| `VMLAB_GUEST_ASSET_DIR` | Searched first for the micro-VM kernel and initramfs (`<arch>/`), the agent binaries (`agent/<os>-<arch>/`) and the bundled UEFI firmware (`firmware/<arch>/`), before the running build's `../guest`, `/usr/share/vmlab/guest` and the data root's `guest/`. |
| `VMLAB_CONFIG_WEAVE_DIR` | Where the playbook engine's guest binaries are, before the bundled and per-user directories. |
| `VMLAB_VIRTIOFSD` | The `virtiofsd` binary to use, before searching `PATH` and the distribution helper directories (`/usr/lib`, `/usr/libexec`, `/usr/lib/qemu`). |
| `VMLAB_FASTPATH` | Overrides the host config's `fastpath`: `auto`, `off`, `sockmap` or `afxdp`. A malformed value is ignored with a warning. See host-profiles.md. |
| `VMLAB_INSTANCE` | The instance this directory's lab runs as, named `<declared>-<instance>`, when `--instance` is not given. Set but empty means none, which also overrides a linked git worktree's name. See "Lab instances" above. |
| `VMLAB_DEV_MACHINE` | Which dev machine `vmlab dev` verbs mean, second on the selection ladder after an explicit argument. See dev-machines.md. |
| `DOCKER_CONFIG` | The directory holding `config.json` with registry credentials. |
| `PATH` | Searched for the emulator, `qemu-img`, `swtpm` and `virtiofsd`. |

## The wire protocol

Every control connection is a unix domain socket carrying JSON lines. The
supervisor listens on `vmlabd.sock` and each lab daemon on its lab's
`control.sock`, both under the runtime directory.

Each line is one object tagged by `type`. A request is `req`, with a
client-chosen `id`, a `cmd` string and an `args` object. The final answer is
`resp` for the same `id`, carrying either `ok` with the result, or `err` with a
prose message and a machine-readable `code`. Commands that produce output as
they run, such as `up` and `machine.logs` with `follow`, send `stream` messages
with a `chunk` before the final `resp`. A connection that has subscribed
receives `event` messages on the same line stream. The supervisor and the lab
daemons speak this protocol to each other as well.

```json
{"type":"req","id":1,"cmd":"machine.ip","args":{"machine":"dc01","nic":null}}
{"type":"resp","id":1,"ok":"10.0.0.10"}
{"type":"req","id":2,"cmd":"snapshot.restore","args":{"name":"nope","machine":"dc01","discard":false}}
{"type":"resp","id":2,"err":"\"dc01\" has no snapshot \"nope\"","code":"not_found"}
```

The message may be reworded between releases; the code is the contract, and it
decides the CLI's exit status. Inside the repository every surface builds
requests through the typed vocabulary in the source rather than spelling the
strings, and the generated reference `docs/protocol.md` (every command, its
arguments, and why it is reachable from where it is) is produced from that
vocabulary, so the two cannot drift.

### Error codes

A failed command answers with one of seven codes. The CLI maps each to its exit
status, so a script can branch on `$?` without parsing output.

| Code | `vmlab` exit code | Meaning |
| --- | --- | --- |
| `unknown_command` | 2 | The daemon does not know the command. Usually a version mismatch between CLI and daemon. |
| `invalid_argument` | 2 | An argument is missing, malformed or out of range. |
| `not_found` | 4 | The lab, machine, snapshot, template or path named does not exist. |
| `conflict` | 5 | The request contradicts current state: a build already running, a halted workspace, a port already claimed. |
| `unsupported` | 6 | This machine or host cannot do what was asked, such as a screen operation on a machine without a display. |
| `failed` | 1 | The operation was attempted and failed: the emulator, the agent, a registry or the guest reported an error. |
| `internal` | 1 | A fault in the daemon itself. |

A command that succeeds exits 0. A CLI-side failure before any request is sent,
such as no `vmlab.wcl` in any parent directory, also exits non-zero with a
message and no code.

A command whose standard output is closed before it finishes, such as
`vmlab template list | head -1`, stops quietly with exit status 141, the
status a shell reports for a process killed by `SIGPIPE`.

### The supervisor socket

The supervisor owns the lab registry, the template store, the registry
catalogue and global segments.

| Group | Commands | Called by |
| --- | --- | --- |
| Liveness | `ping`, `version`, `fastpath`, `status`, `shutdown` | CLI, and daemons for `ping` and `shutdown` |
| Lab daemons | `lab.ensure`, `lab.release`, `lab.restart` | CLI |
| Global segments | `global.attach`, `global.detach`, `global.list`, `global.lease` | Lab daemons only |
| Host USB | `usb.list` | CLI, and lab daemons for a script's `lab.usb_devices()` |
| Template builds | `template.list`, `template.build`, `template.stop_build`, `template.status` | CLI |
| The store | `store.list`, `store.remove`, `store.uses`, `store.forget_uses`, `store.copy_uses`, `store.prune`, `store.export`, `store.import`, `store.pull`, `store.push`, `store.stop_push` | CLI |
| Registries | `registry.search`, `registry.login`, `registry.namespaces`, `registry.namespace_add`, `registry.namespace_remove` | CLI |

### A lab daemon's socket

A lab daemon owns one lab: its machines, network, snapshots, playbooks and
workspaces. Every lab-daemon command is called by the CLI except
`machine.usb_attached`, which the supervisor calls on every running lab to build
`usb.list`.

| Group | Commands |
| --- | --- |
| Lab | `ping`, `status`, `dns.table`, `up`, `pull`, `pull.cancel`, `run`, `down`, `destroy`, `shutdown` |
| Machine lifecycle | `machine.start`, `machine.stop`, `machine.restart`, `machine.destroy`, `machine.capabilities`, `machine.ip`, `machine.osinfo`, `machine.stats`, `machine.logs`, `machine.repair_agent` |
| Display and input | `machine.screenshot`, `machine.sendkeys`, `machine.mouse_move`, `machine.mouse_click`, `machine.mouse_drag`, `machine.ocr`, `machine.find_image` |
| Guest agent | `machine.exec`, `machine.tty_open`, `machine.tty_resize`, `machine.push_file`, `machine.pull_file`, `machine.tail`, `machine.eventlog`, `machine.clipboard_get`, `machine.clipboard_set` |
| Playbooks | `playbook.list`, `playbook.check`, `playbook.apply` |
| Host USB | `machine.usb_attach`, `machine.usb_detach`, `machine.usb_attached` |
| Console recording | `machine.record_start`, `machine.record_stop`, `machine.record_status` |
| Snapshots | `snapshot.take`, `snapshot.restore`, `snapshot.delete`, `snapshot.list` |
| Workspace | `workspace.flush`, `workspace.resolve`, `workspace.diff` |

`machine.tty_open` answers with the path of a second unix socket the caller
connects to and pipes a raw terminal over, which is what `vmlab shell` does.
`machine.record_start` takes
`machine`, an optional absolute `path` and an `options` object (`fps`, `size`,
`compress_idle`, `timeline`, `max_duration`, `no_audio`, each optional) and
answers with the live recording's status; `machine.record_stop` answers with the path and the
video's length; `machine.record_status` lists live recordings, or one machine's.
`up`, `run`, `machine.start` and `machine.restart` each take a `record` list of
`{machine, path?, options}`. A script records through the lab runtime it is
bound to, not over the socket, so the three `record` commands are CLI-only.

### Events on the wire

A subscriber receives each event as an object with `event` and `data`. The
supervisor forwards every event from every lab daemon it has adopted unchanged,
and adds its own: `lab.daemon_crashed`, `host.disk_low` for the store's
filesystem, `segment.peer.up` and `segment.peer.down`, and the `template.op.*`
family.
